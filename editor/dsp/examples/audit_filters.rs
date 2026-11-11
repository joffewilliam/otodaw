//! AUDIT (temporary, untracked): EQ shape near Nyquist, noise floor of low cutoffs, fast cutoff
//! changes, NaN / infinity, denormals.
//!
//!     cargo run -p music-dsp --example audit_filters

use dsp::biquad::{butter_q, rbj, Kind};
use dsp::testutil::*;
use engine::device::Device;
use std::f64::consts::PI;

fn d(x: f64) -> f64 {
    20.0 * x.max(1e-15).log10()
}

/// Analog prototypes of the RBJ shapes at f/fc = w.
fn analog(kind: Kind, w: f64, gain_db: f64, q: f64) -> f64 {
    let a = 10f64.powf(gain_db / 40.0);
    let mag = |nr: f64, ni: f64, dr: f64, di: f64| ((nr * nr + ni * ni) / (dr * dr + di * di)).sqrt();
    let w2 = w * w;
    match kind {
        Kind::Bell => mag(1.0 - w2, w * a / q, 1.0 - w2, w / (a * q)),
        Kind::HighShelf => a * mag(1.0 - a * w2, a.sqrt() / q * w, a - w2, a.sqrt() / q * w),
        Kind::LowShelf => a * mag(a - w2, a.sqrt() / q * w, 1.0 - a * w2, a.sqrt() / q * w),
        Kind::LowPass => mag(1.0, 0.0, 1.0 - w2, w / q),
        Kind::HighPass => mag(-w2, 0.0, 1.0 - w2, w / q),
        Kind::Notch => mag(1.0 - w2, 0.0, 1.0 - w2, w / q),
    }
}

fn cramp(label: &str, kind: Kind, fc: f64, gain: f64, q: f64, sr: f64) {
    let c = rbj(kind, fc, gain, q, sr);
    let mut worst = (0.0, 0.0f64);
    let mut f = 20.0;
    while f <= 20000.0 {
        let dev = d(c.mag(f, sr)) - d(analog(kind, f / fc, gain, q));
        if dev.abs() > worst.1.abs() {
            worst = (f, dev);
        }
        f *= 1.01;
    }
    let at = |f: f64| format!("{:+.2}/{:+.2}", d(c.mag(f, sr)), d(analog(kind, f / fc, gain, q)));
    println!("  {label:<34} sr {sr:>6}: worst {:+.2} dB at {:>6.0} Hz | digital/analog dB at 10k {} 15k {} 18k {} 20k {}", worst.1, worst.0, at(10000.0), at(15000.0), at(18000.0), at(20000.0));
}

fn tone(hz: f64, amp: f32, sr: f64, n: usize) -> [Vec<f32>; 2] {
    sine(hz, amp, sr, n)
}

fn floor_dsp(label: &str, name: &str, set: &[(&str, f64)], hz: f64, amp: f32, sr: f64) {
    let n = 5 * sr as usize;
    let x = tone(hz, amp, sr, n);
    let mut dev = dsp::make(name, set).unwrap();
    dev.prepare(sr, 4096);
    let y = run(dev.as_mut(), &x, sr);
    let seg = &y[0][n - sr as usize..];
    println!("  {label:<52} sr {sr:>6} {hz:>5} Hz at {:>6.1} dBFS: out {:>7.2} dBFS, everything else {:>7.1} dB re the tone", d(amp as f64), d(tone_amp(seg, hz, sr)), thd_n_db(seg, hz, sr));
}

fn rnd_lane(n: usize, lo: f32, hi: f32, seed: u32) -> Vec<f32> {
    let mut r = dsp::common::Rng::new(seed);
    (0..n).map(|_| lo * (hi / lo).powf(0.5 * (r.next_f32() + 1.0))).collect()
}

fn main() {
    println!("== EQ shapes (the EQ's own coefficients, dsp::biquad::rbj) against the analog shape, 20 Hz to 20 kHz");
    for sr in [48000.0, 96000.0] {
        cramp("bell 5 kHz +12 dB Q 1", Kind::Bell, 5000.0, 12.0, 1.0, sr);
        cramp("bell 10 kHz +12 dB Q 1", Kind::Bell, 10000.0, 12.0, 1.0, sr);
        cramp("bell 16 kHz +12 dB Q 1", Kind::Bell, 16000.0, 12.0, 1.0, sr);
        cramp("bell 10 kHz -12 dB Q 0.7", Kind::Bell, 10000.0, -12.0, 0.7071, sr);
        cramp("high shelf 8 kHz +12 dB Q 0.707", Kind::HighShelf, 8000.0, 12.0, 0.7071, sr);
        cramp("high shelf 12 kHz +12 dB Q 0.707", Kind::HighShelf, 12000.0, 12.0, 0.7071, sr);
        cramp("high cut 18 kHz 12 dB/oct", Kind::LowPass, 18000.0, 0.0, butter_q(1, 0), sr);
        cramp("high cut 10 kHz 12 dB/oct", Kind::LowPass, 10000.0, 0.0, butter_q(1, 0), sr);
        cramp("low cut 30 Hz 12 dB/oct", Kind::HighPass, 30.0, 0.0, butter_q(1, 0), sr);
    }
    // tie the numbers to the device: the eq effect itself, bell 16 kHz +12 dB Q 1
    {
        let sr = 48000.0;
        for hz in [10000.0, 16000.0, 19000.0] {
            let mut e = dsp::make("eq", &[("freq", 16000.0), ("gain", 12.0), ("q", 1.0)]).unwrap();
            let x = tone(hz, 0.1, sr, 96000);
            let y = prep_run(e.as_mut(), &x, sr);
            println!("  eq effect, bell 16 kHz +12 dB Q 1, measured at {hz} Hz: {:+.2} dB (analog shape {:+.2})", d(tone_amp(&y[0][48000..], hz, sr) / 0.1), d(analog(Kind::Bell, hz / 16000.0, 12.0, 1.0)));
        }
    }

    println!("== noise floor of low cutoffs: a steady tone through the filter, all that is not the tone (noise + distortion)");
    for sr in [48000.0, 96000.0] {
        floor_dsp("gain (the floor of a 32-bit float tone)", "gain", &[], 1000.0, 0.891, sr);
        floor_dsp("eq lowcut 20 Hz 12 dB/oct", "eq", &[("mode", 0.0), ("freq", 20.0), ("slope", 12.0)], 1000.0, 0.891, sr);
        floor_dsp("eq lowcut 20 Hz 48 dB/oct", "eq", &[("mode", 0.0), ("freq", 20.0), ("slope", 48.0)], 1000.0, 0.891, sr);
        floor_dsp("eq lowcut 40 Hz 48 dB/oct", "eq", &[("mode", 0.0), ("freq", 40.0), ("slope", 48.0)], 100.0, 0.891, sr);
        floor_dsp("eq low shelf 20 Hz +18 dB", "eq", &[("mode", 3.0), ("freq", 20.0), ("gain", 18.0)], 1000.0, 0.25, sr);
        floor_dsp("eq bell 20 Hz +18 dB Q 10", "eq", &[("freq", 20.0), ("gain", 18.0), ("q", 10.0)], 1000.0, 0.25, sr);
        floor_dsp("filter svf hp12 20 Hz", "filter", &[("type", 1.0), ("mode", 4.0), ("cutoff", 20.0)], 1000.0, 0.891, sr);
        floor_dsp("filter svf hp24 20 Hz", "filter", &[("type", 1.0), ("mode", 1.0), ("cutoff", 20.0)], 1000.0, 0.891, sr);
        floor_dsp("filter svf lp24 20 Hz, 20 Hz tone", "filter", &[("type", 1.0), ("mode", 0.0), ("cutoff", 20.0)], 20.0, 0.891, sr);
        floor_dsp("filter ladder hp 20 Hz, tone at -60 dBFS", "filter", &[("mode", 1.0), ("cutoff", 20.0)], 1000.0, 0.001, sr);
        floor_dsp("filter ladder lp 20 Hz, 20 Hz tone at -60 dBFS", "filter", &[("mode", 0.0), ("cutoff", 20.0)], 20.0, 0.001, sr);
        floor_dsp("width above 50 Hz (crossover)", "width", &[("above", 50.0)], 1000.0, 0.891, sr);
        floor_dsp("multiband cross1 20 Hz, thr 0 (crossover only)", "multiband", &[("cross1", 20.0), ("b1_threshold", 0.0), ("b2_threshold", 0.0), ("b3_threshold", 0.0)], 1000.0, 0.891, sr);
        floor_dsp("splitter default", "splitter", &[], 1000.0, 0.891, sr);
        floor_dsp("delay lowcut 20 Hz, wet 0", "delay", &[("lowcut", 20.0), ("wet", 0.0)], 1000.0, 0.891, sr);
        // the engine's test filter: f32 state
        for (mode, mname) in [(engine::devices::FilterMode::HighPass, "hp"), (engine::devices::FilterMode::LowPass, "lp")] {
            for (fc, hz) in [(20.0f32, 1000.0), (40.0, 1000.0), (20.0, 50.0)] {
                if mname == "lp" && hz > 100.0 {
                    continue;
                }
                let n = 5 * sr as usize;
                let hz = if mname == "lp" { 20.0 } else { hz };
                let mut f = engine::devices::Filter::new(mode, fc, 0.0);
                f.prepare(sr, 4096);
                let x = tone(hz, 0.891, sr, n);
                let y = run(&mut f, &x, sr);
                let seg = &y[0][n - sr as usize..];
                println!("  engine test Filter (f32) {mname} {fc} Hz{:<24} sr {sr:>6} {hz:>5} Hz at   -1.0 dBFS: out {:>7.2} dBFS, everything else {:>7.1} dB re the tone", "", d(tone_amp(seg, hz, sr)), thd_n_db(seg, hz, sr));
            }
        }
    }

    println!("== fast cutoff changes: noise at -6 dBFS peak in, a new random cutoff (20 Hz to 20 kHz) every frame; output peak");
    let sr = 48000.0;
    let n = 96000;
    let x = noise(0.5, 11, n);
    for ty in [0.0, 1.0] {
        for mode in 0..8 {
            let mut f = dsp::make("filter", &[("type", ty), ("mode", mode as f64), ("res", 0.4)]).unwrap();
            f.prepare(sr, 4096);
            let lanes = [(1u32, rnd_lane(n, 20.0, 20000.0, 3))];
            let y = run_with(f.as_mut(), &x, sr, &Run { lanes: &lanes, ..Run::default() });
            // every second frame at 20 Hz, the others at 20 kHz
            let mut g = dsp::make("filter", &[("type", ty), ("mode", mode as f64), ("res", 0.4)]).unwrap();
            g.prepare(sr, 4096);
            let alt = [(1u32, (0..n).map(|i| if i % 2 == 0 { 20.0 } else { 20000.0 }).collect::<Vec<f32>>())];
            let z = run_with(g.as_mut(), &x, sr, &Run { lanes: &alt, ..Run::default() });
            println!("  filter type {ty} mode {mode} res 0.4: random {:>7.2} dBFS (finite {}), alternating 20 Hz / 20 kHz {:>7.2} dBFS (finite {})", d(peak(&y[0]) as f64), all_finite(&y), d(peak(&z[0]) as f64), all_finite(&z));
        }
    }
    {
        let mut e = dsp::make("eq", &[("gain", 18.0), ("q", 10.0)]).unwrap();
        e.prepare(sr, 4096);
        let lanes = [(1u32, rnd_lane(n, 20.0, 20000.0, 3))];
        let y = run_with(e.as_mut(), &x, sr, &Run { lanes: &lanes, ..Run::default() });
        println!("  eq bell +18 dB Q 10, random freq every frame: {:>7.2} dBFS (finite {})", d(peak(&y[0]) as f64), all_finite(&y));
        let mut e = dsp::make("eq", &[("mode", 0.0), ("slope", 48.0)]).unwrap();
        e.prepare(sr, 4096);
        let y = run_with(e.as_mut(), &x, sr, &Run { lanes: &lanes, ..Run::default() });
        println!("  eq lowcut 48 dB/oct, random freq every frame: {:>7.2} dBFS (finite {})", d(peak(&y[0]) as f64), all_finite(&y));
        let mut e = dsp::make("eq", &[("mode", 1.0), ("slope", 48.0)]).unwrap();
        e.prepare(sr, 4096);
        let y = run_with(e.as_mut(), &x, sr, &Run { lanes: &lanes, ..Run::default() });
        println!("  eq highcut 48 dB/oct, random freq every frame: {:>7.2} dBFS (finite {})", d(peak(&y[0]) as f64), all_finite(&y));
        // a sweep by the knob (smoothed), bell +18 Q 10, 20 Hz <-> 20 kHz every 20 ms
        let mut e = dsp::make("eq", &[("gain", 18.0), ("q", 10.0)]).unwrap();
        e.prepare(sr, 4096);
        let sets: Vec<(usize, u32, f64)> = (0..n / 960).map(|k| (k * 960, 1u32, if k % 2 == 0 { 20.0 } else { 20000.0 })).collect();
        let y = run_with(e.as_mut(), &x, sr, &Run { sets: &sets, ..Run::default() });
        println!("  eq bell +18 dB Q 10, knob 20 Hz <-> 20 kHz every 20 ms: {:>7.2} dBFS (finite {})", d(peak(&y[0]) as f64), all_finite(&y));
        let mut p = dsp::make("phaser", &[("feedback", 0.9), ("stages", 12.0), ("mix", 1.0)]).unwrap();
        p.prepare(sr, 4096);
        let lanes = [(2u32, rnd_lane(n, 100.0, 8000.0, 5))];
        let y = run_with(p.as_mut(), &x, sr, &Run { lanes: &lanes, ..Run::default() });
        println!("  phaser feedback 0.9, 12 stages, random centre every frame: {:>7.2} dBFS (finite {})", d(peak(&y[0]) as f64), all_finite(&y));
        for fb in [0.9, -0.9] {
            let mut p = dsp::make("flanger", &[("feedback", fb), ("mix", 1.0), ("depth", 1.0), ("rate", 5.0)]).unwrap();
            let y = prep_run(p.as_mut(), &x, sr);
            println!("  flanger feedback {fb}, depth 1, rate 5: {:>7.2} dBFS (finite {})", d(peak(&y[0]) as f64), all_finite(&y));
        }
        for (mode, mname) in [(engine::devices::FilterMode::LowPass, "lp"), (engine::devices::FilterMode::HighPass, "hp"), (engine::devices::FilterMode::BandPass, "bp")] {
            let mut f = engine::devices::Filter::new(mode, 1000.0, 1.0);
            f.prepare(sr, 4096);
            let lanes = [(1u32, rnd_lane(n, 20.0, 20000.0, 3))];
            let y = run_with(&mut f, &x, sr, &Run { lanes: &lanes, ..Run::default() });
            let mut f2 = engine::devices::Filter::new(mode, 1000.0, 1.0);
            f2.prepare(sr, 4096);
            let z = run(&mut f2, &x, sr);
            println!("  engine test Filter {mname} res 1.0: random cutoff every frame {:>7.2} dBFS (finite {}); fixed 1 kHz {:>7.2} dBFS", d(peak(&y[0]) as f64), all_finite(&y), d(peak(&z[0]) as f64));
        }
    }

    println!("== NaN, infinity and huge samples in: is the output finite, and does the effect recover (last second of noise at -12 dBFS)");
    let n = 4 * 48000;
    let mut bad = noise(0.25, 21, n);
    for (k, v) in [(100usize, f32::NAN), (101, f32::INFINITY), (102, f32::NEG_INFINITY), (103, 1.0e30), (104, -3.0e38), (105, f32::MIN_POSITIVE / 4.0)] {
        bad[0][k] = v;
        bad[1][k + 300] = v;
    }
    let clean = noise(0.25, 21, n);
    for (name, ctor) in dsp::catalog() {
        let mut a = ctor();
        let y = prep_run(a.as_mut(), &bad, 48000.0);
        let mut b = ctor();
        let z = prep_run(b.as_mut(), &clean, 48000.0);
        let (ra, rb) = (rms(&y[0][n - 48000..]), rms(&z[0][n - 48000..]));
        let nonfinite = y[0].iter().chain(y[1].iter()).filter(|v| !v.is_finite()).count();
        println!("  {name:<12} non-finite samples out: {nonfinite:>6}; peak out {:>8.2} dBFS; last second {:>7.2} dBFS (same input without the bad samples: {:>7.2})", d(peak(&y[0]).max(peak(&y[1])) as f64), d(ra), d(rb));
    }
    {
        let mut devs: Vec<(&str, Box<dyn Device>)> = vec![
            ("engine Gain", Box::new(engine::devices::Gain::new(0.0))),
            ("engine Filter", Box::new(engine::devices::Filter::new(engine::devices::FilterMode::LowPass, 1000.0, 0.5))),
            ("engine Delay", Box::new(engine::devices::Delay::new(100.0, 0.5, 0.5))),
        ];
        for (name, dev) in devs.iter_mut() {
            dev.prepare(48000.0, 4096);
            let y = run(dev.as_mut(), &bad, 48000.0);
            let nonfinite = y[0].iter().chain(y[1].iter()).filter(|v| !v.is_finite()).count();
            let last_bad = y[0][n - 48000..].iter().filter(|v| !v.is_finite()).count();
            println!("  {name:<14} (test device, no input check) non-finite samples out: {nonfinite}; in the last second: {last_bad}");
        }
        // the engine's limiter, used by the limiter effect and the clipper behind the Fx input check
        let mut l = engine::limiter::Limiter::new(48000, -1.0);
        let mut bad_out = 0;
        let mut last = 0;
        for i in 0..n {
            let (a, b) = l.process(bad[0][i], bad[1][i]);
            if !a.is_finite() || !b.is_finite() {
                bad_out += 1;
                last = i;
            }
        }
        println!("  engine::limiter::Limiter fed directly: non-finite samples out: {bad_out}, the last at frame {last}");
    }

    println!("== denormals: 1 s of noise then 20 s of silence; subnormal samples in the output, level of the last second, time of the last silent second re the first (noise) second");
    let n = 21 * 48000;
    let mut x = silence(n);
    let nz = noise(0.5, 2, 48000);
    x[0][..48000].copy_from_slice(&nz[0]);
    x[1][..48000].copy_from_slice(&nz[1]);
    for (name, ctor) in dsp::catalog() {
        let mut a = ctor();
        a.prepare(48000.0, 4096);
        let first = [x[0][..48000].to_vec(), x[1][..48000].to_vec()];
        let t0 = std::time::Instant::now();
        let y0 = run(a.as_mut(), &first, 48000.0);
        let t_first = t0.elapsed().as_secs_f64();
        let mid = silence(19 * 48000);
        let ym = run(a.as_mut(), &mid, 48000.0);
        let last = silence(48000);
        let t1 = std::time::Instant::now();
        let yl = run(a.as_mut(), &last, 48000.0);
        let t_last = t1.elapsed().as_secs_f64();
        let sub = y0[0].iter().chain(ym[0].iter()).chain(yl[0].iter()).chain(ym[1].iter()).chain(yl[1].iter()).filter(|v| v.is_subnormal()).count();
        println!("  {name:<12} subnormal out: {sub:>6}; last second peak {:>8.1} dBFS; time ratio {:.2}", d(peak(&yl[0]).max(peak(&yl[1])) as f64), t_last / t_first.max(1e-9));
    }
}
