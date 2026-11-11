//! Sampler sound-quality checks by measurement: the reading kernel's pass band and fold-back,
//! values that move every frame, and the 0 ms release.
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

/// A sine sample of `src_hz` at 48 kHz played `semis` above its root on a 48 kHz engine; the
/// steady part.
fn play(src_hz: f64, semis: f64) -> Vec<f32> {
    let ratio = (semis / 12.0).exp2();
    let frames = ((SKIP + N) as f64 * ratio) as usize + 8000;
    let mut s = Sampler::with_sample(Arc::new(SampleBuf::mono(sine(src_hz, frames), SR)), 60.0);
    s.set_param(p::FINE, (semis - semis.floor()) * 100.0);
    let (l, _) = render(&mut s, SR, SKIP + N, &[on(0, (60.0 + semis.floor()) as u8, 1)]);
    l[SKIP..].to_vec()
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

#[test]
fn reading_is_flat_to_20_khz() {
    // the old kernel (cutoff 0.45, 16 zero crossings) was 0.7 dB down at 20 kHz
    for semis in [0.05, -0.05, 7.37, 12.0, 24.0] {
        let ratio = (semis / 12.0f64).exp2();
        let low = db(level_at(&play(1000.0 / ratio, semis), 1000.0));
        let top = db(level_at(&play(20000.0 / ratio, semis), 20000.0));
        println!("{semis:+} st: 20 kHz {:+.3} dB against 1 kHz", top - low);
        assert!((top - low).abs() < 0.1, "{semis:+} st: {:+.3} dB", top - low);
    }
}

#[test]
fn pitching_up_does_not_fold_back() {
    // tones that land above the output's Nyquist frequency must vanish; at exactly an octave or
    // two up, a halved copy was read with the ratio-1 cutoff and folded back at -54 dB
    for semis in [3.0, 7.0, 12.0, 19.0, 24.0, 36.0] {
        let ratio = (semis / 12.0f64).exp2();
        let mut worst = (-999.0f64, 0.0, 0.0);
        for out in [24600.0, 26000.0, 28000.0, 34000.0, 43000.0] {
            if out / ratio > 0.47 * SR {
                continue;
            }
            let s = spectrum(&play(out / ratio, semis));
            let (i, a) = s.iter().enumerate().skip(14).fold((0, 0f64), |m, (i, &v)| if v > m.1 { (i, v) } else { m });
            if db(a) > worst.0 {
                worst = (db(a), i as f64 * SR / N as f64, out);
            }
        }
        println!("{semis:+} st: strongest fold-back {:.1} dB at {:.0} Hz (tone landing at {:.0} Hz)", worst.0, worst.1, worst.2);
        assert!(worst.0 < -100.0, "{semis:+} st: {:.1} dB at {:.0} Hz", worst.0, worst.1);
    }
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

#[test]
fn the_retired_linear_setting_changes_nothing() {
    let src = Arc::new(SampleBuf::mono(sine(1000.0, 48000), SR));
    let run = |interp: Option<f64>| {
        let mut s = Sampler::with_sample(src.clone(), 60.0);
        if let Some(v) = interp {
            s.set_param(p::INTERP, v);
        }
        render(&mut s, SR, 24000, &[on(0, 67, 1)]).0
    };
    assert_eq!(run(None), run(Some(0.0)));
    assert!(Sampler::new().param_id("Interpolation").is_none(), "no longer listed");
}
