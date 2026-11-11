//! A switch that changes a latency makes no click, by measurement, through the real-time path
//! (`Engine` + `AudioSide`, 256-frame blocks at 48 kHz). The latent device is `LatencyDelay`, a
//! pure delay that reports its length, as a look-ahead or oversampling effect does.
//!
//! - A latent effect that comes in cold (added, in another's place, bypass off) puts out its
//!   first sound `latency` frames late: its side of the crossfade starts there, at weight 0, so
//!   its start is not heard.
//! - A latency that changes moves the timeline of the other paths by the change: their clips,
//!   the delay lines between nodes and a sidechain key crossfade from where they were to where
//!   they are now. Notes go on from where they were sent: none twice, none left out.
//!
//! On a constant 1.0 the right result is 1.0 throughout. On a 100 Hz tone, a crossfade between
//! the tone and the tone moved by `d` frames can step by at most the tone's own step plus the
//! largest difference of the two over the 5 ms fade: `moved_limit(d)`.

#[path = "../examples/audit_common/mod.rs"]
mod common;
use common::*;

use engine::devices::{Ducker, Gain, LatencyDelay, TestSynth, Wave};
use engine::{AudioClip, AudioData, AudioSide, ClipSet, DeviceSlot, Engine, EngineConfig, GraphSpec, Note, NoteClip, NodeId, NodeSpec, Output, SendSpec, SidechainSpec, Tap, TempoMap};
use std::sync::atomic::Ordering;
use std::sync::Arc;

const BLOCK: usize = 256;
const LEN: usize = 6 * 48000;
/// 5 ms.
const XF: usize = 240;
/// The latent device's latency.
const L: u32 = 100;
/// The edit is handed in here; the switch lands on the bar line at frame 96000.
const EDIT: usize = 48128;
const BAR2: usize = 96000;

fn data(x: Vec<f32>) -> Arc<AudioData> {
    Arc::new(AudioData::mono(x))
}
fn one() -> Arc<AudioData> {
    data(vec![1.0; LEN])
}
/// A 100 Hz cosine at 0.5: the bar line lands on a peak, where a cold start steps the most.
fn tone() -> Arc<AudioData> {
    data((0..LEN).map(|i| (0.5 * (2.0 * std::f64::consts::PI * 100.0 * i as f64 / SR).cos()) as f32).collect())
}
fn natural() -> f32 {
    max_step(&sine(100.0, 0.5, 48000), 0, 48000).0
}
/// The largest step of a 5 ms crossfade between the tone and the tone moved by `d` frames.
fn moved_limit(d: u32) -> f32 {
    let diff = 2.0 * 0.5 * (std::f64::consts::PI * 100.0 * d as f64 / SR).sin().abs();
    1.02 * (natural() + diff as f32 / XF as f32)
}

fn latent(id: u64) -> DeviceSlot {
    DeviceSlot::new(id, LatencyDelay::new(L))
}
fn bypassed(mut s: DeviceSlot) -> DeviceSlot {
    s.bypass = true;
    s
}

/// An empty song at 120 BPM, no limiter.
fn base() -> GraphSpec {
    let mut s = GraphSpec::new(SR, BLOCK, TempoMap::constant(SR, 120.0));
    s.master.ceiling_dbtp = None;
    s
}
fn track(id: u64, src: Option<&Arc<AudioData>>) -> NodeSpec {
    let mut n = NodeSpec::new(id, &format!("t{id}"));
    if let Some(src) = src {
        n.clips = Arc::new(ClipSet { audio: vec![AudioClip::new(0, src.clone())], notes: vec![] });
    }
    n
}

/// Play `first`, hand in `second` at `EDIT`; the left channel of 3 s.
fn switch(first: GraphSpec, second: GraphSpec) -> Vec<f32> {
    let (mut eng, mut audio): (Engine, AudioSide) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
    eng.submit(first).unwrap();
    eng.play();
    let mut second = Some(second);
    let frames = 3 * 48000;
    let mut l = vec![0f32; frames];
    let mut r = vec![0f32; frames];
    let mut done = 0;
    while done < frames {
        if done == EDIT {
            eng.submit(second.take().unwrap()).unwrap();
        }
        let n = BLOCK.min(frames - done);
        audio.process(&mut l[done..done + n], &mut r[done..done + n]);
        done += n;
        eng.poll();
    }
    assert!(eng.settled());
    let sh = audio.shared();
    assert_eq!(sh.devices_missing.load(Ordering::Relaxed), 0);
    assert_eq!(sh.garbage_leaked.load(Ordering::Relaxed), 0);
    l
}

/// One track playing `src` with the inserts `a`, then `b`.
fn one_track(src: &Arc<AudioData>, a: &dyn Fn() -> Vec<DeviceSlot>, b: &dyn Fn() -> Vec<DeviceSlot>) -> Vec<f32> {
    let spec = |ins: Vec<DeviceSlot>| {
        let mut s = base();
        let mut n = track(1, Some(src));
        n.inserts = ins;
        s.nodes.push(n);
        s
    };
    switch(spec(a()), spec(b()))
}

#[test]
fn a_latent_effect_that_comes_in_cold_is_not_heard_starting() {
    // (name, before, after, how far the tone moves at the switch)
    let cases: [(&str, &dyn Fn() -> Vec<DeviceSlot>, &dyn Fn() -> Vec<DeviceSlot>, u32); 6] = [
        ("added", &Vec::new, &|| vec![latent(7)], L),
        ("in another's place", &|| vec![latent(7)], &|| vec![latent(8)], 0),
        ("in place of one without latency", &|| vec![DeviceSlot::new(7, Gain::new(0.0))], &|| vec![latent(8)], L),
        ("bypass off, the device kept", &|| vec![bypassed(latent(7))], &|| vec![DeviceSlot::keep(7)], L),
        ("bypass off, a new device", &|| vec![bypassed(latent(7))], &|| vec![latent(8)], L),
        ("added after another", &|| vec![DeviceSlot::new(7, Gain::new(0.0))], &|| vec![DeviceSlot::keep(7), latent(8)], L),
    ];
    for (name, a, b, moved) in cases {
        let d = one_track(&one(), a, b);
        let (dc, at) = max_step(&d, 40000, d.len());
        // the delayed 1.0 joins the 1.0 it fades from: nothing moves
        assert!(dc < 1e-6, "{name}: step {dc} at {at} on a constant 1.0");
        let t = one_track(&tone(), a, b);
        let (tn, at) = max_step(&t, 40000, t.len());
        assert!(tn < moved_limit(moved), "{name}: step {tn} at {at} on the tone, limit {}", moved_limit(moved));
    }
}

#[test]
fn a_latent_effect_removed_or_bypassed_fades_out_running() {
    let cases: [(&str, &dyn Fn() -> Vec<DeviceSlot>, &dyn Fn() -> Vec<DeviceSlot>); 3] = [
        ("removed", &|| vec![latent(7)], &Vec::new),
        ("bypass on, the device kept", &|| vec![latent(7)], &|| vec![bypassed(DeviceSlot::keep(7))]),
        ("bypass on, a new device", &|| vec![latent(7)], &|| vec![bypassed(latent(8))]),
    ];
    for (name, a, b) in cases {
        let d = one_track(&one(), a, b);
        let (dc, at) = max_step(&d, 40000, d.len());
        assert!(dc < 1e-6, "{name}: step {dc} at {at} on a constant 1.0");
        let t = one_track(&tone(), a, b);
        let (tn, at) = max_step(&t, 40000, t.len());
        assert!(tn < moved_limit(L), "{name}: step {tn} at {at} on the tone, limit {}", moved_limit(L));
    }
}

/// Track 1 plays `src`; track 2 is silent and gets or loses the latent effect, so the paths
/// around it move by `L`. `wire` routes the tracks.
fn other_path(src: &Arc<AudioData>, wire: &dyn Fn(&mut GraphSpec, &mut NodeSpec, &mut NodeSpec, bool), add: bool) -> Vec<f32> {
    // `wire` gets `true` for the second graph: it keeps the devices it made in the first
    let spec = |latent_on: bool, second: bool| {
        let mut s = base();
        let mut t1 = track(1, Some(src));
        let mut t2 = track(2, None);
        if latent_on {
            t2.inserts.push(latent(7));
        }
        wire(&mut s, &mut t1, &mut t2, second);
        s.nodes.push(t1);
        s.nodes.push(t2);
        s
    };
    switch(spec(!add, false), spec(add, true))
}

/// A ducker keyed by track 2 (silent: it passes the sound as it is); `keep`: the one already
/// there.
fn keyed_by_2(t: &mut NodeSpec, keep: bool) {
    let mut duck = if keep { DeviceSlot::keep(30) } else { DeviceSlot::new(30, Ducker::new(12.0, 0.5, 5.0)) };
    duck.sidechain = Some(SidechainSpec { from: NodeId(2), tap: Tap::PreFader });
    t.inserts.push(duck);
}

#[test]
fn a_latency_change_on_one_track_moves_the_other_paths_with_a_crossfade() {
    let cases: [(&str, &dyn Fn(&mut GraphSpec, &mut NodeSpec, &mut NodeSpec, bool)); 4] = [
        // the line from track 1 into the master moves
        ("both to the master", &|_, _, _, _| {}),
        // the line from track 1 into the group moves
        ("both into a group", &|s, t1, t2, _| {
            t1.output = Output::Node(NodeId(5));
            t2.output = Output::Node(NodeId(5));
            s.nodes.push(NodeSpec::new(5, "group"));
        }),
        // the send's line into the return moves
        ("a send to a return", &|s, t1, _, second| {
            t1.output = Output::None;
            t1.sends.push(SendSpec { to: NodeId(50), level_db: 0.0, pre_fader: true });
            let mut r = NodeSpec::new(50, "ret");
            r.inserts.push(if second { DeviceSlot::keep(60) } else { DeviceSlot::new(60, Gain::new(0.0)) });
            s.nodes.push(r);
        }),
        // track 1 waits for its sidechain key, track 2: its own timeline moves, and its clip
        ("track 1 keyed by track 2", &|_, t1, _, second| keyed_by_2(t1, second)),
    ];
    let mut bad = vec![];
    for (name, wire) in cases {
        for add in [true, false] {
            let what = if add { "added" } else { "removed" };
            let d = other_path(&tone(), wire, add);
            let (st, at) = max_step(&d, 40000, d.len());
            if st >= moved_limit(L) {
                bad.push(format!("{name}, {what}: step {st} at {at}, limit {}", moved_limit(L)));
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

#[test]
fn a_sidechain_line_whose_delay_changes_keeps_the_key() {
    // Track 3 plays 1.0 through a 100-frame latent effect, then a ducker keyed by track 1's
    // constant -20 dBFS (half way into the ducker's range). The key's own latency goes from 0 to
    // 50 (the key line from 100 frames to 50) and back. The key is constant, so the ducked level
    // is too, if the key goes on without a gap.
    // the second graph keeps track 3's devices
    let spec = |key_lat: u32, first: bool| {
        let mut s = base();
        let mut t1 = track(1, Some(&data(vec![0.1; LEN])));
        t1.output = Output::None;
        if key_lat > 0 {
            t1.inserts.push(DeviceSlot::new(7, LatencyDelay::new(key_lat)));
        }
        let mut t3 = track(3, Some(&one()));
        t3.inserts.push(if first { DeviceSlot::new(31, LatencyDelay::new(L)) } else { DeviceSlot::keep(31) });
        let mut duck = if first { DeviceSlot::new(30, Ducker::new(12.0, 0.5, 5.0)) } else { DeviceSlot::keep(30) };
        duck.sidechain = Some(SidechainSpec { from: NodeId(1), tap: Tap::PreFader });
        t3.inserts.push(duck);
        s.nodes.push(t1);
        s.nodes.push(t3);
        s
    };
    let mut bad = vec![];
    for (what, a, b) in [("shorter", 0, 50), ("longer", 50, 0)] {
        let d = switch(spec(a, true), spec(b, false));
        let (st, at) = max_step(&d, 40000, d.len());
        if st >= 1e-5 {
            bad.push(format!("the key line {what}: step {st} at {at} on the ducked 1.0 ({} before the switch)", d[BAR2 - 1]));
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

#[test]
fn notes_go_on_from_where_they_were_sent_when_the_timeline_moves() {
    // The synth on track 1 waits for its sidechain key, track 2, which gets or loses the latent
    // effect: the synth's timeline moves by L at the switch. A note starts between the old and
    // the new position.
    let at = (BAR2 - L as usize / 2) as i64;
    let len = 9600u64;
    // the second graph keeps the synth and the ducker
    let spec = |latent_on: bool, second: bool| {
        let mut s = base();
        let mut t1 = NodeSpec::new(1, "synth");
        t1.instrument = Some(if second { DeviceSlot::keep(10) } else { DeviceSlot::new(10, TestSynth::new(Wave::Sine)) });
        t1.clips = Arc::new(ClipSet { audio: vec![], notes: vec![NoteClip::new(at, len, vec![Note { start: 0, length: len, key: 69, velocity: 1.0, release: 0.0, channel: 0 }])] });
        keyed_by_2(&mut t1, second);
        let mut t2 = track(2, None);
        t2.output = Output::None;
        if latent_on {
            t2.inserts.push(latent(7));
        }
        s.nodes.push(t1);
        s.nodes.push(t2);
        s
    };
    let peak = |x: &[f32]| x.iter().fold(0f32, |m, v| m.max(v.abs()));
    // the note alone, with no switch
    let alone = switch(spec(false, false), spec(false, true));
    let one_note = peak(&alone[BAR2..BAR2 + 4800]);
    assert!(one_note > 0.1, "{one_note}");
    let end = at as usize + len as usize + L as usize + 48000 / 5;
    // added: the timeline moves back by L; the note was sent before the switch, not again
    let d = switch(spec(false, false), spec(true, true));
    let p = peak(&d[BAR2..BAR2 + 4800]);
    assert!((p - one_note).abs() < 0.02 * one_note, "added: peak {p}, one note {one_note}");
    assert!(peak(&d[end..]) < 1e-4, "added: {} after the note", peak(&d[end..]));
    // removed: the timeline moves on by L; the note in between is sent, late by what it missed
    let d = switch(spec(true, false), spec(false, true));
    let p = peak(&d[BAR2..BAR2 + 4800]);
    assert!((p - one_note).abs() < 0.02 * one_note, "removed: peak {p}, one note {one_note}");
    assert!(peak(&d[end..]) < 1e-4, "removed: {} after the note", peak(&d[end..]));
}
