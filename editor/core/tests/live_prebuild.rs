//! Sound options built in the background (docs/editor.md part 6, "Play"): an offer starts its
//! options' builds, playing an option after its build builds nothing, playing during a build joins
//! it, a pick or a new offer stops the builds still waiting, and a failed build marks only its
//! option. A hook in the sample builder counts and holds the builds, so the tests check counts and
//! order and never how long anything took.
//!
//! Run: cargo test --release -p music-editor-core --test live_prebuild

mod common;
use common::live::*;
use editor_core::playback::samples::{BuildHook, PreOffer, PreOption, PreState};
use std::sync::{Arc, Condvar, Mutex};

const BAR: i64 = 96000;

#[derive(Default)]
struct HState {
    /// (sample, key, built ahead for an option), in the order the builds began.
    calls: Vec<(String, String, bool)>,
    held: bool,
    /// The n-th build ahead (from 0) that fails.
    fail_ahead: Option<usize>,
    ahead_seen: usize,
}

#[derive(Default)]
struct Hook {
    st: Mutex<HState>,
    cv: Condvar,
}

impl Hook {
    fn new(held: bool, fail_ahead: Option<usize>) -> Arc<Hook> {
        let h = Hook::default();
        *h.st.lock().unwrap() = HState { held, fail_ahead, ..Default::default() };
        Arc::new(h)
    }
    fn calls(&self) -> Vec<(String, String, bool)> {
        self.st.lock().unwrap().calls.clone()
    }
    fn release(&self) {
        self.st.lock().unwrap().held = false;
        self.cv.notify_all();
    }
    fn hold(&self) {
        self.st.lock().unwrap().held = true;
    }
}

impl BuildHook for Hook {
    fn before(&self, sample: &str, key: &str, ahead: bool) -> Result<(), String> {
        let mut s = self.st.lock().unwrap();
        s.calls.push((sample.to_string(), key.to_string(), ahead));
        if ahead {
            let i = s.ahead_seen;
            s.ahead_seen += 1;
            if s.fail_ahead == Some(i) {
                return Err("fake: the build failed\nsecond line".into());
            }
        }
        while s.held {
            s = self.cv.wait(s).unwrap();
        }
        Ok(())
    }
}

fn lead(edits: &str) -> String {
    song_text(1, edits, 0.0)
}

/// A rig whose song's own samples are built (the hook is not held yet), and the builds so far.
fn rig(tag: &str, hook: &Arc<Hook>) -> (Rig, usize) {
    let h: Arc<dyn BuildHook> = hook.clone();
    let mut rig = Rig::new_hooked(tag, &lead(""), h);
    rig.ready(1);
    let base = hook.calls().len();
    assert_eq!(base, 3, "the song builds its three samples once: {:?}", hook.calls());
    (rig, base)
}

/// An offer of options that differ in the lead's level: each builds its own lead sample.
fn offer(rig: &Rig, name: &str, levels: &[i32]) -> PreOffer {
    PreOffer {
        name: name.into(),
        options: levels.iter().enumerate().map(|(i, l)| PreOption { n: i as i64 + 1, song: Ok(Arc::new(rig.song(&lead(&format!("\"normalize {l}\""))))) }).collect(),
    }
}

fn option_song(rig: &Rig, level: i32) -> music_model::song::Song {
    rig.song(&lead(&format!("\"normalize {level}\"")))
}

fn ahead_calls(hook: &Hook, base: usize) -> Vec<(String, String, bool)> {
    hook.calls()[base..].to_vec()
}

#[test]
fn an_offer_starts_its_builds_in_order() {
    let hook = Hook::new(false, None);
    let (mut rig, base) = rig("pre_start", &hook);
    let n = rig.player.prebuild(vec![offer(&rig, "lead", &[-6, -12, -24])]);
    rig.wait("every option built", |p| p.prebuild_settled(n));
    let st = rig.player.prebuild_states();
    assert_eq!(st.iter().map(|s| (s.0.as_str(), s.1, s.2.clone())).collect::<Vec<_>>(), vec![("lead", 1, PreState::Ready), ("lead", 2, PreState::Ready), ("lead", 3, PreState::Ready)]);
    let calls = ahead_calls(&hook, base);
    assert_eq!(calls.len(), 3, "one build for each option's lead, none for the samples that didn't change: {calls:?}");
    assert!(calls.iter().all(|c| c.0 == "l" && c.2), "{calls:?}");
    let mut keys: Vec<_> = calls.iter().map(|c| c.1.clone()).collect();
    keys.sort();
    keys.dedup();
    assert_eq!(keys.len(), 3, "three different chain keys");
    // asked again with the same options: the keys are known, nothing builds
    let n = rig.player.prebuild(vec![offer(&rig, "lead", &[-6, -12, -24])]);
    rig.wait("the options checked again", |p| p.prebuild_settled(n));
    assert_eq!(ahead_calls(&hook, base).len(), 3);
}

#[test]
fn play_after_a_build_builds_nothing() {
    let hook = Hook::new(false, None);
    let (mut rig, base) = rig("pre_play", &hook);
    let n = rig.player.prebuild(vec![offer(&rig, "lead", &[-6, -24])]);
    rig.wait("both options built", |p| p.prebuild_settled(n));
    assert_eq!(ahead_calls(&hook, base).len(), 2);
    for level in [-6, -24, -6] {
        rig.player.audition(option_song(&rig, level), 0, BAR);
        rig.wait("the option to play", |p| p.audition_state() == Some("playing"));
    }
    assert_eq!(ahead_calls(&hook, base).len(), 2, "playing the built options builds nothing: {:?}", hook.calls());
    // it was the prebuilt entry the play took: the build count says so, and a pick of it (the
    // song changing to it) builds nothing either
    rig.player.audition_stop();
    rig.change(&lead("\"normalize -24\""));
    rig.ready(2);
    assert_eq!(hook.calls().len(), base + 2, "{:?}", hook.calls());
}

#[test]
fn play_during_a_build_joins_it() {
    let hook = Hook::new(true, None);
    let h: Arc<dyn BuildHook> = hook.clone();
    let mut rig = Rig::new_hooked("pre_join", &lead(""), h);
    // the song's own builds wait on the hold too: let them finish first
    hook.release();
    rig.ready(1);
    let base = hook.calls().len();
    hook.hold();
    let n = rig.player.prebuild(vec![offer(&rig, "lead", &[-6, -24])]);
    rig.wait("option 1 to be in its build", |_| hook.calls().len() == base + 1);
    // play option 1 while its build is going
    rig.player.audition(option_song(&rig, -6), 0, BAR);
    assert_eq!(rig.player.audition_state(), Some("waiting"));
    hook.release();
    rig.wait("the option to play", |p| p.audition_state() == Some("playing"));
    rig.wait("the other option built", |p| p.prebuild_settled(n));
    let calls = ahead_calls(&hook, base);
    assert_eq!(calls.len(), 2, "option 1 once, option 2 once: {calls:?}");
    assert!(calls.iter().all(|c| c.2), "playing started no build of its own: {calls:?}");
    assert_ne!(calls[0].1, calls[1].1);
}

#[test]
fn a_pick_or_a_new_offer_stops_the_builds_still_waiting() {
    let hook = Hook::new(true, None);
    let h: Arc<dyn BuildHook> = hook.clone();
    let mut rig = Rig::new_hooked("pre_cancel", &lead(""), h);
    hook.release();
    rig.ready(1);
    let base = hook.calls().len();

    // a pick: the wanted set goes empty while option 1 builds
    hook.hold();
    rig.player.prebuild(vec![offer(&rig, "lead", &[-6, -12, -24])]);
    rig.wait("option 1 to be in its build", |_| hook.calls().len() == base + 1);
    rig.player.prebuild(vec![]);
    hook.release();
    rig.change(&lead("\"normalize -6\""));
    rig.ready(2);
    assert_eq!(ahead_calls(&hook, base).len(), 1, "only the build that had begun: {:?}", hook.calls());
    assert!(rig.player.prebuild_states().is_empty());

    // a new offer under the same name replaces the options that waited
    let base = hook.calls().len();
    hook.hold();
    rig.player.prebuild(vec![offer(&rig, "bass", &[-30, -31, -32])]);
    rig.wait("option 1 to be in its build", |_| hook.calls().len() == base + 1);
    let n = rig.player.prebuild(vec![offer(&rig, "bass", &[-40])]);
    hook.release();
    rig.wait("the new option built", |p| p.prebuild_settled(n));
    let st = rig.player.prebuild_states();
    assert_eq!(st.iter().map(|s| (s.1, s.2.clone())).collect::<Vec<_>>(), vec![(1, PreState::Ready)]);
    assert_eq!(ahead_calls(&hook, base).len(), 2, "the build that had begun, and the new option: {:?}", hook.calls());
}

#[test]
fn a_failed_build_marks_only_its_option() {
    let hook = Hook::new(false, Some(0));
    let (mut rig, base) = rig("pre_fail", &hook);
    let n = rig.player.prebuild(vec![offer(&rig, "lead", &[-6, -24])]);
    rig.wait("both options done", |p| p.prebuild_settled(n));
    let st = rig.player.prebuild_states();
    assert_eq!(st[0].2, PreState::Failed("fake: the build failed".into()), "one short line");
    assert_eq!(st[1].2, PreState::Ready);
    // the other option plays without another build; the failed one is not tried again
    rig.player.audition(option_song(&rig, -24), 0, BAR);
    rig.wait("option 2 to play", |p| p.audition_state() == Some("playing"));
    assert_eq!(ahead_calls(&hook, base).len(), 2, "{:?}", hook.calls());
    let n = rig.player.prebuild(vec![offer(&rig, "lead", &[-6, -24])]);
    rig.wait("the options checked again", |p| p.prebuild_settled(n));
    assert_eq!(ahead_calls(&hook, base).len(), 2, "a failed key is not built again: {:?}", hook.calls());
    assert_eq!(rig.player.prebuild_states()[0].2, PreState::Failed("fake: the build failed".into()));
    // an option that can't be made is marked the same way, the others stay
    let n = rig.player.prebuild(vec![PreOffer {
        name: "lead".into(),
        options: vec![PreOption { n: 1, song: Err("option 1 no longer works on the song: no track clap\nmore".into()) }, PreOption { n: 2, song: Ok(Arc::new(option_song(&rig, -24))) }],
    }]);
    rig.wait("the options checked again", |p| p.prebuild_settled(n));
    let st = rig.player.prebuild_states();
    assert_eq!(st[0].2, PreState::Failed("option 1 no longer works on the song: no track clap".into()));
    assert_eq!(st[1].2, PreState::Ready);
}
