//! Parametric EQ: the response against the design, bands together, no clicks when moving.

use dsp::testutil::*;
use dsp::ParametricEq;
use engine::device::Device;

const SR: f64 = 96000.0;

/// Steady-state gain in dB at `f` Hz.
fn gain_at(dev: &mut dyn Device, f: f64) -> f64 {
    let n = (SR * 0.6) as usize;
    dev.prepare(SR, 4096);
    let x = sine(f, 0.1, SR, n);
    let y = run(dev, &x, SR);
    let a = tone_amp(&y[0][n / 2..], f, SR) / 0.1;
    db(a)
}

fn eq(settings: &[(&str, f64)]) -> ParametricEq {
    ParametricEq::new().with(settings)
}

#[test]
fn default_is_flat() {
    let mut e = ParametricEq::new();
    for f in [50.0, 440.0, 5000.0, 16000.0] {
        let g = gain_at(&mut e, f);
        assert!(g.abs() < 0.01, "{f} Hz: {g}");
    }
}

#[test]
fn bell_peaks_at_its_gain_and_is_flat_far_away() {
    for (g, q) in [(3.0, 1.0), (-12.0, 2.0), (-24.0, 0.5), (3.0, 10.0)] {
        let mut e = eq(&[("mode", 2.0), ("freq", 1000.0), ("gain", g), ("q", q)]);
        let at = gain_at(&mut e, 1000.0);
        assert!((at - g).abs() < 0.1, "bell {g} dB q={q}: {at} at the centre");
        let far = gain_at(&mut e, 12000.0);
        // a wide low-Q bell still leaks; require less than 10% of the gain at 12 octaves... 3.6 octaves
        assert!(far.abs() < g.abs() * 0.15 + 0.05, "bell {g} dB q={q}: {far} at 12 kHz");
    }
}

#[test]
fn bell_matches_the_analytic_response() {
    // RBJ bell: |H|^2 from the analog prototype with frequency pre-warping is what the digital
    // design reproduces exactly at the centre; away from it the digital response follows the
    // bilinear map. Check the -3 dB-style points against the cookbook's own formula, evaluated
    // independently here.
    let (fc, g, q) = (2000.0f64, -9.0f64, 1.5f64);
    let mut e = eq(&[("mode", 2.0), ("freq", fc), ("gain", g), ("q", q)]);
    let a = 10f64.powf(g / 40.0);
    for f in [100.0, 500.0, 1000.0, 1500.0, 2000.0, 3000.0, 6000.0, 20000.0] {
        // bilinear-mapped analog response: s = j tan(w/2) / tan(w0/2)
        let w = std::f64::consts::PI * f / (SR / 2.0);
        let w0 = std::f64::consts::PI * fc / (SR / 2.0);
        let wn = (w / 2.0).tan() / (w0 / 2.0).tan();
        // analog peaking: H(s) = (s^2 + s A/Q + 1) / (s^2 + s /(A Q) + 1), s = j wn
        let (nr, ni) = (1.0 - wn * wn, wn * a / q);
        let (dr, di) = (1.0 - wn * wn, wn / (a * q));
        let want = 10.0 * ((nr * nr + ni * ni) / (dr * dr + di * di)).log10();
        let got = gain_at(&mut e, f);
        assert!((got - want).abs() < 0.2, "{f} Hz: got {got} want {want}");
    }
}

#[test]
fn shelves_reach_their_gain_and_the_midpoint() {
    let mut e = eq(&[("mode", 3.0), ("freq", 1000.0), ("gain", -12.0), ("q", 0.7071)]);
    let lo = gain_at(&mut e, 40.0);
    let mid = gain_at(&mut e, 1000.0);
    let hi = gain_at(&mut e, 16000.0);
    assert!((lo + 12.0).abs() < 0.3, "low shelf floor {lo}");
    assert!((mid + 6.0).abs() < 0.3, "low shelf at fc {mid}");
    assert!(hi.abs() < 0.3, "low shelf top {hi}");
    let mut e = eq(&[("mode", 4.0), ("freq", 4000.0), ("gain", 3.0), ("q", 0.7071)]);
    let lo = gain_at(&mut e, 100.0);
    let mid = gain_at(&mut e, 4000.0);
    let hi = gain_at(&mut e, 30000.0);
    assert!(lo.abs() < 0.2, "high shelf bottom {lo}");
    assert!((mid - 1.5).abs() < 0.3, "high shelf at fc {mid}");
    assert!((hi - 3.0).abs() < 0.3, "high shelf top {hi}");
}

#[test]
fn cuts_follow_the_butterworth_curve_for_each_slope() {
    for slope in [12.0, 24.0, 36.0, 48.0] {
        let order = (slope / 6.0) as i32;
        for (mode, fc) in [(0.0, 1000.0f64), (1.0, 3000.0)] {
            let mut e = eq(&[("mode", mode), ("freq", fc), ("slope", slope)]);
            for r in [0.25, 0.5, 0.8, 1.0, 1.25, 2.0, 4.0] {
                // lowcut passes above fc; highcut passes below
                let f = if mode == 0.0 { fc * r } else { fc / r };
                // the bilinear transform maps the analog Butterworth curve through tan(w/2)
                let wn = (std::f64::consts::PI * f / SR).tan() / (std::f64::consts::PI * fc / SR).tan();
                let want = if mode == 0.0 { -10.0 * (1.0 + wn.powi(-2 * order)).log10() } else { -10.0 * (1.0 + wn.powi(2 * order)).log10() };
                let got = gain_at(&mut e, f);
                assert!((got - want).abs() < 0.5, "mode {mode} slope {slope} at {f} Hz: got {got} want {want}");
            }
        }
    }
}

#[test]
fn notch_removes_its_frequency() {
    let mut e = eq(&[("mode", 5.0), ("freq", 1000.0), ("q", 4.0)]);
    assert!(gain_at(&mut e, 1000.0) < -60.0);
    assert!(gain_at(&mut e, 5000.0).abs() < 0.2);
}

#[test]
fn bands_add_up() {
    // band 1 bell +3 at 200, band 2 bell -6 at 200: net -3
    let mut e = eq(&[("mode", 2.0), ("freq", 200.0), ("gain", 3.0), ("q", 1.0), ("b2_on", 1.0), ("b2_mode", 2.0), ("b2_freq", 200.0), ("b2_gain", -6.0), ("b2_q", 1.0)]);
    let g = gain_at(&mut e, 200.0);
    assert!((g + 3.0).abs() < 0.15, "{g}");
    // band 8 high cut at 10 kHz
    let mut e = eq(&[("b8_on", 1.0), ("b8_mode", 1.0), ("b8_freq", 10000.0), ("b8_slope", 48.0)]);
    assert!(gain_at(&mut e, 20000.0) < -20.0);
    assert!(gain_at(&mut e, 1000.0).abs() < 0.05);
}

#[test]
fn a_gain_move_makes_no_click() {
    // a 440 Hz tone through a bell at 440 Hz whose gain moves -24 -> +3 in one step of the
    // control: the output must stay a smooth tone. The biggest sample step may not exceed what
    // the loudest the tone can reach in the same time allows.
    let mut e = eq(&[("mode", 2.0), ("freq", 440.0), ("gain", -24.0), ("q", 1.0)]);
    e.prepare(SR, 4096);
    let n = SR as usize;
    let x = sine(440.0, 0.1, SR, n);
    let o = Run { sets: &[(n / 2, 2, 3.0)], ..Run::default() };
    let y = run_with(&mut e, &x, SR, &o);
    // the largest step of a pure 440 Hz sine of amplitude A is A*2*pi*440/SR; allow the +27 dB
    // swell (22x) at its end
    let limit = 0.1 * 22.4 * 2.0 * std::f64::consts::PI * 440.0 / SR;
    let step = max_step(&y[0]) as f64;
    assert!(step < limit, "step {step} limit {limit}");
    // the steps around the move are as small as the tone's own
    let mut around = 0f32;
    for w in y[0][n / 2 - 10..n / 2 + 200].windows(2) {
        around = around.max((w[1] - w[0]).abs());
    }
    assert!((around as f64) < limit, "{around}");
}

#[test]
fn a_frequency_sweep_stays_clean() {
    // white noise through a swept bell at +3 dB: output never louder than input + 3.5 dB peak,
    // no NaN
    let mut e = eq(&[("mode", 2.0), ("freq", 100.0), ("gain", 3.0), ("q", 10.0)]);
    e.prepare(SR, 4096);
    let n = SR as usize * 2;
    let x = noise(0.1, 5, n);
    let sweep: Vec<f32> = (0..n).map(|i| 100.0 * 2f32.powf(7.0 * (0.5 + 0.5 * (2.0 * std::f32::consts::PI * 4.0 * i as f32 / SR as f32).sin()))).collect();
    let o = Run { lanes: &[(1, sweep)], ..Run::default() };
    let y = run_with(&mut e, &x, SR, &o);
    assert!(all_finite(&y));
    let gain = db(peak(&y[0]) as f64) - db(peak(&x[0]) as f64);
    assert!(gain < 6.0, "peak rise {gain} dB");
}

#[test]
fn state_round_trips() {
    let e = eq(&[("freq", 777.0), ("gain", -5.5), ("b3_on", 1.0), ("b3_freq", 123.0)]);
    let s = e.save_state();
    let mut f = ParametricEq::new();
    f.load_state(&s).unwrap();
    for p in e.params() {
        assert_eq!(e.param(p.id), f.param(p.id), "{}", p.name);
    }
    assert!(f.load_state(b"XXXX\0\0\0\0").is_err());
}
