//! `multiband` and `splitter`: the crossover sum against flat, gain reduction in one band, solo,
//! bypass, level, mute, and that a band change does not click. Test tones are -20 dBFS or quieter.
//!
//! Run: cargo test -p music-dsp --test bands

use dsp::testutil::*;
use engine::device::Device;
use rustfft::{num_complex::Complex, FftPlanner};

const SR: f64 = 48000.0;

fn fresh(spec: &str) -> Box<dyn Device> {
    let mut d = dsp::spec::parse(spec).unwrap_or_else(|e| panic!("{spec}: {e}"));
    d.prepare(SR, 4096);
    d
}

fn impulse_response_flatness(spec: &str, sr: f64, n: usize) -> f64 {
    let mut d = dsp::spec::parse(spec).unwrap();
    d.prepare(sr, 4096);
    // quiet, and at a frame other than 0
    let at = 100;
    let x = impulse(n, at, 0.1);
    let y = run(d.as_mut(), &x, sr);
    let mut buf: Vec<Complex<f64>> = y[0][at..].iter().map(|&v| Complex::new(v as f64 / 0.1, 0.0)).collect();
    let fft = FftPlanner::new().plan_fft_forward(buf.len());
    fft.process(&mut buf);
    let mut worst = 0f64;
    for b in buf.iter().take(buf.len() / 2) {
        let m = 20.0 * b.norm().log10();
        if m.abs() > worst {
            worst = m.abs();
        }
    }
    worst
}

#[test]
fn the_bands_add_up_flat() {
    for (spec, what) in [
        ("multiband bands=2 b1_ratio=1 b2_ratio=1", "2 bands, ratio 1"),
        ("multiband bands=3 b1_ratio=1 b2_ratio=1 b3_ratio=1", "3 bands, ratio 1"),
        ("multiband bands=4 cross1=70Hz cross2=500Hz cross3=5000Hz b1_ratio=1 b2_ratio=1 b3_ratio=1 b4_ratio=1", "4 bands, ratio 1"),
        ("multiband bands=4 b1_bypass=1 b2_bypass=1 b3_bypass=1 b4_bypass=1", "4 bands, all bypassed"),
        ("splitter bands=2 cross1=400Hz", "2 band split"),
        ("splitter bands=3 cross1=200Hz cross2=3000Hz", "3 band split"),
    ] {
        let worst = impulse_response_flatness(spec, SR, 96000);
        println!("{what}: largest deviation from flat {worst:.2e} dB");
        assert!(worst < 0.001, "{what}: {worst} dB");
    }
    // and at other sample rates, and with the crossovers near the top
    for sr in [44100.0, 96000.0] {
        let worst = impulse_response_flatness("multiband bands=4 cross1=200Hz cross2=4000Hz cross3=15000Hz b1_ratio=1 b2_ratio=1 b3_ratio=1 b4_ratio=1", sr, 96000);
        println!("4 bands at {sr}: {worst:.2e} dB");
        assert!(worst < 0.001, "{sr}: {worst} dB");
    }
}

/// Three tones, one in each of three bands, quiet enough to sit below any threshold of interest.
fn three_tones(n: usize) -> ([Vec<f32>; 2], [f64; 3]) {
    let hz = [30.0, 800.0, 17000.0];
    let mut x = silence(n);
    for f in hz {
        let t = sine(f, 0.03, SR, n);
        for c in 0..2 {
            for i in 0..n {
                x[c][i] += t[c][i];
            }
        }
    }
    (x, hz)
}

fn amps(y: &[Vec<f32>; 2], hz: &[f64; 3]) -> [f64; 3] {
    let from = y[0].len() / 2;
    [tone_amp(&y[0][from..], hz[0], SR), tone_amp(&y[0][from..], hz[1], SR), tone_amp(&y[0][from..], hz[2], SR)]
}

const CROSS: &str = "bands=3 cross1=100Hz cross2=6000Hz";

fn change_db(spec: &str) -> [f64; 3] {
    let n = 96000;
    let (x, hz) = three_tones(n);
    let dry = amps(&x, &hz);
    let mut d = fresh(spec);
    let y = run(d.as_mut(), &x, SR);
    let wet = amps(&y, &hz);
    [db(wet[0] / dry[0]), db(wet[1] / dry[1]), db(wet[2] / dry[2])]
}

#[test]
fn gain_reduction_lands_in_the_band_set_to_compress() {
    // the crossovers sit far from the tones, so band leakage stays out of the number. The middle
    // tone is -30.5 dBFS (the detector reads about 0.95 of the peak, -0.4 dB): 12.1 dB over a -43 dB
    // threshold at 4:1 is 9.1 dB of reduction
    let quiet = "b1_threshold=0dB b3_threshold=0dB";
    let c = change_db(&format!("multiband {CROSS} {quiet} b2_threshold=-43dB b2_ratio=4 b2_attack=1ms b2_release=50ms"));
    println!("band 2 compressed: {:.2} {:.2} {:.2} dB", c[0], c[1], c[2]);
    assert!((c[1] + 9.1).abs() < 0.7, "the middle band moved {} dB", c[1]);
    assert!(c[0].abs() < 0.2 && c[2].abs() < 0.2, "the other bands moved {} {}", c[0], c[2]);
    // the same reduction in the top band
    let c = change_db(&format!("multiband bands=3 cross1=100Hz cross2=4000Hz b1_threshold=0dB b2_threshold=0dB b3_threshold=-43dB b3_ratio=4 b3_attack=1ms b3_release=50ms"));
    println!("band 3 compressed: {:.2} {:.2} {:.2} dB", c[0], c[1], c[2]);
    assert!((c[2] + 9.1).abs() < 0.7, "the top band moved {} dB", c[2]);
    assert!(c[0].abs() < 0.2 && c[1].abs() < 0.2, "the other bands moved {} {}", c[0], c[1]);
    // each band's makeup is its own
    let c = change_db(&format!("multiband {CROSS} b1_threshold=0dB b2_threshold=0dB b3_threshold=0dB b1_makeup=-6dB b2_makeup=3dB"));
    println!("makeup: {:.2} {:.2} {:.2} dB", c[0], c[1], c[2]);
    assert!((c[0] + 6.0).abs() < 0.2 && (c[1] - 3.0).abs() < 0.2 && c[2].abs() < 0.2, "{c:?}");
}

#[test]
fn compression_tracks_the_level_of_its_own_band() {
    // 6 dB less into a band gives 6 dB less at 1:1 and 1.5 dB less at 4:1
    let n = 96000;
    let spec = format!("multiband {CROSS} b2_threshold=-50dB b2_ratio=4 b2_attack=1ms b2_release=50ms b1_threshold=0dB b3_threshold=0dB");
    let out = |amp: f32| {
        let x = sine(800.0, amp, SR, n);
        let mut d = fresh(&spec);
        let y = run(d.as_mut(), &x, SR);
        tone_amp(&y[0][n / 2..], 800.0, SR)
    };
    let drop = db(out(0.05) / out(0.025));
    println!("6 dB change in at 4:1 changes the output by {drop:.2} dB");
    assert!((drop - 1.5).abs() < 0.2, "{drop}");
}

#[test]
fn solo_plays_only_the_soloed_band() {
    let c = change_db(&format!("multiband {CROSS} b1_threshold=0dB b2_threshold=0dB b3_threshold=0dB b2_solo=1"));
    println!("band 2 solo: {:.2} {:.2} {:.2} dB", c[0], c[1], c[2]);
    assert!(c[1].abs() < 0.2, "the soloed band moved {} dB", c[1]);
    assert!(c[0] < -30.0 && c[2] < -30.0, "the other bands leaked {} {} dB", c[0], c[2]);
    // two bands at once
    let c = change_db(&format!("multiband {CROSS} b1_threshold=0dB b2_threshold=0dB b3_threshold=0dB b1_solo=1 b3_solo=1"));
    println!("bands 1 and 3 solo: {:.2} {:.2} {:.2} dB", c[0], c[1], c[2]);
    assert!(c[0].abs() < 0.2 && c[2].abs() < 0.2 && c[1] < -30.0, "{c:?}");
}

#[test]
fn a_bypassed_band_is_uncompressed_and_keeps_no_makeup() {
    let spec = format!("multiband {CROSS} b1_threshold=0dB b3_threshold=0dB b2_threshold=-50dB b2_ratio=10 b2_makeup=12dB b2_bypass=1");
    let c = change_db(&spec);
    println!("band 2 bypassed: {:.2} {:.2} {:.2} dB", c[0], c[1], c[2]);
    assert!(c[1].abs() < 0.2, "the bypassed band moved {} dB", c[1]);
    assert!(c[0].abs() < 0.2 && c[2].abs() < 0.2, "{c:?}");
    // solo and bypass together: the soloed bypassed band still plays as it came
    let c = change_db(&format!("{spec} b2_solo=1"));
    assert!(c[1].abs() < 0.2 && c[0] < -30.0 && c[2] < -30.0, "{c:?}");
}

#[test]
fn splitter_level_and_mute_work_per_band() {
    let base = "splitter bands=3 cross1=100Hz cross2=6000Hz";
    let c = change_db(&format!("{base} b1_level=-6dB b2_level=3dB"));
    println!("levels: {:.2} {:.2} {:.2} dB", c[0], c[1], c[2]);
    assert!((c[0] + 6.0).abs() < 0.2 && (c[1] - 3.0).abs() < 0.2 && c[2].abs() < 0.2, "{c:?}");
    let c = change_db(&format!("{base} b3_mute=1"));
    println!("band 3 muted: {:.2} {:.2} {:.2} dB", c[0], c[1], c[2]);
    assert!(c[0].abs() < 0.2 && c[1].abs() < 0.2 && c[2] < -30.0, "{c:?}");
    let c = change_db(&format!("{base} b1_mute=1 b2_mute=1"));
    assert!(c[2].abs() < 0.2 && c[0] < -30.0 && c[1] < -30.0, "{c:?}");
    // two bands: the third band's setting does nothing and the second band is everything above
    let c = change_db("splitter bands=2 cross1=200Hz b2_level=-6dB b3_level=-30dB");
    println!("2 bands: {:.2} {:.2} {:.2} dB", c[0], c[1], c[2]);
    assert!(c[0].abs() < 0.2 && (c[1] + 6.0).abs() < 0.2 && (c[2] + 6.0).abs() < 0.2, "{c:?}");
}

/// A setting changing during a tone moves the output no faster than the tone itself does.
fn no_click(spec: &str, param: &str, to: f64) {
    let n = 48000;
    let x = sine(1000.0, 0.1, SR, n);
    let dry = max_step(&x[0]) as f64;
    let mut d = fresh(spec);
    let id = d.params().iter().find(|p| p.name == param).unwrap().id;
    let y = run_with(d.as_mut(), &x, SR, &Run { sets: &[(24000, id, to)], ..Default::default() });
    let step = max_step(&y[0]) as f64;
    println!("{spec}: {param} to {to}: largest step {step:.4}, dry {dry:.4}");
    assert!(step < dry * 3.0, "{spec}: {param} clicked: step {step} against {dry}");
    assert!(all_finite(&y));
}

#[test]
fn band_changes_do_not_click() {
    let c = "multiband bands=4 cross1=100Hz cross2=500Hz cross3=5000Hz b2_threshold=-30dB";
    no_click(c, "b2_bypass", 1.0);
    no_click(c, "b2_solo", 1.0);
    no_click(c, "b3_solo", 1.0);
    no_click(c, "bands", 2.0);
    no_click(c, "cross2", 2000.0);
    no_click(c, "b2_makeup", 18.0);
    let c = "splitter bands=3 cross1=200Hz cross2=2000Hz";
    no_click(c, "b2_mute", 1.0);
    no_click(c, "b2_level", -30.0);
    no_click(c, "bands", 2.0);
    no_click(c, "cross1", 900.0);
}

#[test]
fn automation_moves_band_values_and_the_effect_settles() {
    // a lane on the band makeup: the output follows it
    let n = 48000;
    let x = sine(800.0, 0.05, SR, n);
    let mut d = fresh(&format!("multiband {CROSS} b1_threshold=0dB b2_threshold=0dB b3_threshold=0dB"));
    let id = d.params().iter().find(|p| p.name == "b2_makeup").unwrap().id;
    let lane: Vec<f32> = (0..n).map(|i| if i < n / 2 { 0.0 } else { 6.0 }).collect();
    let y = run_with(d.as_mut(), &x, SR, &Run { lanes: &[(id, lane)], ..Default::default() });
    let a = tone_amp(&y[0][12000..24000], 800.0, SR);
    let b = tone_amp(&y[0][36000..], 800.0, SR);
    println!("a makeup lane: {:.2} dB change", db(b / a));
    assert!((db(b / a) - 6.0).abs() < 0.1, "{}", db(b / a));
}

#[test]
fn silence_noise_and_extreme_settings_stay_finite() {
    let n = 48000;
    for spec in [
        "multiband bands=4 cross1=20Hz cross2=20Hz cross3=20000Hz b1_threshold=-60dB b1_ratio=20 b1_attack=0.1ms b1_release=5ms b1_makeup=24dB",
        "multiband bands=2 b2_threshold=-60dB b2_ratio=20 b2_attack=0.1ms b2_release=5ms",
        "splitter bands=3 cross1=20000Hz cross2=20Hz b1_level=12dB b2_level=12dB b3_level=12dB",
    ] {
        for x in [silence(n), noise(0.5, 9, n), sine(30.0, 0.1, SR, n)] {
            let mut d = fresh(spec);
            let y = run(d.as_mut(), &x, SR);
            assert!(all_finite(&y), "{spec}");
            assert!(peak(&y[0]) < 40.0, "{spec}: peak {}", peak(&y[0]));
        }
    }
}
