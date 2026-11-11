//! AUDIT (temporary, untracked): moving delay lines (the interpolation's treble loss while the
//! delay moves) and gain edges (tremolo, auto-pan, step gate, switched parameters).
//!
//!     cargo run -p music-dsp --example audit_modfx

use dsp::testutil::*;
use engine::device::Device;
use rustfft::{num_complex::Complex, FftPlanner};

const SR: f64 = 48000.0;
const N: usize = 48000;

fn d(x: f64) -> f64 {
    20.0 * x.max(1e-15).log10()
}

/// The envelope of a narrow-band signal (analytic signal by FFT), 1 s.
fn envelope(x: &[f32]) -> Vec<f64> {
    let mut b: Vec<Complex<f64>> = x.iter().map(|v| Complex::new(*v as f64, 0.0)).collect();
    let mut p = FftPlanner::new();
    p.plan_fft_forward(N).process(&mut b);
    for (k, v) in b.iter_mut().enumerate() {
        if k == 0 || k == N / 2 {
        } else if k < N / 2 {
            *v *= 2.0;
        } else {
            *v = Complex::new(0.0, 0.0);
        }
    }
    p.plan_fft_inverse(N).process(&mut b);
    b.iter().map(|c| c.norm() / N as f64).collect()
}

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

/// Level range of the wet tone while the delay moves: (lowest, highest, mean) in dB re the input.
fn wet_range(wet: &[f32], amp: f64) -> (f64, f64, f64) {
    let e = envelope(wet);
    let s = &e[3000..N - 3000];
    let lo = s.iter().cloned().fold(f64::INFINITY, f64::min);
    let hi = s.iter().cloned().fold(0.0, f64::max);
    let mean = s.iter().sum::<f64>() / s.len() as f64;
    (d(lo / amp), d(hi / amp), d(mean / amp))
}

fn main() {
    println!("== moving delay: level of the wet tone as the delay sweeps (0 dB = no loss). Lowest, highest, mean, dB");
    let n = 5 * N;
    for hz in [1000.0, 5000.0, 10000.0, 15000.0, 18000.0] {
        let x = sine(hz, 0.5, SR, n);
        // chorus: mix 0.5 is the most; wet = 2 out - in
        let mut c = dsp::make("chorus", &[("mix", 0.5)]).unwrap();
        let y = prep_run(c.as_mut(), &x, SR);
        let wet: Vec<f32> = (0..N).map(|i| 2.0 * y[0][4 * N - N + i] - x[0][4 * N - N + i]).collect();
        let r = wet_range(&wet, 0.5);
        println!("  chorus (linear) default rate 0.8 depth 0.25   {hz:>6} Hz: {:>6.2} .. {:>6.2}, mean {:>6.2}", r.0, r.1, r.2);
        let mut c = dsp::make("flanger", &[("mix", 1.0), ("feedback", 0.0)]).unwrap();
        let y = prep_run(c.as_mut(), &x, SR);
        let r = wet_range(&y[0][3 * N..4 * N], 0.5);
        println!("  flanger (Catmull-Rom) rate 0.25 depth 0.7     {hz:>6} Hz: {:>6.2} .. {:>6.2}, mean {:>6.2}", r.0, r.1, r.2);
        let mut c = dsp::make("tape", &[("drive", 0.0), ("wow", 1.0), ("flutter", 1.0), ("bump", 0.0), ("rolloff", 20000.0)]).unwrap();
        let y = prep_run(c.as_mut(), &x, SR);
        let r = wet_range(&y[0][3 * N..4 * N], 0.5);
        let mut c0 = dsp::make("tape", &[("drive", 0.0), ("wow", 0.0), ("flutter", 0.0), ("bump", 0.0), ("rolloff", 20000.0)]).unwrap();
        let y0 = prep_run(c0.as_mut(), &x, SR);
        let r0 = wet_range(&y0[0][3 * N..4 * N], 0.5);
        println!("  tape (Catmull-Rom) wow 1 flutter 1            {hz:>6} Hz: {:>6.2} .. {:>6.2}, mean {:>6.2}   (wow 0 flutter 0: {:.2})", r.0, r.1, r.2, r0.2);
    }

    // distortion from the moving read: everything outside +-600 Hz of a 10 kHz tone, in the wet
    println!("== moving delay: wet 10 kHz tone, level of everything farther than 1.5 kHz from the tone (interpolation error), dBc");
    {
        let x = sine(10000.0, 0.5, SR, n);
        let far = |w: &[f32]| {
            let m = spectrum(w);
            // the moving delay spreads the tone over many bins: the reference is all the power within 1.5 kHz
            let (mut p, mut f) = (0.0, 0.0);
            for k in 20..N / 2 {
                if (k as isize - 10000).abs() > 1500 {
                    p += m[k] * m[k];
                } else {
                    f += m[k] * m[k];
                }
            }
            10.0 * (p.max(1e-30) / f).log10()
        };
        let mut c = dsp::make("chorus", &[("mix", 0.5)]).unwrap();
        let y = prep_run(c.as_mut(), &x, SR);
        let wet: Vec<f32> = (0..N).map(|i| 2.0 * y[0][3 * N + i] - x[0][3 * N + i]).collect();
        println!("  chorus default: {:.1}", far(&wet));
        let mut c = dsp::make("chorus", &[("mix", 0.5), ("depth", 1.0), ("rate", 0.4)]).unwrap();
        let y = prep_run(c.as_mut(), &x, SR);
        let wet: Vec<f32> = (0..N).map(|i| 2.0 * y[0][3 * N + i] - x[0][3 * N + i]).collect();
        println!("  chorus depth 1 rate 0.4: {:.1}", far(&wet));
        let mut c = dsp::make("flanger", &[("mix", 1.0), ("feedback", 0.0)]).unwrap();
        let y = prep_run(c.as_mut(), &x, SR);
        println!("  flanger default: {:.1}", far(&y[0][3 * N..4 * N]));
        let mut c = dsp::make("tape", &[("drive", 0.0), ("wow", 1.0), ("flutter", 1.0), ("bump", 0.0), ("rolloff", 20000.0)]).unwrap();
        let y = prep_run(c.as_mut(), &x, SR);
        println!("  tape wow 1 flutter 1: {:.1}", far(&y[0][3 * N..4 * N]));
    }

    // tape latency with the wow off
    {
        let mut c = dsp::make("tape", &[("wow", 0.0), ("flutter", 0.0), ("drive", 0.0)]).unwrap();
        let x = noise(0.001, 5, 48000);
        let y = prep_run(c.as_mut(), &x, SR);
        let mut best = (0usize, 0f64);
        for lag in 0..1000usize {
            let c: f64 = (20000..40000).map(|i| y[0][i] as f64 * x[0][i - lag] as f64).sum();
            if c.abs() > best.1 {
                best = (lag, c.abs());
            }
        }
        println!("== tape latency with wow and flutter 0: reported {}, measured {}", c.latency(), best.0);
    }

    // engine test delay: linear interpolation at a fixed half-frame delay
    println!("== engine::devices::Delay (test device, linear): 480.5 frames, feedback 0, wet only");
    for hz in [1000.0, 5000.0, 10000.0, 15000.0, 20000.0] {
        let mut dl = engine::devices::Delay::new((480.5 / 48.0) as f32, 0.0, 1.0);
        dl.prepare(SR, 4096);
        let x = sine(hz, 0.5, SR, 2 * N);
        let y = run(&mut dl, &x, SR);
        println!("  {hz:>6} Hz: {:+.2} dB", d(tone_amp(&y[0][N..], hz, SR) / 0.5));
    }

    // ------------------------------------------------------------------ gain edges
    println!("== gain edges with a constant 1.0 in (the output is the gain): largest step between two samples");
    let dc = [vec![1.0f32; 2 * N], vec![1.0f32; 2 * N]];
    let tone = sine(100.0, 1.0, SR, 2 * N);
    let splatter = |y: &[f32]| {
        // level above 5 kHz re the 100 Hz tone
        let m = spectrum(y);
        let f = m[90..110].iter().cloned().fold(0.0, f64::max);
        let p: f64 = m[5000..N / 2].iter().map(|v| v * v).sum();
        let p2: f64 = m[1000..N / 2].iter().map(|v| v * v).sum();
        (d((p / 2.0).sqrt() / f), d((p2 / 2.0).sqrt() / f))
    };
    let mut edge = |label: &str, name: &str, set: &[(&str, f64)]| {
        let mut a = dsp::make(name, set).unwrap();
        let y = prep_run(a.as_mut(), &dc, SR);
        let st = max_step(&y[0][N..]).max(max_step(&y[1][N..]));
        let swing = y[0][N..].iter().cloned().fold(0f32, f32::max) - y[0][N..].iter().cloned().fold(2f32, f32::min);
        let mut b = dsp::make(name, set).unwrap();
        let z = prep_run(b.as_mut(), &tone, SR);
        let (s5, s1) = splatter(&z[0][N..]);
        println!("  {label:<52} step {st:.4} ({:>6.1} dBFS), gain swing {swing:.3}; with a 100 Hz tone at 0 dBFS: {s1:>6.1} dBc above 1 kHz, {s5:>6.1} dBc above 5 kHz", d(st as f64));
    };
    edge("tremolo square depth 1 rate 4", "tremolo", &[("shape", 2.0), ("depth", 1.0)]);
    edge("tremolo square depth 1 rate 20", "tremolo", &[("shape", 2.0), ("depth", 1.0), ("rate", 20.0)]);
    edge("tremolo sine depth 1 rate 4 (reference)", "tremolo", &[("shape", 0.0), ("depth", 1.0)]);
    edge("tremolo triangle depth 1 rate 20", "tremolo", &[("shape", 1.0), ("depth", 1.0), ("rate", 20.0)]);
    edge("autopan square depth 1 rate 4", "autopan", &[("shape", 2.0), ("depth", 1.0), ("rate", 4.0)]);
    edge("stepgate default (attack 1 ms, release 10 ms)", "stepgate", &[]);
    edge("stepgate attack 0.1 ms release 0.1 ms", "stepgate", &[("attack", 0.1), ("release", 0.1)]);
    edge("stepgate attack 5 ms release 20 ms", "stepgate", &[("attack", 5.0), ("release", 20.0)]);

    // switched parameters while a tone plays
    println!("== a switch thrown while a 100 Hz tone at -6 dBFS plays: largest step at the switch (steady tone: 0.0065)");
    let x = sine(100.0, 0.5, SR, 2 * N);
    let mut sw = |label: &str, name: &str, set: &[(&str, f64)], param: &str, to: f64| {
        let mut a = dsp::make(name, set).unwrap();
        a.prepare(SR, 4096);
        let id = a.params().iter().find(|p| p.name == param).unwrap().id;
        // not at a zero crossing: frame 48100 is 5/24 of a cycle in
        let at = 48100;
        let y = run_with(a.as_mut(), &x, SR, &Run { sets: &[(at, id, to)], ..Run::default() });
        let lat = a.latency() as usize;
        let st = max_step(&y[0][at - 4..at + lat + 600]);
        let base = max_step(&y[0][20000..40000]);
        println!("  {label:<52} step {st:.4} ({:>6.1} dBFS); steady {base:.4}", d(st as f64));
    };
    sw("filter mode lp -> hp (ladder, cutoff 1 kHz)", "filter", &[], "mode", 1.0);
    sw("filter type ladder -> svf", "filter", &[], "type", 1.0);
    sw("sat curve tanh -> tube (drive 12)", "sat", &[("drive", 12.0)], "curve", 2.0);
    sw("sat level_match on -> off (drive 12)", "sat", &[("drive", 12.0)], "level_match", 0.0);
    sw("eq band 1 mode bell -> lowcut (1 kHz)", "eq", &[], "mode", 0.0);
    sw("eq band 2 on (low shelf 80 Hz +12 dB) 0 -> 1", "eq", &[("b2_gain", 12.0)], "b2_on", 1.0);
    sw("comp detect peak -> rms (thr -30)", "comp", &[("threshold", -30.0)], "detect", 1.0);
    sw("comp lookahead 1 -> 5 ms (thr 0)", "comp", &[("threshold", 0.0)], "lookahead", 5.0);
    sw("gate lookahead 1 -> 5 ms", "gate", &[], "lookahead", 5.0);
    sw("clip true_peak off -> on (drive 12)", "clip", &[("drive", 12.0)], "true_peak", 1.0);
    sw("phaser stages 4 -> 12", "phaser", &[], "stages", 12.0);
    sw("multiband bands 3 -> 2", "multiband", &[], "bands", 2.0);
    sw("multiband b1 solo", "multiband", &[], "b1_solo", 1.0);
    sw("vocoder bands 16 -> 8", "vocoder", &[], "bands", 8.0);
    sw("tremolo shape sine -> square (depth 1)", "tremolo", &[("depth", 1.0)], "shape", 2.0);
    sw("tremolo sync off -> on (depth 1)", "tremolo", &[("depth", 1.0)], "sync", 1.0);
    sw("crush bits 16 -> 4 (smoothed)", "crush", &[("bits", 16.0)], "bits", 4.0);
    sw("gain db 0 -> -60 (smoothed, reference)", "gain", &[], "db", -60.0);
}
