//! Temporary audit: the sampler's and drum sampler's reading when repitched (fold-back, images,
//! top-end loss), loops, and the engine's test sampler. Untracked; safe to delete.
//! Run: cargo run -p music-instruments --example audit_sampler [section]
//! Sections: pure, fold, droop, down, loop, drums, test (default: all).

#[path = "audit_common/mod.rs"]
mod common;
use common::*;

use engine::{AudioData, Device};
use instruments::drums;
use instruments::sampler::p;
use instruments::{Drums, SampleBuf, Sampler};
use std::sync::Arc;

const N: usize = 1 << 16;
const SKIP: usize = 9600;

fn sine(hz: f64, rate: f64, frames: usize) -> Vec<f32> {
    (0..frames).map(|i| (2.0 * std::f64::consts::PI * hz * i as f64 / rate).sin() as f32).collect()
}

/// Plays a sine sample of `src_hz` recorded at `rate`, `semis` above its root (semis may be a
/// fraction), on an engine at `sr`. Returns the steady part.
fn play(src_hz: f64, rate: f64, sr: f64, semis: f64, linear: bool) -> Vec<f32> {
    let ratio = (semis / 12.0).exp2() * rate / sr;
    let frames = ((SKIP + N) as f64 * ratio) as usize + 4000;
    let mut s = Sampler::with_sample(Arc::new(SampleBuf::mono(sine(src_hz, rate, frames), rate)), 60.0);
    let key = 60.0 + semis.floor();
    s.set_param(p::FINE, (semis - semis.floor()) * 100.0);
    s.set_param(p::INTERP, if linear { 0.0 } else { 1.0 });
    let (l, _) = render(&mut s, sr, SKIP + N, &[on(0, key as u8, 1)]);
    l[SKIP..].to_vec()
}

fn pure() {
    println!("\n== Sampler: a 1 kHz sine sample repitched; strongest component that is not the tone ==");
    for (rate, sr) in [(48000.0, 48000.0), (44100.0, 48000.0), (96000.0, 48000.0), (48000.0, 44100.0)] {
        for semis in [-24.0, -12.0, -0.05, 0.0, 0.05, 1.0, 7.0, 12.0, 19.0, 24.0, 36.0] {
            let f = 1000.0 * (semis / 12.0f64).exp2();
            if f > 0.45 * sr {
                continue;
            }
            let x = play(1000.0, rate, sr, semis, false);
            row(&format!("sinc, file {rate} engine {sr}, {semis:+} st"), &harmonic_report(&x, sr, &[f], 1));
        }
    }
    for semis in [7.0, 12.0, 19.0, 24.0] {
        let x = play(1000.0, 48000.0, 48000.0, semis, true);
        row(&format!("LINEAR option, {semis:+} st"), &harmonic_report(&x, 48000.0, &[1000.0 * (semis / 12.0f64).exp2()], 1));
    }
}

/// A source tone that lands at `out_hz` after pitching: the level where it belongs (if under
/// Nyquist) and the strongest other component, in dB against the source's level (0 dB = unity).
fn fold_case(rate: f64, sr: f64, semis: f64, out_hz: f64, linear: bool) -> (f64, f64, f64) {
    let src = out_hz / (semis / 12.0f64).exp2();
    let x = play(src, rate, sr, semis, linear);
    let s = spectrum(&x);
    let hz = sr / N as f64;
    let mut want = 0f64;
    let (mut other, mut at) = (0f64, 0f64);
    let b = out_hz / hz;
    for (i, &v) in s.iter().enumerate().skip(14) {
        if out_hz < sr / 2.0 && (i as f64 - b).abs() <= 14.0 {
            want = want.max(v);
        } else if v > other {
            other = v;
            at = i as f64 * hz;
        }
    }
    (db(want), db(other), at)
}

fn fold() {
    println!("\n== Sampler: fold-back when pitching up. Source tone at unity; 'lands at' = source frequency x pitch ratio ==");
    println!("   (dB against the source level. Anything above 24 kHz must vanish; 'other' is what came out elsewhere)");
    for (rate, sr, semis) in [(48000.0, 48000.0, 24.0), (48000.0, 48000.0, 12.0), (48000.0, 48000.0, 7.0), (48000.0, 48000.0, 19.0), (48000.0, 48000.0, 36.0), (48000.0, 48000.0, 1.0), (96000.0, 48000.0, 0.0), (44100.0, 48000.0, 12.0)] {
        let mut worst = (-999.0, 0.0, 0.0);
        let mut worst20 = (-999.0, 0.0, 0.0);
        let nyq = sr / 2.0;
        for out in [18000.0, 20000.0, 21000.0, 22000.0, 22800.0, 23400.0, 23800.0, 24200.0, 24600.0, 25000.0, 25500.0, 26000.0, 27000.0, 28000.0, 30000.0, 34000.0, 38000.0, 43000.0, 47000.0, 60000.0, 90000.0] {
            if out / (semis / 12.0f64).exp2() > 0.499 * rate {
                continue;
            }
            let (_want, other, at) = fold_case(rate, sr, semis, out, false);
            if other > worst.0 {
                worst = (other, at, out);
            }
            if at < 20000.0 && other > worst20.0 {
                worst20 = (other, at, out);
            }
            let _ = nyq;
        }
        println!(
            "sinc, file {rate} engine {sr}, {semis:+} st: worst stray {:.1} dB at {:.0} Hz (tone landing at {:.0} Hz); worst stray under 20 kHz {:.1} dB at {:.0} Hz (tone landing at {:.0} Hz)",
            worst.0, worst.1, worst.2, worst20.0, worst20.1, worst20.2
        );
    }
    for out in [23800.0, 24600.0, 26000.0, 28000.0, 38000.0] {
        let (want, other, at) = fold_case(48000.0, 48000.0, 24.0, out, false);
        println!("  detail +24 st, tone landing at {out}: at its place {want:.1} dB, strongest elsewhere {other:.1} dB at {at:.0} Hz");
    }
    let (_, other, at) = fold_case(48000.0, 48000.0, 24.0, 28000.0, true);
    println!("LINEAR option, +24 st, tone landing at 28000: strongest {other:.1} dB at {at:.0} Hz");
    let (_, other, at) = fold_case(48000.0, 48000.0, 19.0, 30000.0, true);
    println!("LINEAR option, +19 st, tone landing at 30000: strongest {other:.1} dB at {at:.0} Hz");
}

fn droop() {
    println!("\n== Sampler: level of a tone after reading (pass band), dB against the source ==");
    for (name, rate, sr, semis) in [("root, whole frames", 48000.0, 48000.0, 0.0), ("+5 cents", 48000.0, 48000.0, 0.05), ("-5 cents", 48000.0, 48000.0, -0.05), ("44.1k file on 48k engine", 44100.0, 48000.0, 0.0), ("+7 st", 48000.0, 48000.0, 7.0), ("+12 st", 48000.0, 48000.0, 12.0), ("+24 st", 48000.0, 48000.0, 24.0)] {
        let mut out = String::new();
        for f in [1000.0, 10000.0, 15000.0, 17000.0, 18000.0, 19000.0, 20000.0, 21000.0] {
            let src = f / (semis / 12.0f64).exp2();
            if src > 0.499 * rate {
                continue;
            }
            let (want, _, _) = fold_case(rate, sr, semis, f, false);
            out += &format!(" {:.0}k {want:+.2}", f / 1000.0);
        }
        println!("{name}:{out}");
    }
}

fn down() {
    println!("\n== Sampler: pitching down. A source tone near the file's Nyquist and its image (48 kHz file and engine) ==");
    for semis in [-12.0, -7.0, -24.0] {
        for src in [20000.0, 22000.0, 23000.0, 23500.0, 23900.0] {
            let ratio = (semis / 12.0f64).exp2();
            let x = play(src, 48000.0, 48000.0, semis, false);
            let s = spectrum(&x);
            let hz = 48000.0 / N as f64;
            let at = |f: f64| {
                let b = (f / hz).round() as usize;
                s[b.saturating_sub(10)..(b + 10).min(s.len())].iter().fold(0f64, |m, &v| m.max(v))
            };
            let (tone, image) = (src * ratio, (48000.0 - src) * ratio);
            println!("{semis:+} st, source {src}: tone at {tone:.0} Hz {:.1} dB, image at {image:.0} Hz {:.1} dB (against the source level)", db(at(tone)), db(at(image)));
        }
    }
}

fn looped() {
    let sr = 48000.0;
    println!("\n== Sampler: forward loop of a sample that loops seamlessly (37 sine cycles in 2048 frames) ==");
    let cyc = |frames: usize| -> Vec<f32> { (0..frames).map(|i| (2.0 * std::f64::consts::PI * 37.0 * i as f64 / 2048.0).sin() as f32).collect() };
    let base = 37.0 / 2048.0 * sr;
    for (name, data, ls, le) in [("loop = whole sample", cyc(2048), 0.0, 1.0), ("loop = middle third of a 3x longer sample", cyc(6144), 1.0 / 3.0, 2.0 / 3.0), ("loop = last half, sample ends at the loop end", cyc(4096), 0.5, 1.0)] {
        for (semis, xf) in [(0.0f64, 0.0f64), (0.05, 0.0), (7.0, 0.0), (-12.0, 0.0), (7.0, 10.0)] {
            let mut s = Sampler::with_sample(Arc::new(SampleBuf::mono(data.clone(), sr)), 60.0);
            s.set_param(p::LOOP, 1.0);
            s.set_param(p::LOOP_START, ls);
            s.set_param(p::LOOP_END, le);
            s.set_param(p::XFADE, xf);
            s.set_param(p::FINE, (semis - semis.floor()) * 100.0);
            let key = (60.0 + semis.floor()) as u8;
            let (l, _) = render(&mut s, sr, SKIP + N, &[on(0, key, 1)]);
            let f = base * (semis / 12.0f64).exp2();
            row(&format!("{name}, {semis:+} st, crossfade {xf} ms"), &harmonic_report(&l[SKIP..], sr, &[f], 1));
        }
    }
    // the same loop cut where the wave is at its peak instead of at a zero crossing
    let cosw = |frames: usize| -> Vec<f32> { (0..frames).map(|i| (2.0 * std::f64::consts::PI * 37.0 * i as f64 / 2048.0).cos() as f32).collect() };
    for (name, data, ls, le) in [("loop = whole sample, cut at the wave's peak", cosw(2048), 0.0, 1.0), ("loop = middle third, cut at the peak", cosw(6144), 1.0 / 3.0, 2.0 / 3.0)] {
        for semis in [0.0f64, 0.05, 7.0, -12.0] {
            let mut s = Sampler::with_sample(Arc::new(SampleBuf::mono(data.clone(), sr)), 60.0);
            s.set_param(p::LOOP, 1.0);
            s.set_param(p::LOOP_START, ls);
            s.set_param(p::LOOP_END, le);
            s.set_param(p::XFADE, 0.0);
            s.set_param(p::FINE, (semis - semis.floor()) * 100.0);
            let key = (60.0 + semis.floor()) as u8;
            let (l, _) = render(&mut s, sr, SKIP + N, &[on(0, key, 1)]);
            let f = base * (semis / 12.0f64).exp2();
            row(&format!("{name}, {semis:+} st"), &harmonic_report(&l[SKIP..], sr, &[f], 1));
            if semis == 7.0 {
                let d = (SKIP..SKIP + N - 1).map(|i| (l[i + 1] - l[i]).abs()).fold(0f32, f32::max);
                let mut dd: Vec<f32> = (SKIP..SKIP + N - 1).map(|i| (l[i + 1] - l[i]).abs()).collect();
                dd.sort_by(|a, b| a.partial_cmp(b).unwrap());
                println!("   largest frame-to-frame change {:.3}; 99th percentile {:.3}; peak sample {:.3}", d, dd[dd.len() * 99 / 100], l[SKIP..].iter().fold(0f32, |m, v| m.max(v.abs())));
            }
        }
    }
    // the same with the LINEAR option at the whole-sample loop
    let mut s = Sampler::with_sample(Arc::new(SampleBuf::mono(cyc(2048), sr)), 60.0);
    s.set_param(p::LOOP, 1.0);
    s.set_param(p::INTERP, 0.0);
    let (l, _) = render(&mut s, sr, SKIP + N, &[on(0, 67, 1)]);
    row("LINEAR option, loop = whole sample, +7 st", &harmonic_report(&l[SKIP..], sr, &[base * (7.0f64 / 12.0).exp2()], 1));
    // time domain: the largest frame-to-frame change around the loop point against the steady one
    let mut s = Sampler::with_sample(Arc::new(SampleBuf::mono(cyc(2048), sr)), 60.0);
    s.set_param(p::LOOP, 1.0);
    let (l, _) = render(&mut s, sr, 20000, &[on(0, 67, 1)]);
    let exact = |i: usize, ph: f64| (2.0 * std::f64::consts::PI * (base * (7.0f64 / 12.0).exp2()) * i as f64 / sr + ph).sin();
    // fit the phase on a clean stretch, then report the worst error against the ideal sine
    let mut best = (f64::MAX, 0.0);
    for k in 0..20000 {
        let ph = k as f64 / 20000.0 * 2.0 * std::f64::consts::PI;
        let e: f64 = (300..600).map(|i| (l[i] as f64 - exact(i, ph)).powi(2)).sum();
        if e < best.0 {
            best = (e, ph);
        }
    }
    for (a, b) in [(200usize, 1300usize), (1300, 1450), (1450, 2600), (2600, 2800), (2800, 19000)] {
        let worst = (a..b).map(|i| (l[i] as f64 - exact(i, best.1)).abs()).fold(0f64, f64::max);
        println!("whole-sample loop, +7 st: worst error against the ideal sine in frames {a}..{b}: {:.5} ({:.1} dB re full scale)", worst, db(worst));
    }
}

fn drum() {
    let sr = 48000.0;
    println!("\n== Drum sampler: pad tuned up ==");
    for (tune, src) in [(12.0, 1000.0), (24.0, 1000.0), (19.0, 1000.0), (-12.0, 1000.0)] {
        let mut d = Drums::new();
        d.set_pad(0, Some(Arc::new(SampleBuf::mono(sine(src, sr, 400000), sr))));
        d.set_param(drums::p::pad(0, drums::p::TUNE), tune);
        let (l, _) = render(&mut d, sr, SKIP + N, &[on(0, 36, 1)]);
        row(&format!("drum pad 1 kHz sine, tune {tune:+}"), &harmonic_report(&l[SKIP..], sr, &[src * (tune / 12.0f64).exp2()], 1));
    }
    for land in [26000.0, 28000.0, 38000.0] {
        let mut d = Drums::new();
        d.set_pad(0, Some(Arc::new(SampleBuf::mono(sine(land / 4.0, sr, 400000), sr))));
        d.set_param(drums::p::pad(0, drums::p::TUNE), 24.0);
        let (l, _) = render(&mut d, sr, SKIP + N, &[on(0, 36, 1)]);
        let pk = peaks(&l[SKIP..], sr, 1);
        println!("drum pad tune +24, tone landing at {land}: strongest {:.1} dBFS at {:.0} Hz", db(pk[0].1), pk[0].0);
    }
}

fn test_sampler() {
    let sr = 48000.0;
    println!("\n== engine::devices::Sampler (linear reading; used by engine/src/demo.rs and tests) ==");
    for (key, src) in [(79u8, 1000.0), (84, 7000.0), (79, 9000.0)] {
        let data = Arc::new(AudioData::mono(sine(src, sr, 400000)));
        let mut s = engine::devices::Sampler::new(data, 60.0);
        let (l, _) = render(&mut s, sr, SKIP + N, &[on(0, key, 1)]);
        let f = src * ((key as f64 - 60.0) / 12.0).exp2();
        let pk = peaks(&l[SKIP..], sr, 3);
        println!("key {key} (+{} st), source {src} Hz (lands at {f:.0} Hz): strongest components {:?}", key - 60, pk.iter().map(|(f, a)| format!("{:.0} Hz {:.1} dBFS", f, db(*a))).collect::<Vec<_>>());
    }
}

fn main() {
    let arg = std::env::args().nth(1).unwrap_or_else(|| "all".into());
    let want = |s: &str| arg == "all" || arg == s;
    if want("pure") {
        pure();
    }
    if want("fold") {
        fold();
    }
    if want("droop") {
        droop();
    }
    if want("down") {
        down();
    }
    if want("loop") {
        looped();
    }
    if want("drums") {
        drum();
    }
    if want("test") {
        test_sampler();
    }
}
