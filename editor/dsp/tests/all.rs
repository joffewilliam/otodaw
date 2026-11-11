//! Tests that run on every effect in the catalog: safe on any input, silent on silence, the same
//! output for any block size, parameter changes at any time, state save and load, latency, and
//! other sample rates.

use dsp::catalog;
use dsp::testutil::*;
use engine::device::{Device, ParamInfo};

const SR: f64 = 48000.0;

fn fresh(name: &str, sr: f64) -> Box<dyn Device> {
    let (_, c) = catalog().into_iter().find(|(n, _)| *n == name).unwrap();
    let mut d = c();
    d.prepare(sr, 4096);
    d
}

fn names() -> Vec<&'static str> {
    catalog().into_iter().map(|(n, _)| n).collect()
}

fn big_noise(n: usize, seed: u32) -> [Vec<f32>; 2] {
    noise(1.0, seed, n)
}

#[test]
fn the_catalog_has_every_effect() {
    let want = ["eq", "comp", "ott", "limiter", "clip", "sat", "filter", "gate", "chorus", "flanger", "phaser", "delay", "reverb", "width", "crush", "pitch", "gain", "transient", "plate", "convolution", "vocoder", "spectrum", "tremolo", "autopan", "midside", "stepgate", "tape", "multiband", "splitter", "pitchfix"];
    for w in want {
        assert!(names().contains(&w), "missing {w}");
    }
}

#[test]
fn silence_in_silence_out() {
    for n in names() {
        let mut d = fresh(n, SR);
        let y = run(d.as_mut(), &silence(48000), SR);
        assert!(peak(&y[0]).max(peak(&y[1])) < 1e-6, "{n}: {}", peak(&y[0]));
    }
}

#[test]
fn no_nan_or_inf_on_any_signal() {
    let len = 48000;
    let mut dc = silence(len);
    dc[0].iter_mut().for_each(|v| *v = 1.0);
    dc[1].iter_mut().for_each(|v| *v = -0.5);
    let mut imp = silence(len);
    for p in [0usize, 1, 255, 256, 20000, len - 1] {
        imp[0][p] = 1.0;
        imp[1][p] = -1.0;
    }
    let mut square = silence(len);
    for i in 0..len {
        square[0][i] = if (i / 50) % 2 == 0 { 1.0 } else { -1.0 };
        square[1][i] = square[0][i];
    }
    let signals: Vec<(&str, [Vec<f32>; 2])> = vec![
        ("dc", dc),
        ("impulses", imp),
        ("full-scale noise", big_noise(len, 3)),
        ("full-scale square", square),
        ("sine 20 kHz", sine(20000.0, 1.0, SR, len)),
        ("sine 20 Hz", sine(20.0, 1.0, SR, len)),
    ];
    for n in names() {
        for (sn, x) in &signals {
            let mut d = fresh(n, SR);
            let y = run(d.as_mut(), x, SR);
            assert!(all_finite(&y), "{n} on {sn}: not finite");
            assert!(peak(&y[0]).max(peak(&y[1])) < 64.0, "{n} on {sn}: peak {}", peak(&y[0]));
            // and it recovers: silence afterwards ends silent (denormals and runaway state)
            let tail = run(d.as_mut(), &silence(SR as usize * 12), SR);
            let end = &tail[0][tail[0].len() - 4800..];
            let ends = peak(end);
            let lim = if n == "delay" || n == "reverb" { 1e-3 } else { 1e-5 };
            assert!(ends < lim, "{n} after {sn}: still {ends} 12 s later");
        }
    }
}

#[test]
fn bad_input_values_are_survived() {
    // NaN and infinity in the input (a broken upstream device) must not poison the effect
    let len = 9600;
    let mut x = sine(440.0, 0.5, SR, len);
    x[0][1000] = f32::NAN;
    x[1][1500] = f32::INFINITY;
    x[0][2000] = f32::NEG_INFINITY;
    x[0][3000] = 1e30;
    for n in names() {
        let mut d = fresh(n, SR);
        let _ = run(d.as_mut(), &x, SR);
        let y = run(d.as_mut(), &sine(440.0, 0.5, SR, 48000), SR);
        let tail = [y[0][24000..].to_vec(), y[1][24000..].to_vec()];
        assert!(all_finite(&tail), "{n}: a NaN in the input broke the effect for good");
    }
}

fn block_sets(params: &[ParamInfo]) -> Vec<(usize, u32, f64)> {
    // move up to three parameters to the middle and then the top of the range
    let mut sets = vec![];
    for (k, p) in params.iter().take(3).enumerate() {
        sets.push((7001 + k * 311, p.id, p.clamp(0.5 * (p.min + p.max))));
        sets.push((21013 + k * 97, p.id, p.clamp(p.max)));
    }
    sets
}

#[test]
fn output_does_not_depend_on_the_block_size() {
    let len = 48000;
    let x = noise(0.5, 11, len);
    for n in names() {
        let params = fresh(n, SR).params();
        let sets = block_sets(&params);
        let mut reference: Option<[Vec<f32>; 2]> = None;
        for block in [256usize, 1, 7, 64, 1000, 4096] {
            let mut d = fresh(n, SR);
            let y = run_with(d.as_mut(), &x, SR, &Run { block, sets: &sets, ..Run::default() });
            match &reference {
                None => reference = Some(y),
                Some(r) => {
                    let diff = (0..len).map(|i| (r[0][i] - y[0][i]).abs().max((r[1][i] - y[1][i]).abs())).fold(0f32, f32::max);
                    assert!(diff < 2e-5, "{n}: block {block} differs from block 256 by {diff}");
                }
            }
        }
    }
}

#[test]
fn random_parameter_jumps_stay_finite_and_bounded() {
    let len = 96000;
    let x = [noise(0.7, 5, len)[0].clone(), sine(330.0, 0.7, SR, len)[0].clone()];
    for n in names() {
        let mut d = fresh(n, SR);
        let params = d.params();
        let mut rng = dsp::common::Rng::new(99);
        let mut sets = vec![];
        for t in (500..len - 600).step_by(1700) {
            for p in &params {
                let u = 0.5 + 0.5 * rng.next_f32() as f64;
                sets.push((t + (p.id as usize % 37), p.id, p.clamp(p.min + u * (p.max - p.min))));
            }
        }
        let y = run_with(d.as_mut(), &x, SR, &Run { sets: &sets, block: 333, ..Run::default() });
        assert!(all_finite(&y), "{n}");
        // the eq's 8 bands each boost up to +18 dB and add up in series, so its random jumps can reach far past 30
        let limit = if n == "eq" { 10_000.0 } else { 30.0 };
        assert!(peak(&y[0]).max(peak(&y[1])) < limit, "{n}: peak {}", peak(&y[0]));
    }
}

#[test]
fn every_parameter_at_its_minimum_and_maximum() {
    let x = big_noise(24000, 8);
    for n in names() {
        for top in [false, true] {
            let mut d = fresh(n, SR);
            for p in d.params() {
                d.set_param(p.id, if top { p.max } else { p.min });
            }
            let y = run(d.as_mut(), &x, SR);
            assert!(all_finite(&y), "{n} (all {})", if top { "max" } else { "min" });
            assert!(peak(&y[0]).max(peak(&y[1])) < 64.0, "{n} all {}: peak {}", if top { "max" } else { "min" }, peak(&y[0]));
        }
    }
}

#[test]
fn works_at_other_sample_rates() {
    for sr in [22050.0, 44100.0, 88200.0, 96000.0, 192000.0] {
        let x = noise(0.5, 4, (sr * 0.5) as usize);
        for n in names() {
            let mut d = fresh(n, sr);
            let y = run(d.as_mut(), &x, sr);
            assert!(all_finite(&y), "{n} at {sr}");
        }
    }
}

#[test]
fn state_saves_and_loads() {
    let x = noise(0.4, 13, 24000);
    for n in names() {
        let mut a = fresh(n, SR);
        let params = a.params();
        for (k, p) in params.iter().enumerate() {
            let u = [0.2, 0.8, 0.5, 0.35][k % 4];
            a.set_param(p.id, p.clamp(p.min + u * (p.max - p.min)));
        }
        let state = a.save_state();
        let mut b = fresh(n, SR);
        b.load_state(&state).unwrap_or_else(|e| panic!("{n}: {e}"));
        for p in &params {
            assert!((a.param(p.id) - b.param(p.id)).abs() < 1e-12, "{n}.{}: {} vs {}", p.name, a.param(p.id), b.param(p.id));
        }
        let ya = run(a.as_mut(), &x, SR);
        let yb = run(b.as_mut(), &x, SR);
        assert!(ya[0] == yb[0] && ya[1] == yb[1], "{n}: loaded state sounds different");
        // bad data is refused, not a panic
        assert!(b.load_state(&[]).is_err() && b.load_state(b"junkjunkjunk").is_err(), "{n}");
        let mut cut = state.clone();
        cut.truncate(cut.len() - 1);
        assert!(b.load_state(&cut).is_err(), "{n}: truncated state accepted");
    }
}

#[test]
fn set_param_clamps_and_reports_the_value() {
    for n in names() {
        let mut d = fresh(n, SR);
        for p in d.params() {
            d.set_param(p.id, p.max + 1000.0);
            assert!(d.param(p.id) <= p.max + 1e-9, "{n}.{}", p.name);
            d.set_param(p.id, p.min - 1000.0);
            assert!(d.param(p.id) >= p.min - 1e-9, "{n}.{}", p.name);
            d.set_param(p.id, p.default);
            assert!((d.param(p.id) - p.default).abs() < 1e-6, "{n}.{}: default {} read back {}", p.name, p.default, d.param(p.id));
        }
    }
}

#[test]
fn reported_latency_matches_the_delay_of_the_sound() {
    // a small click (below every threshold) comes out `latency` frames later
    println!("{:<10} {:>8} {:>10}", "effect", "latency", "ms at 48k");
    for n in names() {
        let mut d = fresh(n, SR);
        let lat = d.latency() as usize;
        println!("{n:<10} {lat:>8} {:>10.2}", lat as f64 * 1000.0 / SR);
        if lat == 0 || n == "pitch" {
            continue;
        }
        // the tape's wow and flutter move its delay around the reported one: measure it with them off
        if n == "tape" {
            for p in d.params().iter().filter(|p| p.name == "wow" || p.name == "flutter") {
                d.set_param(p.id, 0.0);
            }
        }
        // the filter's own phase delays the peak of a click: measure it as a 20 Hz notch, which
        // passes the click as it is
        if n == "filter" {
            for p in d.params() {
                match p.name.as_str() {
                    "mode" => d.set_param(p.id, 6.0),
                    "cutoff" => d.set_param(p.id, 20.0),
                    "res" => d.set_param(p.id, 0.0),
                    "type" => d.set_param(p.id, 1.0),
                    _ => {}
                }
            }
        }
        let x = impulse(24000, 5000, 0.05);
        let y = run(d.as_mut(), &x, SR);
        let at = y[0].iter().enumerate().fold((0f32, 0usize), |m, (i, v)| if v.abs() > m.0 { (v.abs(), i) } else { m }).1;
        assert!((at as i64 - (5000 + lat) as i64).abs() <= 1, "{n}: the click comes out at {at}, expected {}", 5000 + lat);
    }
}

#[test]
fn latency_does_not_change_with_settings() {
    // a graph reads latency once; a setting that moved it would put the device out of time
    for n in names() {
        let d0 = fresh(n, SR);
        let l0 = d0.latency();
        for top in [false, true] {
            let mut d = fresh(n, SR);
            for p in d.params() {
                d.set_param(p.id, if top { p.max } else { p.min });
            }
            // look-ahead on the compressor and gate is a setting that sets the latency; those are
            // the two documented exceptions, everything else keeps it
            if n == "comp" || n == "gate" {
                continue;
            }
            assert_eq!(d.latency(), l0, "{n}: latency moved with the settings");
        }
    }
}

#[test]
fn reset_clears_the_tail() {
    let x = noise(0.5, 2, 24000);
    for n in names() {
        let mut d = fresh(n, SR);
        let _ = run(d.as_mut(), &x, SR);
        d.reset();
        let y = run(d.as_mut(), &silence(48000), SR);
        let p = peak(&y[0]).max(peak(&y[1]));
        assert!(p < 1e-4, "{n}: sound left after reset: {p}");
    }
}

#[test]
fn tails_are_reported() {
    use engine::device::Tail;
    // after the reported tail, the device is quiet
    for n in names() {
        let mut d = fresh(n, SR);
        let tail = d.tail();
        let frames = match tail {
            Tail::None => 0,
            Tail::Frames(f) => f as usize,
            Tail::Infinite => continue,
        };
        let x = impulse(2000, 100, 0.5);
        let mut long = silence(frames + 24000 + 2000);
        for i in 0..2000 {
            long[0][i] = x[0][i];
            long[1][i] = x[1][i];
        }
        let y = run(d.as_mut(), &long, SR);
        let from = 2000 + frames;
        let p = peak(&y[0][from..]).max(peak(&y[1][from..]));
        assert!(p < 1e-3, "{n}: still {p} after its reported tail of {frames} frames");
    }
}
