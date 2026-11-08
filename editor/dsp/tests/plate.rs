//! The plate reverb (`plate`): it measures decay, damping, pre-delay, width and level on impulses and
//! noise at -20 dBFS or quieter. Nothing is played aloud.

use dsp::testutil::*;
use engine::device::Device;

const SR: f64 = 48000.0;

fn build(spec: &str) -> Box<dyn Device> {
    let mut d = dsp::spec::parse(spec).unwrap_or_else(|e| panic!("{spec}: {e}"));
    d.prepare(SR, 4096);
    d
}

fn left_impulse(n: usize) -> [Vec<f32>; 2] {
    let mut x = silence(n);
    x[0][0] = 0.1;
    x
}

/// Time in seconds for the backward-integrated energy (Schroeder) of `x` to fall by `db`, read from the
/// energy curve at -5 dB and -25 dB and extended to 60 dB.
fn rt60(x: &[f32]) -> f64 {
    let mut e = vec![0f64; x.len() + 1];
    for i in (0..x.len()).rev() {
        e[i] = e[i + 1] + (x[i] as f64).powi(2);
    }
    let total = e[0];
    let at = |db: f64| e.iter().position(|&v| 10.0 * (v / total).log10() < db).unwrap_or(x.len()) as f64 / SR;
    (at(-25.0) - at(-5.0)) * 3.0
}

#[test]
fn the_decay_parameter_sets_the_reverb_time_and_the_tail_dies() {
    let mut last = 0.0;
    for (decay, lo, hi) in [(0.2, 0.2, 1.5), (0.5, 0.8, 5.0), (0.8, 3.0, 16.0)] {
        let mut d = build(&format!("plate decay={decay} wet=100% damping=20%"));
        let y = run(d.as_mut(), &left_impulse(20 * 48000), SR);
        let t = rt60(&y[0]);
        println!("decay {decay}: reverb time {t:.2} s");
        assert!(t > lo && t < hi, "decay {decay}: {t} s is outside {lo} .. {hi}");
        assert!(t > last, "a higher decay did not give a longer reverb time");
        last = t;
        assert!(all_finite(&y));
    }
}

#[test]
fn the_tail_reported_covers_the_sound() {
    // after the reported tail, an impulse's response is below -60 dB of its start
    for spec in ["plate", "plate decay=85% damping=0", "plate decay=5%"] {
        let mut d = build(spec);
        let tail = match d.tail() {
            engine::device::Tail::Frames(f) => f as usize,
            _ => panic!("{spec}: no finite tail"),
        };
        let n = tail + 48000;
        let y = run(d.as_mut(), &left_impulse(n), SR);
        let after = rms(&y[0][tail..]).max(rms(&y[1][tail..]));
        let before = rms(&y[0][..48000]).max(rms(&y[1][..48000]));
        println!("{spec}: tail {} s, level after it {:.1} dB under the first second", tail as f64 / SR, db(before / after.max(1e-12)));
        assert!(db(after / before) < -60.0, "{spec}: still {:.1} dB after the reported tail", db(after / before));
    }
}

#[test]
fn damping_takes_away_the_highs() {
    let ratio = |damping: f64| {
        let mut d = build(&format!("plate decay=70% wet=100% damping={damping} highcut=20kHz"));
        let y = run(d.as_mut(), &left_impulse(3 * 48000), SR);
        // the tail after half a second, which has been round the loop (and the damping) several times
        let s = &y[0][24000..96000];
        let diff: Vec<f32> = s.windows(2).map(|w| w[1] - w[0]).collect();
        db(rms(&diff) / rms(s))
    };
    let (open, closed) = (ratio(0.0), ratio(1.0));
    println!("highs against the whole: damping 0 {open:.1} dB, damping 1 {closed:.1} dB");
    assert!(closed < open - 6.0, "damping 1 left the highs {closed:.1} dB against {open:.1} dB");
}

#[test]
fn predelay_holds_the_sound_back_and_the_response_starts_dense() {
    let first = |spec: &str| {
        let mut d = build(spec);
        let y = run(d.as_mut(), &left_impulse(24000), SR);
        y[0].iter().zip(y[1].iter()).position(|(a, b)| a.abs().max(b.abs()) > 1e-6).unwrap()
    };
    let a = first("plate wet=100% lowcut=20Hz");
    let b = first("plate wet=100% lowcut=20Hz predelay=50ms");
    println!("first sound at {a} frames, with 50 ms pre-delay at {b}");
    assert!((b - a) as i64 - 2400 <= 2 && (b - a) as i64 - 2400 >= -2, "pre-delay moved the start by {} frames", b - a);
    // dense: more than a thousand frames with sound in the first 100 ms after the start
    let mut d = build("plate wet=100%");
    let y = run(d.as_mut(), &left_impulse(24000), SR);
    let busy = y[0][a..a + 4800].iter().filter(|v| v.abs() > 1e-5).count();
    println!("{busy} of 4800 frames carry sound in the first 100 ms");
    assert!(busy > 2000, "only {busy} frames");
}

#[test]
fn width_zero_is_mono_and_width_one_is_stereo() {
    let x = noise(0.1, 7, 48000);
    let mut mono_in = x.clone();
    mono_in[1] = mono_in[0].clone();
    let mut d = build("plate wet=100% width=0");
    let y = run(d.as_mut(), &x, SR);
    assert!(y[0].iter().zip(y[1].iter()).all(|(a, b)| a == b), "width 0 gave different channels");
    let mut d = build("plate wet=100% width=100%");
    let y = run(d.as_mut(), &mono_in, SR);
    let diff: Vec<f32> = y[0].iter().zip(y[1].iter()).map(|(a, b)| a - b).collect();
    println!("difference of the channels at width 1: {:.1} dB under the sum", db(rms(&diff) / rms(&y[0])));
    assert!(rms(&diff) > 0.1 * rms(&y[0]), "width 1 on a mono input gave near-identical channels");
}

#[test]
fn wet_zero_is_the_dry_signal_to_the_bit_and_the_wet_level_matches_the_input() {
    let x = noise(0.1, 3, 48000);
    let mut d = build("plate wet=0");
    let y = run(d.as_mut(), &x, SR);
    assert!(y[0] == x[0] && y[1] == x[1], "wet 0 changed the signal");
    // wet 100% on white noise carries about the energy of the input at the defaults
    let x = noise(0.1, 4, 4 * 48000);
    let mut d = build("plate wet=100% lowcut=20Hz highcut=20kHz");
    let y = run(d.as_mut(), &x, SR);
    let (a, b) = (rms(&x[0][48000..]), rms(&y[0][48000..]));
    println!("level of wet noise against the input: {:+.2} dB", db(b / a));
    assert!(db(b / a).abs() < 3.0, "{:+.2} dB", db(b / a));
}

#[test]
fn it_stays_finite_and_quiet_after_loud_input_and_reset_clears_the_tail() {
    let mut d = build("plate decay=85% damping=0 wet=100%");
    let mut x = noise(1.0, 9, 24000);
    x[0].extend(vec![0.0; 24000]);
    x[1].extend(vec![0.0; 24000]);
    let y = run(d.as_mut(), &x, SR);
    assert!(all_finite(&y));
    assert!(peak(&y[0]).max(peak(&y[1])) < 20.0, "peak {}", peak(&y[0]));
    d.reset();
    let z = run(d.as_mut(), &silence(48000), SR);
    assert!(peak(&z[0]).max(peak(&z[1])) == 0.0, "reset left a tail of {}", peak(&z[0]));
}
