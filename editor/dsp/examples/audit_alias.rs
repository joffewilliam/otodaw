//! AUDIT (temporary, untracked): aliasing of every nonlinear effect.
//! A loud 5 kHz sine, and a 1010 Hz + 1111 Hz pair (so that folded products do not land on the
//! intermodulation grid: 101 does not divide 48000), at 48 kHz. 3 s to settle, 1 s analysed with a
//! Blackman-Harris window (1 Hz bins). Everything that is not within 8 bins of a multiple of the
//! grid (5000 Hz, or 101 Hz) is counted as aliasing.
//!
//!     cargo run -p music-dsp --example audit_alias

use dsp::testutil::*;
use rustfft::{num_complex::Complex, FftPlanner};

const SR: f64 = 48000.0;
const N: usize = 48000;
const SETTLE: usize = 3 * 48000;

fn spectrum(x: &[f32]) -> Vec<f64> {
    assert_eq!(x.len(), N);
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

struct Res {
    fund_db: f64,
    worst_all: (usize, f64),
    worst_audio: (usize, f64),
    total_dbc: f64,
    total_audio_dbc: f64,
    harm_dbc: f64,
}

/// `grid`: the spacing of the wanted (harmonic and intermodulation) lines in bins; `fund`: the bin of the fundamental.
fn analyse(y: &[f32], grid: usize, fund: usize) -> Res {
    let m = spectrum(y);
    let f = m[fund - 3..=fund + 3].iter().cloned().fold(0.0, f64::max);
    let on_grid = |k: usize| {
        let r = k % grid;
        r <= 8 || grid - r <= 8
    };
    let (mut wa, mut wb) = ((0usize, 0f64), (0usize, 0f64));
    let (mut pa, mut pb, mut ph) = (0f64, 0f64, 0f64);
    // the window spreads a line over about 2 bins of power: sum of squares / 1.97 (BH4 noise bandwidth 2.0 bins)
    for k in 9..N / 2 {
        if on_grid(k) {
            if (k as isize - fund as isize).abs() > 8 {
                ph += m[k] * m[k];
            }
            continue;
        }
        pa += m[k] * m[k];
        if m[k] > wa.1 {
            wa = (k, m[k]);
        }
        if k < 20000 {
            pb += m[k] * m[k];
            if m[k] > wb.1 {
                wb = (k, m[k]);
            }
        }
    }
    let d = |v: f64| 20.0 * (v.max(1e-15) / f).log10();
    Res {
        fund_db: 20.0 * f.max(1e-15).log10(),
        worst_all: (wa.0, d(wa.1)),
        worst_audio: (wb.0, d(wb.1)),
        total_dbc: d((pa / 2.0).sqrt()),
        total_audio_dbc: d((pb / 2.0).sqrt()),
        harm_dbc: d((ph / 2.0).sqrt()),
    }
}

fn tone5k(amp: f32) -> [Vec<f32>; 2] {
    sine(5000.0, amp, SR, SETTLE + N)
}

fn pair(amp: f32) -> [Vec<f32>; 2] {
    let v: Vec<f32> = (0..SETTLE + N)
        .map(|i| {
            let t = 2.0 * std::f64::consts::PI * i as f64 / SR;
            (amp as f64 * 0.5 * ((1010.0 * t).sin() + (1111.0 * t).sin())) as f32
        })
        .collect();
    [v.clone(), v]
}

fn row(label: &str, sig: &str, r: &Res) {
    println!(
        "{label:<46} {sig:<5} fund {:>7.2} dBFS | worst alias {:>6} Hz {:>8.1} dBc | worst <20k {:>6} Hz {:>8.1} dBc | alias sum {:>7.1} dBc (<20k {:>7.1}) | harmonics+IMD {:>7.1} dBc",
        r.fund_db, r.worst_all.0, r.worst_all.1, r.worst_audio.0, r.worst_audio.1, r.total_dbc, r.total_audio_dbc, r.harm_dbc
    );
}

fn test(label: &str, name: &str, set: &[(&str, f64)], amp: f32) {
    for (sig, x, grid, fund) in [("5k", tone5k(amp), 5000usize, 5000usize), ("pair", pair(amp), 101, 1010)] {
        let mut d = dsp::make(name, set).unwrap();
        let y = prep_run(d.as_mut(), &x, SR);
        assert!(all_finite(&y), "{label}: not finite");
        row(label, sig, &analyse(&y[0][SETTLE..], grid, fund));
    }
}

// ---- the master's bus clipper (songrender::master::bus_clip), copied here because this crate
// cannot depend on songrender: scipy resample_poly's filter (Kaiser beta 5, 81 taps at 4x), hard clip at 4x.
fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term) = (1.0, 1.0);
    let q = x * x / 4.0;
    for k in 1..200 {
        term *= q / (k as f64 * k as f64);
        sum += term;
    }
    sum
}
fn firwin_kaiser(numtaps: usize, cutoff: f64, beta: f64) -> Vec<f64> {
    let alpha = 0.5 * (numtaps as f64 - 1.0);
    let mut h: Vec<f64> = (0..numtaps)
        .map(|n| {
            let m = n as f64 - alpha;
            let r = m / alpha;
            let w = bessel_i0(beta * (1.0 - r * r).max(0.0).sqrt()) / bessel_i0(beta);
            let s = if m == 0.0 { 1.0 } else { (std::f64::consts::PI * cutoff * m).sin() / (std::f64::consts::PI * cutoff * m) };
            cutoff * s * w
        })
        .collect();
    let s: f64 = h.iter().sum();
    h.iter_mut().for_each(|v| *v /= s);
    h
}
fn master_bus_clip(x: &[f32], thr: f64) -> Vec<f32> {
    let h = firwin_kaiser(81, 0.25, 5.0);
    let n = x.len();
    // up 4: zero-stuff, filter (gain 4), centred
    let mut u = vec![0f64; 4 * n];
    for (k, o) in u.iter_mut().enumerate() {
        let mut acc = 0.0;
        for (j, hj) in h.iter().enumerate() {
            let q = k as isize + 40 - j as isize;
            if q >= 0 && q % 4 == 0 && ((q / 4) as usize) < n {
                acc += 4.0 * hj * x[(q / 4) as usize] as f64;
            }
        }
        *o = acc.clamp(-thr, thr);
    }
    (0..n)
        .map(|k| {
            let mut acc = 0.0;
            for (j, hj) in h.iter().enumerate() {
                let q = 4 * k as isize + 40 - j as isize;
                if q >= 0 && (q as usize) < 4 * n {
                    acc += hj * u[q as usize];
                }
            }
            acc as f32
        })
        .collect()
}

fn main() {
    println!("== measurement floor: gain 0 dB (should show nothing)");
    test("gain db=0", "gain", &[("db", 0.0)], 1.0);

    println!("== clipper (4x oversampled), input 0 dBFS");
    test("clip drive=24 hard", "clip", &[("drive", 24.0), ("soft", 0.0)], 1.0);
    test("clip drive=24 soft=1", "clip", &[("drive", 24.0), ("soft", 1.0)], 1.0);
    test("clip drive=24 hard true_peak", "clip", &[("drive", 24.0), ("soft", 0.0), ("true_peak", 1.0)], 1.0);
    test("clip drive=6 hard", "clip", &[("drive", 6.0), ("soft", 0.0)], 1.0);
    test("clip drive=6 soft=1", "clip", &[("drive", 6.0), ("soft", 1.0)], 1.0);
    test("clip drive=0 hard, input +3 dB over ceiling", "clip", &[("drive", 3.0), ("soft", 0.0)], 1.0);

    println!("== saturation (2x oversampled), input 0 dBFS");
    for (c, n) in [(0.0, "tanh"), (1.0, "tape"), (2.0, "tube")] {
        test(&format!("sat drive=24 {n}"), "sat", &[("drive", 24.0), ("curve", c)], 1.0);
        test(&format!("sat drive=24 {n} level_match=0"), "sat", &[("drive", 24.0), ("curve", c), ("level_match", 0.0)], 1.0);
        test(&format!("sat drive=6 (default) {n}"), "sat", &[("drive", 6.0), ("curve", c)], 1.0);
        test(&format!("sat drive=6 {n}, input -12 dBFS"), "sat", &[("drive", 6.0), ("curve", c)], 0.25);
    }

    println!("== tape (tanh, 2x oversampled), wow=flutter=0, bump 0, rolloff 20k, input 0 dBFS");
    let t = |d: f64| vec![("drive", d), ("wow", 0.0), ("flutter", 0.0), ("bump", 0.0), ("rolloff", 20000.0)];
    test("tape drive=24", "tape", &t(24.0), 1.0);
    test("tape drive=6 (default)", "tape", &t(6.0), 1.0);
    test("tape drive=6, input -12 dBFS", "tape", &t(6.0), 0.25);
    test("tape default settings but wow=flutter=0", "tape", &[("wow", 0.0), ("flutter", 0.0)], 1.0);

    println!("== filter, ladder (tanh at the input and in the loop, no oversampling)");
    test("filter ladder lp 20 kHz res 0, in 0 dBFS", "filter", &[("cutoff", 20000.0), ("res", 0.0)], 1.0);
    test("filter ladder lp 20 kHz res 0.4, in 0 dBFS", "filter", &[("cutoff", 20000.0), ("res", 0.4)], 1.0);
    test("filter ladder lp 20 kHz res 0, in +12 dBFS", "filter", &[("cutoff", 20000.0), ("res", 0.0)], 4.0);
    test("filter ladder lp 8 kHz res 0.4, in 0 dBFS", "filter", &[("cutoff", 8000.0), ("res", 0.4)], 1.0);
    test("filter ladder hp 200 Hz res 0.1, in 0 dBFS", "filter", &[("mode", 1.0), ("cutoff", 200.0)], 1.0);
    test("filter ladder lp 20 kHz res 0, in -12 dBFS", "filter", &[("cutoff", 20000.0), ("res", 0.0)], 0.25);
    test("filter ladder lp 20 kHz res 0, in -24 dBFS", "filter", &[("cutoff", 20000.0), ("res", 0.0)], 0.0625);
    test("filter svf lp 20 kHz (linear, for reference)", "filter", &[("cutoff", 20000.0), ("type", 1.0)], 1.0);

    println!("== bitcrush (aliasing is the effect: intended)");
    test("crush bits=8 rate=48000", "crush", &[("bits", 8.0), ("rate", 48000.0)], 1.0);
    test("crush bits=16 rate=12000", "crush", &[("bits", 16.0), ("rate", 12000.0)], 1.0);

    println!("== dynamics (gain moves: products are on the grid; anything off it would be a bug)");
    test("limiter gain=24", "limiter", &[("gain", 24.0)], 1.0);
    test("limiter gain=6", "limiter", &[("gain", 6.0)], 1.0);
    test("comp thr=-40 ratio=20 att=0.1 rel=5 la=0", "comp", &[("threshold", -40.0), ("ratio", 20.0), ("attack", 0.1), ("release", 5.0), ("lookahead", 0.0)], 1.0);
    test("comp thr=-40 ratio=20 att=0.1 rel=5 rms", "comp", &[("threshold", -40.0), ("ratio", 20.0), ("attack", 0.1), ("release", 5.0), ("detect", 1.0)], 1.0);
    test("gate (open)", "gate", &[], 1.0);
    test("ott depth=1 time=0.1", "ott", &[("depth", 1.0), ("time", 0.1)], 1.0);
    let mut mb = vec![];
    for b in ["b1", "b2", "b3"] {
        for (p, v) in [("threshold", -40.0), ("ratio", 20.0), ("attack", 0.1), ("release", 5.0)] {
            mb.push((format!("{b}_{p}"), v));
        }
    }
    let mbr: Vec<(&str, f64)> = mb.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    test("multiband thr=-40 ratio=20 att=0.1 rel=5", "multiband", &mbr, 1.0);
    test("transient attack=4 sustain=-12", "transient", &[("attack", 4.0), ("sustain", -12.0)], 1.0);

    println!("== master bus clipper (copy of songrender::master::bus_clip: 4x, scipy Kaiser beta 5 filter, hard clip)");
    for (over_db, label) in [(6.0, "6 dB over the clip level"), (2.0, "2 dB over"), (0.5, "0.5 dB over")] {
        let thr = 10f64.powf((-1.25 + 0.5) / 20.0);
        let amp = (thr * 10f64.powf(over_db / 20.0)) as f32;
        for (sig, x, grid, fund) in [("5k", tone5k(amp), 5000usize, 5000usize), ("pair", pair(amp), 101, 1010)] {
            // only the analysed second and a little before it (the copy is slow)
            let seg = &x[0][SETTLE - 2000..];
            let y = master_bus_clip(seg, thr);
            row(&format!("master bus clip, {label}"), sig, &analyse(&y[2000..], grid, fund));
        }
    }
}
