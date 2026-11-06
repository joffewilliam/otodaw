//! Proof that the recording code on audio threads never allocates or frees: a counting global
//! allocator counts every allocation, reallocation and free made while a thread is inside the
//! code marked by `engine::rt` (on with the `rt-check` feature).
//!
//! The marked code is the engine's audio callback (with the metronome, the input monitor and
//! the live MIDI thru inside it), `InputProcessor::process` (the input callback), the
//! `OutputSync::tick` that follows the output callback, and `MidiSink::handle` (the MIDI port's
//! callback).
//!
//! Run: cargo test -p music-recording --features rt-check --test rt_alloc

mod common;

use common::*;
use engine::devices::{TestSynth, Wave};
use engine::{DeviceSlot, Engine, EngineConfig, GraphSpec, NodeSpec, TempoMap};
use recording::midi::{midi_queues, MidiMessage};
use recording::sim::SimConfig;
use recording::thru::{BendTarget, Thru, PARAM_TRANSPOSE};
use recording::RecordPlan;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering};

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

#[test]
fn the_counter_sees_an_allocation_in_audio_code() {
    // the next test may run at the same time; this one measures a difference
    let before = counts();
    engine::rt::enter();
    let v = std::hint::black_box(vec![1u8; 100]);
    drop(v);
    engine::rt::leave();
    let after = counts();
    assert!(after.0 > before.0 && after.1 > before.1, "the counting allocator must see audio-thread heap use");
}

/// Recording through the simulated device with callbacks of different sizes: input callback,
/// output callback, tick, metronome, input monitor, and the transport changes of a punch and of
/// a loop recording.
fn record_session() {
    let cfg = SimConfig { out_block: 480, in_block: 333, out_latency: 512, in_latency: 64, loopback: true, input_first: false };
    let mut r = rig_full(cfg, 8, true, Some(Box::new(|t| {
        let x = (t as f32 * 0.05).sin() * 0.3;
        [x, -x]
    })));
    let dir = r.dir.path().to_path_buf();
    // a count-in and a punch
    let plan = RecordPlan::from_bars(&r.tempo, 2, Some((2, 3)), None, 1, &dir, "punch");
    r.rec.start(&mut r.eng, plan, Some(METRO));
    r.run(4 * BAR as u64);
    r.rec.stop(&mut r.eng);
    r.run(BAR as u64 / 2);
    // a loop: two passes of one bar
    let plan = RecordPlan::from_bars(&r.tempo, 3, None, Some((3, 3)), 0, &dir, "loop");
    r.rec.start(&mut r.eng, plan, Some(METRO));
    r.run(2 * BAR as u64 + BAR as u64 / 2);
    r.rec.stop(&mut r.eng);
    r.run(BAR as u64 / 4);
    assert!(r.rec.takes().len() >= 2, "the session made takes: {}", r.rec.takes().len());
}

/// Live MIDI through `Thru` into a synth, with the port's callback feeding it.
fn live_midi_session() {
    let sr = 48000.0;
    let block = 256;
    let tempo = TempoMap::constant(sr, 120.0);
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: sr, block, threads: 0 });
    let q = midi_queues(0, 1024);
    let mut sink = q.sink;
    let live = q.live;
    let thru = Thru::new(Box::new(TestSynth::new(Wave::Saw)), live).bend(BendTarget { param: 3, min: -24.0, max: 0.0 });
    let mut spec = GraphSpec::new(sr, block, tempo);
    spec.master.ceiling_dbtp = None;
    let mut n = NodeSpec::new(1, "keys");
    n.instrument = Some(DeviceSlot::new(30, thru));
    spec.nodes.push(n);
    eng.submit(spec).unwrap();
    eng.set_param(engine::DeviceId(30), PARAM_TRANSPOSE, 0.0);
    eng.play();
    let mut buf = vec![0f32; 2 * block];
    let press = |sink: &mut recording::midi::MidiSink, m: MidiMessage| sink.handle(0, &m.bytes());
    for i in 0..400u32 {
        let key = 48 + (i % 24) as u8;
        match i % 8 {
            0 => press(&mut sink, MidiMessage::NoteOn { channel: 0, key, velocity: 90 }),
            1 => press(&mut sink, MidiMessage::PitchBend { channel: 0, value: ((i as i32 * 37) % 16000 - 8000) as i16 }),
            2 => press(&mut sink, MidiMessage::ControlChange { channel: 0, controller: 64, value: 127 }),
            3 => press(&mut sink, MidiMessage::NoteOff { channel: 0, key: key - 3, velocity: 0 }),
            4 => press(&mut sink, MidiMessage::ControlChange { channel: 0, controller: 1, value: (i % 128) as u8 }),
            5 => press(&mut sink, MidiMessage::ControlChange { channel: 0, controller: 64, value: 0 }),
            6 => sink.handle(0, &[0xF8]),
            _ => press(&mut sink, MidiMessage::ControlChange { channel: 0, controller: 123, value: 0 }),
        }
        audio.process_interleaved(&mut buf, 2);
        eng.poll();
    }
}

#[test]
fn audio_threads_never_touch_the_heap() {
    // build everything first (that allocates), then count only what the marked code does
    let base = counts();
    record_session();
    live_midi_session();
    let after = counts();
    // allow the sanity test's single vec (one alloc, one free) if it ran in parallel
    let allocs = after.0 - base.0;
    let frees = after.1 - base.1;
    assert!(allocs <= 1 && frees <= 1, "audio code allocated {allocs} times and freed {frees} times");
}
