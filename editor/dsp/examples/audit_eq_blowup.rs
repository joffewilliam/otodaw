//! AUDIT (temporary, untracked): how fast an automated EQ frequency (or phaser centre) has to move
//! before the output grows without bound, and whether the effect recovers afterwards.
//!
//!     cargo run -p music-dsp --example audit_eq_blowup

use dsp::testutil::*;

const SR: f64 = 48000.0;

fn d(x: f64) -> f64 {
    20.0 * x.max(1e-15).log10()
}

fn rnd_hold(n: usize, lo: f32, hi: f32, hold: usize, seed: u32) -> Vec<f32> {
    let mut r = dsp::common::Rng::new(seed);
    let mut v = lo;
    (0..n)
        .map(|i| {
            if i % hold == 0 {
                v = lo * (hi / lo).powf(0.5 * (r.next_f32() + 1.0));
            }
            v
        })
        .collect()
}

fn tri(n: usize, lo: f32, hi: f32, hz: f64) -> Vec<f32> {
    (0..n)
        .map(|i| {
            let p = (i as f64 * hz / SR).fract();
            let t = if p < 0.5 { 2.0 * p } else { 2.0 - 2.0 * p };
            lo * (hi / lo).powf(t as f32)
        })
        .collect()
}

fn square(n: usize, lo: f32, hi: f32, hold: usize) -> Vec<f32> {
    (0..n).map(|i| if (i / hold) % 2 == 0 { lo } else { hi }).collect()
}

fn go(label: &str, name: &str, set: &[(&str, f64)], id: u32, lane: Vec<f32>) {
    let n = lane.len();
    let x = noise(0.5, 11, n);
    let mut e = dsp::make(name, set).unwrap();
    e.prepare(SR, 4096);
    let lanes = [(id, lane)];
    let y = run_with(e.as_mut(), &x, SR, &Run { lanes: &lanes, ..Run::default() });
    let bad = y[0].iter().filter(|v| !v.is_finite()).count();
    // then one more second with the parameter held still
    let x2 = noise(0.5, 12, 96000);
    let hold = [(id, vec![1000.0f32; 96000])];
    let y2 = run_with(e.as_mut(), &x2, SR, &Run { lanes: &hold, ..Run::default() });
    let bad2 = y2[0][48000..].iter().filter(|v| !v.is_finite()).count();
    let pk = y[0].iter().filter(|v| v.is_finite()).fold(0f32, |m, v| m.max(v.abs()));
    println!("  {label:<64} peak {:>8.1} dBFS, non-finite {bad:>6}; afterwards (parameter still): non-finite {bad2}, level {:.1} dBFS", d(pk as f64), d(rms(&y2[0][48000..])));
}

fn main() {
    let n = 4 * 48000;
    println!("== eq band 1 bell +18 dB Q 10, noise at -6 dBFS peak in, `freq` automated by a lane");
    let bell: &[(&str, f64)] = &[("gain", 18.0), ("q", 10.0)];
    for hold in [1usize, 2, 4, 8, 16, 64, 256, 2400] {
        go(&format!("random 20 Hz..20 kHz, new value every {hold} frames"), "eq", bell, 1, rnd_hold(n, 20.0, 20000.0, hold, 3));
    }
    for hz in [1.0, 10.0, 100.0, 1000.0, 5000.0] {
        go(&format!("triangle sweep 20 Hz..20 kHz at {hz} Hz"), "eq", bell, 1, tri(n, 20.0, 20000.0, hz));
    }
    for hold in [1usize, 4, 24, 480] {
        go(&format!("square 100 Hz / 10 kHz, {hold} frames each"), "eq", bell, 1, square(n, 100.0, 10000.0, hold));
    }
    for hold in [1usize, 8, 64] {
        go(&format!("random 200 Hz..5 kHz, every {hold} frames"), "eq", bell, 1, rnd_hold(n, 200.0, 5000.0, hold, 3));
    }
    println!("== eq band 1 bell +6 dB Q 0.7 (a mild setting)");
    let mild: &[(&str, f64)] = &[("gain", 6.0), ("q", 0.7071)];
    for hold in [1usize, 8, 64] {
        go(&format!("random 20 Hz..20 kHz, every {hold} frames"), "eq", mild, 1, rnd_hold(n, 20.0, 20000.0, hold, 3));
    }
    println!("== eq band 1 lowcut 48 dB/oct");
    let lc: &[(&str, f64)] = &[("mode", 0.0), ("slope", 48.0)];
    for hold in [1usize, 8, 64, 2400] {
        go(&format!("random 20 Hz..20 kHz, every {hold} frames"), "eq", lc, 1, rnd_hold(n, 20.0, 20000.0, hold, 3));
    }
    for hz in [10.0, 100.0, 1000.0] {
        go(&format!("triangle sweep 20 Hz..20 kHz at {hz} Hz"), "eq", lc, 1, tri(n, 20.0, 20000.0, hz));
    }
    println!("== eq band 1 lowcut 12 dB/oct");
    let lc12: &[(&str, f64)] = &[("mode", 0.0), ("slope", 12.0)];
    for hold in [1usize, 8] {
        go(&format!("random 20 Hz..20 kHz, every {hold} frames"), "eq", lc12, 1, rnd_hold(n, 20.0, 20000.0, hold, 3));
    }
    println!("== phaser feedback 0.9, 12 stages, mix 1, `center` automated by a lane");
    let ph: &[(&str, f64)] = &[("feedback", 0.9), ("stages", 12.0), ("mix", 1.0)];
    for hold in [1usize, 4, 16, 64, 2400] {
        go(&format!("random 100 Hz..8 kHz, every {hold} frames"), "phaser", ph, 2, rnd_hold(n, 100.0, 8000.0, hold, 5));
    }
    for hz in [10.0, 100.0, 1000.0] {
        go(&format!("triangle sweep 100 Hz..8 kHz at {hz} Hz"), "phaser", ph, 2, tri(n, 100.0, 8000.0, hz));
    }
    println!("== phaser default feedback 0.3, 4 stages");
    for hold in [1usize, 16] {
        go(&format!("random 100 Hz..8 kHz, every {hold} frames"), "phaser", &[("mix", 1.0)], 2, rnd_hold(n, 100.0, 8000.0, hold, 5));
    }
    println!("== phaser's own LFO at its fastest (rate 5, depth 1), feedback 0.9, 12 stages, no automation");
    {
        let x = noise(0.5, 11, n);
        for fb in [0.9, -0.9] {
            let mut p = dsp::make("phaser", &[("feedback", fb), ("stages", 12.0), ("mix", 1.0), ("rate", 5.0), ("depth", 1.0)]).unwrap();
            let y = prep_run(p.as_mut(), &x, SR);
            println!("  feedback {fb}: peak {:.1} dBFS, finite {}", d(peak(&y[0]) as f64), all_finite(&y));
        }
    }
    println!("== filter (svf and ladder) and multiband crossover for comparison: random every frame");
    go("filter svf lp24 res 0.4, cutoff random 20 Hz..20 kHz every frame", "filter", &[("type", 1.0), ("res", 0.4)], 1, rnd_hold(n, 20.0, 20000.0, 1, 3));
    go("filter ladder lp res 0.4, cutoff random every frame", "filter", &[("res", 0.4)], 1, rnd_hold(n, 20.0, 20000.0, 1, 3));
    go("multiband cross1 random 20 Hz..20 kHz every frame", "multiband", &[], 1, rnd_hold(n, 20.0, 20000.0, 1, 3));
    go("ott low random 40..500 Hz every frame", "ott", &[], 2, rnd_hold(n, 40.0, 500.0, 1, 3));
    go("width above random 50..2000 Hz every frame", "width", &[], 1, rnd_hold(n, 50.0, 2000.0, 1, 3));
    go("tape rolloff random 1 kHz..20 kHz every frame", "tape", &[], 4, rnd_hold(n, 1000.0, 20000.0, 1, 3));
    go("vocoder low random 50..500 Hz every frame", "vocoder", &[], 1, rnd_hold(n, 50.0, 500.0, 1, 3));
    go("comp sc_hp random 20..1000 Hz every frame", "comp", &[], 9, rnd_hold(n, 20.0, 1000.0, 1, 3));
}
