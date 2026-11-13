//! Proof that the instruments never touch the heap in audio code: a counting global allocator
//! counts every allocation and free made inside `engine::rt::enter`/`leave` (feature
//! `rt-check`). Each instrument plays notes, chords past its voice limit (stealing), glides,
//! mono and poly, slice mode, loops, automation lanes, set values and all-notes-off, pitch bend,
//! controllers, the sustain pedal, pressure, note expressions and MPE, at odd block sizes. Then
//! all of them play inside a real engine graph, with control points in the note clips.
//!
//! Run: cargo test -p music-instruments --features rt-check --test rt_alloc
//! Set RT_TRACE=1 to print a backtrace for each heap call found in audio code.

mod common;

use common::*;
use engine::{Device, Event, ParamLane, ProcessCtx, Transport};
use instruments::sampler::p as sp;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering};

struct Counting;

static RT_ALLOCS: AtomicU64 = AtomicU64::new(0);

thread_local! { static IN_TRACE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
fn trace() {
    if !IN_TRACE.with(|c| c.get()) {
        IN_TRACE.with(|c| c.set(true));
        if std::env::var_os("RT_TRACE").is_none() {
            IN_TRACE.with(|c| c.set(false));
            return;
        }
        engine::rt::leave();
        eprintln!("RT ALLOC\n{}", std::backtrace::Backtrace::force_capture());
        engine::rt::enter();
        IN_TRACE.with(|c| c.set(false));
    }
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if engine::rt::in_audio_code() {
            RT_ALLOCS.fetch_add(1, Ordering::Relaxed);
            trace();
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
            RT_ALLOCS.fetch_add(1, Ordering::Relaxed);
        }
        System.dealloc(p, l)
    }
}

#[global_allocator]
static A: Counting = Counting;

/// Drive a device through a busy script inside audio code; returns heap calls counted there.
fn drive(d: &mut dyn Device, sr: f64, lanes_for: &[u32]) -> u64 {
    d.prepare(sr, 1024);
    let sizes = [256usize, 17, 1024, 1, 333, 64, 960];
    let total = (sr * 3.0) as usize;
    let mut l = vec![0f32; 1024];
    let mut r = vec![0f32; 1024];
    let z = vec![0f32; 1024];
    let lane_vals: Vec<Vec<f32>> = lanes_for.iter().map(|_| (0..1024).map(|k| 0.3 + 0.2 * (k as f32 / 1024.0)).collect()).collect();
    let mut events: Vec<Event> = Vec::with_capacity(256);
    let t = Transport { playing: true, frame: 0, sample_rate: sr, bpm: 140.0, beat: 0.0, bar: 0, bar_start_beat: 0.0, sig_num: 4, sig_den: 4, loop_range: None, pieces: Default::default() };
    let before = RT_ALLOCS.load(Ordering::Relaxed);
    let mut done = 0;
    let mut k = 0;
    let mut id = 1u32;
    while done < total {
        let n = sizes[k % sizes.len()].min(total - done);
        events.clear();
        // a burst of notes every few blocks: chords past the voice limit, then offs
        if k % 3 == 0 {
            for j in 0..12u8 {
                events.push(Event::NoteOn { offset: (j as u32 * 3).min(n as u32 - 1), key: 36 + ((j as usize * 5 + k) % 48) as u8, velocity: 0.5 + j as f32 / 30.0, channel: 0, id });
                id += 1;
            }
        } else if k % 3 == 1 {
            for back in 1..=12u32 {
                events.push(Event::NoteOff { offset: 0, key: 0, channel: 0, id: id - back, velocity: 0.0 });
            }
        }
        if k % 7 == 0 {
            events.push(Event::Param { offset: (n / 2) as u32, id: lanes_for.first().copied().unwrap_or(0), value: 0.2 });
        }
        // expression: bend, controllers, the pedal, pressure and note expressions every block
        let o = |x: usize| (x % n) as u32;
        let ch = (k % 16) as u8;
        events.push(Event::PitchBend { offset: o(k * 7), channel: ch, value: ((k % 21) as f32 / 10.0) - 1.0 });
        events.push(Event::Cc { offset: o(k * 3), channel: ch, cc: engine::cc::MOD_WHEEL, value: (k % 11) as f32 / 10.0 });
        events.push(Event::Cc { offset: o(k * 5), channel: 0, cc: engine::cc::SUSTAIN, value: if k % 10 < 5 { 1.0 } else { 0.0 } });
        events.push(Event::Cc { offset: o(k), channel: ch, cc: engine::cc::BRIGHTNESS, value: (k % 5) as f32 / 4.0 });
        events.push(Event::ChannelPressure { offset: o(k * 11), channel: ch, value: (k % 9) as f32 / 8.0 });
        for back in 1..=4u32 {
            let nid = id.saturating_sub(back);
            events.push(Event::PolyPressure { offset: o(k + back as usize), key: 40, channel: 0, id: nid, value: 0.5 });
            for kind in engine::Expression::ALL {
                events.push(Event::NoteExpression { offset: o(k * 13 + back as usize), key: 40, channel: 0, id: nid, kind, value: 0.3 });
            }
        }
        if k % 41 == 40 {
            events.push(Event::Cc { offset: 0, channel: 0, cc: engine::cc::ALL_NOTES_OFF, value: 0.0 });
        }
        if k % 29 == 28 {
            events.push(Event::AllNotesOff { offset: 0 });
        }
        events.sort_by_key(|e| (e.offset(), e.rank()));
        let lanes: Vec<ParamLane> = lanes_for.iter().zip(&lane_vals).map(|(&id, v)| ParamLane { id, values: &v[..n] }).collect();
        engine::rt::enter();
        d.process(ProcessCtx { frames: n, input: [&z[..n], &z[..n]], output: [&mut l[..n], &mut r[..n]], sidechain: None, events: &events, automation: &lanes, transport: &t });
        engine::rt::leave();
        drop(lanes);
        assert!(l[..n].iter().chain(&r[..n]).all(|v| v.is_finite()), "non-finite output");
        done += n;
        k += 1;
    }
    RT_ALLOCS.load(Ordering::Relaxed) - before
}

#[test]
fn sampler_never_allocates() {
    let _turn = serial();
    for mono in [false, true] {
        for slice in [false, true] {
            let mut s = instruments::Sampler::with_sample(saw_sample(48000.0, 110.0, 1.0), 45.0);
            s.set_param(sp::MONO, mono as u32 as f64);
            s.set_param(sp::GLIDE, 40.0);
            s.set_param(sp::LOOP, 1.0);
            s.set_param(sp::LOOP_START, 0.2);
            s.set_param(sp::FILTER, 5.0);
            s.set_param(sp::VOICES, 6.0);
            if slice {
                s.slice_by_beats(140.0, 0.25);
                s.set_param(sp::SLICE_MODE, 1.0);
                s.set_param(sp::SLICE_KEY, 36.0);
            }
            s.set_param(sp::MPE, mono as u32 as f64);
            s.set_param(sp::WHEEL_CUTOFF, 24.0);
            s.set_param(sp::PRESSURE_LEVEL, 0.5);
            let n = drive(&mut s, 96000.0, &[sp::CUTOFF, sp::BEND_RANGE]);
            assert!(n <= SLACK, "sampler (mono {mono}, slice {slice}) touched the heap {n} times");
        }
    }
}

/// The player of an instrument file: velocity layers, round robin, one-shots, a choke group, and
/// zones whose audio arrives while it plays. Notes on zones without audio, and the same notes
/// once the audio is there, stay off the heap.
#[test]
fn instrument_file_player_never_allocates() {
    let _turn = serial();
    let laters: Vec<std::sync::Arc<instruments::Later>> = (0..8).map(|_| std::sync::Arc::new(instruments::Later::new())).collect();
    let mut zones = vec![];
    for (i, l) in laters.iter().enumerate() {
        let lo = 36 + (i as u8 / 2) * 12;
        let mut z = instruments::Zone::later(l.clone(), lo as f32 + 6.0).keys(lo, lo + 11).rr(i as u32 % 2 + 1);
        z.one_shot = i >= 6;
        z.choke = if i >= 6 { 1 } else { 0 };
        if i < 2 {
            z.loop_frames = Some((4800, 24000));
        }
        zones.push(z);
    }
    let mut s = instruments::Sampler::instrument();
    s.set_zones(zones);
    // half the zones have their audio; notes on the others are silent and ask for it
    for l in laters.iter().step_by(2) {
        l.set(saw_sample(48000.0, 110.0, 1.0));
    }
    let n = drive(&mut s, 96000.0, &[3, 0]);
    assert!(n <= SLACK, "instrument file player touched the heap {n} times with zones still loading");
    assert!(laters.iter().skip(1).step_by(2).all(|l| l.wanted()), "the notes asked for the missing zones");
    for l in laters.iter().skip(1).step_by(2) {
        l.set(saw_sample(44100.0, 220.0, 0.5));
    }
    let n = drive(&mut s, 96000.0, &[3, 0]);
    assert!(n <= SLACK, "instrument file player touched the heap {n} times");
}

/// The SFZ player: layers, round robin by `seq` and `rand`, release regions, loop modes, envelope
/// stages, a group that cuts another, keyswitches, and a file's own loop.
#[test]
fn sfz_player_never_allocates() {
    use instruments::sampler::{SfzLoop, SfzTrigger, SfzZone, ZoneEnv};
    let _turn = serial();
    let laters: Vec<std::sync::Arc<instruments::Later>> = (0..10).map(|_| std::sync::Arc::new(instruments::Later::new())).collect();
    let mut zones = vec![];
    for (i, l) in laters.iter().enumerate() {
        let lo = 36 + (i as u8 % 4) * 12;
        let mut z = instruments::Zone::later(l.clone(), lo as f32 + 6.0).keys(lo, lo + 11);
        z.sfz = Some(Box::new(SfzZone {
            trigger: if i == 8 { SfzTrigger::Release } else { SfzTrigger::Attack },
            seq: if i < 4 { (2, i as u32 % 2 + 1) } else { (1, 1) },
            rand: if (4..6).contains(&i) { (0.5 * (i - 4) as f32, 0.5 * (i - 3) as f32) } else { (0.0, 1.0) },
            offset: if i == 6 { 1000 } else { 0 },
            end: if i == 6 { Some(30000) } else { None },
            env: ZoneEnv { delay_ms: if i == 7 { 20.0 } else { 0.0 }, attack_ms: 5.0, hold_ms: 10.0, decay_ms: 100.0, sustain: 0.6, release_ms: 200.0 },
            loop_mode: [Some(SfzLoop::Continuous), Some(SfzLoop::Sustain), Some(SfzLoop::OneShot), None][i % 4],
            rt_decay: if i == 8 { 3.0 } else { 0.0 },
            group: if i == 9 { 2 } else { 1 },
            off_by: if i == 9 { Some(1) } else { None },
            sw_last: if i == 3 { Some(24) } else { None },
            reverse: i == 5,
            pan: 0.25,
            keytrack: 0.9,
            vel_track: if i == 4 { -1.0 } else { 1.0 },
        }));
        if i % 4 == 0 {
            z.loop_frames = Some((4800, 24000));
        }
        zones.push(z);
    }
    let mut s = instruments::Sampler::sfz();
    s.set_keyswitch(24, 26, Some(24));
    s.set_zones(zones);
    for l in laters.iter().step_by(2) {
        l.set_file_loop((2400, 12000));
        l.set(saw_sample(48000.0, 110.0, 1.0));
    }
    let n = drive(&mut s, 96000.0, &[3, 0]);
    assert!(n <= SLACK, "SFZ player touched the heap {n} times with zones still loading");
    for l in laters.iter().skip(1).step_by(2) {
        l.set(saw_sample(44100.0, 220.0, 0.5));
    }
    let n = drive(&mut s, 96000.0, &[3, 0]);
    assert!(n <= SLACK, "SFZ player touched the heap {n} times");
}

#[test]
fn the_counter_sees_an_allocation_in_audio_code() {
    let _turn = serial();
    let before = RT_ALLOCS.load(Ordering::Relaxed);
    engine::rt::enter();
    let v = std::hint::black_box(vec![1u8; 100]);
    drop(v);
    engine::rt::leave();
    assert!(RT_ALLOCS.load(Ordering::Relaxed) >= before + 2, "the counting allocator must see audio-code heap use");
}

// The counter is shared by every thread (the engine runs devices on worker threads), so the
// tests take turns.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
const SLACK: u64 = 0;

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

#[test]
fn synth_never_allocates() {
    let _turn = serial();
    use instruments::synth::{dst, p, presets, src};
    for name in presets::NAMES {
        for mono in [false, true] {
            let mut s = instruments::Synth::preset(name).unwrap();
            s.set_param(p::MONO, mono as u32 as f64);
            s.set_param(p::VOICES, 6.0);
            s.set_param(p::GLIDE, 30.0);
            // a free-running synced LFO and one more route on top of the preset
            s.set_param(p::lfo(1, 3), 0.0);
            s.set_param(p::lfo(1, 2), 7.0);
            s.set_param(p::mm(7, 0), src::LFO2 as f64);
            s.set_param(p::mm(7, 1), dst::OSC_POS as f64);
            s.set_param(p::mm(7, 2), 0.5);
            s.set_param(p::MPE, mono as u32 as f64);
            s.set_param(p::mm(6, 0), src::AFTERTOUCH as f64);
            s.set_param(p::mm(6, 1), dst::F1_CUT as f64);
            s.set_param(p::mm(6, 2), 0.3);
            let n = drive(&mut s, 96000.0, &[p::F1_CUT, p::BEND_RANGE, p::osc(0, p::FM)]);
            assert!(n <= SLACK, "synth {name} (mono {mono}) touched the heap {n} times");
        }
    }
}

#[test]
fn drums_never_allocate() {
    let _turn = serial();
    use instruments::drums::p as dp;
    let mut d = instruments::Drums::new();
    for i in 0..16 {
        d.set_pad(i, Some(saw_sample(48000.0, 100.0 + 30.0 * i as f64, 0.3)));
        d.set_param(dp::pad(i as u32, dp::CHOKE), (i % 3) as f64);
        d.set_param(dp::pad(i as u32, dp::DECAY), 50.0 + 100.0 * i as f64);
    }
    let n = drive(&mut d, 96000.0, &[dp::MASTER]);
    assert!(n <= SLACK, "drums touched the heap {n} times");
}

#[test]
fn generated_percussion_and_keys_never_allocate() {
    let _turn = serial();
    use instruments::generated::percussion_keys as pk;
    for name in pk::NAMES {
        let mut d = pk::make(name).unwrap();
        // lanes on the first two parameters (the level, and a tone or drawbar control)
        let n = drive(d.as_mut(), 96000.0, &[0, 1]);
        assert!(n <= SLACK, "{name} touched the heap {n} times");
    }
}

#[test]
fn all_instruments_in_an_engine_graph() {
    let _turn = serial();
    use engine::{ClipSet, DeviceSlot, Engine, EngineConfig, GraphSpec, NodeSpec, Note, NoteClip, TempoMap};
    use std::sync::Arc;
    let sr = 96000.0;
    let block = 256;
    let beat = (sr * 60.0 / 140.0) as u64;
    let notes = |keys: &[u8], len: u64| -> Arc<ClipSet> {
        let n: Vec<Note> = (0..32u64).map(|k| Note { start: k * beat / 2, length: len, key: keys[k as usize % keys.len()], velocity: 0.8, release: 0.0, channel: 0 }).collect();
        // control points of every kind through the clip
        let ctl: Vec<engine::Control> = (0..512u64)
            .map(|i| {
                let v = (i % 8) as f32 / 8.0;
                let kind = match i % 5 {
                    0 => engine::ControlKind::PitchBend { channel: 0, value: v * 2.0 - 1.0 },
                    1 => engine::ControlKind::Cc { channel: 0, cc: [1u8, 64, 74][(i / 5 % 3) as usize], value: v },
                    2 => engine::ControlKind::ChannelPressure { channel: 0, value: v },
                    3 => engine::ControlKind::PolyPressure { note: (i / 16) as u32 % 32, value: v },
                    _ => engine::ControlKind::NoteExpression { note: (i / 16) as u32 % 32, kind: engine::Expression::Tuning, value: v },
                };
                engine::Control { at: i * beat / 32, kind }
            })
            .collect();
        Arc::new(ClipSet { audio: vec![], notes: vec![NoteClip::new(0, 16 * beat, n).with_controls(ctl)] })
    };
    let mut g = GraphSpec::new(sr, block, TempoMap::constant(sr, 140.0));
    let mut id = 10;
    for name in instruments::synth::presets::NAMES {
        let mut n = NodeSpec::new(id, name);
        n.instrument = Some(DeviceSlot::new(id + 1, instruments::Synth::preset(name).unwrap()));
        n.clips = notes(&[36, 43, 48, 51, 55], beat / 3);
        g.nodes.push(n);
        id += 2;
    }
    let mut n = NodeSpec::new(id, "Sampler");
    let mut s = instruments::Sampler::with_sample(saw_sample(48000.0, 110.0, 1.0), 45.0);
    s.slice_by_beats(140.0, 0.25);
    s.set_param(sp::SLICE_MODE, 1.0);
    n.instrument = Some(DeviceSlot::new(id + 1, s));
    n.clips = notes(&[60, 61, 62, 63], beat / 4);
    g.nodes.push(n);
    id += 2;
    let mut n = NodeSpec::new(id, "Drums");
    let mut d = instruments::Drums::new();
    for i in 0..4 {
        d.set_pad(i, Some(saw_sample(48000.0, 60.0 + 50.0 * i as f64, 0.2)));
    }
    n.instrument = Some(DeviceSlot::new(id + 1, d));
    n.clips = notes(&[36, 37, 38, 39], beat / 8);
    g.nodes.push(n);
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: sr, block, threads: 2 });
    eng.submit(g).unwrap();
    eng.play();
    let mut buf = vec![0f32; 2 * 4096];
    let before = RT_ALLOCS.load(Ordering::Relaxed);
    let sizes = [256usize, 480, 17, 1024, 333, 1];
    let mut done = 0;
    let mut k = 0;
    let mut loud = 0f32;
    while done < (16 * beat) as usize {
        let n = sizes[k % sizes.len()];
        k += 1;
        audio.process_interleaved(&mut buf[..2 * n], 2);
        loud = buf[..2 * n].iter().fold(loud, |m, v| m.max(v.abs()));
        assert!(buf[..2 * n].iter().all(|v| v.is_finite()));
        done += n;
        eng.poll();
    }
    let n = RT_ALLOCS.load(Ordering::Relaxed) - before;
    assert!(loud > 0.01, "the graph made no sound");
    assert!(n <= SLACK, "the engine graph with all instruments touched the heap {n} times");
}
