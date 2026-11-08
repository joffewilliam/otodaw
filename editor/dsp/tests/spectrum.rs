//! The spectrum analyser (`spectrum`): the sound passes through unchanged, and the 64 band levels
//! it publishes follow the signal. Signals are at -20 dBFS or quieter; nothing is played aloud.

use dsp::spectrum::{band_edge, BANDS};
use dsp::testutil::*;
use engine::device::Device;
use std::sync::atomic::Ordering;

const SR: f64 = 48000.0;

fn build(spec: &str) -> Box<dyn Device> {
    let mut d = dsp::spec::parse(spec).unwrap_or_else(|e| panic!("{spec}: {e}"));
    d.prepare(SR, 4096);
    d
}

fn levels(d: &dyn Device) -> Vec<f32> {
    let t = d.tap().expect("the analyser publishes a tap");
    (0..BANDS).map(|k| f32::from_bits(t[k].load(Ordering::Relaxed))).collect()
}

fn band_of(hz: f64) -> usize {
    (0..BANDS).find(|&b| band_edge(b + 1) > hz).unwrap()
}

#[test]
fn the_output_is_the_input_to_the_bit() {
    let x = noise(0.1, 3, 30000);
    let mut d = build("spectrum");
    let y = run(d.as_mut(), &x, SR);
    assert!(y[0] == x[0] && y[1] == x[1], "the analyser changed the sound");
    assert_eq!(d.latency(), 0);
}

#[test]
fn a_tone_shows_in_its_band_at_its_level() {
    for (hz, amp) in [(100.0, 0.05f32), (440.0, 0.1), (1000.0, 0.1), (5000.0, 0.03), (12000.0, 0.1)] {
        let mut d = build("spectrum");
        let _ = run(d.as_mut(), &sine(hz, amp, SR, 24000), SR);
        let l = levels(d.as_ref());
        let want = 20.0 * (amp as f64).log10();
        let top = (0..BANDS).max_by(|&a, &b| l[a].partial_cmp(&l[b]).unwrap()).unwrap();
        println!("{hz} Hz at {want:.1} dB: peak band {top} (the tone's is {}), reads {:.1} dB", band_of(hz), l[top]);
        assert!((top as i64 - band_of(hz) as i64).abs() <= 1, "{hz} Hz: peak in band {top}, tone in band {}", band_of(hz));
        assert!((l[top] as f64 - want).abs() < 2.0, "{hz} Hz: reads {:.1} dB, tone is {want:.1} dB", l[top]);
        // far bands are far down
        let far = (0..BANDS).filter(|&b| (b as i64 - top as i64).abs() > 8).map(|b| l[b]).fold(-200f32, f32::max);
        assert!(far < l[top] - 30.0, "{hz} Hz: far bands at {far:.1} dB");
    }
}

#[test]
fn noise_reads_flat_in_energy_per_octave_and_silence_reads_the_floor() {
    let mut d = build("spectrum floor=-80dB");
    let _ = run(d.as_mut(), &silence(24000), SR);
    assert!(levels(d.as_ref()).iter().all(|&v| v == -80.0), "silence is not at the floor");
    // white noise: the wide upper bands read about the same (a band's peak bin over many bins)
    let mut d = build("spectrum");
    let _ = run(d.as_mut(), &noise(0.1, 5, 48000), SR);
    let l = levels(d.as_ref());
    let hi: Vec<f32> = l[40..60].to_vec();
    let spread = hi.iter().cloned().fold(-200f32, f32::max) - hi.iter().cloned().fold(200f32, f32::min);
    println!("noise, bands 40..60: spread {spread:.1} dB, level {:.1} dB", hi[0]);
    assert!(spread < 12.0, "spread {spread}");
}

#[test]
fn a_fall_takes_the_set_time_for_60_db() {
    for fall in [200.0, 1000.0] {
        let mut d = build(&format!("spectrum fall={fall}ms floor=-120dB"));
        let _ = run(d.as_mut(), &sine(1000.0, 0.1, SR, 24000), SR);
        let b = band_of(1000.0);
        // let the 2048-frame window empty of the tone, then time the fall
        let _ = run(d.as_mut(), &silence(2560), SR);
        let start = levels(d.as_ref())[b];
        let n = (fall / 1000.0 * SR / 4.0) as usize / 512 * 512;
        let _ = run(d.as_mut(), &silence(n), SR);
        let fell = start - levels(d.as_ref())[b];
        let want = 60.0 * (n as f64 / SR * 1000.0) / fall;
        println!("fall {fall} ms: {fell:.1} dB in {:.0} ms (want {want:.1})", n as f64 / SR * 1000.0);
        assert!((fell as f64 - want).abs() < 1.0, "fell {fell:.1} dB, want {want:.1}");
    }
}

#[test]
fn the_levels_do_not_depend_on_the_block_size_and_reset_clears_them() {
    let x = noise(0.1, 6, 30000);
    let mut reference: Option<Vec<u32>> = None;
    for block in [1usize, 100, 512, 4096] {
        let mut d = build("spectrum");
        let _ = run_with(d.as_mut(), &x, SR, &Run { block, ..Run::default() });
        let t = d.tap().unwrap();
        let bits: Vec<u32> = (0..=BANDS).map(|k| t[k].load(Ordering::Relaxed)).collect();
        match &reference {
            None => reference = Some(bits),
            Some(r) => assert!(*r == bits, "block {block} gave other levels"),
        }
    }
    let mut d = build("spectrum floor=-100dB");
    let _ = run(d.as_mut(), &x, SR);
    assert!(levels(d.as_ref()).iter().any(|&v| v > -60.0));
    d.reset();
    assert!(levels(d.as_ref()).iter().all(|&v| v <= -100.0 || v == -120.0), "reset left levels");
}

#[test]
fn loud_and_broken_input_stays_finite_and_the_count_grows() {
    let mut x = noise(1.0, 7, 12000);
    x[0][10] = f32::NAN;
    let mut d = build("spectrum");
    let y = run(d.as_mut(), &x, SR);
    assert!(all_finite(&y));
    let t = d.tap().unwrap();
    let c0 = t[BANDS].load(Ordering::Relaxed);
    let _ = run(d.as_mut(), &noise(0.1, 8, 4096), SR);
    assert!(t[BANDS].load(Ordering::Relaxed) > c0, "the update count did not grow");
    assert!(levels(d.as_ref()).iter().all(|v| v.is_finite()));
}
