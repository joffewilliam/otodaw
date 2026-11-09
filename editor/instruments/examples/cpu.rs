//! CPU use of the instruments at 96 kHz in 256-frame blocks: one voice and 32 voices held,
//! as a share of one core's real-time budget (2.67 ms per block). Each run is timed in
//! stretches of `CHUNK` blocks (43 ms of audio), and a row is the fastest stretch over `RUNS`
//! runs, so other load on the machine (which comes and goes) skews the numbers less.
//!
//! Run from `editor/`: cargo run -p music-instruments --release --example cpu
//! Add words to time only the rows that contain one of them: ... --example cpu -- Pad sampler
//! Add `--plain` to time the synth without its AVX2 unison code.

use engine::{Device, Event, ProcessCtx, Transport};
use instruments::sampler::p as sp;
use instruments::synth::{p, presets};
use instruments::{SampleBuf, Sampler, Synth};
use std::sync::Arc;
use std::time::Instant;

const SR: f64 = 96000.0;
const BLOCK: usize = 256;
const SECS: f64 = 1.5;
const RUNS: usize = 5;
/// Blocks per timed stretch.
const CHUNK: usize = 16;

/// Seconds of CPU per second of audio with `voices` notes held.
fn measure(d: &mut dyn Device, voices: usize, base_key: u8) -> f64 {
    d.prepare(SR, BLOCK);
    let t = Transport { playing: true, frame: 0, sample_rate: SR, bpm: 140.0, beat: 0.0, bar: 0, bar_start_beat: 0.0, sig_num: 4, sig_den: 4, loop_range: None, pieces: Default::default() };
    let z = vec![0f32; BLOCK];
    let (mut l, mut r) = (vec![0f32; BLOCK], vec![0f32; BLOCK]);
    let ons: Vec<Event> = (0..voices).map(|i| Event::NoteOn { offset: 0, key: base_key + (i % 40) as u8, velocity: 0.8, channel: 0, id: i as u32 + 1 }).collect();
    let chunks = (SR * SECS) as usize / BLOCK / CHUNK;
    // the fastest stretch of `n` blocks, as seconds per second of audio
    let mut run = |evs: &[Event], n: usize| {
        let mut best = f64::INFINITY;
        for b in 0..n {
            let start = Instant::now();
            for c in 0..CHUNK {
                let e = if b == 0 && c == 0 { evs } else { &[] };
                d.process(ProcessCtx { frames: BLOCK, input: [&z, &z], output: [&mut l, &mut r], sidechain: None, events: e, automation: &[], transport: &t });
                std::hint::black_box(&l);
            }
            best = best.min(start.elapsed().as_secs_f64() / (CHUNK * BLOCK) as f64 * SR);
        }
        best
    };
    // warm up past attacks, then time
    run(&ons, 200 / CHUNK);
    (0..RUNS).map(|_| run(&[], chunks)).fold(f64::INFINITY, f64::min)
}

/// `--plain`: time the synth without its AVX2 unison code.
fn no_simd() -> bool {
    std::env::args().any(|a| a == "--plain")
}

fn row(name: &str, mk: &dyn Fn() -> Box<dyn Device>, key: u8) {
    let only: Vec<String> = std::env::args().skip(1).filter(|a| a != "--plain").collect();
    if !only.is_empty() && !only.iter().any(|w| name.contains(w.as_str())) {
        return;
    }
    let one = measure(mk().as_mut(), 1, key);
    let many = measure(mk().as_mut(), 32, key);
    println!("{name:<34} 1 voice {:>6.2}%   32 voices {:>6.1}%   per voice at 32 {:>6.2}%", one * 100.0, many * 100.0, many * 100.0 / 32.0);
}

fn main() {
    println!("CPU at 96 kHz, 256-frame blocks, share of one core:");
    let plain = || {
        let mut s = Synth::new();
        s.set_param(p::VOICES, 32.0);
        s.set_simd(!no_simd());
        Box::new(s) as Box<dyn Device>
    };
    row("synth one saw, no unison", &plain, 40);
    for name in presets::NAMES {
        let n = name.to_string();
        let mk = move || {
            let mut s = Synth::preset(&n).unwrap();
            s.set_param(p::MONO, 0.0);
            s.set_param(p::VOICES, 32.0);
            s.set_simd(!no_simd());
            Box::new(s) as Box<dyn Device>
        };
        let voices = |s: &Synth| -> usize { (0..3).filter(|&o| s.param(p::osc(o, p::ON)) > 0.5).map(|o| s.param(p::osc(o, p::UNISON)) as usize).sum() };
        let u = voices(&Synth::preset(name).unwrap());
        row(&format!("synth {name} ({u} osc voices)"), &mk, 40);
    }
    let n = (48000.0 * 30.0) as usize;
    let saw = |hz: f64| -> Vec<f32> { (0..n).map(|i| ((i as f64 * hz / 48000.0).fract() * 2.0 - 1.0) as f32 * 0.3).collect() };
    let mono: Arc<SampleBuf> = Arc::new(SampleBuf::mono(saw(110.0), 48000.0));
    let stereo: Arc<SampleBuf> = Arc::new(SampleBuf::new(vec![saw(110.0), saw(111.0)], 48000.0));
    let rows = [
        ("sampler sinc, pitched up", &mono, 1.0, 64u8),
        ("sampler sinc, pitched down", &mono, 1.0, 20),
        ("sampler sinc, stereo, pitched up", &stereo, 1.0, 64),
        ("sampler linear", &mono, 0.0, 64),
    ];
    for (name, src, interp, key) in rows {
        let s = src.clone();
        let mk = move || {
            let mut x = Sampler::with_sample(s.clone(), 45.0);
            x.set_param(sp::INTERP, interp);
            x.set_param(sp::VOICES, 32.0);
            x.set_param(sp::FILTER, 5.0);
            x.set_param(sp::CUTOFF, 3000.0);
            // looped, so the notes pitched up the most keep sounding through every run
            x.set_param(sp::LOOP, 1.0);
            Box::new(x) as Box<dyn Device>
        };
        row(name, &mk, key);
    }
}
