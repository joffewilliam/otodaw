//! Chorus, flanger, phaser, width, utility, bitcrush, multiband (ott) and pitch shift.

use dsp::testutil::*;
use dsp::{BitcrushFx, ChorusFx, FlangerFx, MultibandFx, PhaserFx, PitchShiftFx, UtilityFx, WidthFx};
use engine::device::Device;

const SR: f64 = 48000.0;

/// Frequency of a steady tone from positive-going zero crossings (first to last).
fn frequency(x: &[f32], sr: f64) -> f64 {
    let mut z = vec![];
    for i in 1..x.len() {
        if x[i - 1] < 0.0 && x[i] >= 0.0 {
            z.push(i as f64 - 1.0 + (-x[i - 1] / (x[i] - x[i - 1])) as f64);
        }
    }
    (z.len() - 1) as f64 * sr / (z[z.len() - 1] - z[0])
}

fn run_fresh(dev: &mut dyn Device, x: &[Vec<f32>; 2]) -> [Vec<f32>; 2] {
    dev.prepare(SR, 4096);
    run(dev, x, SR)
}

// ----------------------------------------------------------------------------- modulation

#[test]
fn modulation_effects_pass_dry_at_zero_mix_and_keep_the_level() {
    let x = noise(0.3, 5, (SR * 1.0) as usize);
    let mut c = ChorusFx::new().with(&[("mix", 0.0)]);
    let mut f = FlangerFx::new().with(&[("mix", 0.0)]);
    let mut p = PhaserFx::new().with(&[("mix", 0.0)]);
    for (n, d) in [("chorus", &mut c as &mut dyn Device), ("flanger", &mut f), ("phaser", &mut p)] {
        let y = run_fresh(d, &x);
        let diff = x[0].iter().zip(&y[0]).fold(0f32, |m, (a, b)| m.max((a - b).abs()));
        assert!(diff < 1e-6, "{n} at mix 0 differs by {diff}");
    }
    // at the default settings the level stays within 3 dB of the input (white noise)
    for (n, mut d) in [("chorus", Box::new(ChorusFx::new()) as Box<dyn Device>), ("flanger", Box::new(FlangerFx::new())), ("phaser", Box::new(PhaserFx::new()))] {
        let y = run_fresh(d.as_mut(), &x);
        let dl = db(rms(&y[0][4800..]) / rms(&x[0][4800..]));
        println!("{n} default level change {dl:.2} dB");
        assert!(dl.abs() < 3.0, "{n} {dl}");
    }
}

#[test]
fn chorus_delays_the_wet_signal_by_the_set_time() {
    // depth 0: a fixed delay, an impulse comes back `delay` ms later
    let mut c = ChorusFx::new().with(&[("depth", 0.0), ("delay", 10.0), ("mix", 0.5), ("feedback", 0.0)]);
    let x = impulse(4800, 100, 1.0);
    let y = run_fresh(&mut c, &x);
    let at = (SR * 0.010) as usize + 100;
    let (mut best, mut bi) = (0f32, 0);
    for (i, v) in y[0].iter().enumerate().skip(101) {
        if v.abs() > best {
            best = v.abs();
            bi = i;
        }
    }
    assert!((bi as i64 - at as i64).abs() <= 2, "wet impulse at {bi}, expected {at}");
    assert!((best - 0.5).abs() < 0.05, "wet impulse level {best}");
    assert!((y[0][100] - 0.5).abs() < 1e-3, "dry half {}", y[0][100]);
}

#[test]
fn modulation_makes_sidebands_at_the_lfo_rate() {
    // a steady sine through the chorus gets side tones; with depth 0 it does not
    let n = (SR * 2.0) as usize;
    let x = sine(1000.0, 0.3, SR, n);
    let side = |depth: f64| {
        let mut c = ChorusFx::new().with(&[("depth", depth), ("rate", 2.0), ("mix", 0.5)]);
        let y = run_fresh(&mut c, &x);
        let s = &y[0][n / 4..];
        (db(tone_amp(s, 1002.0, SR) / 0.3), db(tone_amp(s, 998.0, SR) / 0.3))
    };
    let (a0, b0) = side(0.0);
    let (a1, b1) = side(0.8);
    println!("chorus sidebands depth 0: {a0:.1} {b0:.1} dB, depth 0.8: {a1:.1} {b1:.1} dB");
    assert!(a1 > a0 + 12.0 && b1 > b0 + 12.0);
}

#[test]
fn flanger_has_comb_notches_and_phaser_has_notches() {
    // flanger with depth 0, positive feedback 0: notches at odd multiples of 1/(2 delay)
    let mut f = FlangerFx::new().with(&[("depth", 0.0), ("delay", 1.0), ("feedback", 0.0), ("mix", 0.5)]);
    let g = |d: &mut dyn Device, hz: f64| {
        d.prepare(SR, 4096);
        let n = (SR * 0.5) as usize;
        let y = run(d, &sine(hz, 0.2, SR, n), SR);
        db(tone_amp(&y[0][n / 2..], hz, SR) / 0.2)
    };
    let notch = g(&mut f, 500.0); // 1 ms delay: first notch at 500 Hz
    let peak = g(&mut f, 1000.0);
    println!("flanger notch {notch:.1} dB, peak {peak:.1} dB");
    assert!(notch < -20.0 && peak.abs() < 0.5, "mix 0.5 comb: notch to nothing, peaks at 0 dB");
    // phaser: 4 stages, depth 0: a notch somewhere in the sweep centre region and flat far away
    let mut p = PhaserFx::new().with(&[("depth", 0.0), ("center", 1000.0), ("feedback", 0.0), ("mix", 0.5), ("stages", 4.0)]);
    let lo = (200..4000).step_by(100).map(|hz| g(&mut p, hz as f64)).fold(99.0, f64::min);
    let far = g(&mut p, 12000.0);
    println!("phaser deepest notch {lo:.1} dB, far {far:.1} dB");
    assert!(lo < -12.0 && far.abs() < 3.0);
}

#[test]
fn modulation_effects_sweep_without_clicks() {
    let x = sine(220.0, 0.4, SR, (SR * 2.0) as usize);
    for (n, mut d) in [("chorus", Box::new(ChorusFx::new()) as Box<dyn Device>), ("flanger", Box::new(FlangerFx::new())), ("phaser", Box::new(PhaserFx::new()))] {
        d.prepare(SR, 4096);
        let rate = d.params().iter().find(|p| p.name == "rate").unwrap().id;
        let ps = d.params();
        let delay = ps.iter().find(|p| p.name == "delay" || p.name == "center").unwrap();
        let (did, dmin, dmax) = (delay.id, delay.min, delay.max);
        let y = run_with(
            d.as_mut(),
            &x,
            SR,
            &Run { sets: &[(24000, rate, 4.0), (48000, did, dmin), (72000, did, dmax), (96000 - 100, rate, 0.1)], ..Run::default() },
        );
        let s = max_step(&y[0]);
        println!("{n} max step {s:.3}");
        // a 220 Hz sine at 0.4 steps at most 0.4*2*pi*220/48000 = 0.0115 per sample; allow 2x for the mix
        assert!(s < 0.05, "{n} clicked: {s}");
    }
}

// --------------------------------------------------------------------------------- stereo

#[test]
fn width_scales_the_side_and_keeps_the_mid() {
    let n = 24000;
    let l: Vec<f32> = (0..n).map(|i| 0.3 * (i as f32 * 0.2).sin() + 0.1 * (i as f32 * 0.9).sin()).collect();
    let r: Vec<f32> = (0..n).map(|i| 0.3 * (i as f32 * 0.2).sin() - 0.1 * (i as f32 * 0.9).sin()).collect();
    let x = [l.clone(), r.clone()];
    // 1.0 with no mono bass: the input through an allpass, so each channel keeps its level
    let mut w = WidthFx::new().with(&[("amount", 1.0), ("mono_low", 0.0)]);
    let y = run_fresh(&mut w, &x);
    let dl = db(rms(&y[0][2000..]) / rms(&l[2000..]));
    let dr = db(rms(&y[1][2000..]) / rms(&r[2000..]));
    println!("width 1.0 level change: L {dl:.3} dB, R {dr:.3} dB");
    assert!(dl.abs() < 0.05 && dr.abs() < 0.05);
    // 0: mono
    let mut w = WidthFx::new().with(&[("amount", 0.0), ("mono_low", 0.0)]);
    let y = run_fresh(&mut w, &x);
    let s = (2000..n).map(|i| (y[0][i] - y[1][i]).abs()).fold(0f32, f32::max);
    assert!(s < 1e-3, "width 0 should be mono, side {s}");
    // 1.5: side up by 3.5 dB, mid unchanged
    let mut w = WidthFx::new().with(&[("amount", 1.5), ("mono_low", 0.0)]);
    let y = run_fresh(&mut w, &x);
    let side_in: Vec<f32> = (0..n).map(|i| 0.5 * (l[i] - r[i])).collect();
    let side_out: Vec<f32> = (0..n).map(|i| 0.5 * (y[0][i] - y[1][i])).collect();
    let gdb = db(rms(&side_out[2000..]) / rms(&side_in[2000..]));
    assert!((gdb - 20.0 * 1.5f64.log10()).abs() < 0.2, "{gdb}");
}

#[test]
fn width_mono_low_collapses_the_bass_only() {
    let n = (SR * 0.5) as usize;
    let lo = sine(60.0, 0.3, SR, n);
    let hi = sine(3000.0, 0.3, SR, n);
    let mk = |s: &[Vec<f32>; 2]| [s[0].clone(), s[0].iter().map(|v| -v).collect::<Vec<f32>>()];
    let mut w = WidthFx::new().with(&[("amount", 1.0), ("above", 200.0), ("mono_low", 1.0)]);
    let y = run_fresh(&mut w, &mk(&lo));
    assert!(rms(&y[0][n / 2..]) < 0.01, "bass side should vanish: {}", rms(&y[0][n / 2..]));
    let y = run_fresh(&mut w, &mk(&hi));
    let keep = rms(&y[0][n / 2..]) / rms(&hi[0][n / 2..]);
    assert!((keep - 1.0).abs() < 0.05, "treble side kept: {keep}");
}

#[test]
fn utility_gain_pan_mono_invert_swap() {
    let n = 4800;
    let x = [vec![0.5f32; n], vec![0.25f32; n]];
    let at = |s: &[(&str, f64)]| {
        let mut u = UtilityFx::new().with(s);
        let y = run_fresh(&mut u, &x);
        (y[0][n - 1], y[1][n - 1])
    };
    let (l, r) = at(&[("db", 6.0)]);
    assert!((l - 0.5 * 1.9953).abs() < 1e-3 && (r - 0.25 * 1.9953).abs() < 1e-3);
    let (l, r) = at(&[("pan", 1.0)]);
    assert!(l.abs() < 1e-4 && (r - 0.25).abs() < 1e-4, "pan right {l} {r}");
    let (l, r) = at(&[("pan", -0.5)]);
    assert!((l - 0.5).abs() < 1e-4 && (r - 0.125).abs() < 1e-4, "{l} {r}");
    let (l, r) = at(&[("mono", 1.0)]);
    assert!((l - 0.375).abs() < 1e-4 && (r - 0.375).abs() < 1e-4);
    let (l, r) = at(&[("invert_l", 1.0)]);
    assert!((l + 0.5).abs() < 1e-4 && (r - 0.25).abs() < 1e-4);
    let (l, r) = at(&[("swap", 1.0)]);
    assert!((l - 0.25).abs() < 1e-4 && (r - 0.5).abs() < 1e-4);
}

#[test]
fn utility_switch_does_not_click() {
    let n = 9600;
    let x = sine(100.0, 0.5, SR, n);
    let mut u = UtilityFx::new();
    u.prepare(SR, 4096);
    let id = UtilityFx::id_of("invert_l").unwrap();
    let y = run_with(&mut u, &x, SR, &Run { sets: &[(4000, id, 1.0)], ..Run::default() });
    // inverting over 5 ms passes through zero; the largest step is the ramp, not a jump to -x
    let s = max_step(&y[0]);
    println!("utility invert max step {s:.4}");
    assert!(s < 0.1, "{s}");
}

// ----------------------------------------------------------------------------- bitcrush

#[test]
fn bitcrush_quantises_and_holds() {
    let n = 4800;
    let x = sine(220.0, 0.9, SR, n);
    // 4 bits: steps of 1/16 (Pedalboard's Bitcrush: spacing 2^-bits)
    let mut c = BitcrushFx::new().with(&[("bits", 4.0), ("rate", 48000.0)]);
    let y = run_fresh(&mut c, &x);
    let mut levels: Vec<i32> = y[0].iter().map(|v| (v * 16.0).round() as i32).collect();
    for (v, l) in y[0].iter().zip(&levels) {
        assert!((v * 16.0 - *l as f32).abs() < 1e-4, "not on the 4-bit grid: {v}");
    }
    levels.sort();
    levels.dedup();
    assert!(levels.len() <= 29 && levels.len() >= 20, "{} levels", levels.len());
    // 12 kHz rate on a 48 kHz stream: each value held for 4 frames
    let mut c = BitcrushFx::new().with(&[("bits", 16.0), ("rate", 12000.0)]);
    let y = run_fresh(&mut c, &x);
    let holds = (100..n - 4).filter(|&i| y[0][i] == y[0][i + 1] && y[0][i] == y[0][i + 2] && y[0][i] == y[0][i + 3]).count();
    assert!(holds > (n - 104) / 5, "{holds} held runs");
    // 16 bits, full rate: untouched
    let mut c = BitcrushFx::new().with(&[("bits", 16.0), ("rate", 48000.0)]);
    let y = run_fresh(&mut c, &x);
    assert!(y[0].iter().zip(&x[0]).all(|(a, b)| a == b));
    // mix 0 is dry
    let mut c = BitcrushFx::new().with(&[("bits", 2.0), ("rate", 1000.0), ("mix", 0.0)]);
    let y = run_fresh(&mut c, &x);
    assert!(y[0].iter().zip(&x[0]).all(|(a, b)| (a - b).abs() < 1e-6));
}

// ------------------------------------------------------------------------------ multiband

#[test]
fn ott_squeezes_loud_against_quiet() {
    // Loud and quiet 400 ms in turn for 8 s. The output is level-matched to the input over
    // 400 ms (as the Python ott), so only changes faster than that show: the loud part comes
    // down and the quiet part comes up against each other.
    let n = (SR * 8.0) as usize;
    let seg = (SR * 0.4) as usize;
    let mk = |a: f32| {
        let s1 = sine(100.0, a, SR, n);
        let s2 = sine(1000.0, a, SR, n);
        let s3 = sine(6000.0, a, SR, n);
        (0..n).map(|i| s1[0][i] + s2[0][i] + s3[0][i]).collect::<Vec<f32>>()
    };
    let (quiet, loud) = (mk(0.01), mk(0.25));
    let v: Vec<f32> = (0..n).map(|i| if (i / seg) % 2 == 1 { loud[i] } else { quiet[i] }).collect();
    let x = [v.clone(), v];
    // the last quiet and loud segments, skipping the first 150 ms of each (attack and release)
    let last_loud = ((n / seg - 1) / 2 * 2 - 1).max(1) * seg;
    let (l0, l1) = (last_loud + 7200, last_loud + seg);
    let (q0, q1) = (last_loud - seg + 7200, last_loud);
    let measure = |y: &[Vec<f32>; 2]| db(rms(&y[0][l0..l1]) / rms(&y[0][q0..q1]));
    let mut o = MultibandFx::new().with(&[("depth", 1.0)]);
    let y = run_fresh(&mut o, &x);
    assert!(all_finite(&y));
    let (r_in, r_out) = (measure(&x), measure(&y));
    println!("ott loud over quiet: input {r_in:.1} dB, output {r_out:.1} dB");
    assert!(r_out < r_in - 5.0, "loud should come down against quiet");
    // depth 0 keeps the ratio
    let mut o = MultibandFx::new().with(&[("depth", 0.0)]);
    let y = run_fresh(&mut o, &x);
    let r0 = measure(&y);
    assert!((r0 - r_in).abs() < 0.3, "depth 0 changed the ratio by {}", r0 - r_in);
}

#[test]
fn ott_bands_add_back_flat() {
    // depth 0, long noise: output spectrum level within 0.5 dB of the input in octave bands
    let n = (SR * 4.0) as usize;
    let x = noise(0.3, 9, n);
    let mut o = MultibandFx::new().with(&[("depth", 0.0)]);
    let y = run_fresh(&mut o, &x);
    for hz in [60.0, 120.0, 250.0, 500.0, 1000.0, 2500.0, 5000.0, 10000.0] {
        let t = sine(hz, 0.1, SR, (SR * 0.5) as usize);
        let mut o2 = MultibandFx::new().with(&[("depth", 0.0)]);
        let z = run_fresh(&mut o2, &t);
        let g = db(tone_amp(&z[0][12000..], hz, SR) / 0.1);
        assert!(g.abs() < 0.4, "{hz} Hz: {g} dB");
    }
    assert!(all_finite(&y));
}

// ---------------------------------------------------------------------------------- pitch

#[test]
fn pitch_shift_moves_a_tone_and_reports_its_latency() {
    let n = (SR * 2.0) as usize;
    let x = sine(440.0, 0.4, SR, n);
    let mut p = PitchShiftFx::new().with(&[("semitones", 12.0)]);
    p.prepare(SR, 4096);
    let lat = p.latency();
    println!("pitch shift latency {lat} frames ({:.1} ms)", lat as f64 * 1000.0 / SR);
    assert!(lat > 0 && lat < 8000);
    let y = run(&mut p, &x, SR);
    assert!(all_finite(&y));
    let tail = &y[0][n / 2..];
    let (f, level) = (frequency(tail, SR), rms(tail) * 2f64.sqrt());
    println!("+12 st: {f:.1} Hz, level {level:.3} (input 0.4)");
    assert!((f / 880.0 - 1.0).abs() < 0.01, "frequency {f}");
    assert!((db(level / 0.4)).abs() < 1.0, "level {level}");
    // 0 semitones keeps the tone, delayed by the reported latency
    let mut p = PitchShiftFx::new();
    p.prepare(SR, 4096);
    let lat = p.latency() as usize;
    let y = run(&mut p, &x, SR);
    let a = rms(&y[0][n / 2..]) * 2f64.sqrt();
    assert!((a - 0.4).abs() < 0.04, "0 st level {a}");
    // the output lines up with the input shifted by `lat`
    let mut best = (f64::MAX, 0usize);
    for d in 0..lat + 400 {
        let e: f64 = (n / 2..n / 2 + 4000).map(|i| ((y[0][i] - x[0][i - d]) as f64).powi(2)).sum();
        if e < best.0 {
            best = (e, d);
        }
    }
    println!("0 st: best alignment {} frames, reported latency {lat}", best.1);
    assert!((best.1 as i64 - lat as i64).abs() <= 2, "aligned at {} but reported {lat}", best.1);
}

#[test]
fn pitch_shift_is_block_size_independent() {
    let n = (SR * 1.0) as usize;
    let x = noise(0.3, 21, n);
    let mut a = PitchShiftFx::new().with(&[("semitones", 5.0)]);
    a.prepare(SR, 4096);
    let ya = run_with(&mut a, &x, SR, &Run { block: 64, ..Run::default() });
    let mut b = PitchShiftFx::new().with(&[("semitones", 5.0)]);
    b.prepare(SR, 4096);
    let yb = run_with(&mut b, &x, SR, &Run { block: 1000, ..Run::default() });
    let d = ya[0].iter().zip(&yb[0]).fold(0f32, |m, (p, q)| m.max((p - q).abs()));
    assert!(d < 1e-5, "{d}");
}
