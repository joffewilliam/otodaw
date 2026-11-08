//! Proof that plugin devices never allocate or free on the audio threads: the engine's counting
//! allocator check (`engine::rt`, on with the `rt-check` feature) over a graph with hosted
//! plugins. It runs notes, set values, automation lanes, the plugin's own edits, a graph switch
//! that keeps the plugins, a latency change, a seek, stop and play, a hung plugin (missed
//! deadlines), a crashed plugin, and its restart, on 3 worker threads with odd callback sizes.
//! The clips carry control points of every kind (pitch bend, CC, sustain, pressure, poly
//! pressure, note expressions) and live expression events go in too.
//!
//! Run: cargo test -p music-plugdev --features rt-check --test rt_alloc

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use common::*;
use engine::automation::{Curve, Point, Shape};
use engine::devices::{Gain, TestSynth, Wave};
use engine::{cc, BusInput, ClipSet, Control, ControlKind, DeviceId, DeviceSlot, Engine, EngineConfig, Event, Expression, GraphSpec, Lane, NodeId, NodeSpec, Note, NoteClip, Target, TempoMap};
use plughost::PluginRef;
use plugdev::{DeviceOptions, Notice, PluginDevice, PluginHandle};

struct Counting;

static RT_ALLOCS: AtomicU64 = AtomicU64::new(0);
static RT_FREES: AtomicU64 = AtomicU64::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if engine::rt::in_audio_code() {
            RT_ALLOCS.fetch_add(1, Ordering::Relaxed);
        }
        System.alloc(l)
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        if engine::rt::in_audio_code() {
            RT_ALLOCS.fetch_add(1, Ordering::Relaxed);
        }
        System.alloc_zeroed(l)
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        if engine::rt::in_audio_code() {
            RT_ALLOCS.fetch_add(1, Ordering::Relaxed);
        }
        System.realloc(p, l, n)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        if engine::rt::in_audio_code() {
            RT_FREES.fetch_add(1, Ordering::Relaxed);
        }
        System.dealloc(p, l)
    }
}

#[global_allocator]
static A: Counting = Counting;

fn counts() -> (u64, u64) {
    (RT_ALLOCS.load(Ordering::Relaxed), RT_FREES.load(Ordering::Relaxed))
}

const SR: f64 = 96000.0;
const BLOCK: usize = 256;

fn notes() -> Vec<Note> {
    (0..200).map(|k| Note { start: k * 9600, length: 8000, key: 60 + (k % 12) as u8, velocity: 0.7, release: 0.0, channel: 0 }).collect()
}

/// A control point every 480 frames, every kind in turn.
fn controls() -> Vec<Control> {
    (0..4000u64)
        .map(|k| {
            let v = ((k as f32) * 0.37).sin() * 0.5 + 0.5;
            let note = (k / 20) as u32 % 200;
            let kind = match k % 8 {
                0 => ControlKind::PitchBend { channel: 0, value: v * 2.0 - 1.0 },
                1 => ControlKind::Cc { channel: 0, cc: cc::MOD_WHEEL, value: v },
                2 => ControlKind::Cc { channel: 0, cc: cc::SUSTAIN, value: if k % 16 == 2 { 1.0 } else { 0.0 } },
                3 => ControlKind::ChannelPressure { channel: 0, value: v },
                4 => ControlKind::PolyPressure { note, value: v },
                5 => ControlKind::NoteExpression { note, kind: Expression::Tuning, value: v - 0.5 },
                6 => ControlKind::NoteExpression { note, kind: Expression::Pan, value: v * 2.0 - 1.0 },
                _ => ControlKind::NoteExpression { note, kind: Expression::Volume, value: v },
            };
            Control { at: k * 480, kind }
        })
        .collect()
}

/// Node 1: plugin sine (automated) into the plugin delay; node 2: a second plugin sine (the one
/// that hangs); node 3: a built-in synth. Plugin devices are new the first time, kept after.
fn song(first: Option<(PluginDevice, PluginDevice, PluginDevice)>, variant: u32) -> GraphSpec {
    let mut s = GraphSpec::new(SR, BLOCK, TempoMap::constant(SR, 120.0));
    let clips = Arc::new(ClipSet { audio: vec![], notes: vec![NoteClip::new(0, 200 * 9600, notes()).with_controls(controls())] });
    let (a, b, c) = match first {
        Some((a, b, c)) => (DeviceSlot::boxed(10, Box::new(a)), DeviceSlot::boxed(11, Box::new(b)), DeviceSlot::boxed(20, Box::new(c))),
        None => (DeviceSlot::keep(10), DeviceSlot::keep(11), DeviceSlot::keep(20)),
    };
    let mut n1 = NodeSpec::new(1, "plugin synth");
    n1.instrument = Some(a);
    n1.inserts.push(c);
    n1.inserts.push(DeviceSlot::new(30 + variant as u64, Gain::new(-3.0)));
    n1.clips = clips.clone();
    let ramp = |lo: f32, hi: f32| Curve::new(vec![Point { frame: 0, value: lo, shape: Shape::Linear }, Point { frame: (SR * 4.0) as i64, value: hi, shape: Shape::Smooth }, Point { frame: (SR * 8.0) as i64, value: lo, shape: Shape::Linear }]).unwrap();
    n1.automation.push(Lane { target: Target::Param { device: DeviceId(10), param: 0 }, curve: ramp(0.1, 0.6) });
    n1.automation.push(Lane { target: Target::Param { device: DeviceId(10), param: 1 }, curve: ramp(-5.0, 5.0) });
    let mut n2 = NodeSpec::new(2, "plugin synth 2");
    n2.instrument = Some(b);
    n2.clips = clips.clone();
    let mut n3 = NodeSpec::new(3, "built-in");
    n3.instrument = Some(DeviceSlot::new(40 + variant as u64, TestSynth::new(Wave::Saw)));
    n3.clips = clips;
    n3.volume_db = -12.0;
    s.nodes.push(n1);
    s.nodes.push(n2);
    s.nodes.push(n3);
    s
}

fn run(audio: &mut engine::AudioSide, eng: &mut Engine, handles: &mut [&mut PluginHandle], frames: usize, sizes: &[usize], seen: &mut Vec<Notice>) {
    let mut buf = vec![0f32; 2 * 4096];
    let mut done = 0;
    let mut k = 0;
    while done < frames {
        let n = sizes[k % sizes.len()].min(frames - done);
        k += 1;
        audio.process_interleaved(&mut buf[..2 * n], 2);
        done += n;
        eng.poll();
        for h in handles.iter_mut() {
            seen.extend(h.poll());
            h.edits(|_| {});
        }
    }
}

#[test]
fn the_counter_sees_an_allocation_in_audio_code() {
    let before = counts();
    engine::rt::enter();
    let v = std::hint::black_box(vec![1u8; 100]);
    drop(v);
    engine::rt::leave();
    let after = counts();
    assert!(after.0 > before.0 && after.1 > before.1, "the counting allocator must see audio-thread heap use");
}

#[test]
fn plugin_devices_never_touch_the_heap_on_audio_threads() {
    let (sine, mut hs) = PluginDevice::launch(host_opts(), PluginRef::internal("sine"), DeviceOptions { deadline: Some(Duration::from_millis(50)), ..DeviceOptions::default() }).unwrap();
    let (sine2, mut hh) = PluginDevice::launch(host_opts(), PluginRef::internal("sine"), DeviceOptions { deadline: Some(Duration::from_millis(2)), stall_after: Some(8), ..DeviceOptions::default() }).unwrap();
    let (delay, mut hd) = PluginDevice::launch(host_opts(), PluginRef::internal("delay"), DeviceOptions { deadline: Some(Duration::from_millis(50)), ..DeviceOptions::default() }).unwrap();
    hs.save_state().unwrap();
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 3 });
    let shared = audio.shared();
    eng.submit(song(Some((sine, sine2, delay)), 0)).unwrap();
    let sizes = [256, 480, 17, 1024, 333, 64, 960, 1];
    let mut seen = vec![];
    let base = counts();
    eng.set_loop(Some((0, (SR * 6.0) as i64)));
    eng.play();
    macro_rules! go {
        ($frames:expr) => {
            run(&mut audio, &mut eng, &mut [&mut hs, &mut hh, &mut hd], $frames, &sizes, &mut seen)
        };
    }
    go!(96000);
    // a switch that keeps every plugin device
    eng.submit(song(None, 1)).unwrap();
    go!(3 * 96000);
    assert!(eng.settled(), "the new graph must have switched in");
    // live values, a latency change, the plugin's meter edits keep flowing
    eng.set_param(DeviceId(10), 0, 0.4);
    eng.set_param(DeviceId(11), 1, 3.0);
    hd.remote().set_param(0, 128.0 / 1024.0).unwrap();
    for i in 0..40 {
        eng.send_event(DeviceId(10), Event::PitchBend { offset: 0, channel: 0, value: i as f32 / 40.0 });
        eng.send_event(DeviceId(11), Event::Cc { offset: 0, channel: 1, cc: cc::SUSTAIN, value: (i % 2) as f32 });
        eng.send_event(DeviceId(10), Event::NoteExpression { offset: 0, key: 60, channel: 0, id: i, kind: Expression::Brightness, value: 0.5 });
    }
    go!(48000);
    // a hang, a seek, a stop and play
    hh.remote().test_hang().unwrap();
    eng.seek(12345);
    go!(48000);
    eng.stop();
    go!(20000);
    eng.play();
    go!(48000);
    // a crash and a restart while playing
    hs.remote().test_crash();
    go!(48000);
    hs.restart(None).unwrap();
    hh.restart(None).unwrap();
    go!(96000);
    let after = counts();
    let st = hs.stats();
    println!("sine: {st:?}");
    println!("hung sine: {:?}", hh.stats());
    println!("notices: {seen:?}");
    assert!(seen.iter().any(|n| matches!(n, Notice::Crashed { .. })));
    assert!(seen.iter().any(|n| matches!(n, Notice::Stalled { .. })));
    assert!(seen.contains(&Notice::LatencyChanged { latency: 128 }));
    assert!(st.dead > 0 && st.restarts == 1 && st.blocks > 1000);
    assert!(hh.stats().missed > 0);
    assert_eq!(shared.devices_missing.load(Ordering::Relaxed), 0);
    assert_eq!(shared.garbage_leaked.load(Ordering::Relaxed), 0);
    let allocs = after.0 - base.0;
    let frees = after.1 - base.1;
    // the sanity test above may run at the same time and add its own single vec
    assert!(allocs <= 1 && frees <= 1, "audio threads allocated {allocs} times and freed {frees} times");
}

#[test]
fn a_plugin_with_extra_outputs_never_touches_the_heap_on_audio_threads() {
    let (multi, mut h) = PluginDevice::launch(host_opts(), PluginRef::internal("multi"), DeviceOptions { multi_out: true, deadline: Some(Duration::from_millis(50)), ..DeviceOptions::default() }).unwrap();
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 3 });
    let shared = audio.shared();
    let build = |first: Option<PluginDevice>, variant: u32| {
        let mut s = GraphSpec::new(SR, BLOCK, TempoMap::constant(SR, 120.0));
        let mut n1 = NodeSpec::new(1, "multi");
        n1.instrument = Some(match first {
            Some(d) => DeviceSlot::boxed(10, Box::new(d)),
            None => DeviceSlot::keep(10),
        });
        n1.clips = Arc::new(ClipSet { audio: vec![], notes: vec![NoteClip::new(0, 200 * 9600, notes())] });
        s.nodes.push(n1);
        for bus in 0..2 {
            let mut n = NodeSpec::new(2 + bus as u64, "strip");
            n.bus_input = Some(BusInput { node: NodeId(1), device: DeviceId(10), bus });
            n.polarity = variant == 1;
            n.stereo_sep = variant as f32 * 50.0;
            n.inserts.push(DeviceSlot::new(30 + bus as u64 + 10 * variant as u64, Gain::new(-3.0)));
            s.nodes.push(n);
        }
        s
    };
    eng.submit(build(Some(multi), 0)).unwrap();
    let sizes = [256, 480, 17, 1024, 333, 64, 960, 1];
    let mut seen = vec![];
    let base = counts();
    eng.set_loop(Some((0, (SR * 6.0) as i64)));
    eng.play();
    run(&mut audio, &mut eng, &mut [&mut h], 96000, &sizes, &mut seen);
    // a switch that keeps the plugin
    eng.submit(build(None, 1)).unwrap();
    run(&mut audio, &mut eng, &mut [&mut h], 3 * 96000, &sizes, &mut seen);
    assert!(eng.settled(), "the new graph must have switched in");
    eng.seek(12345);
    run(&mut audio, &mut eng, &mut [&mut h], 48000, &sizes, &mut seen);
    let after = counts();
    assert!(h.stats().blocks > 100);
    assert_eq!(shared.devices_missing.load(Ordering::Relaxed), 0);
    let (allocs, frees) = (after.0 - base.0, after.1 - base.1);
    // the sanity test may run at the same time and add its own single vec
    assert!(allocs <= 1 && frees <= 1, "audio threads allocated {allocs} times and freed {frees} times");
}
