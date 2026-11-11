//! CPU use of each effect: time to process audio at 96 kHz (or `BENCH_SR`) in blocks of 256 frames, as a share of
//! the real time the audio lasts.
//!
//!     cargo run --release -p music-dsp --example bench
//!
//! Each effect runs at its default settings and at a heavy setting (the most expensive path:
//! more bands, oversampling, feedback), over 20 s of noise after a 2 s warm-up. The result is the
//! best of 3 runs, so a busy machine does not inflate it.

use dsp::spec;
use dsp::testutil::*;
use engine::device::{Device, Event, ProcessCtx};
use std::time::Instant;

fn sr() -> f64 {
    std::env::var("BENCH_SR").ok().and_then(|v| v.parse().ok()).unwrap_or(96000.0)
}
const BLOCK: usize = 256;

fn bench(spec_text: &str, seconds: f64) -> f64 {
    #[allow(non_snake_case)]
    let SR = sr();
    let n = (seconds * SR) as usize / BLOCK * BLOCK;
    let x = noise(0.3, 1, n);
    let mut best = f64::MAX;
    for _ in 0..3 {
        let mut d: Box<dyn Device> = spec::parse(spec_text).unwrap();
        d.prepare(SR, BLOCK);
        let mut out = [vec![0f32; BLOCK], vec![0f32; BLOCK]];
        let t = transport(SR, 120.0);
        let ev: Vec<Event> = vec![];
        let mut pos = 0;
        // warm-up: 2 s
        let warm = (2.0 * SR) as usize / BLOCK * BLOCK;
        let mut run_block = |d: &mut Box<dyn Device>, pos: usize| {
            let (ol, or) = out.split_at_mut(1);
            d.process(ProcessCtx {
                frames: BLOCK,
                input: [&x[0][pos..pos + BLOCK], &x[1][pos..pos + BLOCK]],
                output: [&mut ol[0][..], &mut or[0][..]],
                sidechain: None,
                events: &ev,
                automation: &[],
                transport: &t,
            });
        };
        while pos < warm.min(n) {
            run_block(&mut d, pos);
            pos += BLOCK;
        }
        let start = Instant::now();
        let mut pos = 0;
        let mut blocks = 0usize;
        while pos + BLOCK <= n {
            run_block(&mut d, pos);
            pos += BLOCK;
            blocks += 1;
        }
        let secs = start.elapsed().as_secs_f64();
        let audio = blocks as f64 * BLOCK as f64 / SR;
        best = best.min(secs / audio);
    }
    best
}

fn main() {
    // (name, default spec, heavy spec)
    let rows: &[(&str, &str, &str)] = &[
        ("eq", "eq bell 1kHz 3dB", "eq lowcut 100Hz slope=48 b2_on=1 b3_on=1 b4_on=1 b5_on=1 b6_on=1 b7_on=1 b8_on=1"),
        ("comp", "comp", "comp detect=rms lookahead=5ms"),
        ("ott", "ott", "ott 100%"),
        ("limiter", "limiter", "limiter gain=12dB"),
        ("clip", "clip 6dB", "clip 24dB soft=100% true_peak=1"),
        ("sat", "sat 6dB", "sat 24dB curve=tube"),
        ("tape", "tape", "tape drive=24dB wow=100% flutter=100%"),
        ("multiband", "multiband", "multiband"),
        ("stepgate", "stepgate", "stepgate"),
        ("filter", "filter lp 1kHz", "filter lp 1kHz res=0.4"),
        ("filter svf", "filter lp 1kHz type=svf", "filter lp 1kHz res=0.4 type=svf"),
        ("transient", "transient 3dB -3dB", "transient 4dB 3dB"),
        ("gate", "gate", "gate -20dB lookahead=5ms"),
        ("chorus", "chorus", "chorus depth=100% feedback=50%"),
        ("flanger", "flanger", "flanger feedback=90%"),
        ("phaser", "phaser", "phaser stages=12"),
        ("delay", "delay 1/8", "delay 1/16 feedback=60% wet=100%"),
        ("reverb", "reverb", "reverb size=85% wet=100%"),
        ("width", "width 1.2", "width 1.5 above=2kHz"),
        ("crush", "crush", "crush 4 rate=8kHz"),
        ("pitch", "pitch 3", "pitch 12 formant_comp=on"),
        ("gain", "gain 3dB", "gain -6dB"),
    ];
    println!("{} Hz, blocks of {BLOCK} frames, stereo; share of one core in real time (best of 3)", sr());
    println!("{:<9} {:>10} {:>10} {:>14}", "effect", "default", "heavy", "latency (48k)");
    let mut worst: f64 = 0.0;
    // an optional first argument runs only the effect of that name
    let only = std::env::args().nth(1);
    for (name, a, b) in rows {
        if only.as_deref().is_some_and(|o| o != *name) {
            continue;
        }
        let da = bench(a, 20.0);
        let db_ = bench(b, 20.0);
        worst = worst.max(da).max(db_);
        let mut d = spec::parse(a).unwrap();
        d.prepare(48000.0, BLOCK);
        println!("{name:<9} {:>9.2}% {:>9.2}% {:>9} frames", da * 100.0, db_ * 100.0, d.latency());
    }
    println!("slowest: {:.2}% of one core", worst * 100.0);
}
