//! Tests the sounds of the installed instruments in the background, so the `instruments` search
//! finds the results kept (`<tools>/cache/sound_checks.json`) instead of playing test notes
//! while the agent waits.
//!
//! - `plan` lists the sounds: each instrument plugin's default sound and its presets, then the
//!   sampled instruments.
//! - `run` tests them one at a time through the `Plugins` seam. A sound with a kept result is
//!   skipped, so a run after a restart carries on where the last one stopped. It waits while
//!   `busy` says the editor is playing, recording or running an agent turn, and one plugin that
//!   fails does not stop the others.
//! - `SoundPrep` runs it on a worker thread at below-normal priority. It starts when the plugin
//!   list is known and again after a plugin scan, and it stops when the app quits. It opens no
//!   window: the plugins run in the plugin host process.
//!
//! `MUSIC_EDITOR_MUTE=1` turns it off, so test runs don't start it.

use crossbeam_channel::{unbounded, Receiver, Sender};
use music_model::seams::{make_plugins, Plugins};
use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// How many sounds of one plugin in a row may fail before the rest of its sounds are left.
const MAX_FAILS_IN_A_ROW: usize = 3;

/// How often a paused run looks again.
pub const PAUSE_POLL: Duration = Duration::from_secs(2);

/// One sound to test: a plugin's default sound (`preset` None), one of its presets, or a
/// sampled instrument (the sampler plugin with the instrument as the preset).
#[derive(Clone, Debug, PartialEq)]
pub struct Sound {
    pub plugin_id: String,
    pub preset: Option<String>,
}

/// What a run did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    /// Sounds tested now.
    pub tested: usize,
    /// Sounds that already had a kept result.
    pub cached: usize,
    /// Sounds that failed to load or crashed, and sounds left because their plugin kept failing.
    pub failed: usize,
    /// The run was stopped before the last sound.
    pub stopped: bool,
}

/// The sounds to test, in order: for each instrument plugin its default sound and its presets,
/// then the sampled instruments. As the search does, a plugin installed in two formats counts
/// once (VST3 first) and sfizz is left to its sampled instruments.
pub fn plan(plugins: &mut dyn Plugins) -> Vec<Sound> {
    let mut list = plugins.list().unwrap_or_default();
    list.retain(|d| d.kind == "instrument" && !d.name.to_lowercase().starts_with("sfizz"));
    list.sort_by_key(|d| d.format != "vst3");
    let mut seen: Vec<String> = vec![];
    let mut out = vec![];
    for d in list {
        if seen.contains(&d.name) {
            continue;
        }
        seen.push(d.name.clone());
        out.push(Sound { plugin_id: d.id.clone(), preset: None });
        for p in plugins.presets(&d.id).unwrap_or_default() {
            if !music_model::commands::not_a_sound(&p) {
                out.push(Sound { plugin_id: d.id.clone(), preset: Some(p) });
            }
        }
    }
    for s in plugins.sampled().unwrap_or_default() {
        out.push(Sound { plugin_id: s.plugin_id, preset: Some(s.name) });
    }
    out
}

/// Test the sounds of `plan`, one at a time. Before each one it waits while `busy()`, polling
/// every `poll`, and it ends at once when `stop` is set.
pub fn run(plugins: &mut dyn Plugins, busy: &dyn Fn() -> bool, stop: &AtomicBool, poll: Duration) -> Outcome {
    let mut out = Outcome::default();
    let mut fails: HashMap<String, usize> = HashMap::new();
    for sound in plan(plugins) {
        if stop.load(Ordering::SeqCst) {
            out.stopped = true;
            return out;
        }
        if fails.get(&sound.plugin_id).copied().unwrap_or(0) >= MAX_FAILS_IN_A_ROW {
            out.failed += 1;
            continue;
        }
        // asked after any wait: a search may have kept the result meanwhile
        while busy() {
            if stop.load(Ordering::SeqCst) {
                out.stopped = true;
                return out;
            }
            std::thread::sleep(poll);
        }
        if stop.load(Ordering::SeqCst) {
            out.stopped = true;
            return out;
        }
        let preset = sound.preset.as_deref();
        if plugins.sound_checked(&sound.plugin_id, preset) {
            out.cached += 1;
            continue;
        }
        match catch_unwind(AssertUnwindSafe(|| plugins.check_sound(&sound.plugin_id, preset))) {
            Ok(Ok(Some(_))) => {
                out.tested += 1;
                fails.remove(&sound.plugin_id);
            }
            // this program can't test sounds
            Ok(Ok(None)) => return out,
            Ok(Err(_)) | Err(_) => {
                out.failed += 1;
                *fails.entry(sound.plugin_id.clone()).or_default() += 1;
            }
        }
    }
    out
}

/// True when `MUSIC_EDITOR_MUTE` is set to anything but "" or "0".
pub fn muted() -> bool {
    mute_value(std::env::var("MUSIC_EDITOR_MUTE").ok().as_deref())
}

fn mute_value(v: Option<&str>) -> bool {
    v.map(|v| !v.is_empty() && v != "0").unwrap_or(false)
}

/// The worker. Dropping it, or `stop`, ends it after the sound it is testing.
pub struct SoundPrep {
    stop: Arc<AtomicBool>,
    wake: Sender<()>,
}

impl SoundPrep {
    /// Start the worker, waiting for the first `start_run`. `busy` says the editor is playing,
    /// recording or running an agent turn. None with `MUSIC_EDITOR_MUTE` set.
    pub fn start(busy: Arc<dyn Fn() -> bool + Send + Sync>) -> Option<SoundPrep> {
        if muted() {
            return None;
        }
        SoundPrep::start_with(busy, make_plugins, PAUSE_POLL)
    }

    /// `start`, with the plugin list and the poll time given, for tests.
    pub fn start_with(busy: Arc<dyn Fn() -> bool + Send + Sync>, make: fn() -> Box<dyn Plugins>, poll: Duration) -> Option<SoundPrep> {
        let stop = Arc::new(AtomicBool::new(false));
        let (wake, rx) = unbounded();
        let flag = stop.clone();
        std::thread::Builder::new()
            .name("sound-prep".into())
            .spawn(move || work(rx, flag, busy, make, poll))
            .ok()?;
        Some(SoundPrep { stop, wake })
    }

    /// Run (again) when the plugin list is known or has changed. A run that is going on finishes
    /// first, then the next one sees the new list.
    pub fn start_run(&self) {
        let _ = self.wake.send(());
    }

    /// End the worker. A sound being tested finishes first; the process may exit meanwhile.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.wake.send(());
    }
}

impl Drop for SoundPrep {
    fn drop(&mut self) {
        self.stop();
    }
}

fn work(rx: Receiver<()>, stop: Arc<AtomicBool>, busy: Arc<dyn Fn() -> bool + Send + Sync>, make: fn() -> Box<dyn Plugins>, poll: Duration) {
    lower_priority();
    while rx.recv().is_ok() {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        // runs asked for while one was going are one run
        while rx.try_recv().is_ok() {}
        let mut plugins = make();
        let busy = busy.clone();
        let _ = catch_unwind(AssertUnwindSafe(|| run(plugins.as_mut(), &*busy, &stop, poll)));
    }
}

/// The tests share the machine with the audio thread and the UI.
fn lower_priority() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use music_model::seams::{PluginDesc, PluginParamDesc, SampledDesc, SeamError, SoundFacts, SR};
    use std::sync::Mutex;

    fn desc(id: &str, name: &str, format: &str) -> PluginDesc {
        PluginDesc {
            id: id.into(),
            name: name.into(),
            vendor: "v".into(),
            version: "1".into(),
            kind: "instrument".into(),
            format: format.into(),
            category: String::new(),
        }
    }

    fn facts() -> SoundFacts {
        SoundFacts { sounds: true, low: 36, high: 84, attack_ms: 5, sustains: true, tone: "warm".into(), load_ms: 10, fingerprint: "f".into(), ..Default::default() }
    }

    /// A plugin list that records what was tested. `kept` is the kept results, `fail` the
    /// plugins whose tests fail, `panics` the ones that crash.
    #[derive(Default)]
    struct Fake {
        list: Vec<PluginDesc>,
        presets: HashMap<String, Vec<String>>,
        sampled: Vec<SampledDesc>,
        kept: Vec<(String, Option<String>)>,
        fail: Vec<String>,
        panics: Vec<String>,
        tested: Arc<Mutex<Vec<(String, Option<String>)>>>,
        on_test: Option<Box<dyn FnMut()>>,
    }

    impl Plugins for Fake {
        fn list(&mut self) -> SR<Vec<PluginDesc>> {
            Ok(self.list.clone())
        }
        fn params(&mut self, _: &str) -> SR<Vec<PluginParamDesc>> {
            Ok(vec![])
        }
        fn presets(&mut self, id: &str) -> SR<Vec<String>> {
            Ok(self.presets.get(id).cloned().unwrap_or_default())
        }
        fn preset_state(&mut self, _: &str, _: &str) -> SR<Vec<u8>> {
            Ok(vec![])
        }
        fn sampled(&mut self) -> SR<Vec<SampledDesc>> {
            Ok(self.sampled.clone())
        }
        fn sound_checked(&mut self, id: &str, preset: Option<&str>) -> bool {
            self.kept.contains(&(id.to_string(), preset.map(String::from)))
        }
        fn check_sound(&mut self, id: &str, preset: Option<&str>) -> SR<Option<SoundFacts>> {
            if let Some(f) = self.on_test.as_mut() {
                f();
            }
            if self.panics.iter().any(|p| p == id) {
                panic!("the plugin crashed");
            }
            if self.fail.iter().any(|p| p == id) {
                return Err(SeamError::User("failed to load".into()));
            }
            let key = (id.to_string(), preset.map(String::from));
            self.tested.lock().unwrap().push(key.clone());
            self.kept.push(key);
            Ok(Some(facts()))
        }
    }

    fn fake() -> Fake {
        let mut f = Fake::default();
        f.list = vec![desc("clap:a", "Alpha", "clap"), desc("vst3:a", "Alpha", "vst3"), desc("vst3:b", "Beta", "vst3"), desc("vst3:sf", "sfizz", "vst3")];
        f.list.push(PluginDesc { kind: "effect".into(), ..desc("vst3:fx", "Echo", "vst3") });
        f.presets.insert("vst3:a".into(), vec!["Pad".into(), "Init".into(), "Bass".into()]);
        f.sampled = vec![SampledDesc { plugin: "sfizz".into(), plugin_id: "vst3:sf".into(), name: "Piano".into(), about: String::new(), keys: String::new() }];
        f
    }

    fn s(id: &str, p: Option<&str>) -> (String, Option<String>) {
        (id.to_string(), p.map(String::from))
    }

    const POLL: Duration = Duration::from_millis(5);

    #[test]
    fn the_plan_goes_plugin_by_plugin_then_the_sampled_instruments() {
        let mut f = fake();
        let plan: Vec<(String, Option<String>)> = plan(&mut f).into_iter().map(|x| (x.plugin_id, x.preset)).collect();
        // one Alpha (VST3), not the effect or sfizz, no "Init" preset
        assert_eq!(plan, [s("vst3:a", None), s("vst3:a", Some("Pad")), s("vst3:a", Some("Bass")), s("vst3:b", None), s("vst3:sf", Some("Piano"))]);
    }

    #[test]
    fn sounds_are_tested_in_order_and_kept_results_are_skipped() {
        let mut f = fake();
        f.kept = vec![s("vst3:a", None), s("vst3:a", Some("Bass"))];
        let tested = f.tested.clone();
        let out = run(&mut f, &|| false, &AtomicBool::new(false), POLL);
        assert_eq!(out, Outcome { tested: 3, cached: 2, failed: 0, stopped: false });
        assert_eq!(*tested.lock().unwrap(), [s("vst3:a", Some("Pad")), s("vst3:b", None), s("vst3:sf", Some("Piano"))]);
        // the same again tests nothing: it resumes after a restart
        let out = run(&mut f, &|| false, &AtomicBool::new(false), POLL);
        assert_eq!(out, Outcome { tested: 0, cached: 5, failed: 0, stopped: false });
    }

    #[test]
    fn a_failing_or_crashing_plugin_does_not_stop_the_others() {
        let mut f = fake();
        f.fail = vec!["vst3:a".into()];
        f.panics = vec!["vst3:b".into()];
        let tested = f.tested.clone();
        let out = run(&mut f, &|| false, &AtomicBool::new(false), POLL);
        // Alpha fails three sounds in a row (its default, Pad, Bass), Beta crashes once
        assert_eq!(out.tested, 1, "{out:?}");
        assert_eq!(out.failed, 4, "{out:?}");
        assert_eq!(*tested.lock().unwrap(), [s("vst3:sf", Some("Piano"))]);
    }

    #[test]
    fn a_plugin_that_keeps_failing_is_left_after_three_sounds() {
        let mut f = fake();
        f.presets.insert("vst3:a".into(), (0..10).map(|i| format!("P{i}")).collect());
        f.fail = vec!["vst3:a".into()];
        let out = run(&mut f, &|| false, &AtomicBool::new(false), POLL);
        assert_eq!(out.failed, 11, "{out:?}");
        assert_eq!(out.tested, 2, "{out:?}");
    }

    #[test]
    fn it_waits_while_busy_and_goes_on_after() {
        let mut f = fake();
        let tested = f.tested.clone();
        // busy for the first five looks, in which nothing is tested
        let looks = std::sync::atomic::AtomicUsize::new(0);
        let seen_while_busy = Arc::new(Mutex::new(vec![]));
        let seen = seen_while_busy.clone();
        let t2 = tested.clone();
        let busy = move || {
            let n = looks.fetch_add(1, Ordering::SeqCst);
            if n < 5 {
                seen.lock().unwrap().push(t2.lock().unwrap().len());
                true
            } else {
                false
            }
        };
        let out = run(&mut f, &busy, &AtomicBool::new(false), POLL);
        assert_eq!(*seen_while_busy.lock().unwrap(), [0, 0, 0, 0, 0]);
        assert_eq!(out.tested, 5);
        assert_eq!(tested.lock().unwrap().len(), 5);
    }

    #[test]
    fn a_result_kept_during_the_wait_is_not_tested_again() {
        let mut f = fake();
        let tested = f.tested.clone();
        let first = Arc::new(AtomicBool::new(true));
        // while it waits for the first sound, a search keeps it
        let kept_by_search = Arc::new(Mutex::new(false));
        let k = kept_by_search.clone();
        let busy = move || {
            if first.swap(false, Ordering::SeqCst) {
                *k.lock().unwrap() = true;
                return true;
            }
            false
        };
        // the fake sees the search's result through this hook on its first look
        let mut plugins = Searched { inner: &mut f, kept_by_search };
        let out = run(&mut plugins, &busy, &AtomicBool::new(false), POLL);
        assert_eq!(out.cached, 1, "{out:?}");
        assert!(!tested.lock().unwrap().contains(&s("vst3:a", None)));
    }

    /// Wraps the fake: once `kept_by_search` is set, the first plugin's default sound counts as kept.
    struct Searched<'a> {
        inner: &'a mut Fake,
        kept_by_search: Arc<Mutex<bool>>,
    }

    impl Plugins for Searched<'_> {
        fn list(&mut self) -> SR<Vec<PluginDesc>> {
            self.inner.list()
        }
        fn params(&mut self, id: &str) -> SR<Vec<PluginParamDesc>> {
            self.inner.params(id)
        }
        fn presets(&mut self, id: &str) -> SR<Vec<String>> {
            self.inner.presets(id)
        }
        fn preset_state(&mut self, id: &str, p: &str) -> SR<Vec<u8>> {
            self.inner.preset_state(id, p)
        }
        fn sampled(&mut self) -> SR<Vec<SampledDesc>> {
            self.inner.sampled()
        }
        fn sound_checked(&mut self, id: &str, preset: Option<&str>) -> bool {
            (*self.kept_by_search.lock().unwrap() && id == "vst3:a" && preset.is_none()) || self.inner.sound_checked(id, preset)
        }
        fn check_sound(&mut self, id: &str, preset: Option<&str>) -> SR<Option<SoundFacts>> {
            self.inner.check_sound(id, preset)
        }
    }

    #[test]
    fn stop_ends_the_run_between_sounds_and_ends_a_wait() {
        let mut f = fake();
        let stop = Arc::new(AtomicBool::new(false));
        let s2 = stop.clone();
        f.on_test = Some(Box::new(move || s2.store(true, Ordering::SeqCst)));
        let out = run(&mut f, &|| false, &stop, POLL);
        assert_eq!(out.tested, 1, "{out:?}");
        assert!(out.stopped);
        // stopped while paused: nothing tested
        let mut f = fake();
        let tested = f.tested.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let s3 = stop.clone();
        let busy = move || {
            s3.store(true, Ordering::SeqCst);
            true
        };
        let out = run(&mut f, &busy, &stop, POLL);
        assert!(out.stopped && out.tested == 0 && tested.lock().unwrap().is_empty(), "{out:?}");
    }

    #[test]
    fn a_program_that_cannot_test_sounds_ends_the_run() {
        struct NoTests;
        impl Plugins for NoTests {
            fn list(&mut self) -> SR<Vec<PluginDesc>> {
                Ok(vec![desc("vst3:a", "Alpha", "vst3")])
            }
            fn params(&mut self, _: &str) -> SR<Vec<PluginParamDesc>> {
                Ok(vec![])
            }
            fn presets(&mut self, _: &str) -> SR<Vec<String>> {
                Ok(vec!["One".into(), "Two".into()])
            }
            fn preset_state(&mut self, _: &str, _: &str) -> SR<Vec<u8>> {
                Ok(vec![])
            }
        }
        let out = run(&mut NoTests, &|| false, &AtomicBool::new(false), POLL);
        assert_eq!(out, Outcome::default());
    }

    #[test]
    fn the_worker_runs_when_asked_pauses_for_busy_and_stops() {
        static TESTED: Mutex<Vec<(String, Option<String>)>> = Mutex::new(vec![]);
        static LISTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        fn make() -> Box<dyn Plugins> {
            LISTS.fetch_add(1, Ordering::SeqCst);
            let mut f = fake();
            f.tested = Arc::new(Mutex::new(vec![]));
            Box::new(Recording(f))
        }
        struct Recording(Fake);
        impl Plugins for Recording {
            fn list(&mut self) -> SR<Vec<PluginDesc>> {
                self.0.list()
            }
            fn params(&mut self, id: &str) -> SR<Vec<PluginParamDesc>> {
                self.0.params(id)
            }
            fn presets(&mut self, id: &str) -> SR<Vec<String>> {
                self.0.presets(id)
            }
            fn preset_state(&mut self, id: &str, p: &str) -> SR<Vec<u8>> {
                self.0.preset_state(id, p)
            }
            fn sampled(&mut self) -> SR<Vec<SampledDesc>> {
                self.0.sampled()
            }
            fn check_sound(&mut self, id: &str, preset: Option<&str>) -> SR<Option<SoundFacts>> {
                TESTED.lock().unwrap().push((id.to_string(), preset.map(String::from)));
                Ok(Some(facts()))
            }
        }
        let busy_now = Arc::new(AtomicBool::new(true));
        let b = busy_now.clone();
        let prep = SoundPrep::start_with(Arc::new(move || b.load(Ordering::SeqCst)), make, Duration::from_millis(5)).unwrap();
        // nothing runs until it is asked
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(LISTS.load(Ordering::SeqCst), 0);
        prep.start_run();
        // busy: asked, but nothing is tested
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(LISTS.load(Ordering::SeqCst), 1);
        assert!(TESTED.lock().unwrap().is_empty());
        busy_now.store(false, Ordering::SeqCst);
        let t0 = std::time::Instant::now();
        while TESTED.lock().unwrap().len() < 5 && t0.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(TESTED.lock().unwrap().len(), 5);
        prep.stop();
        // a run asked after stop does nothing
        prep.start_run();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(LISTS.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn mute_turns_it_off() {
        assert!(mute_value(Some("1")));
        assert!(!mute_value(Some("0")));
        assert!(!mute_value(Some("")));
        assert!(!mute_value(None));
    }
}
