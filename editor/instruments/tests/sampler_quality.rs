//! Sampler sound-quality checks by measurement: values that move every frame, and the 0 ms
//! release.
//!
//! Spectra use the audit programs' measurement (examples/audit_common): a Kaiser window with
//! side lobes under -150 dB.

#[path = "../examples/audit_common/mod.rs"]
#[allow(dead_code)]
mod audit;

use audit::*;
use engine::{Device, Event};
use instruments::sampler::p;
use instruments::{SampleBuf, Sampler};
use std::f64::consts::PI;
use std::sync::Arc;

const SR: f64 = 48000.0;
const N: usize = 1 << 16;
const SKIP: usize = 9600;

fn sine(hz: f64, frames: usize) -> Vec<f32> {
    (0..frames).map(|i| (2.0 * PI * hz * i as f64 / SR).sin() as f32).collect()
}

/// Amplitude of the component at exactly `hz` (a windowed correlation, so no scalloping).
fn level_at(x: &[f32], hz: f64) -> f64 {
    let w = window(x.len());
    let (mut re, mut im, mut sum) = (0f64, 0f64, 0f64);
    for (i, (&v, &wi)) in x.iter().zip(&w).enumerate() {
        let ph = 2.0 * PI * hz * i as f64 / SR;
        re += v as f64 * wi * ph.cos();
        im += v as f64 * wi * ph.sin();
        sum += wi;
    }
    2.0 * (re * re + im * im).sqrt() / sum
}

/// Largest frame-to-frame change in `x[a..b]`.
fn step(x: &[f32], a: usize, b: usize) -> f32 {
    (a..b).map(|i| (x[i + 1] - x[i]).abs()).fold(0.0, f32::max)
}

#[test]
fn pan_moves_every_frame() {
    // a DC sample panned across by a set value (smoothed over 20 ms): the pan gains stepped once
    // per 16 frames, 94 % of the frames held still
    let mut s = Sampler::with_sample(Arc::new(SampleBuf::mono(vec![1.0; 96000], SR)), 60.0);
    s.set_param(p::PAN, -0.5);
    s.set_param(p::ATTACK, 0.0);
    let ev = [on(0, 60, 1), (24000, Event::Param { offset: 0, id: p::PAN, value: 0.5 })];
    let (l, _) = render(&mut s, SR, 48000, &ev);
    let steps: Vec<f32> = (24100..24700).map(|i| (l[i + 1] - l[i]).abs()).collect();
    let still = steps.iter().filter(|&&d| d < 1e-7).count();
    let (big, mean) = (steps.iter().fold(0f32, |m, &d| m.max(d)), steps.iter().sum::<f32>() / steps.len() as f32);
    println!("pan: {still} of {} frames still, largest change x{:.2} of the mean", steps.len(), big / mean);
    assert!(still == 0 && big < 1.5 * mean, "{still} still, largest x{:.2}", big / mean);
}

#[test]
fn resonance_moves_every_frame() {
    // an 1100 Hz sine through a 12 dB low pass at 2 kHz while the resonance moves: changed once
    // per 16 frames (3 kHz), it put sidebands 3 and 6 kHz either side of the tone
    let mut s = Sampler::with_sample(Arc::new(SampleBuf::mono(sine(1100.0, 4 * 48000), SR)), 60.0);
    s.set_param(p::FILTER, 1.0);
    s.set_param(p::CUTOFF, 2000.0);
    s.set_param(p::RES, 0.1);
    let ev = [on(0, 60, 1), (SKIP + 20000, Event::Param { offset: 0, id: p::RES, value: 0.8 })];
    let (l, _) = render(&mut s, SR, SKIP + N, &ev);
    let x = &l[SKIP..];
    let tone = level_at(x, 1100.0);
    let side = [1900.0, 4100.0, 4900.0, 7100.0].iter().map(|&f| level_at(x, f)).fold(0f64, f64::max);
    println!("resonance moving: sidebands 3 and 6 kHz from the tone {:.1} dB", db(side / tone));
    assert!(db(side / tone) < -100.0, "{:.1} dB", db(side / tone));
}

#[test]
fn zero_release_takes_a_millisecond() {
    let run = |r: f64| {
        let mut s = Sampler::with_sample(Arc::new(SampleBuf::mono(vec![1.0; 48000], SR)), 60.0);
        s.set_param(p::RELEASE, r);
        render(&mut s, SR, 24000, &[on(0, 60, 1), off(12000, 60, 1)]).0
    };
    let (zero, one) = (run(0.0), run(1.0));
    assert_eq!(zero, one, "0 ms plays as 1 ms");
    // a jump from full level to silence was a step of 1.0
    let s = step(&zero, 11000, 23000);
    println!("release 0 ms on a DC sample: largest change {s:.3}");
    assert!(s < 0.2, "{s:.3}");
}

