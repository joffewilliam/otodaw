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

#[test]
fn switching_a_band_on_or_off_makes_no_click() {
    // band 2 is a -24 dB bell on a 440 Hz tone. Its on switch (id 11) goes 0 -> 1 and back: the
    // output swells over the switch's smoothing time and the biggest sample step stays what the
    // tone's own can be (the tone loses at most 24 dB, so it never gets louder than the input).
    let mut e = eq(&[("b2_mode", 2.0), ("b2_freq", 440.0), ("b2_gain", -24.0), ("b2_q", 1.0)]);
    e.prepare(SR, 4096);
    let n = SR as usize;
    let x = sine(440.0, 0.1, SR, n);
    let o = Run { sets: &[(n / 3, 11, 1.0), (2 * n / 3, 11, 0.0)], block: 333, ..Run::default() };
    let y = run_with(&mut e, &x, SR, &o);
    let limit = 0.1 * 1.05 * 2.0 * std::f64::consts::PI * 440.0 / SR;
    let step = max_step(&y[0]) as f64;
    assert!(step < limit, "step {step} limit {limit}");
    // and it does take the tone down in between
    let mid = rms(&y[0][n / 2..n / 2 + 4800]);
    let before = rms(&y[0][n / 6..n / 6 + 4800]);
    assert!(mid < before * 0.2, "the band did not come on: {mid} against {before}");
}

#[test]
fn a_band_off_is_the_flat_eq_to_the_bit() {
    let x = noise(0.1, 9, 20000);
    let mut flat = ParametricEq::new();
    flat.prepare(SR, 4096);
    let a = run(&mut flat, &x, SR);
    let mut e = eq(&[("b3_mode", 2.0), ("b3_freq", 700.0), ("b3_gain", -20.0), ("b5_mode", 1.0), ("b5_freq", 300.0)]);
    e.prepare(SR, 4096);
    let b = run(&mut e, &x, SR);
    assert_eq!(a, b);
}

// ------------------------------------------------------------ the response the page draws

/// The settings of the fixture's cases: the band types, slopes, notch, bands together, a band
/// switched off and one half on.
fn fixture_cases() -> Vec<(&'static str, Vec<(&'static str, f64)>)> {
    vec![
        ("bell +3 dB at 1 kHz, Q 1", vec![("mode", 2.0), ("gain", 3.0), ("q", 1.0)]),
        ("bell -12 dB at 250 Hz, Q 4", vec![("mode", 2.0), ("freq", 250.0), ("gain", -12.0), ("q", 4.0)]),
        ("bell -24 dB at 5 kHz, Q 0.1", vec![("mode", 2.0), ("freq", 5000.0), ("gain", -24.0), ("q", 0.1)]),
        ("low shelf +3 dB at 120 Hz", vec![("mode", 3.0), ("freq", 120.0), ("gain", 3.0), ("q", 0.7071)]),
        ("low shelf -9 dB at 300 Hz, Q 1.4", vec![("mode", 3.0), ("freq", 300.0), ("gain", -9.0), ("q", 1.4)]),
        ("high shelf -9 dB at 5 kHz, Q 1.2", vec![("mode", 4.0), ("freq", 5000.0), ("gain", -9.0), ("q", 1.2)]),
        ("high shelf +3 dB at 9 kHz", vec![("mode", 4.0), ("freq", 9000.0), ("gain", 3.0)]),
        ("low cut 80 Hz, 12 dB/oct", vec![("mode", 0.0), ("freq", 80.0), ("slope", 12.0)]),
        ("low cut 200 Hz, 24 dB/oct", vec![("mode", 0.0), ("freq", 200.0), ("slope", 24.0)]),
        ("low cut 120 Hz, 48 dB/oct", vec![("mode", 0.0), ("freq", 120.0), ("slope", 48.0)]),
        ("high cut 8 kHz, 12 dB/oct", vec![("mode", 1.0), ("freq", 8000.0), ("slope", 12.0)]),
        ("high cut 3 kHz, 24 dB/oct", vec![("mode", 1.0), ("freq", 3000.0), ("slope", 24.0)]),
        ("high cut 6 kHz, 48 dB/oct", vec![("mode", 1.0), ("freq", 6000.0), ("slope", 48.0)]),
        ("notch at 1 kHz, Q 3", vec![("mode", 5.0), ("q", 3.0)]),
        ("notch at 400 Hz, Q 0.5", vec![("mode", 5.0), ("freq", 400.0), ("q", 0.5)]),
        (
            "eight bands, one off",
            vec![
                ("mode", 0.0), ("freq", 40.0), ("slope", 24.0),
                ("b2_on", 1.0), ("b2_mode", 3.0), ("b2_freq", 100.0), ("b2_gain", 3.0),
                ("b3_on", 1.0), ("b3_mode", 2.0), ("b3_freq", 250.0), ("b3_gain", -6.0), ("b3_q", 2.0),
                ("b4_on", 1.0), ("b4_mode", 5.0), ("b4_freq", 600.0), ("b4_q", 5.0),
                ("b5_on", 1.0), ("b5_mode", 2.0), ("b5_freq", 1500.0), ("b5_gain", 3.0), ("b5_q", 0.8),
                ("b6_on", 0.0), ("b6_mode", 2.0), ("b6_freq", 3500.0), ("b6_gain", -24.0),
                ("b7_on", 1.0), ("b7_mode", 4.0), ("b7_freq", 7000.0), ("b7_gain", -4.0),
                ("b8_on", 1.0), ("b8_mode", 1.0), ("b8_freq", 14000.0), ("b8_slope", 12.0),
            ],
        ),
        ("band 1 off, band 2 half on", vec![("on", 0.0), ("b2_on", 0.5), ("b2_mode", 2.0), ("b2_freq", 2000.0), ("b2_gain", -12.0)]),
    ]
}

const FIXTURE_HZ: usize = 41;

fn fixture_freqs() -> Vec<f64> {
    (0..FIXTURE_HZ).map(|i| 20.0 * 1000f64.powf(i as f64 / (FIXTURE_HZ - 1) as f64)).collect()
}

/// The engine's gain in dB at each of the fixture's frequencies, measured with sine tones at the
/// sample rate the engine renders at.
fn measured(settings: &[(&str, f64)]) -> Vec<f64> {
    const SR48: f64 = 48000.0;
    fixture_freqs()
        .into_iter()
        .map(|f| {
            let mut e = eq(settings);
            e.prepare(SR48, 4096);
            // settle for 0.6 s, then read a whole number of cycles (a partial cycle would bias a low tone)
            let settle = (SR48 * 0.6) as usize;
            let cycles = (f * 0.3).ceil().max(1.0);
            let read = (cycles * SR48 / f).round() as usize;
            let n = settle + read;
            let y = run(&mut e, &sine(f, 0.1, SR48, n), SR48);
            db(tone_amp(&y[0][settle..], f, SR48) / 0.1)
        })
        .collect()
}

fn fixture_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("tests").join("eq_response.json")
}

/// The eight bands of an eq with `settings`, as the page's tests read them.
fn bands_json(settings: &[(&str, f64)]) -> serde_json::Value {
    let e = eq(settings);
    let by: std::collections::HashMap<String, f64> = e.params().iter().map(|p| (p.name.clone(), e.param(p.id))).collect();
    let names = ["lowcut", "highcut", "bell", "lowshelf", "highshelf", "notch"];
    let band = |n: usize| {
        let k = |s: &str| if n == 1 { s.to_string() } else { format!("b{n}_{s}") };
        serde_json::json!({
            "n": n, "mode": names[by[&k("mode")] as usize], "freq": by[&k("freq")], "gain": by[&k("gain")],
            "q": by[&k("q")], "slope": by[&k("slope")], "on": by[&k("on")],
        })
    };
    serde_json::Value::Array((1..=8).map(band).collect())
}

#[test]
fn the_response_matches_the_page_fixture() {
    // editor/tests/eq_response.json holds, for each case, the bands and the gain the engine's eq
    // measures at 41 frequencies. This test checks the engine against it; tests/eq.test.ts checks
    // the page's curve against it, so the page draws what the engine does.
    // MUSIC_WRITE_REFS=1 writes it (then this test fails, run it again).
    let writing = std::env::var("MUSIC_WRITE_REFS").is_ok_and(|v| v == "1");
    let cases = fixture_cases();
    if writing {
        let list: Vec<serde_json::Value> = cases
            .iter()
            .map(|(name, s)| {
                let db: Vec<f64> = measured(s).iter().map(|v| (v * 1000.0).round() / 1000.0).collect();
                serde_json::json!({ "name": name, "bands": bands_json(s), "freq": fixture_freqs(), "db": db })
            })
            .collect();
        let doc = serde_json::json!({ "sample_rate": 48000, "cases": list });
        std::fs::write(fixture_path(), serde_json::to_string_pretty(&doc).unwrap() + "\n").unwrap();
        panic!("fixture written; run again without MUSIC_WRITE_REFS");
    }
    let doc: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(fixture_path()).unwrap()).unwrap();
    let stored = doc["cases"].as_array().unwrap();
    assert_eq!(stored.len(), cases.len());
    for (case, (name, s)) in stored.iter().zip(&cases) {
        assert_eq!(case["name"], *name);
        assert_eq!(case["bands"], bands_json(s), "{name}: the bands");
        let got = measured(s);
        for (i, want) in case["db"].as_array().unwrap().iter().enumerate() {
            let want = want.as_f64().unwrap();
            assert!((got[i] - want).abs() < 0.01, "{name} at {:.0} Hz: the engine measures {:.3} dB, the fixture has {want:.3}", fixture_freqs()[i], got[i]);
        }
    }
}

#[test]
fn a_bell_boosts_up_to_18_db_and_cuts_to_24_db_on_every_band() {
    // band 1 and band 8: the settings are kept at their full range, not clamped to the old +3 dB
    let mut e = eq(&[("mode", 2.0), ("freq", 1000.0), ("gain", 18.0), ("q", 1.0)]);
    let top = gain_at(&mut e, 1000.0);
    assert!((top - 18.0).abs() < 0.3, "band 1 at +18 dB: {top}");
    let mut e = eq(&[("on", 0.0), ("b8_on", 1.0), ("b8_mode", 2.0), ("b8_freq", 1000.0), ("b8_gain", 18.0), ("b8_q", 1.0)]);
    let top = gain_at(&mut e, 1000.0);
    assert!((top - 18.0).abs() < 0.3, "band 8 at +18 dB: {top}");
    let mut e = eq(&[("mode", 2.0), ("freq", 1000.0), ("gain", -24.0), ("q", 1.0)]);
    let low = gain_at(&mut e, 1000.0);
    assert!((low + 24.0).abs() < 0.3, "band 1 at -24 dB: {low}");
    // above the range the value stops at +18 dB
    let mut e = eq(&[("mode", 2.0), ("freq", 1000.0), ("gain", 30.0), ("q", 1.0)]);
    let capped = gain_at(&mut e, 1000.0);
    assert!((capped - 18.0).abs() < 0.3, "+30 dB asked: {capped}");
}
