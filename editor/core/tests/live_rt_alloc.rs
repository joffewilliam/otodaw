//! Proof that the live player's audio side never allocates or frees: the port (engine graph,
//! live master, output meters, loudness) runs inside `engine::rt` marks while a counting
//! allocator counts heap use there. The control side does everything the editor does meanwhile:
//! edits that switch graphs at bar lines (with delay compensation carried across), fader drags,
//! solo inside a group, seeks, loops, stop and play, and meter reads.
//!
//! Run: cargo test -p music-editor-core --features rt-check --test live_rt_alloc

mod common;
use common::live::*;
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

/// Play `frames` with the whole port call marked as audio code.
fn run(rig: &mut Rig, frames: usize) {
    let sizes = [480, 17, 1024, 333, 1, 256, 960];
    let mut buf = vec![0f32; 2 * 1024];
    let mut done = 0;
    let mut k = 0;
    while done < frames {
        let n = sizes[k % sizes.len()].min(frames - done);
        k += 1;
        engine::rt::enter();
        rig.port.process(&mut buf[..2 * n]);
        engine::rt::leave();
        done += n;
        if k % 4 == 0 {
            let _ = rig.player.tick();
        }
    }
}

/// A recording input's clock for the port's hook, and its monitor ring (no device: the test
/// only needs the audio side's part).
fn rec_input() -> (editor_core::recording::HookItem, recording::SyncReader, recording::ring::FrameConsumer, recording::ring::FrameProducer) {
    let received = std::sync::Arc::new(AtomicU64::new(0));
    let (sync, reader) = recording::sync_channel(received, 1 << 16, 256);
    let (mon_p, mon_c, _) = recording::ring::frame_ring(48000);
    (editor_core::recording::HookItem { sync, latency: recording::LatencyState::new(48000.0) }, reader, mon_c, mon_p)
}

#[test]
fn the_recording_parts_never_touch_the_heap() {
    // the hook ticks an input's clock, a second input replaces it (the old one goes back to the
    // control side), and the metronome and the input monitor play in the graph
    let mut rig = Rig::new("rt_rec", &song_text(7, "", 0.0));
    rig.ready(1);
    let (item, _reader, mon, _mon_p) = rec_input();
    rig.player.rec_hook.set(Some(item));
    rig.player.set_record_parts(true, Some(mon));
    rig.player.set_device_param(editor_core::recording::METRO_DEV, editor_core::recording::METRO_ON, 1.0);
    rig.player.set_device_param(editor_core::recording::MONITOR_DEV, editor_core::recording::PARAM_MONITOR, 1.0);
    rig.wait("the recording nodes", |p| p.status().settled);
    let base = (RT_ALLOCS.load(Ordering::Relaxed), RT_FREES.load(Ordering::Relaxed));
    rig.player.seek(0);
    rig.player.play();
    run(&mut rig, 2 * 48000);
    let (item2, _reader2, _mon2, _mon_p2) = rec_input();
    rig.player.rec_hook.set(Some(item2));
    run(&mut rig, 48000);
    // the MIDI clock in its own slot, and the MIDI port's callback (editor_core::midi)
    let (midi_item, _midi_reader, _m, _mp) = rec_input();
    rig.player.rec_hook.set_midi(Some(midi_item));
    let mut q = recording::midi_queues(0, 64);
    for k in 0..32u8 {
        q.sink.handle_at(k as u64, 0, &[0x90, 60 + k % 12, 100]);
        q.sink.handle_at(k as u64, 0, &[0xE0, 0, 0x40 + k]);
    }
    run(&mut rig, 48000);
    rig.player.rec_hook.set_midi(None);
    rig.player.rec_hook.set(None);
    run(&mut rig, 48000);
    rig.player.rec_hook.collect();
    let after = (RT_ALLOCS.load(Ordering::Relaxed), RT_FREES.load(Ordering::Relaxed));
    let (allocs, frees) = (after.0 - base.0, after.1 - base.1);
    assert!(allocs == 0 && frees == 0, "the recording parts allocated {allocs} times and freed {frees} times");
}

#[test]
fn the_live_audio_side_never_touches_the_heap() {
    let mut rig = Rig::new("rt", &song_text(7, "", 0.0));
    rig.ready(1);
    let base = (RT_ALLOCS.load(Ordering::Relaxed), RT_FREES.load(Ordering::Relaxed));
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    run(&mut rig, 3 * 48000);
    // an edit: the graph switches at the next bar, the comp's delay compensation carried
    rig.change(&song_text(6, "", 0.0));
    run(&mut rig, 3 * 48000);
    assert!(rig.player.status().live_version >= 2);
    // a fader drag, then the fader in the song
    for k in 0..40 {
        rig.player.set_preview("hat", Some(-(k as f64) * 0.5), Some(0.1));
        run(&mut rig, 480);
    }
    rig.player.clear_preview();
    rig.change(&song_text(6, "", -3.0));
    run(&mut rig, 48000);
    // solo inside the drums group, and meters read while it plays
    rig.player.set_solo(vec!["kick".into()]);
    run(&mut rig, 48000);
    let _ = rig.player.levels();
    rig.player.set_solo(vec![]);
    run(&mut rig, 48000);
    let _ = rig.player.levels();
    // loop, seek, stop, play
    rig.player.set_loop(4 * 96000, 5 * 96000);
    rig.player.seek(4 * 96000);
    run(&mut rig, 3 * 48000);
    rig.player.stop();
    run(&mut rig, 9600);
    rig.player.seek(48000);
    rig.player.play();
    run(&mut rig, 48000);
    // a sample edit: a new build switches in
    rig.change(&song_text(6, "\"normalize -9\"", -3.0));
    rig.wait("the rebuilt sample", |p| p.status().complete_version >= rig_version(p));
    rig.player.play();
    run(&mut rig, 3 * 48000);
    let after = (RT_ALLOCS.load(Ordering::Relaxed), RT_FREES.load(Ordering::Relaxed));
    assert_eq!(rig.player.eng.devices_missing.load(Ordering::Relaxed), 0);
    assert_eq!(rig.player.eng.garbage_leaked.load(Ordering::Relaxed), 0);
    let (allocs, frees) = (after.0 - base.0, after.1 - base.1);
    assert!(allocs == 0 && frees == 0, "the live audio side allocated {allocs} times and freed {frees} times");
    // and the counter does see heap use in marked code
    engine::rt::enter();
    drop(std::hint::black_box(vec![1u8; 64]));
    engine::rt::leave();
    assert!(RT_ALLOCS.load(Ordering::Relaxed) > after.0 && RT_FREES.load(Ordering::Relaxed) > after.1);
}

fn rig_version(p: &editor_core::playback::Player) -> u64 {
    p.version()
}

#[test]
fn sends_polarity_stereo_and_keyed_gates_never_touch_the_heap() {
    let text = |sep: f64| {
        format!(
            r#"[song]
name = "rt_routes"
bpm = 120.0
key = "C minor"
bars = 4

[samples.t]
from = "tone.wav"

[[tracks]]
name = "a"
polarity = true
stereo_sep = {sep:.1}
sends = {{ b = -6.0 }}
fx = ["gate -30dB key=k"]

[[tracks]]
name = "b"

[[tracks]]
name = "k"

[[clips]]
track = "a"
bars = [1, 4]
sample = "t"
loop = true

[[clips]]
track = "k"
bars = [2, 3]
sample = "t"
loop = true

[[automation]]
track = "a"
param = "stereo_sep"
points = [[1.0, -100.0], [4.0, 100.0]]

[[automation]]
track = "a"
param = "polarity"
points = [[1.0, 0.0], [3.0, 1.0]]
"#
        )
    };
    let mut rig = Rig::new("rt_routes", &text(50.0));
    rig.ready(1);
    let base = (RT_ALLOCS.load(Ordering::Relaxed), RT_FREES.load(Ordering::Relaxed));
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    run(&mut rig, 2 * 48000);
    rig.change(&text(25.0));
    run(&mut rig, 3 * 48000);
    assert!(rig.player.status().live_version >= 2);
    let after = (RT_ALLOCS.load(Ordering::Relaxed), RT_FREES.load(Ordering::Relaxed));
    let (allocs, frees) = (after.0 - base.0, after.1 - base.1);
    assert!(allocs == 0 && frees == 0, "the routes allocated {allocs} times and freed {frees} times");
}
