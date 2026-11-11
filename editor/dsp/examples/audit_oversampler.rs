//! AUDIT (temporary, untracked): the oversampler's filters, measured from outside, and the
//! reported latency of every effect against the measured delay.
//!
//!     cargo run -p music-dsp --example audit_oversampler

use dsp::oversample::Oversampler;
use dsp::testutil::*;

const SR: f64 = 48000.0;
const N: usize = 48000;

fn amp_at(x: &[f32], hz: f64, sr: f64) -> f64 {
    tone_amp(x, hz, sr)
}

fn db(x: f64) -> f64 {
    20.0 * x.max(1e-15).log10()
}

/// Round trip (up, nothing, down) gain at `hz`.
fn round_trip(factor: usize, hz: f64) -> f64 {
    let mut o = Oversampler::new(factor, SR, 4096);
    let x = sine(hz, 0.5, SR, 2 * N);
    let mut l = x[0].clone();
    let mut r = x[1].clone();
    for (a, b) in l.chunks_mut(4096).zip(r.chunks_mut(4096)) {
        o.process(a, b, |_, _| {});
    }
    amp_at(&l[N..], hz, SR) / 0.5
}

/// The up stage alone: level of the strongest image of a tone at `hz`, re the tone, at the high rate.
fn up_image(factor: usize, hz: f64) -> (f64, f64) {
    let mut o = Oversampler::new(factor, SR, 4096);
    let x = sine(hz, 0.5, SR, 2 * N);
    let mut l = x[0].clone();
    let mut r = x[1].clone();
    let mut hi: Vec<f32> = vec![];
    for (a, b) in l.chunks_mut(4096).zip(r.chunks_mut(4096)) {
        o.process(a, b, |u, _| hi.extend_from_slice(u));
    }
    let hsr = SR * factor as f64;
    let seg = &hi[N * factor..];
    let f0 = amp_at(seg, hz, hsr);
    let mut worst = (0.0, 0.0);
    let mut k = 1;
    loop {
        let c = SR * k as f64;
        for f in [c - hz, c + hz] {
            if f > 0.0 && f < hsr / 2.0 {
                let a = amp_at(seg, f, hsr);
                if a > worst.1 {
                    worst = (f, a);
                }
            }
        }
        if c > hsr / 2.0 {
            break;
        }
        k += 1;
    }
    (worst.0, db(worst.1 / f0))
}

/// The down stage alone: a tone at `hz` (above the base Nyquist) put in at the high rate; the level
/// that comes out at the frequency it folds to, re the tone.
fn down_alias(factor: usize, hz: f64) -> (f64, f64) {
    let mut o = Oversampler::new(factor, SR, 4096);
    let hsr = SR * factor as f64;
    let mut l = vec![0f32; 2 * N];
    let mut r = vec![0f32; 2 * N];
    let mut n = 0usize;
    for (a, b) in l.chunks_mut(4096).zip(r.chunks_mut(4096)) {
        o.process(a, b, |u, v| {
            for (x, y) in u.iter_mut().zip(v.iter_mut()) {
                *x = (0.5 * (2.0 * std::f64::consts::PI * hz * n as f64 / hsr).sin()) as f32;
                *y = *x;
                n += 1;
            }
        });
    }
    let folded = (hz - SR * (hz / SR).round()).abs();
    (folded, db(amp_at(&l[N..], folded, SR) / 0.5))
}

fn main() {
    for factor in [2usize, 4] {
        println!("== x{factor} at 48 kHz, latency {} frames", Oversampler::new(factor, SR, 64).latency());
        // pass band
        let mut worst = (0.0, 0.0f64);
        for hz in (20..=20000).step_by(20) {
            let g = db(round_trip(factor, hz as f64));
            if g.abs() > worst.1.abs() {
                worst = (hz as f64, g);
            }
        }
        println!("pass band 20 Hz to 20 kHz, round trip: largest deviation {:+.4} dB at {} Hz", worst.1, worst.0);
        for hz in [10000.0, 16000.0, 18000.0, 19000.0, 20000.0, 21000.0, 22000.0, 23000.0, 23500.0] {
            println!("  round trip gain at {hz:>7} Hz: {:+.3} dB", db(round_trip(factor, hz)));
        }
        // up stage images
        println!("up stage: strongest image of a tone, re the tone");
        let mut w = (0.0, 0.0, -400.0f64);
        for hz in (500..=20000).step_by(500) {
            let (f, d) = up_image(factor, hz as f64);
            if d > w.2 {
                w = (hz as f64, f, d);
            }
        }
        println!("  worst for tones up to 20 kHz: tone {} Hz, image at {} Hz, {:.1} dB", w.0, w.1, w.2);
        for hz in [1000.0, 5000.0, 10000.0, 15000.0, 18000.0, 19000.0, 20000.0, 22000.0] {
            let (f, d) = up_image(factor, hz);
            println!("  tone {hz:>7} Hz: image at {f:>8} Hz {d:>8.1} dB");
        }
        // down stage rejection
        println!("down stage: a tone above 24 kHz at the high rate, level at the frequency it folds to");
        let top = 24000 * factor;
        let mut w_audio = (0.0, 0.0, -400.0f64);
        let mut hz = 24250;
        while hz < top {
            let (f, d) = down_alias(factor, hz as f64);
            if f < 20000.0 && f > 10.0 && d > w_audio.2 {
                w_audio = (hz as f64, f, d);
            }
            hz += 250;
        }
        println!("  worst that lands under 20 kHz: tone {} Hz -> {} Hz, {:.1} dB", w_audio.0, w_audio.1, w_audio.2);
        let mut w_stop = (0.0, 0.0, -400.0f64);
        let mut hz = 30000;
        while hz < top {
            let (f, d) = down_alias(factor, hz as f64);
            if f > 10.0 && d > w_stop.2 {
                w_stop = (hz as f64, f, d);
            }
            hz += 250;
        }
        println!("  worst for tones from 30 kHz up (stop band proper): tone {} Hz -> {} Hz, {:.1} dB", w_stop.0, w_stop.1, w_stop.2);
        for hz in [24500.0, 25000.0, 26000.0, 27000.0, 28000.0, 29000.0, 30000.0, 32000.0, 36000.0, 40000.0, 47000.0] {
            if hz < top as f64 {
                let (f, d) = down_alias(factor, hz);
                println!("  tone {hz:>7} Hz -> {f:>7} Hz {d:>8.1} dB");
            }
        }
        if factor == 4 {
            for hz in [50000.0, 60000.0, 67000.0, 72000.0, 77000.0, 85000.0, 91000.0, 95000.0] {
                let (f, d) = down_alias(factor, hz);
                println!("  tone {hz:>7} Hz -> {f:>7} Hz {d:>8.1} dB");
            }
        }
    }

    // reported latency against the measured delay, every effect that reports one
    println!("== latency: reported by the device, and measured (lag of the best match with quiet noise in)");
    for (name, ctor) in dsp::catalog() {
        let mut d = ctor();
        d.prepare(SR, 4096);
        let lat = d.latency() as usize;
        if lat == 0 {
            continue;
        }
        let x = noise(0.001, 5, 48000);
        let y = run(d.as_mut(), &x, SR);
        let mut best = (0usize, 0f64);
        for lag in 0..6000usize {
            let mut c = 0f64;
            for i in 20000..40000 {
                c += y[0][i] as f64 * x[0][i - lag.min(i)] as f64;
            }
            if c.abs() > best.1 {
                best = (lag, c.abs());
            }
        }
        println!("  {name:<12} reported {lat:>5}  measured {:>5}", best.0);
    }

    // dry and wet lined up in the mix: a 10 kHz tone at a low level, mix 0.5, should keep its level
    println!("== mix 0.5 with a quiet 10 kHz tone (a dry path that is not lined up would comb)");
    for (name, set) in [
        ("sat", vec![("mix", 0.5), ("drive", 0.0), ("level_match", 0.0)]),
        ("tape", vec![("mix", 0.5), ("drive", 0.0), ("wow", 0.0), ("flutter", 0.0), ("bump", 0.0), ("rolloff", 20000.0)]),
    ] {
        let mut d = dsp::make(name, &set).unwrap();
        let x = sine(10000.0, 0.001, SR, 96000);
        let y = prep_run(d.as_mut(), &x, SR);
        println!("  {name}: level {:+.3} dB re the input", db(amp_at(&y[0][48000..], 10000.0, SR) / 0.001));
    }
}
