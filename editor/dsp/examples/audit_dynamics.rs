//! AUDIT (temporary, untracked): compressor, limiter, gate, multiband, ducker.
//! Distortion on bass from fast attack and release, the limiter's true peak, look-ahead, and the
//! clipper's overshoot of its ceiling.
//!
//!     cargo run -p music-dsp --example audit_dynamics

use dsp::testutil::*;
use engine::device::Device;
use rustfft::{num_complex::Complex, FftPlanner};

const SR: f64 = 48000.0;
const N: usize = 48000;
const SETTLE: usize = 3 * 48000;

fn spectrum(x: &[f32]) -> Vec<f64> {
    let a = [0.35875, 0.48829, 0.14128, 0.01168];
    let mut wsum = 0.0;
    let mut buf: Vec<Complex<f64>> = (0..N)
        .map(|i| {
            let t = 2.0 * std::f64::consts::PI * i as f64 / N as f64;
            let w = a[0] - a[1] * t.cos() + a[2] * (2.0 * t).cos() - a[3] * (3.0 * t).cos();
            wsum += w;
            Complex::new(x[i] as f64 * w, 0.0)
        })
        .collect();
    FftPlanner::new().plan_fft_forward(N).process(&mut buf);
    buf[..N / 2 + 1].iter().map(|c| 2.0 * c.norm() / wsum).collect()
}

/// True peak over the frames `from..to` only (32x, 128 taps a phase), reading the signal on both
/// sides, so a buffer end does not ring in the meter.
fn tp_inner(x: &[Vec<f32>; 2], from: usize, to: usize) -> f64 {
    let taps = 128usize;
    let back = taps / 2 - 1;
    let h = engine::limiter::interp_taps(32, taps);
    let mut p = 0f64;
    for ch in x.iter() {
        for c in from..to {
            p = p.max(ch[c].abs() as f64);
            for ph in &h {
                let acc: f64 = ph.iter().enumerate().map(|(j, v)| v * ch[c + j - back] as f64).sum();
                p = p.max(acc.abs());
            }
        }
    }
    p
}

fn d(x: f64) -> f64 {
    20.0 * x.max(1e-15).log10()
}

/// THD (harmonics 2.. up to 20 kHz, re the fundamental), the strongest harmonic, and the level of the fundamental.
fn thd(y: &[f32], hz: usize) -> (f64, usize, f64, f64) {
    let m = spectrum(y);
    let pk = |k: usize| m[k - 3..=k + 3].iter().cloned().fold(0.0, f64::max);
    let f = pk(hz);
    let (mut p, mut top) = (0.0, (0usize, 0.0));
    let mut k = 2 * hz;
    while k < 20000 {
        let a = pk(k);
        p += a * a;
        if a > top.1 {
            top = (k / hz, a);
        }
        k += hz;
    }
    (d(p.sqrt() / f), top.0, d(top.1 / f), d(f))
}

fn bass(label: &str, name: &str, set: &[(&str, f64)], hz: usize, amp: f32) {
    let x = sine(hz as f64, amp, SR, SETTLE + N);
    let mut dev = dsp::make(name, set).unwrap();
    let y = prep_run(dev.as_mut(), &x, SR);
    let (t, h, hd, f) = thd(&y[0][SETTLE..], hz);
    println!("{label:<58} {hz:>4} Hz in {:>6.1} dBFS | out {f:>7.2} dBFS | THD {t:>7.1} dB ({:.4} %) | strongest: harmonic {h} at {hd:.1} dBc", d(amp as f64), 100.0 * 10f64.powf(t / 20.0));
}

fn main() {
    println!("== distortion of a steady bass tone (gain ripple inside each cycle)");
    for hz in [50usize, 100] {
        bass("gain (floor of the measurement)", "gain", &[], hz, 0.5);
        bass("comp default (thr -18, 4:1, 5/100 ms, peak, la 1 ms)", "comp", &[], hz, 0.5);
        bass("comp thr -30 20:1 att 0.1 rel 5 peak", "comp", &[("threshold", -30.0), ("ratio", 20.0), ("attack", 0.1), ("release", 5.0)], hz, 0.5);
        bass("comp thr -30 20:1 att 0.1 rel 5 rms", "comp", &[("threshold", -30.0), ("ratio", 20.0), ("attack", 0.1), ("release", 5.0), ("detect", 1.0)], hz, 0.5);
        bass("comp thr -30 4:1 att 1 rel 50 peak", "comp", &[("threshold", -30.0), ("attack", 1.0), ("release", 50.0)], hz, 0.5);
        bass("comp thr -30 4:1 att 10 rel 100 peak", "comp", &[("threshold", -30.0), ("attack", 10.0), ("release", 100.0)], hz, 0.5);
        bass("comp default rms", "comp", &[("detect", 1.0)], hz, 0.5);
        bass("ott default (depth 0.35)", "ott", &[], hz, 0.5);
        bass("ott depth 1 time 0.1", "ott", &[("depth", 1.0), ("time", 0.1)], hz, 0.5);
        bass("ott depth 1 time 1", "ott", &[("depth", 1.0)], hz, 0.5);
        bass("multiband default (thr -18, 4:1, 5/100 ms)", "multiband", &[], hz, 0.5);
        bass(
            "multiband b1 thr -30 20:1 att 0.1 rel 5",
            "multiband",
            &[("b1_threshold", -30.0), ("b1_ratio", 20.0), ("b1_attack", 0.1), ("b1_release", 5.0)],
            hz,
            0.5,
        );
        bass("limiter gain 3 (about 2 dB of limiting)", "limiter", &[("gain", 3.0), ("ceiling", -6.0)], hz, 0.5);
        bass("limiter gain 6", "limiter", &[("gain", 6.0), ("ceiling", -6.0)], hz, 0.5);
        bass("limiter gain 12", "limiter", &[("gain", 12.0), ("ceiling", -6.0)], hz, 0.5);
        bass("limiter gain 24", "limiter", &[("gain", 24.0), ("ceiling", -6.0)], hz, 0.5);
        bass("transient attack 4 sustain -12", "transient", &[("attack", 4.0), ("sustain", -12.0)], hz, 0.5);
        bass("gate default (open)", "gate", &[], hz, 0.5);
        bass("gate thr -8 (the tone crosses it each cycle) hold 0 rel 1", "gate", &[("threshold", -8.0), ("hold", 0.0), ("release", 1.0), ("hysteresis", 0.0)], hz, 0.5);
    }

    // the engine's ducker: a 1 kHz tone ducked by a 50 Hz key
    println!("== engine Ducker: 1 kHz tone, 50 Hz key at -3 dBFS: sidebands at 1 kHz +- n*50 Hz");
    for (att, rel) in [(5.0f32, 120.0f32), (0.1, 1.0), (0.1, 20.0)] {
        let mut dk = engine::devices::Ducker::new(12.0, att, rel);
        dk.prepare(SR, 4096);
        let x = sine(1000.0, 0.5, SR, SETTLE + N);
        let key = sine(50.0, 0.7, SR, SETTLE + N);
        let y = run_with(&mut dk, &x, SR, &Run { sidechain: Some(&key), ..Run::default() });
        let m = spectrum(&y[0][SETTLE..]);
        let f = m[1000];
        let mut side = 0.0;
        for k in 100..20000usize {
            if (k as isize - 1000).abs() > 8 {
                side += m[k] * m[k];
            }
        }
        println!("  attack {att} ms release {rel} ms: tone {:.2} dBFS, all sidebands {:.1} dBc", d(f), d((side / 2.0).sqrt() / f));
    }

    // ---- limiter: true peak and look-ahead
    println!("== limiter effect, ceiling -1 dBTP: sample peak and true peak (32x meter, 128 taps) of the output");
    let n = 96000;
    let mut sigs: Vec<(&str, [Vec<f32>; 2])> = vec![];
    sigs.push(("white noise +12 dB", noise(4.0, 9, n)));
    sigs.push(("sine 11.99 kHz +9.5 dB", {
        let v: Vec<f32> = (0..n).map(|i| (3.0 * (2.0 * std::f64::consts::PI * 11990.0 * i as f64 / SR + 0.785).sin()) as f32).collect();
        [v.clone(), v]
    }));
    sigs.push(("square 648 Hz +6 dB", {
        let v: Vec<f32> = (0..n).map(|i| if (i / 37) % 2 == 0 { 2.0 } else { -2.0 }).collect();
        [v.clone(), v.iter().map(|x| -x).collect()]
    }));
    sigs.push(("1 kHz: -20 dBFS then a step to +20 dBFS", {
        let v: Vec<f32> = (0..n).map(|i| ((if i < n / 2 { 0.1 } else { 10.0 }) * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / SR).sin()) as f32).collect();
        [v.clone(), v]
    }));
    sigs.push(("50 Hz +18 dB", sine(50.0, 8.0, SR, n)));
    for (name, x) in &sigs {
        let mut dev = dsp::make("limiter", &[("ceiling", -1.0)]).unwrap();
        let y = prep_run(dev.as_mut(), x, SR);
        let tp = tp_inner(&y, 2000, n - 2000);
        let sp = peak(&y[0]).max(peak(&y[1]));
        println!("  {name:<42} sample peak {:>7.3} dBFS, true peak {:>7.3} dBTP", d(sp as f64), d(tp as f64));
    }

    // ---- the clipper's ceiling
    println!("== clipper, ceiling -0.1 dB: how far the output passes it (true_peak off / on)");
    for (name, x, set) in [
        ("5 kHz sine, drive 24, hard", sine(5000.0, 1.0, SR, n), vec![("drive", 24.0)]),
        ("997 Hz sine, drive 24, hard", sine(997.0, 1.0, SR, n), vec![("drive", 24.0)]),
        ("white noise 0 dBFS, drive 24, hard", noise(1.0, 3, n), vec![("drive", 24.0)]),
        ("white noise 0 dBFS, drive 6, hard", noise(1.0, 3, n), vec![("drive", 6.0)]),
        ("white noise 0 dBFS, drive 24, soft 1", noise(1.0, 3, n), vec![("drive", 24.0), ("soft", 1.0)]),
    ] {
        for tp_on in [0.0, 1.0] {
            let mut s = set.clone();
            s.push(("true_peak", tp_on));
            let mut dev = dsp::make("clip", &s).unwrap();
            let y = prep_run(dev.as_mut(), &x, SR);
            let tp = tp_inner(&y, 4000, n - 2000);
            let sp = peak(&y[0][4000..]).max(peak(&y[1][4000..]));
            println!("  {name:<38} true_peak={tp_on}: sample peak {:>+6.2} dB re ceiling, true peak {:>+6.2} dB re ceiling", d(sp as f64) + 0.1, d(tp as f64) + 0.1);
        }
    }

    // ---- compressor look-ahead: a tone burst from silence
    println!("== compressor on a 1 kHz burst at 0 dBFS from silence (thr -20, 20:1, attack 0.1 ms): first peak re the settled level");
    for la in [0.0, 1.0, 5.0, 10.0] {
        let mut x = silence(n);
        for i in 24000..n {
            let v = (2.0 * std::f64::consts::PI * 1000.0 * (i - 24000) as f64 / SR).sin() as f32;
            x[0][i] = v;
            x[1][i] = v;
        }
        let mut dev = dsp::make("comp", &[("threshold", -20.0), ("ratio", 20.0), ("attack", 0.1), ("release", 100.0), ("knee", 0.0), ("lookahead", la)]).unwrap();
        let y = prep_run(dev.as_mut(), &x, SR);
        let lat = dev.latency() as usize;
        let first = peak(&y[0][24000 + lat..24000 + lat + 480]);
        let settled = peak(&y[0][n - 4800..]);
        println!("  lookahead {la:>4} ms (latency {lat:>3}): first 10 ms peak {:>6.2} dBFS, settled {:>6.2} dBFS, overshoot {:>5.2} dB", d(first as f64), d(settled as f64), d((first / settled) as f64));
    }

    println!("== gate on the same burst at -20 dBFS (thr -40, attack 0.5 ms): level of the first half cycle re the input's");
    for la in [0.0, 1.0, 5.0] {
        let mut x = silence(n);
        for i in 24000..n {
            let v = (0.1 * (2.0 * std::f64::consts::PI * 1000.0 * (i - 24000) as f64 / SR).sin()) as f32;
            x[0][i] = v;
            x[1][i] = v;
        }
        let mut dev = dsp::make("gate", &[("lookahead", la)]).unwrap();
        let y = prep_run(dev.as_mut(), &x, SR);
        let lat = dev.latency() as usize;
        let first = peak(&y[0][24000 + lat..24000 + lat + 24]);
        println!("  lookahead {la:>4} ms: first half cycle {:>6.2} dB re the input's", d(first as f64 / 0.1));
    }

    // ---- a stepped parameter that moves the audio delay: lookahead changed while a tone plays
    println!("== compressor lookahead changed from 1 ms to 5 ms while a 100 Hz tone at -6 dBFS plays (thr 0: no compression)");
    {
        let x = sine(100.0, 0.5, SR, n);
        let mut dev = dsp::make("comp", &[("threshold", 0.0)]).unwrap();
        dev.prepare(SR, 4096);
        let id = dev.params().iter().find(|p| p.name == "lookahead").unwrap().id;
        let y = run_with(dev.as_mut(), &x, SR, &Run { sets: &[(48000, id, 5.0)], ..Run::default() });
        let normal = max_step(&y[0][20000..40000]);
        let at = max_step(&y[0][47990..48300]);
        println!("  largest sample-to-sample step: {:.4} in the steady tone, {:.4} at the change ({:.1} dBFS click)", normal, at, d(at as f64));
    }
}
