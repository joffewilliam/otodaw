//! Compressor, gate, limiter and clipper: static curves, timing, ceiling, latency, aliasing.

use dsp::dynamics::comp_curve;
use dsp::testutil::*;
use dsp::{Clipper, Compressor, Gate, LimiterFx, Saturation};
use engine::device::{Device, Tail};

const SR: f64 = 48000.0;

fn dc(level: f32, n: usize) -> [Vec<f32>; 2] {
    [vec![level; n], vec![level; n]]
}

#[test]
fn compressor_static_curve_matches_the_formula() {
    // a steady 1 kHz sine, slow release: the gain reduction settles at the curve value for the
    // sine's peak level
    for (knee, ratio) in [(0.0f64, 4.0f64), (6.0, 4.0), (12.0, 8.0), (24.0, 2.0)] {
        for peak_db in [-50.0f32, -30.0, -24.0, -20.0, -15.0, -10.0, -3.0] {
            let mut c = Compressor::new().with(&[("threshold", -20.0), ("ratio", ratio), ("knee", knee), ("attack", 0.1), ("release", 2000.0)]);
            c.prepare(SR, 4096);
            let a = 10f32.powf(peak_db / 20.0);
            let n = (SR * 1.5) as usize;
            let x = sine(1000.0, a, SR, n);
            let y = run(&mut c, &x, SR);
            let got = db(peak(&y[0][n / 2..]) as f64) - db(peak(&x[0][n / 2..]) as f64);
            let want = comp_curve(peak_db + 20.0, ratio as f32, knee as f32) as f64;
            // a sine's instantaneous level swings under its peak, so the settled reduction sits
            // a little under the curve at the peak: allow 0.6 dB
            assert!((got - want).abs() < 0.6, "knee {knee} ratio {ratio} peak {peak_db}: got {got:.2} want {want:.2}");
        }
    }
}

#[test]
fn compressor_timing_is_the_time_constant() {
    // DC steps are exact: the output / input ratio is the gain. A step from quiet to -6 dB,
    // threshold -26, ratio 4: final reduction -15 dB, 63.2% of it at `attack` ms. The step comes
    // after 0.1 s of quiet: the compressor starts at the gain reduction of its first frame.
    for (att, rel) in [(5.0f64, 100.0f64), (1.0, 20.0), (20.0, 500.0)] {
        let mut c = Compressor::new().with(&[("threshold", -26.0), ("ratio", 4.0), ("knee", 0.0), ("attack", att), ("release", rel), ("lookahead", 0.0)]);
        c.prepare(SR, 4096);
        let n_lead = (SR * 0.1) as usize;
        let n_hold = n_lead + (SR * 3.0) as usize;
        let mut x = dc(0.001, n_lead);
        let loud = dc(0.5, n_hold - n_lead);
        let quiet = dc(0.001, (SR * 3.0) as usize);
        for c in 0..2 {
            x[c].extend_from_slice(&loud[c]);
            x[c].extend_from_slice(&quiet[c]);
        }
        let y = run(&mut c, &x, SR);
        let gain_db = |i: usize, lvl: f32| db((y[0][i] / lvl) as f64);
        assert!(gain_db(n_lead - 1, 0.001).abs() < 1e-4, "no reduction before the step");
        // attack: first frame where the gain passes 63.2% of -15 dB
        let target = -15.0 * 0.632;
        let i = (n_lead..n_hold).find(|&i| gain_db(i, 0.5) <= target).unwrap();
        let t_att = (i - n_lead) as f64 / SR * 1000.0;
        assert!((t_att - att).abs() < att * 0.1 + 0.05, "attack {att} ms measured {t_att:.2} ms");
        // settled value
        assert!((gain_db(n_hold - 1, 0.5) + 15.0).abs() < 0.05);
        // release: after the drop the reduction falls from -15 dB to 0; 63.2% recovered at `rel`
        let j = (n_hold..x[0].len()).find(|&j| gain_db(j, 0.001) >= -15.0 * (1.0 - 0.632)).unwrap();
        let t_rel = (j - n_hold) as f64 / SR * 1000.0;
        assert!((t_rel - rel).abs() < rel * 0.1 + 0.05, "release {rel} ms measured {t_rel:.2} ms");
    }
}

#[test]
fn compressor_starts_at_the_curve_like_python() {
    // a loud DC from the first frame: the Python compressor starts its smoothing at the first
    // block's gain reduction, so ours starts at the curve, with and without look-ahead, and again
    // after a reset
    for la in [0.0, 1.0, 5.0] {
        let mut c = Compressor::new().with(&[("threshold", -26.0), ("ratio", 4.0), ("knee", 0.0), ("attack", 20.0), ("release", 100.0), ("lookahead", la)]);
        c.prepare(SR, 4096);
        let lat = c.latency() as usize;
        let x = dc(0.5, 4000);
        let want = comp_curve(20.0 * 0.5f32.log10() + 26.0, 4.0, 0.0) as f64;
        for round in 0..2 {
            let y = run(&mut c, &x, SR);
            for i in [lat, lat + 1, lat + 100] {
                let g = db((y[0][i] / 0.5) as f64);
                assert!((g - want).abs() < 0.001, "lookahead {la} ms, round {round}, frame {i}: gain {g:.3} dB");
            }
            c.reset();
        }
    }
}

#[test]
fn compressor_rms_reads_a_sine_3_db_under_its_peak() {
    let a = 10f32.powf(-10.0 / 20.0);
    let n = (SR * 1.5) as usize;
    let x = sine(1000.0, a, SR, n);
    let mk = |detect: f64| {
        let mut c = Compressor::new().with(&[("threshold", -30.0), ("ratio", 4.0), ("knee", 0.0), ("attack", 0.1), ("release", 2000.0), ("detect", detect)]);
        c.prepare(SR, 4096);
        let y = run(&mut c, &x, SR);
        db(peak(&y[0][n / 2..]) as f64) - db(peak(&x[0][n / 2..]) as f64)
    };
    let (pk, rm) = (mk(0.0), mk(1.0));
    let want_pk = comp_curve(-10.0 + 30.0, 4.0, 0.0) as f64;
    let want_rm = comp_curve(-10.0 - 3.01 + 30.0, 4.0, 0.0) as f64;
    assert!((pk - want_pk).abs() < 0.6, "peak {pk} want {want_pk}");
    assert!((rm - want_rm).abs() < 0.6, "rms {rm} want {want_rm}");
}

#[test]
fn compressor_sidechain_makes_the_key_drive_the_gain() {
    let mut c = Compressor::new().with(&[("threshold", -20.0), ("ratio", 10.0), ("attack", 0.5), ("release", 50.0)]);
    assert!(c.info().sidechain);
    c.prepare(SR, 4096);
    let n = SR as usize;
    let quiet = sine(440.0, 0.05, SR, n); // -26 dBFS: under the threshold
    let key = sine(100.0, 0.9, SR, n);
    let plain = run(&mut c, &quiet, SR);
    c.reset();
    let keyed = run_with(&mut c, &quiet, SR, &Run { sidechain: Some(&key), ..Run::default() });
    let a = rms(&plain[0][n / 2..]);
    let b = rms(&keyed[0][n / 2..]);
    assert!((db(a / rms(&quiet[0][n / 2..]))).abs() < 0.1, "unkeyed changed the level");
    assert!(db(b / a) < -10.0, "keyed reduction only {} dB", db(b / a));
}

#[test]
fn compressor_lookahead_is_latency_and_delays_the_audio() {
    let mut c = Compressor::new().with(&[("lookahead", 5.0), ("threshold", 0.0), ("ratio", 1.0)]);
    c.prepare(SR, 4096);
    let lat = c.latency() as usize;
    assert_eq!(lat, 240);
    assert_eq!(c.tail(), Tail::Frames(240));
    let x = impulse(2000, 500, 0.5);
    let y = run(&mut c, &x, SR);
    let at = y[0].iter().position(|v| v.abs() > 0.1).unwrap();
    assert_eq!(at, 500 + lat);
    // with 0 ms there is no latency; the default is 1 ms, as the Python compressor reads each block before it applies the gain
    let c0 = Compressor::new().with(&[("lookahead", 0.0)]);
    assert_eq!(c0.latency(), 0);
    let mut cd = Compressor::new();
    cd.prepare(SR, 4096);
    assert_eq!(cd.latency(), 48);
}

#[test]
fn compressor_lookahead_catches_the_peak() {
    // a hard onset: without look-ahead the first milliseconds pass; with 5 ms look-ahead and a
    // 1 ms attack the gain is down before the onset arrives at the output
    let n = 4800;
    let mut x = silence(n);
    for i in 2400..n {
        x[0][i] = 0.9 * (2.0 * std::f32::consts::PI * 200.0 * i as f32 / SR as f32).sin();
        x[1][i] = x[0][i];
    }
    let settings = [("threshold", -30.0), ("ratio", 20.0), ("knee", 0.0), ("attack", 1.0), ("release", 100.0), ("lookahead", 0.0)];
    let mut a = Compressor::new().with(&settings);
    a.prepare(SR, 4096);
    let ya = run(&mut a, &x, SR);
    let mut b = Compressor::new().with(&settings).with(&[("lookahead", 5.0)]);
    b.prepare(SR, 4096);
    let yb = run(&mut b, &x, SR);
    let lat = b.latency() as usize;
    let first = |y: &[f32], from: usize| y[from..from + 1000].iter().fold(0f32, |m, v| m.max(v.abs()));
    let pa = first(&ya[0], 2400);
    let pb = first(&yb[0], 2400 + lat);
    assert!(pb < pa * 0.7, "first 20 ms peak: without {pa}, with look-ahead {pb}");
}

#[test]
fn compressor_mix_and_makeup() {
    let x = noise(0.5, 1, 20000);
    let mut c = Compressor::new().with(&[("mix", 0.0), ("threshold", -40.0), ("ratio", 20.0), ("lookahead", 0.0)]);
    c.prepare(SR, 4096);
    let y = run(&mut c, &x, SR);
    assert_eq!(y[0], x[0]);
    let mut c = Compressor::new().with(&[("threshold", 0.0), ("ratio", 1.0), ("makeup", 3.0), ("lookahead", 0.0)]);
    c.prepare(SR, 4096);
    let y = run(&mut c, &x, SR);
    let g = db(rms(&y[0]) / rms(&x[0]));
    assert!((g - 3.0).abs() < 0.01, "{g}");
}

#[test]
fn gate_opens_and_closes_at_the_threshold() {
    let n = (SR * 2.0) as usize;
    // 0.5 s loud (-6 dB), 0.5 s quiet (-60 dB), 0.5 s loud, 0.5 s silence
    let mut x = silence(n);
    let q = SR as usize / 2;
    for i in 0..n {
        let lvl = match i / q {
            0 | 2 => 0.5,
            1 => 0.001,
            _ => 0.0,
        };
        x[0][i] = lvl * (2.0 * std::f32::consts::PI * 300.0 * i as f32 / SR as f32).sin();
        x[1][i] = x[0][i];
    }
    let mut g = Gate::new().with(&[("threshold", -40.0), ("release", 20.0), ("floor", -80.0)]);
    g.prepare(SR, 4096);
    let y = run(&mut g, &x, SR);
    let seg = |a: usize, b: usize| db(rms(&y[0][a..b]) / rms(&x[0][a..b]).max(1e-9));
    assert!(seg(q / 2, q).abs() < 0.2, "open passes the signal: {}", seg(q / 2, q));
    assert!(seg(q + q / 2, 2 * q) < -60.0, "quiet part is gated: {}", seg(q + q / 2, 2 * q));
    assert!(seg(2 * q + q / 2, 3 * q).abs() < 0.2, "reopens");
}

#[test]
fn gate_timing_attack_hold_release() {
    // DC steps: output / input = gain. Floor -40 dB so the closed gain is measurable.
    let mut g = Gate::new().with(&[("threshold", -30.0), ("attack", 2.0), ("hold", 50.0), ("release", 40.0), ("floor", -40.0), ("hysteresis", 3.0)]);
    g.prepare(SR, 4096);
    let a = (SR * 0.5) as usize;
    let mut x = dc(0.0, a); // closed first (input 0 keeps the gate closed; gain settles on the floor)
    x[0].extend(vec![0.5; a]);
    x[1].extend(vec![0.5; a]);
    x[0].extend(vec![0.0001; a]); // below threshold -> closes after hold
    x[1].extend(vec![0.0001; a]);
    // gain is only observable with a nonzero input: use a small constant under the threshold
    // mixed in by the input itself, so measure on the third part only
    let y = run(&mut g, &x, SR);
    // second part: open; first output sample after the onset is attenuated, then rises with a 2 ms time constant
    let gain = |i: usize, lvl: f32| (y[0][i] / lvl) as f64;
    let floor = 0.01;
    // attack: gain goes from floor to 1; 63.2% of the way at ~2 ms
    let i = (a..2 * a).find(|&i| gain(i, 0.5) >= floor + (1.0 - floor) * 0.632).unwrap();
    let t_att = (i - a) as f64 / SR * 1000.0;
    assert!((t_att - 2.0).abs() < 0.3, "attack {t_att} ms");
    // hold: after the input drops, the gate stays open for ~50 ms, then closes with the 40 ms release
    let b = 2 * a;
    assert!(gain(b + (0.04 * SR) as usize, 0.0001) > 0.95, "still open at 40 ms");
    let j = (b..3 * a).find(|&j| gain(j, 0.0001) <= 1.0 - (1.0 - floor) * 0.632).unwrap();
    let t = (j - b) as f64 / SR * 1000.0;
    assert!((t - 90.0).abs() < 5.0, "hold + release to 63%: {t} ms (want 50 + 40)");
}

#[test]
fn limiter_never_passes_the_ceiling_in_true_peak() {
    let sr = 48000.0;
    for ceiling in [-1.0f64, -0.3, -6.0] {
        let mut l = LimiterFx::new().with(&[("ceiling", ceiling), ("gain", 12.0)]);
        l.prepare(sr, 4096);
        let lat = l.latency() as usize;
        assert!(lat > 0);
        let n = sr as usize * 2;
        for (name, x) in [
            ("noise", noise(1.0, 3, n)),
            ("sine", sine(997.0, 0.9, sr, n)),
            ("intersample", {
                // fs/4 at 45 degrees: samples reach 0.707 A, the true peak is A
                let v: Vec<f32> = (0..n).map(|i| (1.4 * (std::f64::consts::FRAC_PI_2 * i as f64 + std::f64::consts::FRAC_PI_4).sin()) as f32).collect();
                [v.clone(), v]
            }),
        ] {
            l.reset();
            let y = run(&mut l, &x, sr);
            let tp = db(true_peak(&y) as f64);
            assert!(tp <= ceiling + 0.01, "{name} at ceiling {ceiling}: true peak {tp:.3} dBTP");
            // it does limit close to the ceiling when asked to
            assert!(tp > ceiling - 1.0, "{name} at ceiling {ceiling}: only {tp:.3} dBTP (over-limiting)");
        }
        let _ = lat;
    }
}

#[test]
fn limiter_leaves_quiet_signals_alone_and_reports_its_latency() {
    let mut l = LimiterFx::new();
    l.prepare(SR, 4096);
    let lat = l.latency() as usize;
    let n = SR as usize;
    let x = sine(440.0, 0.1, SR, n);
    let y = run(&mut l, &x, SR);
    let mut err = 0f64;
    for i in lat + 100..n {
        err = err.max((y[0][i] - x[0][i - lat]).abs() as f64);
    }
    assert!(err < 1e-5, "{err}");
    assert_eq!(l.tail(), Tail::Frames(lat as u64));
}

#[test]
fn limiter_ceiling_move_is_smooth() {
    let mut l = LimiterFx::new();
    l.prepare(SR, 4096);
    let n = SR as usize;
    let x = sine(200.0, 0.1, SR, n);
    let o = Run { sets: &[(n / 2, 1, -24.0)], ..Run::default() };
    let y = run_with(&mut l, &x, SR, &o);
    // the sine's step at 200 Hz, 0.1: 0.0026; a 24 dB drop over 10 ms must stay close to it
    assert!(max_step(&y[0]) < 0.0027, "{}", max_step(&y[0]));
}

#[test]
fn clipper_holds_the_ceiling() {
    let mut c = Clipper::new().with(&[("drive", 24.0), ("ceiling", -6.0)]);
    c.prepare(SR, 4096);
    let n = SR as usize;
    let x = sine(1000.0, 0.5, SR, n);
    let y = run(&mut c, &x, SR);
    let lat = c.latency() as usize;
    let pk = db(peak(&y[0][lat + 200..]) as f64);
    let tp = db(true_peak(&y) as f64);
    println!("clip 24 dB drive, ceiling -6: sample peak {pk:.2} dB, true peak {tp:.2} dB, latency {lat}");
    // the ceiling holds in the oversampled signal; the down-sampling filter rings up to about 1.2 dB over it
    assert!(pk < -6.0 + 1.2, "sample peak {pk}");
    assert!(pk > -6.0 - 0.1);
    assert!(tp < -6.0 + 1.3, "true peak {tp}");
    // below the ceiling it is transparent
    let mut c = Clipper::new().with(&[("drive", 0.0), ("ceiling", -0.1)]);
    c.prepare(SR, 4096);
    let x = sine(1000.0, 0.3, SR, n);
    let y = run(&mut c, &x, SR);
    let mut err = 0f64;
    for i in lat + 200..n {
        err = err.max((y[0][i] - x[0][i - lat]).abs() as f64);
    }
    assert!(err < 2e-4, "{err}");
}

#[test]
fn clipper_aliasing_is_far_below_a_plain_clip() {
    // 9 kHz sine hard-clipped: the 5th harmonic (45 kHz) folds to 3 kHz at 48 kHz. Measure it.
    let mut c = Clipper::new().with(&[("drive", 12.0), ("ceiling", -6.0)]);
    c.prepare(SR, 8192);
    let n = 16384;
    let x = sine(9000.0, 0.5, SR, n);
    let y = run(&mut c, &x, SR);
    let cl = db(10f64.powf(-6.0 / 20.0));
    let _ = cl;
    let plain: Vec<f32> = x[0].iter().map(|v| (v * 3.98).clamp(-0.5, 0.5)).collect();
    let a_plain = tone_amp(&plain[1000..], 3000.0, SR);
    let a_ours = tone_amp(&y[0][1000..], 3000.0, SR);
    println!("alias at 3 kHz: plain {:.1} dB, ours {:.1} dB", db(a_plain), db(a_ours));
    assert!(a_ours < a_plain * 0.1, "plain {a_plain} ours {a_ours}");
}

#[test]
fn clipper_soft_blend_and_trim() {
    let n = SR as usize;
    let x = sine(500.0, 1.0, SR, n);
    let mut hard = Clipper::new().with(&[("drive", 12.0), ("ceiling", -6.0)]);
    let mut soft = Clipper::new().with(&[("drive", 12.0), ("ceiling", -6.0), ("soft", 1.0)]);
    hard.prepare(SR, 4096);
    soft.prepare(SR, 4096);
    let yh = run(&mut hard, &x, SR);
    let ys = run(&mut soft, &x, SR);
    let h = thd_n_db(&yh[0][n / 2..], 500.0, SR);
    let s = thd_n_db(&ys[0][n / 2..], 500.0, SR);
    println!("clip 12 dB: hard thd {h:.1} dB, soft {s:.1} dB");
    assert!(s < h, "soft {s} should have less distortion than hard {h}");
    let mut t = Clipper::new().with(&[("trim", -12.0)]);
    t.prepare(SR, 4096);
    let x2 = sine(500.0, 0.1, SR, n);
    let y2 = run(&mut t, &x2, SR);
    let g = db(rms(&y2[0][n / 2..]) / rms(&x2[0][n / 2..]));
    assert!((g + 12.0).abs() < 0.05, "{g}");
}

#[test]
fn saturation_level_matches_and_distorts() {
    let n = (SR * 2.0) as usize;
    let x = sine(440.0, 10f32.powf(-12.0 / 20.0) * 1.414, SR, n);
    for curve in [0.0, 1.0, 2.0] {
        let mut s = Saturation::new().with(&[("drive", 12.0), ("curve", curve)]);
        s.prepare(SR, 4096);
        let lat = s.latency() as usize;
        assert!(lat > 0);
        let y = run(&mut s, &x, SR);
        let g = db(rms(&y[0][n * 3 / 4..]) / rms(&x[0][n * 3 / 4..]));
        let thd = thd_n_db(&y[0][n * 3 / 4..], 440.0, SR);
        println!("sat curve {curve} drive 12: level change {g:.2} dB, thd+n {thd:.1} dB");
        assert!(g.abs() < 1.0, "curve {curve}: level changed {g}");
        assert!(thd > -60.0 && thd < -5.0, "curve {curve}: thd {thd}");
    }
    // without level match and with trim it is the Python `drive`
    let mut d = Saturation::new().with(&[("drive", 24.0), ("level_match", 0.0)]);
    d.prepare(SR, 4096);
    let y = run(&mut d, &x, SR);
    let g = db(rms(&y[0][n * 3 / 4..]) / rms(&x[0][n * 3 / 4..]));
    assert!(g > 5.0, "unmatched drive adds level: {g}");
}

#[test]
fn saturation_tube_has_no_dc() {
    let n = (SR * 2.0) as usize;
    let x = sine(200.0, 0.3, SR, n);
    let mut s = Saturation::new().with(&[("drive", 18.0), ("curve", 2.0), ("level_match", 0.0)]);
    s.prepare(SR, 4096);
    let y = run(&mut s, &x, SR);
    let mean: f64 = y[0][n / 2..].iter().map(|&v| v as f64).sum::<f64>() / (n / 2) as f64;
    assert!(mean.abs() < 0.003, "DC {mean}");
    // asymmetric: even harmonic present
    let h2 = tone_amp(&y[0][n / 2..], 400.0, SR);
    let h3 = tone_amp(&y[0][n / 2..], 600.0, SR);
    assert!(h2 > 0.01 && h3 > 0.01, "h2 {h2} h3 {h3}");
}

fn tp_signals(n: usize) -> Vec<(&'static str, [Vec<f32>; 2])> {
    vec![
        ("sine", sine(997.0, 0.9, SR, n)),
        ("high sine", sine(7919.0, 0.9, SR, n)),
        ("noise", noise(1.0, 5, n)),
        ("intersample", {
            // fs/4 at 45 degrees: the samples reach 0.707 A, the true peak is A
            let v: Vec<f32> = (0..n).map(|i| (1.4 * (std::f64::consts::FRAC_PI_2 * i as f64 + std::f64::consts::FRAC_PI_4).sin()) as f32).collect();
            [v.clone(), v]
        }),
    ]
}

#[test]
fn clipper_true_peak_mode_holds_the_ceiling() {
    let n = SR as usize;
    let mut worst_off = f64::MIN;
    let mut worst_on = f64::MIN;
    let mut cases = 0;
    for ceiling in [-0.1f64, -1.0, -6.0] {
        for drive in [0.0f64, 6.0, 24.0] {
            for soft in [0.0f64, 1.0] {
                for (name, x) in tp_signals(n) {
                    let mut plain = 0.0;
                    for tp in [0.0, 1.0] {
                        let mut c = Clipper::new().with(&[("drive", drive), ("ceiling", ceiling), ("soft", soft), ("true_peak", tp)]);
                        c.prepare(SR, 4096);
                        let y = run(&mut c, &x, SR);
                        // away from the two ends, where the cut-off signal would ring in the meter
                        let over = db(true_peak_between(&y, 2000, n - 2000) as f64) - ceiling;
                        if tp == 0.0 {
                            plain = over;
                            worst_off = worst_off.max(over);
                        } else {
                            cases += 1;
                            worst_on = worst_on.max(over);
                            assert!(over < 0.05, "{name} drive {drive} soft {soft} ceiling {ceiling}: true peak {over:+.3} dB over (plain: {plain:+.3})");
                        }
                    }
                }
            }
        }
    }
    println!("clip true peak over the ceiling, worst of {cases} cases: plain {worst_off:+.2} dB, true_peak mode {worst_on:+.3} dB");
    // the plain mode does pass the ceiling on some of these, or the test proves nothing
    assert!(worst_off > 0.5, "{worst_off}");
}

#[test]
fn clipper_true_peak_mode_keeps_the_level_and_the_latency() {
    let n = SR as usize;
    // Music-like: three tones that clip a little at the peaks of their sum. The limiter only
    // takes the overshoot that the down-sampling filter leaves, so the level hardly moves.
    let tones = |i: usize| -> f32 {
        let t = i as f64 / SR;
        let w = 2.0 * std::f64::consts::PI;
        (0.45 * (w * 110.0 * t).sin() + 0.3 * (w * 440.0 * t).sin() + 0.2 * (w * 2300.0 * t).sin()) as f32
    };
    let v: Vec<f32> = (0..n).map(tones).collect();
    let x = [v.clone(), v];
    for (label, sig, bound) in [("tones", &x, 0.5), ("white noise", &noise(0.7, 8, n), 6.0)] {
        let mut a = Clipper::new().with(&[("drive", 6.0), ("ceiling", -3.0)]);
        let mut b = Clipper::new().with(&[("drive", 6.0), ("ceiling", -3.0), ("true_peak", 1.0)]);
        a.prepare(SR, 4096);
        b.prepare(SR, 4096);
        assert_eq!(a.latency(), b.latency());
        let (ya, yb) = (run(&mut a, sig, SR), run(&mut b, sig, SR));
        let d = db(rms(&yb[0][4800..]) / rms(&ya[0][4800..]));
        println!("true_peak on against off, 6 dB drive {label}: level {d:+.3} dB, latency {}", a.latency());
        assert!(d.abs() < bound, "{label}: {d}");
    }
    // below the ceiling both are the input, delayed by the latency
    let q = sine(500.0, 0.2, SR, n);
    let mut c = Clipper::new().with(&[("true_peak", 1.0)]);
    c.prepare(SR, 4096);
    let y = run(&mut c, &q, SR);
    let lat = c.latency() as usize;
    let err = (lat + 300..n).map(|i| (y[0][i] - q[0][i - lat]).abs()).fold(0f32, f32::max);
    assert!(err < 2e-4, "{err}");
}

#[test]
fn clipper_true_peak_switch_does_not_click() {
    let n = SR as usize;
    // a loud clipped sine; the mode goes on one second in and off again at two
    let x = sine(300.0, 0.8, SR, 3 * n);
    let mut c = Clipper::new().with(&[("drive", 12.0), ("ceiling", -3.0)]);
    c.prepare(SR, 4096);
    let tp_id = Clipper::id_of("true_peak").unwrap();
    let o = Run { sets: &[(n, tp_id, 1.0), (2 * n, tp_id, 0.0)], ..Run::default() };
    let y = run_with(&mut c, &x, SR, &o);
    let mut base = Clipper::new().with(&[("drive", 12.0), ("ceiling", -3.0)]);
    base.prepare(SR, 4096);
    let yb = run(&mut base, &x, SR);
    // the clipped sine's own largest step, away from the switches
    let own = max_step(&yb[0][n / 2..n - 2000]);
    for (name, from, to) in [("on", n - 200, n + 500), ("off", 2 * n - 200, 2 * n + 500)] {
        let st = max_step(&y[0][from..to]);
        println!("true_peak switch {name}: largest step {st:.4}, signal's own {own:.4}");
        assert!(st < own * 1.5, "{name}: {st} against {own}");
    }
}
