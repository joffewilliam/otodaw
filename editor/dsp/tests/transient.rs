//! Transient shaper: unity at rest, attack and sustain move the right part of a note.

use dsp::testutil::*;
use dsp::TransientFx;
use engine::device::Device;

const SR: f64 = 48000.0;

/// Silence for 0.2 s, then a 200 Hz tone at 0.5 that decays with a time constant of 80 ms.
fn plucked(total_s: f64) -> [Vec<f32>; 2] {
    let n = (SR * total_s) as usize;
    let start = (SR * 0.2) as usize;
    let mut x = silence(n);
    for i in start..n {
        let t = (i - start) as f64 / SR;
        let v = (0.5 * (-t / 0.08).exp() * (2.0 * std::f64::consts::PI * 200.0 * t).sin()) as f32;
        x[0][i] = v;
        x[1][i] = v;
    }
    x
}

fn shaped(attack: f64, sustain: f64, x: &[Vec<f32>; 2]) -> [Vec<f32>; 2] {
    let mut f = TransientFx::new().with(&[("attack", attack), ("sustain", sustain)]);
    f.prepare(SR, 4096);
    run(&mut f, x, SR)
}

/// Level change in dB of `y` against `x` over a span (seconds from the start of the note).
fn change(y: &[Vec<f32>; 2], x: &[Vec<f32>; 2], from: f64, to: f64, use_peak: bool) -> f64 {
    let a = ((0.2 + from) * SR) as usize;
    let b = ((0.2 + to) * SR) as usize;
    if use_peak {
        db(peak(&y[0][a..b]) as f64 / peak(&x[0][a..b]) as f64)
    } else {
        let e = |s: &[f32]| (s.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / s.len() as f64).sqrt();
        db(e(&y[0][a..b]) / e(&x[0][a..b]))
    }
}

#[test]
fn at_rest_it_is_transparent() {
    let x = plucked(1.0);
    let y = shaped(0.0, 0.0, &x);
    assert!(change(&y, &x, 0.0, 0.6, false).abs() < 0.01);
    let n = noise(0.3, 5, 48000);
    let y = shaped(0.0, 0.0, &n);
    let worst = (0..48000).map(|i| (y[0][i] - n[0][i]).abs()).fold(0.0f32, f32::max);
    assert!(worst < 1e-6, "{worst}");
}

#[test]
fn attack_raises_the_start_of_a_note_and_leaves_the_decay() {
    let x = plucked(1.0);
    let y = shaped(4.0, 0.0, &x);
    let onset = change(&y, &x, 0.0, 0.03, true);
    let late = change(&y, &x, 0.25, 0.6, false);
    println!("attack +4 dB: onset peak {onset:+.2} dB, decay {late:+.2} dB");
    assert!(onset > 1.5 && onset < 4.2, "onset {onset}");
    assert!(late.abs() < 0.5, "decay {late}");
    let y = shaped(-12.0, 0.0, &x);
    let onset = change(&y, &x, 0.0, 0.03, true);
    println!("attack -12 dB: onset peak {onset:+.2} dB");
    assert!(onset < -6.0 && onset > -12.5, "onset {onset}");
}

#[test]
fn sustain_moves_the_decay_and_leaves_the_start() {
    let x = plucked(1.0);
    let y = shaped(0.0, -10.0, &x);
    let onset = change(&y, &x, 0.0, 0.01, true);
    let late = change(&y, &x, 0.25, 0.6, false);
    println!("sustain -10 dB: first 10 ms {onset:+.2} dB, decay {late:+.2} dB");
    assert!(onset.abs() < 1.0, "onset {onset}");
    assert!(late < -6.0 && late > -10.5, "decay {late}");
    let y = shaped(0.0, 3.0, &x);
    let late = change(&y, &x, 0.25, 0.6, false);
    println!("sustain +3 dB: decay {late:+.2} dB");
    assert!(late > 1.5 && late < 3.2, "decay {late}");
}

#[test]
fn it_never_changes_the_level_by_more_than_its_range() {
    let x = noise(0.5, 3, 96000);
    for (a, s) in [(4.0, 3.0), (-12.0, -12.0), (4.0, -12.0), (-12.0, 3.0)] {
        let y = shaped(a, s, &x);
        assert!(all_finite(&y));
        let up = 4.0f64.max(3.0);
        let ratio = db(peak(&y[0]) as f64 / peak(&x[0]) as f64);
        assert!(ratio < up + 0.01, "{a} {s}: {ratio}");
        for i in 0..96000 {
            let g = if x[0][i].abs() > 1e-4 { (y[0][i] / x[0][i]) as f64 } else { 1.0 };
            assert!(g <= 10f64.powf(4.0 / 20.0) + 1e-3 && g >= 10f64.powf(-12.0 / 20.0) - 1e-3, "gain {g} at {i}");
        }
    }
}

#[test]
fn state_round_trips() {
    let a = TransientFx::new().with(&[("attack", -3.0), ("sustain", 2.0)]);
    let mut b = TransientFx::new();
    b.load_state(&a.save_state()).unwrap();
    for n in ["attack", "sustain"] {
        let id = TransientFx::id_of(n).unwrap();
        assert_eq!(a.param(id), b.param(id));
    }
}
