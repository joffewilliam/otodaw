//! The vocoder (`vocoder`): the output follows the band envelope of the modulator (the side-chain
//! key) and takes its fine structure from the carrier (the input). Signals are at -20 dBFS or
//! quieter; nothing is played aloud.

use dsp::testutil::*;
use engine::device::Device;
use rustfft::num_complex::Complex32;
use rustfft::FftPlanner;

const SR: f64 = 48000.0;

fn build(spec: &str) -> Box<dyn Device> {
    let mut d = dsp::spec::parse(spec).unwrap_or_else(|e| panic!("{spec}: {e}"));
    d.prepare(SR, 4096);
    d
}

fn voc(spec: &str, carrier: &[Vec<f32>; 2], key: &[Vec<f32>; 2]) -> [Vec<f32>; 2] {
    let mut d = build(spec);
    run_with(d.as_mut(), carrier, SR, &Run { sidechain: Some(key), ..Run::default() })
}

/// Energy of `x` between `lo` and `hi` Hz (power spectrum of the whole slice, Hann window).
fn band_energy(x: &[f32], lo: f64, hi: f64) -> f64 {
    let n = x.len().next_power_of_two() / 2;
    let fft = FftPlanner::<f32>::new().plan_fft_forward(n);
    let mut buf: Vec<Complex32> = (0..n).map(|i| Complex32::new(x[i] * (0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / n as f64).cos() as f32), 0.0)).collect();
    fft.process(&mut buf);
    let df = SR / n as f64;
    (1..n / 2).filter(|&k| (k as f64 * df) >= lo && (k as f64 * df) < hi).map(|k| buf[k].norm_sqr() as f64).sum()
}

fn tone(hz: f64, amp: f32, n: usize) -> [Vec<f32>; 2] {
    sine(hz, amp, SR, n)
}

#[test]
fn the_output_has_the_spectrum_of_the_modulator_and_the_fine_structure_of_the_carrier() {
    // white noise carrier, a tone as the modulator: the sound sits in the band of the tone
    let n = 48000;
    let carrier = noise(0.05, 4, n);
    for hz in [300.0, 1000.0, 4000.0] {
        let key = tone(hz, 0.1, n);
        let y = voc("vocoder bands=24 sibilance=0", &carrier, &key);
        let seg = &y[0][12000..];
        let near = band_energy(seg, hz / 1.35, hz * 1.35);
        let far = band_energy(seg, hz * 2.6, hz * 6.0).max(band_energy(seg, 60.0, hz / 2.6));
        println!("modulator {hz} Hz: {:.1} dB more energy within a third of an octave than far from it", 10.0 * (near / far).log10());
        assert!(near > 100.0 * far, "modulator {hz} Hz: near {near:e}, far {far:e}");
        assert!(all_finite(&y));
    }
}

#[test]
fn the_output_level_follows_the_modulators_band_envelope_over_time() {
    // the modulator is a 1 kHz tone gated 0.2 s on, 0.2 s off; the carrier is steady noise
    let n = 48000;
    let mut key = tone(1000.0, 0.1, n);
    for i in 0..n {
        if (i / 9600) % 2 == 1 {
            key[0][i] = 0.0;
            key[1][i] = 0.0;
        }
    }
    let y = voc("vocoder bands=16 attack=1ms release=10ms sibilance=0", &noise(0.05, 5, n), &key);
    let on = rms(&y[0][2400..9000]);
    let off = rms(&y[0][9600 + 4800..19200 - 480]);
    let on2 = rms(&y[0][19200 + 2400..28800 - 600]);
    println!("level while the modulator plays {:.1} dB, while it is off {:.1} dB, second gate {:.1} dB", db(on), db(off), db(on2));
    assert!(db(on) - db(off) > 40.0, "{:.1} dB between on and off", db(on) - db(off));
    assert!((db(on) - db(on2)).abs() < 3.0, "the two gates differ by {:.1} dB", db(on) - db(on2));
    // a louder modulator band gives a louder output, in proportion
    let loud = voc("vocoder bands=16 sibilance=0", &noise(0.05, 5, n), &tone(1000.0, 0.2, n));
    let quiet = voc("vocoder bands=16 sibilance=0", &noise(0.05, 5, n), &tone(1000.0, 0.1, n));
    let d = db(rms(&loud[0][20000..])) - db(rms(&quiet[0][20000..]));
    println!("modulator 6 dB louder: output {d:+.2} dB");
    assert!((d - 6.02).abs() < 0.5, "{d} dB");
}

#[test]
fn the_carrier_gives_the_pitch() {
    // a 220 Hz saw-like carrier (a sum of harmonics) under a 1 kHz modulator: the output has the carrier's harmonics, not a 1 kHz tone
    let n = 48000;
    let mut carrier = silence(n);
    for h in 1..=40 {
        let t = tone(220.0 * h as f64, 0.02 / h as f32, n);
        for i in 0..n {
            carrier[0][i] += t[0][i];
            carrier[1][i] += t[0][i];
        }
    }
    let y = voc("vocoder bands=32 sibilance=0", &carrier, &noise(0.1, 6, n));
    let seg = &y[0][12000..];
    let a = tone_amp(seg, 220.0 * 4.0, SR);
    let between = tone_amp(seg, 220.0 * 4.5, SR);
    println!("harmonic {a:e}, between harmonics {between:e}");
    assert!(a > 20.0 * between, "the carrier's harmonic is {:.1} dB over the gap", db(a / between));
}

#[test]
fn with_no_key_the_input_is_its_own_modulator_and_a_silent_key_is_silence() {
    let n = 24000;
    let x = noise(0.05, 8, n);
    let mut d = build("vocoder");
    let own = run(d.as_mut(), &x, SR);
    assert!(rms(&own[0][4800..]) > 1e-5, "no key: silent");
    let y = voc("vocoder", &x, &silence(n));
    println!("silent key: peak {:e}", peak(&y[0]));
    assert!(peak(&y[0]) == 0.0 && peak(&y[1]) == 0.0, "a silent modulator did not give silence");
}

#[test]
fn the_band_count_changes_the_sound_and_every_count_is_stable() {
    let n = 24000;
    let x = noise(0.05, 9, n);
    let key = tone(700.0, 0.1, n);
    let mut last: Option<Vec<f32>> = None;
    for bands in [4, 8, 16, 24, 32] {
        let y = voc(&format!("vocoder bands={bands}"), &x, &key);
        assert!(all_finite(&y) && peak(&y[0]) < 1.0, "bands {bands}: peak {}", peak(&y[0]));
        assert!(rms(&y[0][6000..]) > 1e-4, "bands {bands}: silent");
        if let Some(l) = &last {
            assert!(*l != y[0], "bands {bands} gave the same sound as the last count");
        }
        last = Some(y[0].clone());
    }
    assert!(dsp::spec::parse("vocoder bands=3").is_err() && dsp::spec::parse("vocoder bands=33").is_err());
}

#[test]
fn sibilance_adds_the_highs_of_the_modulator() {
    let n = 48000;
    // a modulator of noise above 7 kHz: no band reaches it at a high of 4 kHz
    let key = {
        let mut hp = dsp::spec::parse("filter hp 7kHz").unwrap();
        hp.prepare(SR, 4096);
        run(hp.as_mut(), &noise(0.2, 11, n), SR)
    };
    let carrier = tone(200.0, 0.05, n);
    let off = voc("vocoder sibilance=0 high=4kHz", &carrier, &key);
    let on = voc("vocoder sibilance=1 high=4kHz", &carrier, &key);
    let (e_off, e_on) = (band_energy(&off[0][12000..], 6000.0, 16000.0), band_energy(&on[0][12000..], 6000.0, 16000.0));
    println!("energy above 6 kHz: sibilance 0 {:.1} dB, 1 {:.1} dB", 10.0 * e_off.max(1e-30).log10(), 10.0 * e_on.log10());
    assert!(e_on > 30.0 * e_off.max(1e-12), "sibilance added only {:.1} dB", 10.0 * (e_on / e_off.max(1e-12)).log10());
}

#[test]
fn mix_zero_is_the_carrier_to_the_bit_and_reset_clears_the_tail() {
    let n = 12000;
    let x = noise(0.05, 12, n);
    let y = voc("vocoder mix=0", &x, &tone(500.0, 0.1, n));
    assert!(y[0] == x[0] && y[1] == x[1], "mix 0 changed the carrier");
    let mut d = build("vocoder");
    let key = tone(500.0, 0.1, n);
    let _ = run_with(d.as_mut(), &x, SR, &Run { sidechain: Some(&key), ..Run::default() });
    d.reset();
    let z = run_with(d.as_mut(), &silence(n), SR, &Run { sidechain: Some(&silence(n)), ..Run::default() });
    assert!(peak(&z[0]) == 0.0 && peak(&z[1]) == 0.0, "reset left {}", peak(&z[0]));
}

#[test]
fn the_block_size_does_not_change_a_frame_with_a_key() {
    let n = 20000;
    let x = noise(0.05, 13, n);
    let key = noise(0.1, 14, n);
    let mut reference: Option<[Vec<f32>; 2]> = None;
    for block in [1usize, 33, 512, 4096] {
        let mut d = build("vocoder bands=20");
        let y = run_with(d.as_mut(), &x, SR, &Run { block, sidechain: Some(&key), ..Run::default() });
        match &reference {
            None => reference = Some(y),
            Some(r) => assert!(r[0] == y[0] && r[1] == y[1], "block {block} differs"),
        }
    }
}

#[test]
fn loud_or_broken_input_stays_finite() {
    let n = 12000;
    let mut x = noise(1.0, 15, n);
    x[0][100] = f32::NAN;
    x[1][200] = f32::INFINITY;
    let mut key = noise(1.0, 16, n);
    key[0][300] = f32::NAN;
    let y = voc("vocoder gain=30dB release=500ms attack=0.5ms", &x, &key);
    assert!(all_finite(&y));
}
