//! Measurements of the master chain: the bus clipper's oversampling (response with nothing
//! clipping, aliases when it clips), the bass distortion of the two limiters (the master's
//! `songrender::master::tp_limit` and the engine's `engine::limiter::Limiter`), and what the
//! master does to the engine's demo song (loudness, true peak, limiter reduction).
//!
//!     cargo run --release -p music-songrender --example audit_master [-- <premaster.wav> ...]
//!
//! Every WAV given (48 kHz stereo, before the master) is mastered too, and its figures printed.

use engine::limiter::Limiter;
use rustfft::{num_complex::Complex, FftPlanner};
use songrender::master::{bus_clip, lufs, master_stage, tp_limit};
use songrender::resample::true_peak_db;

const SR: f64 = 48000.0;
const TAU: f64 = 2.0 * std::f64::consts::PI;

fn db(a: f64) -> f64 {
    20.0 * a.max(1e-300).log10()
}

fn i0(x: f64) -> f64 {
    let (mut s, mut t) = (1.0, 1.0);
    let q = x * x / 4.0;
    for k in 1..500 {
        t *= q / (k as f64 * k as f64);
        s += t;
        if t < s * 1e-18 {
            break;
        }
    }
    s
}

/// Amplitude of the component of `y` at `hz` (a whole number of periods in `y`).
fn amp_at(y: &[f64], hz: f64) -> f64 {
    let (mut a, mut b) = (0.0, 0.0);
    for (i, v) in y.iter().enumerate() {
        let p = TAU * hz * i as f64 / SR;
        a += v * p.cos();
        b += v * p.sin();
    }
    2.0 * (a * a + b * b).sqrt() / y.len() as f64
}

/// THD in dB of the last second of `y`: harmonics 2 up to 20 kHz against the fundamental `hz`.
fn thd(y: &[f32], hz: f64) -> (f64, f64) {
    let seg: Vec<f64> = y[y.len() - 48000..].iter().map(|v| *v as f64).collect();
    let f = amp_at(&seg, hz);
    let mut s = 0.0;
    let mut k = 2.0;
    while k * hz <= 20000.0 {
        let a = amp_at(&seg, k * hz);
        s += a * a;
        k += 1.0;
    }
    (db(s.sqrt() / f), db(f))
}

fn sine(hz: f64, amp: f64, n: usize) -> Vec<f32> {
    (0..n).map(|i| (amp * (TAU * hz * i as f64 / SR).sin()) as f32).collect()
}

/// Highest and lowest gain (dB) the limiter applied in the last second, where the input is loud
/// enough to tell.
fn gain_span(x: &[f32], y: &[f32]) -> (f64, f64) {
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for i in x.len() - 48000..x.len() {
        if x[i].abs() > 0.05 {
            let g = db((y[i] / x[i]).abs() as f64);
            lo = lo.min(g);
            hi = hi.max(g);
        }
    }
    (lo, hi)
}

fn limiters() {
    println!("== limiter bass distortion: 3 s of a steady tone, the last second measured ==");
    let n = 3 * 48000;
    for (hz, over) in [(50.0, 3.0), (50.0, 6.0), (40.0, 6.0), (30.0, 6.0), (100.0, 6.0)] {
        // the master's limiter, ceiling -1.25 dBTP as master_stage starts it
        let c = 10f64.powf(-1.25 / 20.0);
        let x = sine(hz, c * 10f64.powf(over / 20.0), n);
        let (y, gr) = tp_limit([&x, &x], -1.25);
        let (t, f) = thd(&y[0], hz);
        let (lo, hi) = gain_span(&x, &y[0]);
        println!("  master tp_limit  {hz:>5} Hz, {over} dB over: THD {t:>7.1} dB, out {f:+.2} dBFS, max reduction {gr:.2} dB, gain moves {:.3} dB, true peak {:+.2} dBTP", hi - lo, true_peak_db([&y[0], &y[1]]));
        // the engine's limiter, ceiling -1 dBTP (it works 0.25 dB under it)
        let lr: Vec<f32> = x.iter().flat_map(|v| [*v, *v]).collect();
        let out = Limiter::run_offline(48000, -1.0, &lr, 1.0);
        let yl: Vec<f32> = out.iter().step_by(2).copied().collect();
        let (t, f) = thd(&yl, hz);
        let (lo, hi) = gain_span(&x, &yl);
        println!("  engine Limiter   {hz:>5} Hz, {over} dB over: THD {t:>7.1} dB, out {f:+.2} dBFS, gain moves {:.3} dB, true peak {:+.2} dBTP", hi - lo, true_peak_db([&yl, &yl]));
    }
    // a bass note with a strong second harmonic: its largest peaks are a whole period apart
    for hz in [41.2, 55.0] {
        let c = 10f64.powf(-1.25 / 20.0);
        let x: Vec<f32> = (0..n).map(|i| {
            let p = TAU * hz * i as f64 / SR;
            (c * 2.0 / 1.5 * (p.sin() + 0.5 * (2.0 * p + 0.9).sin())) as f32
        }).collect();
        let (y, gr) = tp_limit([&x, &x], -1.25);
        let (lo, hi) = gain_span(&x, &y[0]);
        let lr: Vec<f32> = x.iter().flat_map(|v| [*v, *v]).collect();
        let out = Limiter::run_offline(48000, -1.0, &lr, 1.0);
        let yl: Vec<f32> = out.iter().step_by(2).copied().collect();
        let (lo2, hi2) = gain_span(&x, &yl);
        println!("  {hz} Hz with a second harmonic: master tp_limit gain moves {:.3} dB (max reduction {gr:.2} dB); engine Limiter gain moves {:.3} dB", hi - lo, hi2 - lo2);
    }
}

fn clipper() {
    println!("\n== bus clipper ==");
    let n = 65536 + 8000;
    let m = 65536;
    let beta = 20.0;
    let win: Vec<f64> = (0..m).map(|i| {
        let r = 2.0 * i as f64 / (m as f64 - 1.0) - 1.0;
        i0(beta * (1.0 - r * r).max(0.0).sqrt()) / i0(beta)
    }).collect();
    let w2: f64 = win.iter().map(|w| w * w).sum();
    let fft = FftPlanner::new().plan_fft_forward(m);
    let power = |y: &[f32]| -> Vec<f64> {
        let mut b: Vec<Complex<f64>> = y[4000..4000 + m].iter().zip(&win).map(|(v, w)| Complex::new(*v as f64 * w, 0.0)).collect();
        fft.process(&mut b);
        b[..m / 2 + 1].iter().map(|c| c.norm_sqr()).collect()
    };
    let amp = |p: &[f64], k: usize| -> f64 {
        let (a, b) = (k.saturating_sub(10), (k + 10).min(m / 2));
        (4.0 * p[a..=b].iter().sum::<f64>() / (m as f64 * w2)).sqrt()
    };
    let hz = SR / m as f64;
    println!("  nothing clipping (threshold +20 dBFS): gain of a tone, and the largest other component");
    for f0 in [1007.0, 10007.0, 16007.0, 18007.0, 20007.0, 21007.0, 22007.0, 23007.0] {
        let x = sine(f0, 0.5, n);
        let y = bus_clip([&x, &x], 20.0);
        let p = power(&y[0]);
        let k0 = (f0 / hz).round() as usize;
        let g = amp(&p, k0);
        let other = (12..m / 2 - 1).filter(|k| k.abs_diff(k0) > 24).max_by(|a, b| p[*a].partial_cmp(&p[*b]).unwrap()).unwrap();
        println!("    {f0:>6} Hz: {:+.4} dB; largest other {:.1} dBc at {:.0} Hz", db(g / 0.5), db(amp(&p, other) / g), other as f64 * hz);
    }
    println!("  a full-scale sine clipped: the largest component that is not a harmonic (an alias)");
    for over in [3.0, 6.0] {
        for f0 in [997.0, 2503.0, 5100.0, 9100.0] {
            let x = sine(f0, 1.0, n);
            let y = bus_clip([&x, &x], -over);
            let p = power(&y[0]);
            let k0 = (f0 / hz).round() as usize;
            let fund = amp(&p, k0);
            let harm: Vec<usize> = (1..).map(|h| f0 * h as f64).take_while(|f| *f < 24000.0).map(|f| (f / hz).round() as usize).collect();
            let mut worst = (0usize, 0f64);
            let mut worst20 = (0usize, 0f64);
            for k in 12..m / 2 - 1 {
                if harm.iter().any(|h| k.abs_diff(*h) <= 24) {
                    continue;
                }
                if p[k] > worst.1 {
                    worst = (k, p[k]);
                }
                if (k as f64) * hz <= 20000.0 && p[k] > worst20.1 {
                    worst20 = (k, p[k]);
                }
            }
            println!(
                "    {f0:>5} Hz, {over} dB over: largest alias {:.1} dBc at {:.0} Hz; largest under 20 kHz {:.1} dBc at {:.0} Hz",
                db(amp(&p, worst.0) / fund),
                worst.0 as f64 * hz,
                db(amp(&p, worst20.0) / fund),
                worst20.0 as f64 * hz
            );
        }
    }
    let x = sine(997.0, 1.0, 20 * 48000);
    let t = std::time::Instant::now();
    let _ = bus_clip([&x, &x], -3.0);
    println!("  time to clip 20 s of stereo: {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
}

fn mastered(name: &str, l: &[f32], r: &[f32]) {
    let pre = lufs([l, r]);
    println!("  {name}: {:.1} s, before the master {pre:.2} LUFS, true peak {:+.2} dBTP", l.len() as f64 / SR, true_peak_db([l, r]));
    for target in [-14.0, -9.0] {
        let t = std::time::Instant::now();
        let (y, info) = master_stage([l, r], target);
        println!(
            "    master to {target} LUFS: {:.2} LUFS, true peak {:+.2} dBTP, gain {:+.2} dB, limiter {:.2} dB, clipper {:.2} dB over on {:.3}% of samples, {} steps, {:.1} s",
            lufs([&y[0], &y[1]]),
            true_peak_db([&y[0], &y[1]]),
            info.gain_db,
            info.limiter_gr_db,
            info.clip_over_db,
            info.clipped_samples_pct,
            info.steps,
            t.elapsed().as_secs_f64()
        );
    }
    // the same gain into each limiter alone, so a change of the limiter shows as a change of level
    for gain_db in [3.0f64, 6.0, 12.0] {
        let g = 10f64.powf((-14.0 - pre + gain_db) / 20.0) as f32;
        let (gl, gr): (Vec<f32>, Vec<f32>) = (l.iter().map(|v| v * g).collect(), r.iter().map(|v| v * g).collect());
        let (y, red) = tp_limit([&gl, &gr], -1.25);
        let lr: Vec<f32> = gl.iter().zip(&gr).flat_map(|(a, b)| [*a, *b]).collect();
        let out = Limiter::run_offline(48000, -1.0, &lr, 1.0);
        let (el, er): (Vec<f32>, Vec<f32>) = (out.iter().step_by(2).copied().collect(), out.iter().skip(1).step_by(2).copied().collect());
        println!(
            "    gained to {:.0} LUFS, then a limiter alone: master tp_limit {:.2} LUFS, {:+.2} dBTP, max reduction {red:.2} dB; engine Limiter {:.2} LUFS, {:+.2} dBTP",
            -14.0 + gain_db,
            lufs([&y[0], &y[1]]),
            true_peak_db([&y[0], &y[1]]),
            lufs([&el, &er]),
            true_peak_db([&el, &er])
        );
    }
}

fn songs() {
    println!("\n== the master on whole songs ==");
    let kit = engine::demo::kit(SR);
    let spec = engine::demo::small_song(SR, 256, 124.0, 8, 0, false, &kit);
    let opts = engine::RenderOptions::bars(&spec.tempo, 1, 8, 0, 2.0);
    match engine::render(spec, &opts) {
        Ok(r) => mastered("the engine's demo song", &r.audio[0], &r.audio[1]),
        Err(e) => println!("  the demo song did not render: {e}"),
    }
    for p in std::env::args().skip(1) {
        match songrender::samples::load_audio(std::path::Path::new(&p)) {
            Ok(d) => mastered(&p, d.left(), d.right()),
            Err(e) => println!("  {e}"),
        }
    }
}

fn main() {
    limiters();
    clipper();
    songs();
}
