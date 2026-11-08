//! The adapter in the engine, against the plugin host's built-in test plugins (no installed
//! plugins needed): `internal:sine` (an instrument with gain, pitch and a meter it sets itself)
//! and `internal:delay` (an effect whose delay is its latency). Covers src/device.rs and
//! src/handle.rs: notes, set values, automation, the value cache, the plugin's own edits, delay
//! compensation and latency changes, missed deadlines, crashes and restarts, state, offline
//! renders.
//!
//! Run: cargo test -p music-plugdev --test internal

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::*;
use engine::automation::{Curve, Point, Shape};
use engine::devices::{TestSynth, Wave};
use engine::{AudioClip, AudioData, ClipSet, Device, DeviceId, DeviceSlot, Engine, EngineConfig, GraphSpec, Lane, NodeId, NodeSpec, Note, NoteClip, RenderOptions, Target, TempoMap};
use plughost::PluginRef;
use plugdev::{DeviceOptions, EditKind, Notice, PluginDevice, PluginHandle};

const SR: f64 = 48000.0;
const BLOCK: usize = 256;
const SINE: u64 = 10;
const DELAY: u64 = 20;

/// Real-time deadline for tests that check behavior, not timing. The test loop isn't paced,
/// so one late block from a busy machine (the default deadline is 2.7 ms) would make every
/// following block miss too, until the host caught up. The host's audio thread runs at Pro
/// Audio priority, so 250 ms holds with every core busy.
const PATIENT: Duration = Duration::from_millis(250);

/// Real-time options with the `PATIENT` deadline.
fn patient() -> DeviceOptions {
    DeviceOptions { deadline: Some(PATIENT), ..DeviceOptions::default() }
}

fn sine(opts: DeviceOptions) -> (PluginDevice, PluginHandle) {
    PluginDevice::launch(host_opts(), PluginRef::internal("sine"), opts).unwrap()
}

fn delay(opts: DeviceOptions) -> (PluginDevice, PluginHandle) {
    PluginDevice::launch(host_opts(), PluginRef::internal("delay"), opts).unwrap()
}

fn spec() -> GraphSpec {
    let mut s = GraphSpec::new(SR, BLOCK, TempoMap::constant(SR, 120.0));
    s.master.ceiling_dbtp = None;
    s
}

fn note(start: u64, length: u64, key: u8, velocity: f32) -> Note {
    Note { start, length, key, velocity, release: 0.0, channel: 0 }
}

/// A node playing `notes` on a device in its instrument slot.
fn synth_node(id: u64, slot: DeviceSlot, notes: Vec<Note>, length: u64) -> NodeSpec {
    let mut n = NodeSpec::new(id, "synth");
    n.instrument = Some(slot);
    n.clips = Arc::new(ClipSet { audio: vec![], notes: vec![NoteClip::new(0, length, notes)] });
    n
}

fn hold(points: &[(i64, f32)]) -> Curve {
    Curve::new(points.iter().map(|&(frame, value)| Point { frame, value, shape: Shape::Hold }).collect()).unwrap()
}

fn lane(device: u64, param: u32, curve: Curve) -> Lane {
    Lane { target: Target::Param { device: DeviceId(device), param }, curve }
}

fn wait_notice(h: &mut PluginHandle, what: impl Fn(&Notice) -> bool, limit: Duration) -> Option<Notice> {
    let t = Instant::now();
    while t.elapsed() < limit {
        if let Some(n) = h.poll().into_iter().find(|n| what(n)) {
            return Some(n);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    None
}

#[test]
fn notes_play_at_pitch_and_level_in_an_offline_render() {
    let (dev, h) = sine(DeviceOptions::offline());
    assert_eq!(dev.info().kind, engine::DeviceKind::Instrument);
    let mut s = spec();
    s.nodes.push(synth_node(1, DeviceSlot::boxed(SINE, Box::new(dev)), vec![note(0, 19200, 69, 0.8)], 24000));
    let r = engine::render(s, &RenderOptions::frames(0, 24000)).unwrap();
    let f = pitch(&r.audio[0][2400..19000], SR).unwrap();
    println!("A4 through the adapter: {f:.2} Hz, peak {:.4}", peak(&r.audio[0]));
    assert!(cents(f, 440.0).abs() < 2.0, "{f} Hz");
    // gain 0.5 x velocity 0.8
    assert!((peak(&r.audio[0][..19200]) - 0.4).abs() < 0.01);
    assert_eq!(peak(&r.audio[0][19200..]), 0.0, "note-off at its frame");
    assert_eq!(r.audio[0], r.audio[1]);
    let st = h.stats();
    assert_eq!((st.missed, st.dead, st.busy), (0, 0, 0));
    assert_eq!(st.blocks, (24000f64 / BLOCK as f64).ceil() as u64);
}

#[test]
fn automation_is_sample_accurate() {
    let (dev, h) = sine(DeviceOptions::offline());
    let mut s = spec();
    let mut n = synth_node(1, DeviceSlot::boxed(SINE, Box::new(dev)), vec![note(0, 48000, 69, 1.0)], 48000);
    // gain 0.5, to 0 at frame 10007; pitch +12 semitones (plain) from frame 20000
    n.automation.push(lane(SINE, 0, hold(&[(0, 0.5), (10007, 0.0), (15000, 0.5)])));
    n.automation.push(lane(SINE, 1, hold(&[(0, 0.0), (20000, 12.0)])));
    s.nodes.push(n);
    let r = engine::render(s, &RenderOptions::frames(0, 40000)).unwrap();
    let l = &r.audio[0];
    assert!(l[10006].abs() > 1e-4, "sound before the step");
    assert_eq!(peak(&l[10007..15000]), 0.0, "gain 0 from frame 10007 exactly");
    assert!(l[15000].abs() > 0.0 || l[15001].abs() > 0.0, "back at 15000");
    let before = pitch(&l[15100..19900], SR).unwrap();
    let after = pitch(&l[20100..39000], SR).unwrap();
    println!("pitch automation: {before:.2} Hz -> {after:.2} Hz");
    assert!(cents(before, 440.0).abs() < 2.0);
    assert!(cents(after, 880.0).abs() < 2.0);
    // the cache holds the last automated values
    assert_eq!(h.value(0), Some(0.5));
    assert!((h.value(1).unwrap() - 12.0).abs() < 1e-6);
}

#[test]
fn an_automated_ramp_reaches_the_plugin_smoothly() {
    let (dev, _h) = sine(DeviceOptions::offline());
    let mut s = spec();
    let mut n = synth_node(1, DeviceSlot::boxed(SINE, Box::new(dev)), vec![note(0, 48000, 69, 1.0)], 48000);
    // gain 1 -> 0 over one second
    n.automation.push(lane(SINE, 0, Curve::new(vec![Point { frame: 0, value: 1.0, shape: Shape::Linear }, Point { frame: 48000, value: 0.0, shape: Shape::Linear }]).unwrap()));
    s.nodes.push(n);
    let r = engine::render(s, &RenderOptions::frames(0, 48000)).unwrap();
    // the envelope of each 440 Hz cycle follows the ramp
    let mut worst = 0f64;
    for k in 1..40 {
        let a = k * 1200;
        let got = peak(&r.audio[0][a..a + 110]) as f64;
        let want = 1.0 - (a + 55) as f64 / 48000.0;
        worst = worst.max((got - want).abs());
    }
    println!("ramp envelope: worst error {worst:.5}");
    assert!(worst < 0.004, "{worst}");
}

#[test]
fn set_values_and_the_plugins_own_edits_reach_the_cache() {
    let (dev, mut h) = sine(patient());
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
    let mut s = spec();
    s.nodes.push(synth_node(1, DeviceSlot::boxed(SINE, Box::new(dev)), vec![note(0, 96000, 69, 0.8)], 96000));
    eng.submit(s).unwrap();
    eng.play();
    let out = play(&mut eng, &mut audio, 24000, &[480], |f, e| {
        if f == 12000 {
            e.set_param(DeviceId(SINE), 0, 0.25);
        }
    });
    let a = peak(&out[0][4800..11000]);
    let b = peak(&out[0][14000..24000]);
    println!("set value: peak {a:.4} -> {b:.4}");
    assert!((a - 0.4).abs() < 0.01 && (b - 0.2).abs() < 0.01);
    assert_eq!(h.value(0), Some(0.25));
    assert_eq!(h.remote().get_param(0).unwrap().0, 0.25, "the plugin has it too");
    // the sine's meter (read-only, set by the plugin each block) comes back as edits
    let mut seen = vec![];
    h.edits(|e| seen.push(e));
    let last = seen.iter().rev().find(|e| e.id == 2).expect("meter edits");
    let EditKind::Value { plain, normalized } = last.kind else { panic!("{last:?}") };
    println!("{} plugin edits; last meter {plain:.4} at frame {}", seen.len(), last.frame);
    assert!((plain - 0.2).abs() < 0.01 && plain == normalized);
    assert!(last.frame > 12000 && last.frame < 24000);
    assert!((h.value(2).unwrap() - 0.2).abs() < 0.01);
    assert_eq!(h.stats().missed, 0);
}

#[test]
fn stop_releases_held_notes() {
    let (dev, h) = sine(patient());
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
    let mut s = spec();
    s.nodes.push(synth_node(1, DeviceSlot::boxed(SINE, Box::new(dev)), vec![note(0, 480000, 69, 0.8)], 480000));
    eng.submit(s).unwrap();
    eng.play();
    let mut stop_at = 0;
    let out = play(&mut eng, &mut audio, 24000, &[256], |f, e| {
        if f >= 12000 && stop_at == 0 {
            stop_at = f;
            e.stop();
        }
    });
    // no missed block, so the silence below is the plugin's own, not a missed block's
    assert_eq!(h.stats().missed, 0, "{:?}", h.stats());
    assert!(peak(&out[0][6000..12000]) > 0.3);
    assert_eq!(peak(&out[0][stop_at + 1024..]), 0.0, "the note-off went to the plugin");
}

/// A dry track and the same impulse through the test delay: both land on the same frame.
fn pdc_spec(slot: DeviceSlot, at: i64) -> GraphSpec {
    let mut s = spec();
    let imp = Arc::new(AudioData::mono(vec![0.25]));
    let clips = Arc::new(ClipSet { audio: vec![AudioClip::new(at, imp)], notes: vec![] });
    let mut dry = NodeSpec::new(1, "dry");
    dry.clips = clips.clone();
    let mut wet = NodeSpec::new(2, "wet");
    wet.clips = clips;
    wet.inserts.push(slot);
    s.nodes.push(dry);
    s.nodes.push(wet);
    s
}

#[test]
fn delay_compensation_lines_up_a_dry_track() {
    for frames in [64u32, 300] {
        let (mut dev, h) = delay(DeviceOptions::offline());
        if frames != 64 {
            dev.set_param(0, frames as f64); // plain value: samples
        }
        let mut o = RenderOptions::frames(0, 4000);
        o.stems = vec![NodeId(1), NodeId(2)];
        let r = engine::render(pdc_spec(DeviceSlot::boxed(DELAY, Box::new(dev)), 1000), &o).unwrap();
        println!("delay {frames}: graph latency {}, master peak {} at {:?}", r.latency, peak(&r.audio[0]), first_above(&r.audio[0], 0.0));
        assert_eq!(r.latency, frames);
        assert_eq!(first_above(&r.audio[0], 0.0), Some(1000));
        assert_eq!(r.audio[0][1000], 0.5, "dry and wet add up on one frame");
        assert_eq!(r.audio[0].iter().filter(|v| **v != 0.0).count(), 1);
        for st in &r.stems {
            assert_eq!(first_above(&st.audio[0], 0.0), Some(1000), "stem {}", st.name);
        }
        assert_eq!(h.latency(), frames);
    }
}

#[test]
fn a_latency_change_while_playing_asks_for_a_new_graph() {
    let (dev, mut h) = delay(patient());
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
    let at = (3.0 * SR) as i64; // after the bar-2 switch at 2 s
    eng.submit(pdc_spec(DeviceSlot::boxed(DELAY, Box::new(dev)), at)).unwrap();
    eng.play();
    let mut out = play(&mut eng, &mut audio, 9600, &[480], |_, _| {});
    assert_eq!(eng.shared.live_latency.load(std::sync::atomic::Ordering::Relaxed), 64);
    // the plugin changes its latency (as a real plugin does when a mode changes)
    h.remote().set_param(0, 200.0 / 1024.0).unwrap();
    let n = wait_notice(&mut h, |n| matches!(n, Notice::LatencyChanged { .. }), Duration::from_secs(2));
    assert_eq!(n, Some(Notice::LatencyChanged { latency: 200 }));
    // the app records the new latency and submits the same song again, keeping the device
    assert!(eng.set_device_latency(DeviceId(DELAY), 200));
    assert_eq!(eng.device_latency(DeviceId(DELAY)), Some(200));
    eng.submit(pdc_spec(DeviceSlot::keep(DELAY), at)).unwrap();
    let rest = play(&mut eng, &mut audio, (4.0 * SR) as usize - 9600, &[480, 333, 1024], |_, _| {});
    out[0].extend_from_slice(&rest[0]);
    assert!(eng.settled());
    assert_eq!(eng.shared.live_latency.load(std::sync::atomic::Ordering::Relaxed), 200);
    // playback output runs the graph latency behind the timeline
    let hit = first_above(&out[0], 0.0);
    println!("after the rebuild: impulse at {hit:?} (timeline {at} + latency 200), value {}", out[0][hit.unwrap()]);
    assert_eq!(hit, Some(at as usize + 200));
    assert_eq!(out[0][at as usize + 200], 0.5, "dry and wet on one frame");
    assert_eq!(out[0].iter().filter(|v| **v != 0.0).count(), 1);
    assert_eq!(h.latency(), 200);
}

#[test]
fn a_hung_plugin_misses_deadlines_in_silence_and_restarts() {
    // a deadline well over a busy machine's scheduling delay (see PATIENT), and well under the
    // 500 ms the hung blocks may take in all
    let deadline = Duration::from_millis(100);
    let opts = DeviceOptions { deadline: Some(deadline), stall_after: Some(4), ..DeviceOptions::default() };
    let (dev, mut h) = sine(opts);
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
    let mut s = spec();
    // a short note every 0.1 s
    let notes = (0..40).map(|k| note(k * 4800, 4000, 69, 0.8)).collect();
    s.nodes.push(synth_node(1, DeviceSlot::boxed(SINE, Box::new(dev)), notes, 192000));
    eng.submit(s).unwrap();
    eng.play();
    let a = play(&mut eng, &mut audio, 9600, &[256], |_, _| {});
    assert_eq!(h.stats().missed, 0, "before the hang: {:?}", h.stats());
    assert!(peak(&a[0]) > 0.3);
    h.remote().test_hang().unwrap();
    let t = Instant::now();
    let b = play(&mut eng, &mut audio, 9600, &[256], |_, _| {});
    let took = t.elapsed();
    let st = h.stats();
    println!("hung: 9600 frames in {took:?}, missed {} of {} blocks", st.missed, st.missed + st.blocks);
    assert!(st.missed >= 36, "{st:?}");
    assert_eq!(peak(&b[0][512..]), 0.0, "silence while it hangs");
    // one block waits out the deadline; the rest see the host still busy and return at once
    assert!(took < Duration::from_millis(500), "the engine is not held up: {took:?}");
    assert!(took < deadline * 3, "only one block waited for the deadline: {took:?}");
    let n = h.poll();
    assert!(n.contains(&Notice::Stalled { missed: 4 }), "{n:?}");
    h.restart(None).unwrap();
    assert!(h.is_alive());
    let missed = h.stats().missed;
    let c = play(&mut eng, &mut audio, 14400, &[256], |_, _| {});
    assert_eq!(h.stats().missed, missed, "after the restart: {:?}", h.stats());
    assert!(peak(&c[0][4800..]) > 0.3, "plays again after the restart");
    assert_eq!(h.stats().restarts, 1);
}

#[test]
fn a_crash_goes_silent_the_engine_plays_on_and_restart_restores_the_state() {
    let (mut dev, mut h) = sine(patient());
    dev.set_param(0, 0.25);
    let saved = h.save_state().unwrap();
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
    let mut s = spec();
    let notes: Vec<Note> = (0..40).map(|k| note(k * 4800, 4000, 69, 1.0)).collect();
    // the plugin hard left, a built-in synth hard right
    let mut p = synth_node(1, DeviceSlot::boxed(SINE, Box::new(dev)), notes.clone(), 192000);
    p.pan = -1.0;
    let mut b = synth_node(2, DeviceSlot::new(30, TestSynth::new(Wave::Sine)), notes, 192000);
    b.pan = 1.0;
    b.volume_db = -12.0;
    s.nodes.push(p);
    s.nodes.push(b);
    eng.submit(s).unwrap();
    eng.play();
    let a = play(&mut eng, &mut audio, 9600, &[480], |_, _| {});
    assert!((peak(&a[0]) - 0.25).abs() < 0.01, "{}", peak(&a[0]));
    // change a value after the save: the restart brings back the saved state
    eng.set_param(DeviceId(SINE), 0, 0.5);
    let _ = play(&mut eng, &mut audio, 4800, &[480], |_, _| {});
    h.remote().test_crash();
    let t = Instant::now();
    let n = wait_notice(&mut h, |n| matches!(n, Notice::Crashed { .. }), Duration::from_secs(2));
    let c = play(&mut eng, &mut audio, 19200, &[480], |_, _| {});
    let n = n.or_else(|| h.poll().into_iter().find(|n| matches!(n, Notice::Crashed { .. })));
    println!("crash notice after {:?}: {n:?}", t.elapsed());
    assert_eq!(n, Some(Notice::Crashed { exit_code: Some(0xC000_0005) }));
    assert!(h.crashed());
    // the first block may be one the engine made before the crash
    assert_eq!(peak(&c[0][BLOCK..]), 0.0, "the crashed plugin is silent");
    assert!(peak(&c[1][4800..]) > 0.05, "the engine plays on");
    assert!(h.stats().dead > 0);
    let t = Instant::now();
    h.restart(None).unwrap();
    println!("restart took {:?}", t.elapsed());
    assert!(!h.crashed());
    assert_eq!(h.value(0), Some(0.25), "the saved state is back");
    assert_eq!(h.last_state().unwrap(), saved);
    let d = play(&mut eng, &mut audio, 19200, &[480], |_, _| {});
    assert!((peak(&d[0][4800..]) - 0.25).abs() < 0.01, "{}", peak(&d[0][4800..]));
    assert!(peak(&d[1][4800..]) > 0.05);
}

#[test]
fn a_host_dead_before_prepare_comes_back_with_restart() {
    let (dev, mut h) = sine(DeviceOptions::offline());
    h.remote().test_crash();
    std::thread::sleep(Duration::from_millis(100));
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
    let mut s = spec();
    let notes: Vec<Note> = (0..40).map(|k| note(k * 4800, 4000, 69, 0.8)).collect();
    s.nodes.push(synth_node(1, DeviceSlot::boxed(SINE, Box::new(dev)), notes, 192000));
    eng.submit(s).unwrap();
    let ns = h.poll();
    assert!(ns.iter().any(|n| matches!(n, Notice::PrepareFailed { .. })), "{ns:?}");
    assert!(ns.iter().any(|n| matches!(n, Notice::Crashed { .. })), "{ns:?}");
    eng.play();
    let a = play(&mut eng, &mut audio, 4800, &[256], |_, _| {});
    assert_eq!(peak(&a[0]), 0.0);
    h.restart(None).unwrap();
    let b = play(&mut eng, &mut audio, 14400, &[256], |_, _| {});
    assert!(peak(&b[0][4800..]) > 0.3, "prepared by the restart and playing");
}

fn render_sine(dev: PluginDevice) -> Vec<f32> {
    let mut s = spec();
    let notes = vec![note(0, 20000, 60, 0.9), note(10000, 20000, 67, 0.6)];
    let mut n = synth_node(1, DeviceSlot::boxed(SINE, Box::new(dev)), notes, 40000);
    n.automation.push(lane(SINE, 1, Curve::new(vec![Point { frame: 0, value: 0.0, shape: Shape::Linear }, Point { frame: 40000, value: 2.0, shape: Shape::Linear }]).unwrap()));
    s.nodes.push(n);
    engine::render(s, &RenderOptions::frames(0, 40000)).unwrap().audio[0].clone()
}

#[test]
fn state_round_trip_and_renders_are_bit_identical() {
    let (mut a, ha) = sine(DeviceOptions::offline());
    a.set_param(0, 0.3);
    a.set_param(1, 7.0);
    let state = a.save_state();
    assert_eq!(ha.last_state().unwrap(), state);
    let (mut b, hb) = sine(DeviceOptions::offline());
    assert_eq!(b.param(0), 0.5);
    b.load_state(&state).unwrap();
    assert_eq!(b.param(0), 0.3);
    assert!((b.param(1) - 7.0).abs() < 1e-9);
    assert_eq!(hb.value(0), Some(0.3));
    let (ra, rb) = (render_sine(a), render_sine(b));
    assert!(peak(&ra) > 0.2);
    assert!(ra == rb, "the restored instance renders the same samples");
    // a second render with a fresh instance and the same state
    let (mut c, _) = sine(DeviceOptions::offline());
    c.load_state(&state).unwrap();
    assert!(render_sine(c) == ra, "renders are bit-identical");
    // a bad state is an error, not a crash
    let (mut d, _) = sine(DeviceOptions::offline());
    assert!(d.load_state(b"nonsense").is_err());
}

#[test]
fn parameters_map_to_plain_values() {
    let (d, h) = delay(DeviceOptions::default());
    let ps = d.params();
    assert_eq!(ps.len(), 1);
    assert_eq!((ps[0].min, ps[0].max, ps[0].steps, ps[0].unit), (0.0, 1024.0, Some(1025), "smp"));
    assert_eq!(ps[0].default, 64.0);
    assert_eq!(d.param(0), 64.0);
    assert_eq!(h.to_normalized(0, 256.0), Some(0.25));
    assert_eq!(h.param_text(0, 256.0).unwrap(), "256 smp");
    let (s, _) = sine(DeviceOptions::default());
    let ps = s.params();
    assert_eq!(ps.iter().map(|p| (p.name.as_str(), p.min, p.max)).collect::<Vec<_>>(), [("Gain", 0.0, 1.0), ("Pitch", -12.0, 12.0), ("Meter", 0.0, 1.0)]);
    assert_eq!(s.param(1), 0.0, "pitch default is plain 0 semitones");
}

#[test]
fn control_points_reach_the_plugin_at_their_frames() {
    use engine::{Control, ControlKind, Expression};
    // the test sine bends 2 semitones and follows note expression tuning
    let (dev, h) = sine(DeviceOptions::offline());
    let mut s = spec();
    let mut n = synth_node(1, DeviceSlot::boxed(SINE, Box::new(dev)), vec![], 48000);
    let c = |at, kind| Control { at, kind };
    let clip = NoteClip::new(0, 48000, vec![note(0, 40000, 69, 0.8)]).with_controls(vec![
        c(9600, ControlKind::PitchBend { channel: 0, value: 1.0 }),
        c(19200, ControlKind::PitchBend { channel: 0, value: 0.0 }),
        c(19200, ControlKind::NoteExpression { note: 0, kind: Expression::Tuning, value: -5.0 }),
        // other channels and controllers don't move the pitch
        c(28800, ControlKind::PitchBend { channel: 4, value: -1.0 }),
        c(28800, ControlKind::Cc { channel: 0, cc: engine::cc::SUSTAIN, value: 1.0 }),
        c(28800, ControlKind::ChannelPressure { channel: 0, value: 0.5 }),
        c(28800, ControlKind::PolyPressure { note: 0, value: 0.5 }),
    ]);
    n.clips = Arc::new(ClipSet { audio: vec![], notes: vec![clip] });
    s.nodes.push(n);
    let r = engine::render(s, &RenderOptions::frames(0, 48000)).unwrap();
    let a = &r.audio[0];
    let f = pitch(&a[2400..9600], SR).unwrap();
    assert!(cents(f, 440.0).abs() < 2.0, "{f} Hz before the bend");
    let f = pitch(&a[9600..19200], SR).unwrap();
    assert!(cents(f, 440.0 * 2f64.powf(2.0 / 12.0)).abs() < 2.0, "{f} Hz at bend +1");
    let f = pitch(&a[19200..28800], SR).unwrap();
    assert!(cents(f, 440.0 * 2f64.powf(-5.0 / 12.0)).abs() < 2.0, "{f} Hz at tuning -5");
    let f = pitch(&a[28800..38400], SR).unwrap();
    assert!(cents(f, 440.0 * 2f64.powf(-5.0 / 12.0)).abs() < 2.0, "{f} Hz after the other controllers");
    // the bend lands on its frame: the waveform matches 440 Hz up to frame 9600
    let w = std::f64::consts::TAU * 440.0 / SR;
    let shift = (0..200).map(|i| (a[9400 + i] as f64 - 0.4 * (w * (9400 + i) as f64).sin()).abs()).fold(0.0, f64::max);
    assert!(shift < 1e-3, "{shift}: pitch moved before the bend's frame");
    let after = (0..200).map(|i| (a[9800 + i] as f64 - 0.4 * (w * (9800 + i) as f64).sin()).abs()).fold(0.0, f64::max);
    assert!(after > 0.01, "pitch didn't move after the bend's frame");
    assert_eq!(h.stats().dropped_events, 0);
}

#[test]
fn live_expression_events_reach_the_plugin() {
    let (dev, _h) = sine(patient());
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
    let mut s = spec();
    s.nodes.push(synth_node(1, DeviceSlot::boxed(SINE, Box::new(dev)), vec![note(0, 480000, 69, 0.8)], 480000));
    eng.submit(s).unwrap();
    eng.play();
    let mut sent = false;
    let out = play(&mut eng, &mut audio, 24000, &[256], |f, e| {
        if f >= 12000 && !sent {
            sent = true;
            e.send_event(DeviceId(SINE), engine::Event::PitchBend { offset: 0, channel: 0, value: -1.0 });
        }
    });
    let f = pitch(&out[0][4800..11000], SR).unwrap();
    assert!(cents(f, 440.0).abs() < 2.0, "{f} Hz");
    let f = pitch(&out[0][14000..], SR).unwrap();
    assert!(cents(f, 440.0 * 2f64.powf(-2.0 / 12.0)).abs() < 2.0, "{f} Hz after a live bend of -1");
}

/// Waits for the crash notice, then plays a little so the engine has run blocks with the dead
/// plugin.
fn crash_and_wait(h: &mut PluginHandle, eng: &mut Engine, audio: &mut engine::AudioSide) {
    h.remote().test_crash();
    let n = wait_notice(h, |n| matches!(n, Notice::Crashed { .. }), Duration::from_secs(10));
    let _ = play(eng, audio, 4800, &[BLOCK], |_, _| {});
    let n = n.or_else(|| h.poll().into_iter().find(|n| matches!(n, Notice::Crashed { .. })));
    assert!(n.is_some() && h.crashed(), "no crash notice");
}

#[test]
fn a_song_note_held_through_a_crash_sounds_again_after_the_restart_until_its_note_off() {
    let (dev, mut h) = sine(patient());
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
    let mut s = spec();
    // the note starts at 0 and ends at frame 96000; the crash and restart happen inside it
    s.nodes.push(synth_node(1, DeviceSlot::boxed(SINE, Box::new(dev)), vec![note(0, 96000, 69, 0.8)], 192000));
    eng.submit(s).unwrap();
    eng.play();
    let a = play(&mut eng, &mut audio, 9600, &[BLOCK], |_, _| {});
    assert!(peak(&a[0][4800..]) > 0.3, "the note sounds before the crash");
    crash_and_wait(&mut h, &mut eng, &mut audio);
    h.restart(None).unwrap();
    // 9600 + 4800 played so far; the note is still on for 81600 frames
    let b = play(&mut eng, &mut audio, 9600, &[BLOCK], |_, _| {});
    assert!(peak(&b[0][BLOCK * 4..]) > 0.3, "the held note sounds again after the restart");
    assert!((pitch(&b[0][2400..], SR).unwrap() - 440.0).abs() < 2.0);
    // its note-off ends it: nothing after frame 96000
    let _ = play(&mut eng, &mut audio, 96000 - 9600 - 4800 - 9600 + 2 * BLOCK, &[BLOCK], |_, _| {});
    let c = play(&mut eng, &mut audio, 9600, &[BLOCK], |_, _| {});
    assert_eq!(peak(&c[0][BLOCK * 4..]), 0.0, "the note stopped at its note-off");
    assert_eq!(h.stats().restarts, 1);
}

#[test]
fn a_note_off_while_the_plugin_is_down_leaves_no_note_after_the_restart() {
    let (dev, mut h) = sine(patient());
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
    let mut s = spec();
    // ends at 14400, after the crash at about 9600 and before the restart
    s.nodes.push(synth_node(1, DeviceSlot::boxed(SINE, Box::new(dev)), vec![note(0, 14400, 69, 0.8)], 192000));
    eng.submit(s).unwrap();
    eng.play();
    let _ = play(&mut eng, &mut audio, 8000, &[BLOCK], |_, _| {});
    h.remote().test_crash();
    let n = wait_notice(&mut h, |n| matches!(n, Notice::Crashed { .. }), Duration::from_secs(10));
    assert!(n.is_some() || h.crashed());
    let _ = play(&mut eng, &mut audio, 12000, &[BLOCK], |_, _| {});
    h.restart(None).unwrap();
    let d = play(&mut eng, &mut audio, 9600, &[BLOCK], |_, _| {});
    assert_eq!(peak(&d[0]), 0.0, "a note that ended during the crash is not started again");
}

#[test]
fn a_live_key_held_through_a_crash_sounds_again_after_the_restart_until_released() {
    let (dev, mut h) = sine(patient());
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
    let mut s = spec();
    s.nodes.push(synth_node(1, DeviceSlot::boxed(SINE, Box::new(dev)), vec![], 192000));
    eng.submit(s).unwrap();
    eng.play();
    let mut sent = false;
    let a = play(&mut eng, &mut audio, 9600, &[BLOCK], |_, e| {
        if !sent {
            sent = true;
            e.send_event(DeviceId(SINE), engine::Event::NoteOn { offset: 0, key: 69, velocity: 0.8, channel: 0, id: 7 });
        }
    });
    assert!(peak(&a[0][4800..]) > 0.3, "the key sounds before the crash");
    crash_and_wait(&mut h, &mut eng, &mut audio);
    h.restart(None).unwrap();
    let b = play(&mut eng, &mut audio, 9600, &[BLOCK], |_, _| {});
    assert!(peak(&b[0][BLOCK * 4..]) > 0.3, "the held key sounds again after the restart");
    let mut off = false;
    let c = play(&mut eng, &mut audio, 9600, &[BLOCK], |_, e| {
        if !off {
            off = true;
            e.send_event(DeviceId(SINE), engine::Event::NoteOff { offset: 0, key: 69, channel: 0, id: 7, velocity: 0.0 });
        }
    });
    assert_eq!(peak(&c[0][BLOCK * 4..]), 0.0, "released: silent");
    // a key released while the plugin is down is not started again either
    let mut on = false;
    let _ = play(&mut eng, &mut audio, 4800, &[BLOCK], |_, e| {
        if !on {
            on = true;
            e.send_event(DeviceId(SINE), engine::Event::NoteOn { offset: 0, key: 70, velocity: 0.8, channel: 0, id: 8 });
        }
    });
    crash_and_wait(&mut h, &mut eng, &mut audio);
    e_off(&mut eng, &mut audio);
    h.restart(None).unwrap();
    let d = play(&mut eng, &mut audio, 9600, &[BLOCK], |_, _| {});
    assert_eq!(peak(&d[0]), 0.0, "a key released during the crash is not started again");
}

fn e_off(eng: &mut Engine, audio: &mut engine::AudioSide) {
    let mut off = false;
    let _ = play(eng, audio, 4800, &[BLOCK], |_, e| {
        if !off {
            off = true;
            e.send_event(DeviceId(SINE), engine::Event::NoteOff { offset: 0, key: 70, channel: 0, id: 8, velocity: 0.0 });
        }
    });
}
