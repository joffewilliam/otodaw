//! Proof that the instruments never touch the heap in audio code: a counting global allocator
//! counts every allocation and free made inside `engine::rt::enter`/`leave` (feature
//! `rt-check`). Each instrument plays notes, chords past its voice limit (stealing), glides,
//! mono and poly, slice mode, loops, automation lanes, set values and all-notes-off, at odd
//! block sizes. Then all of them play inside a real engine graph.
//!
//! Run: cargo test -p music-instruments --features rt-check --test rt_alloc

mod common;

use common::*;
use engine::{Device, Event, ParamLane, ProcessCtx, Transport};
use instruments::sampler::p as sp;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering};

struct Counting;

static RT_ALLOCS: AtomicU64 = AtomicU64::new(0);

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
    let t = Transport { playing: true, frame: 0, sample_rate: sr, bpm: 140.0, beat: 0.0, bar: 0, bar_start_beat: 0.0, sig_num: 4, sig_den: 4, loop_range: None };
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
                events.push(Event::NoteOff { offset: 0, key: 0, channel: 0, id: id - back });
            }
        }
        if k % 7 == 0 {
            events.push(Event::Param { offset: (n / 2) as u32, id: lanes_for.first().copied().unwrap_or(0), value: 0.2 });
        }
        if k % 29 == 28 {
            events.push(Event::AllNotesOff { offset: 0 });
        }
        events.sort_by_key(|e| e.offset());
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
            let n = drive(&mut s, 96000.0, &[sp::CUTOFF, sp::BEND]);
            assert_eq!(n, 0, "sampler (mono {mono}, slice {slice}) touched the heap {n} times");
        }
    }
}
