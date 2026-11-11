//! Proof that the audio threads never allocate or free: a counting global allocator counts every
//! allocation, reallocation and free made while a thread is inside the engine's audio code
//! (`engine::rt`, on with the `rt-check` feature). The test drives the real-time path through
//! everything it does: graph switches at bar lines (kept, replaced and removed devices and
//! nodes), loops, seeks, stop and play, set values, faders, sends, the metronome, automation,
//! sidechains, delay compensation, the worker pool, and expression events (control points in
//! note clips, their chase after a seek, live events).
//!
//! Run: cargo test -p music-engine --features rt-check --test rt_alloc

use engine::demo;
use engine::devices::{TestSynth, Wave};
use engine::{ClipSet, Control, ControlKind, DeviceId, DeviceSlot, Engine, EngineConfig, Event, Expression, Note, NoteClip, NodeId, NodeSpec};
use std::sync::Arc;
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
    // this test and the next share the counters, so it measures a difference
    let before = counts();
    engine::rt::enter();
    let v = std::hint::black_box(vec![1u8; 100]);
    drop(v);
    engine::rt::leave();
    let after = counts();
    assert!(after.0 > before.0 && after.1 > before.1, "the counting allocator must see audio-thread heap use");
}

#[test]
fn audio_threads_never_touch_the_heap() {
    // the sanity test above may run at the same time; it adds exactly its own counts
    let sr = 96000.0;
    let block = 256;
    let kit = demo::kit(sr);
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: sr, block, threads: 3 });
    let shared = audio.shared();
    eng.submit(demo::small_song(sr, block, 140.0, 8, 0, false, &kit)).unwrap();
    // the big graph's ids don't clash with the small song's devices: add it as extra nodes later
    let run = |audio: &mut engine::AudioSide, eng: &mut Engine, frames: usize, sizes: &[usize]| {
        let mut buf = vec![0f32; 2 * 4096];
        let mut done = 0;
        let mut k = 0;
        while done < frames {
            let n = sizes[k % sizes.len()].min(frames - done);
            k += 1;
            audio.process_interleaved(&mut buf[..2 * n], 2);
            done += n;
            eng.poll();
        }
    };
    let sizes = [256, 480, 17, 1024, 333, 64, 960, 1];
    let base = counts();
    eng.set_metronome(true, -30.0);
    eng.set_loop(Some((0, (sr * 60.0 / 140.0 * 4.0 * 2.0) as i64)));
    eng.play();
    run(&mut audio, &mut eng, 96000, &sizes);
    // a change: kept devices, new bass notes
    eng.submit(demo::small_song(sr, block, 140.0, 8, 1, true, &kit)).unwrap();
    run(&mut audio, &mut eng, 2 * 96000, &sizes);
    assert!(eng.settled(), "the new graph must have switched in");
    // replace a device (a new filter with the same id), then remove a node (the echo return)
    let mut s = demo::small_song(sr, block, 140.0, 8, 1, true, &kit);
    s.nodes[1].inserts[0] = engine::DeviceSlot::new(demo::ids::BASS_FILTER, engine::devices::Filter::new(engine::devices::FilterMode::HighPass, 100.0, 0.1));
    eng.submit(s).unwrap();
    let mut s = demo::small_song(sr, block, 140.0, 8, 1, true, &kit);
    s.nodes.retain(|n| n.id != NodeId(demo::ids::ECHO));
    for n in s.nodes.iter_mut() {
        n.sends.clear();
    }
    eng.submit(s).unwrap();
    run(&mut audio, &mut eng, 4 * 96000, &sizes);
    assert!(eng.settled());
    // live controls
    eng.set_param(DeviceId(demo::ids::BASS_DUCK), 0, 12.0);
    eng.set_fader(NodeId(demo::ids::DRUMS), -6.0, 0.3, false);
    eng.set_master_gain(-3.0);
    eng.seek(12345);
    run(&mut audio, &mut eng, 48000, &sizes);
    eng.stop();
    run(&mut audio, &mut eng, 20000, &sizes);
    eng.set_loop(None);
    eng.play();
    run(&mut audio, &mut eng, 48000, &sizes);
    // expression: a clip with points of every kind, live events, a seek into held notes
    let mut s = demo::small_song(sr, block, 140.0, 8, 1, true, &kit);
    s.nodes.retain(|n| n.id != NodeId(demo::ids::ECHO));
    for n in s.nodes.iter_mut() {
        n.sends.clear();
    }
    let notes: Vec<Note> = (0..16).map(|i| Note { start: i * 9000, length: 40000, key: 48 + i as u8, velocity: 0.7, release: 0.0, channel: (i % 4) as u8 }).collect();
    let kinds = |i: u64| -> ControlKind {
        let note = (i % 16) as u32;
        let v = (i % 7) as f32 / 7.0;
        match i % 7 {
            0 => ControlKind::PitchBend { channel: (i % 4) as u8, value: v * 2.0 - 1.0 },
            1 => ControlKind::Cc { channel: (i % 4) as u8, cc: [1u8, 64, 74, 11][(i / 7 % 4) as usize], value: v },
            2 => ControlKind::ChannelPressure { channel: (i % 4) as u8, value: v },
            3 => ControlKind::PolyPressure { note, value: v },
            4 => ControlKind::NoteExpression { note, kind: Expression::Tuning, value: v * 4.0 - 2.0 },
            5 => ControlKind::NoteExpression { note, kind: Expression::Volume, value: v },
            _ => ControlKind::NoteExpression { note, kind: Expression::Brightness, value: v },
        }
    };
    let controls: Vec<Control> = (0..4000u64).map(|i| Control { at: i * 47, kind: kinds(i) }).collect();
    let mut n = NodeSpec::new(900, "expression");
    n.instrument = Some(DeviceSlot::new(901, TestSynth::new(Wave::Saw)));
    n.clips = Arc::new(ClipSet { audio: vec![], notes: vec![NoteClip::new(0, 190000, notes).with_controls(controls)] });
    s.nodes.push(n);
    eng.submit(s).unwrap();
    eng.seek(0);
    run(&mut audio, &mut eng, 4 * 96000, &sizes);
    assert!(eng.settled());
    for k in 0..300u32 {
        let dev = DeviceId(901);
        eng.send_event(dev, Event::PitchBend { offset: 0, channel: (k % 16) as u8, value: (k as f32 / 300.0) * 2.0 - 1.0 });
        eng.send_event(dev, Event::NoteExpression { offset: 0, key: 60, channel: 0, id: 3, kind: Expression::Pan, value: 0.2 });
        if k % 30 == 0 {
            run(&mut audio, &mut eng, 512, &sizes);
        }
    }
    eng.seek(100_000);
    run(&mut audio, &mut eng, 48000, &sizes);
    eng.seek(55_555);
    run(&mut audio, &mut eng, 48000, &sizes);
    // fades at a switch: an insert bypassed, then removed (it fades out, then goes to the bin);
    // a volume lane added, edited and removed; a device parameter's lane edited; an insert with
    // latency added, then replaced by one with less (the other paths move, their delay lines
    // fade from the old ones); faders and a send gliding across the switches; play while the
    // sound still rings (a fade out first)
    let edited = |f: &dyn Fn(&mut engine::GraphSpec)| {
        let mut s = demo::small_song(sr, block, 140.0, 8, 1, true, &kit);
        s.nodes.retain(|n| n.id != NodeId(demo::ids::ECHO));
        for n in s.nodes.iter_mut() {
            n.sends.clear();
        }
        f(&mut s);
        s
    };
    let flat = |v: f32| engine::automation::Curve::new(vec![engine::automation::Point { frame: 0, value: v, shape: engine::automation::Shape::Hold }]).unwrap();
    let vol = |v: f32| engine::Lane { target: engine::Target::Volume, curve: flat(v) };
    let latent = |id: u64, frames: u32| DeviceSlot::new(id, engine::devices::LatencyDelay::new(frames));
    let steps: [&dyn Fn(&mut engine::GraphSpec); 8] = [
        &|s| s.nodes[0].inserts[0].bypass = true,
        &|s| {
            s.nodes[0].inserts.remove(0);
        },
        &|s| {
            s.nodes[0].inserts.remove(0);
            s.nodes[0].automation.push(vol(-6.0));
        },
        &|s| {
            s.nodes[0].inserts.remove(0);
            s.nodes[0].automation.push(vol(-12.0));
            for l in s.nodes[1].automation.iter_mut() {
                l.curve = flat(900.0);
            }
        },
        &|s| {
            s.nodes[0].inserts.remove(0);
            s.nodes[1].automation.clear();
        },
        &|s| {
            s.nodes[0].inserts[0] = latent(950, 64);
        },
        &|s| {
            s.nodes[0].inserts[0] = latent(951, 32);
        },
        &|s| {
            s.nodes[0].inserts.remove(0);
        },
    ];
    for (k, f) in steps.iter().enumerate() {
        eng.submit(edited(*f)).unwrap();
        for j in 0..40 {
            eng.set_fader(NodeId(demo::ids::BASS), -3.0 - 0.1 * (k * 40 + j) as f32, 0.2, j % 16 == 0);
            eng.set_master_gain(-0.02 * (k * 40 + j) as f32);
            run(&mut audio, &mut eng, 96000 / 20, &sizes);
        }
        assert!(eng.settled(), "step {k}");
    }
    eng.stop();
    run(&mut audio, &mut eng, 300, &sizes);
    eng.play();
    run(&mut audio, &mut eng, 300, &sizes);
    eng.stop();
    eng.play();
    run(&mut audio, &mut eng, 48000, &sizes);
    // the big graph through the worker pool
    eng.submit(demo::big(sr, block, 30, 4, 8, &kit)).unwrap();
    run(&mut audio, &mut eng, 3 * 96000, &sizes);
    assert!(eng.settled());
    let after = counts();
    assert_eq!(shared.devices_missing.load(Ordering::Relaxed), 0);
    assert_eq!(shared.garbage_leaked.load(Ordering::Relaxed), 0);
    assert!(shared.swaps.load(Ordering::Relaxed) >= 11, "swaps: {}", shared.swaps.load(Ordering::Relaxed));
    // allow the sanity test's single vec (one alloc, one free) if it ran in parallel
    let allocs = after.0 - base.0;
    let frees = after.1 - base.1;
    assert!(allocs <= 1 && frees <= 1, "audio threads allocated {allocs} times and freed {frees} times");
}
