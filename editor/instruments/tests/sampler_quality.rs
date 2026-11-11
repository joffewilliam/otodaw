//! Sampler sound-quality checks by measurement: the reading kernel's pass band and fold-back,
//! loops whose seams the kernel reads through, the crossfade of a loop that starts at the
//! sample's start, values that move every frame, and the 0 ms release.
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

/// 37 sine cycles in 2048 frames: loops seamlessly at 2048 frames.
fn cycles(frames: usize, phase: f64) -> Vec<f32> {
    (0..frames).map(|i| (2.0 * PI * 37.0 * i as f64 / 2048.0 + phase).sin() as f32).collect()
}

fn looped(data: Vec<f32>, mode: f64, ls: f64, le: f64, xfade: f64, semis: f64) -> Vec<f32> {
    let mut s = Sampler::with_sample(Arc::new(SampleBuf::mono(data, SR)), 60.0);
    s.set_param(p::LOOP, mode);
    s.set_param(p::LOOP_START, ls);
    s.set_param(p::LOOP_END, le);
    s.set_param(p::XFADE, xfade);
    s.set_param(p::FINE, (semis - semis.floor()) * 100.0);
    let (l, _) = render(&mut s, SR, SKIP + N, &[on(0, (60.0 + semis.floor()) as u8, 1)]);
    l[SKIP..].to_vec()
}

#[test]
fn a_seamless_loop_stays_seamless() {
    // the kernel read zeros past a loop that ends at the sample's end, and the sample's own
    // frames past any other loop end: -60..-80 dB of junk at each pass of the seam
    let base = 37.0 / 2048.0 * SR;
    let cases = [("whole sample", 2048, 0.0, 1.0), ("middle third", 6144, 1.0 / 3.0, 2.0 / 3.0), ("last half", 4096, 0.5, 1.0)];
    for (name, frames, ls, le) in cases {
        for (phase, cut) in [(0.0, "zero crossing"), (PI / 2.0, "peak")] {
            for semis in [0.05, 7.0, 12.0, -12.0] {
                for xfade in [0.0, 10.0] {
                    let x = looped(cycles(frames, phase), 1.0, ls, le, xfade, semis);
                    let r = harmonic_report(&x, SR, &[base * (semis / 12.0f64).exp2()], 1);
                    let any = db(r.all.amp / r.fund);
                    println!("{name}, cut at a {cut}, {semis:+} st, crossfade {xfade} ms: {any:.1} dB");
                    assert!(any < -110.0, "{name}, cut at a {cut}, {semis:+} st, crossfade {xfade} ms: {any:.1} dB");
                }
            }
        }
    }
}

#[test]
fn a_ping_pong_loop_turns_smoothly() {
    // a cosine of 64 frames a cycle with the loop from its first to its last peak: played back
    // and forth it is the same cosine going on; the kernel reads the turned frames at both ends
    let data: Vec<f32> = (0..=1280).map(|i| (2.0 * PI * i as f64 / 64.0).cos() as f32).collect();
    for semis in [0.0, 0.05, 7.0, -12.0] {
        let x = looped(data.clone(), 2.0, 0.0, 1.0, 0.0, semis);
        let r = harmonic_report(&x, SR, &[750.0 * (semis / 12.0f64).exp2()], 1);
        let any = db(r.all.amp / r.fund);
        println!("ping-pong {semis:+} st: {any:.1} dB");
        assert!(any < -100.0, "ping-pong {semis:+} st: {any:.1} dB");
    }
}

/// Largest frame-to-frame change in `x[a..b]`.
fn step(x: &[f32], a: usize, b: usize) -> f32 {
    (a..b).map(|i| (x[i + 1] - x[i]).abs()).fold(0.0, f32::max)
}

#[test]
fn a_loop_from_the_sample_start_can_crossfade() {
    // the loop cuts a 441.3 Hz sine mid-cycle and starts at the sample's start, so there is
    // nothing before it to fade to: the crossfade used to be turned off. It now fades the loop's
    // first frames from the frames after its end, which keeps the loop's length
    let src = sine(441.3, 48000);
    let run = |xfade: f64| {
        let mut s = Sampler::with_sample(Arc::new(SampleBuf::mono(src.clone(), SR)), 69.0);
        s.set_param(p::LOOP, 1.0);
        s.set_param(p::LOOP_START, 0.0);
        s.set_param(p::LOOP_END, 0.4071);
        s.set_param(p::XFADE, xfade);
        render(&mut s, SR, 4 * 48000, &[on(0, 69, 1)]).0
    };
    let (hard, soft) = (run(0.0), run(30.0));
    let natural = (2.0 * PI * 441.3 / SR) as f32;
    let (hs, ss) = (step(&hard, 1000, 4 * 48000 - 1) / natural, step(&soft, 1000, 4 * 48000 - 1) / natural);
    println!("loop from the sample start: largest change x{hs:.2} of the tone's own without a crossfade, x{ss:.2} with 30 ms");
    assert!(hs > 3.0, "the test loop should click without a crossfade (x{hs:.2})");
    assert!(ss < 1.3, "x{ss:.2}");
    // the loop keeps its length: one seam every 0.4071 s
    let seams = |x: &[f32]| (1000..x.len() - 1).filter(|&i| (x[i + 1] - x[i]).abs() > 3.0 * natural).count();
    assert!(seams(&hard) >= 8, "seams {}", seams(&hard));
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
