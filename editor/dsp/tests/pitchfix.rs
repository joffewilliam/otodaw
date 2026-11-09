//! `pitchfix`: a detuned sine and a harmonic tone reach the scale note within a measured number of
//! cents, the latency reported is the real delay, strength and speed do what they say, the
//! formants stay put, and silence and noise stay clean. Test tones are -20 dBFS or quieter.
//!
//! Run: cargo test -p music-dsp --test pitchfix

use dsp::testutil::*;
use engine::device::Device;

const SR: f64 = 48000.0;

fn fresh(spec: &str) -> Box<dyn Device> {
    let mut d = dsp::spec::parse(spec).unwrap_or_else(|e| panic!("{spec}: {e}"));
    d.prepare(SR, 4096);
    d
}

/// The frequency of the strongest partial near `around`, from a finely stepped single-bin scan of
/// the last second.
fn pitch_of(y: &[f32], around: f64) -> f64 {
    let x = &y[y.len() - 48000..];
    let (mut lo, mut hi) = (around * 0.9, around * 1.1);
    for _ in 0..4 {
        let step = (hi - lo) / 40.0;
        let mut best = lo;
        let mut best_a = -1.0;
        let mut f = lo;
        while f <= hi {
            let a = tone_amp(x, f, SR);
            if a > best_a {
                best_a = a;
                best = f;
            }
            f += step;
        }
        lo = best - step;
        hi = best + step;
    }
    (lo + hi) * 0.5
}

fn cents(f: f64, to: f64) -> f64 {
    1200.0 * (f / to).log2()
}

fn pull(spec: &str, x: &[Vec<f32>; 2], from: f64, to: f64) -> f64 {
    let mut d = fresh(spec);
    let y = run(d.as_mut(), x, SR);
    assert!(all_finite(&y), "{spec}");
    let f = pitch_of(&y[0], to);
    let c = cents(f, to);
    println!("{spec}: {from} Hz came out {f:.2} Hz, {c:+.2} cents from {to} Hz");
    c
}

fn harmonic(f0: f64, amp: f32, n: usize) -> [Vec<f32>; 2] {
    let mut x = silence(n);
    let two_pi = 2.0 * std::f64::consts::PI;
    for i in 0..n {
        let t = i as f64 / SR;
        let mut v = 0.0;
        for k in 1..=6 {
            v += (two_pi * f0 * k as f64 * t).sin() / k as f64;
        }
        x[0][i] = (v as f32) * amp;
        x[1][i] = x[0][i];
    }
    x
}

#[test]
fn a_detuned_sine_goes_to_the_note() {
    let n = 3 * 48000;
    let chromatic = "pitchfix speed=0";
    for (hz, want) in [(450.0, 440.0), (430.0, 440.0), (225.0, 220.0), (880.0 * 1.02, 880.0), (140.0, 138.59)] {
        let c = pull(chromatic, &sine(hz, 0.1, SR, n), hz, want);
        assert!(c.abs() < 3.0, "{hz} Hz: {c} cents from {want}");
    }
}

#[test]
fn a_harmonic_tone_goes_to_the_note() {
    let n = 3 * 48000;
    for (f0, want) in [(216.0, 220.0), (445.0, 440.0), (147.0, 146.83)] {
        let x = harmonic(f0, 0.04, n);
        let c = pull("pitchfix speed=0", &x, f0, want);
        assert!(c.abs() < 3.0, "{f0} Hz: {c} cents from {want}");
    }
}

#[test]
fn the_scale_chooses_the_note() {
    let n = 3 * 48000;
    // 320 Hz is close to D#4 (311 Hz); C major has no D#, so the nearest note is E4 (329.63 Hz)
    let c = pull("pitchfix scale=major root=C speed=0", &sine(320.0, 0.1, SR, n), 320.0, 329.63);
    assert!(c.abs() < 3.0, "C major: {c}");
    // A minor has no D#: 300 Hz goes to D4 (293.66 Hz), the nearer of D4 and E4
    let c = pull("pitchfix scale=minor root=A speed=0", &sine(300.0, 0.1, SR, n), 300.0, 293.66);
    assert!(c.abs() < 3.0, "A minor: {c}");
    // chromatic takes the nearest semitone
    let c = pull("pitchfix scale=chromatic speed=0", &sine(303.0, 0.1, SR, n), 303.0, 311.13);
    assert!(c.abs() < 3.0, "chromatic: {c}");
    // custom notes only: E4 goes to G4, the only note allowed near it
    let c = pull(
        "pitchfix scale=custom speed=0 note_c=0 note_cs=0 note_d=0 note_ds=0 note_e=0 note_f=0 note_fs=0 note_gs=0 note_a=0 note_as=0 note_b=0",
        &sine(329.63, 0.1, SR, n),
        329.63,
        392.0,
    );
    assert!(c.abs() < 3.0, "custom: {c}");
    // no notes allowed: the pitch stays
    let c = pull(
        "pitchfix scale=custom speed=0 note_c=0 note_cs=0 note_d=0 note_ds=0 note_e=0 note_f=0 note_fs=0 note_g=0 note_gs=0 note_a=0 note_as=0 note_b=0",
        &sine(450.0, 0.1, SR, n),
        450.0,
        450.0,
    );
    assert!(c.abs() < 3.0, "no notes: {c}");
}

#[test]
fn strength_scales_the_correction() {
    let n = 3 * 48000;
    let x = sine(450.0, 0.1, SR, n);
    let c0 = pull("pitchfix speed=0 strength=0", &x, 450.0, 450.0);
    assert!(c0.abs() < 3.0, "strength 0 moved the pitch {c0} cents");
    // A4 is 38.91 cents below 450 Hz; half strength gives half of that
    let c = pull("pitchfix speed=0 strength=50%", &x, 450.0, 440.0);
    assert!((c - 19.46).abs() < 3.0, "half strength: {c} cents from the note");
}

#[test]
fn a_slow_speed_arrives_late() {
    let n = 96000;
    let x = sine(450.0, 0.1, SR, n);
    let at_end = |spec: &str, len: usize| {
        let mut d = fresh(spec);
        let y = run(d.as_mut(), &x, SR);
        let lat = d.latency() as usize;
        let tail = &y[0][..lat + len];
        let piece = &tail[tail.len() - 4096..];
        // a little past the latency, a 300 ms pull has barely moved; the instant one is there
        let mut best = (0.0, -1.0);
        let mut f = 420.0;
        while f <= 470.0 {
            let a = tone_amp(piece, f, SR);
            if a > best.1 {
                best = (f, a);
            }
            f += 0.2;
        }
        best.0
    };
    let instant = at_end("pitchfix speed=0", 4800);
    let slow = at_end("pitchfix speed=300ms", 4800);
    let slow_late = at_end("pitchfix speed=300ms", 72000);
    println!("after 100 ms: speed 0 {instant:.1} Hz, speed 300 ms {slow:.1} Hz; after 1.5 s {slow_late:.1} Hz");
    assert!((instant - 440.0).abs() < 3.0, "speed 0 at {instant}");
    assert!(slow > 445.0, "speed 300 ms already at {slow}");
    assert!((slow_late - 440.0).abs() < 3.0, "speed 300 ms never got there: {slow_late}");
}

#[test]
fn the_reported_latency_is_the_delay_of_the_sound() {
    let n = 48000;
    let d = fresh("pitchfix");
    let lat = d.latency() as usize;
    println!("latency {lat} frames, {:.1} ms", lat as f64 * 1000.0 / SR);
    // the same for every setting
    let other = fresh("pitchfix scale=custom speed=500ms strength=0 note_c=0");
    assert_eq!(other.latency() as usize, lat);
    for x in [noise(0.1, 17, n), sine(1000.0, 0.1, SR, n)] {
        // unvoiced (noise) and a tone left at its pitch both play at exactly the latency
        let mut d = fresh("pitchfix speed=0 strength=0");
        let y = run(d.as_mut(), &x, SR);
        assert_eq!(y[0].len(), n);
        let mut err = 0f64;
        let mut sig = 0f64;
        for i in 8000..n - lat {
            let e = (y[0][i + lat] - x[0][i]) as f64;
            err += e * e;
            sig += x[0][i] as f64 * x[0][i] as f64;
        }
        let residual = 10.0 * (err / sig.max(1e-30)).max(1e-30).log10();
        println!("output against the input moved by the latency: {residual:.1} dB");
        assert!(residual < -40.0, "residual {residual} dB");
    }
}

#[test]
fn level_stays_steady_while_shifting() {
    let n = 2 * 48000;
    let x = sine(450.0, 0.1, SR, n);
    let mut d = fresh("pitchfix speed=0");
    let y = run(d.as_mut(), &x, SR);
    let r = rms(&y[0][24000..]) / rms(&x[0][24000..]);
    println!("level through a pull: {:.2} dB", db(r));
    assert!(db(r).abs() < 1.0, "{} dB", db(r));
    // stereo stays stereo: the right channel is the same but scaled
    let mut x2 = sine(450.0, 0.1, SR, n);
    x2[1].iter_mut().for_each(|v| *v *= 0.25);
    let mut d = fresh("pitchfix speed=0");
    let y = run(d.as_mut(), &x2, SR);
    let ratio = rms(&y[1][24000..]) / rms(&y[0][24000..]);
    println!("right over left: {:.3}", ratio);
    assert!((ratio - 0.25).abs() < 0.02, "{ratio}");
}

#[test]
fn the_formant_stays_put_when_the_pitch_moves() {
    // pulses at 180 Hz through one resonance at 1800 Hz; 180 Hz pulled to A3 (220 Hz, +3.5 semitones)
    // moves the harmonics but should leave the peak of the envelope near 1800 Hz
    let n = 3 * 48000;
    let mut x = silence(n);
    let (f0, fc, q) = (180.0, 1800.0, 6.0);
    let period = (SR / f0) as usize;
    let mut z = (0.0f64, 0.0f64);
    let w = 2.0 * std::f64::consts::PI * fc / SR;
    let r = 1.0 - w / (2.0 * q);
    for i in 0..n {
        let u = if i % period == 0 { 0.5 } else { 0.0 };
        let y = u + 2.0 * r * w.cos() * z.0 - r * r * z.1;
        z = (y, z.0);
        x[0][i] = y as f32 * 0.03;
        x[1][i] = x[0][i];
    }
    let centroid = |y: &[f32], f: f64| {
        // energy-weighted harmonic frequency, 900 Hz to 3600 Hz
        let piece = &y[y.len() - 24000..];
        let (mut sum, mut total) = (0.0, 0.0);
        let mut k = 1;
        while k as f64 * f < 3600.0 {
            if k as f64 * f > 900.0 {
                let a = tone_amp(piece, k as f64 * f, SR);
                sum += a * a * k as f64 * f;
                total += a * a;
            }
            k += 1;
        }
        sum / total
    };
    let mut d = fresh("pitchfix speed=0 scale=custom note_c=0 note_cs=0 note_d=0 note_ds=0 note_e=0 note_f=0 note_fs=0 note_g=0 note_gs=0 note_a=1 note_as=0 note_b=0");
    let y = run(d.as_mut(), &x, SR);
    assert!(all_finite(&y));
    // A is the only note allowed
    let f = pitch_of(&y[0], 220.0);
    assert!((cents(f, 220.0)).abs() < 5.0, "pitch {f}");
    let dry_c = centroid(&x[0], f0);
    let wet_c = centroid(&y[0], f);
    let pure_shift = dry_c * (f / f0);
    println!("formant centre: dry {dry_c:.0} Hz, after a shift to {f:.1} Hz: {wet_c:.0} Hz (a plain resample would give {pure_shift:.0})");
    // nearer the dry position than the resampled one, and within 10 %
    assert!((wet_c - dry_c).abs() < (wet_c - pure_shift).abs() + 15.0, "the formant followed the pitch");
    assert!(((wet_c - dry_c) / dry_c).abs() < 0.1, "the formant moved {:.1} %", 100.0 * (wet_c - dry_c) / dry_c);
}

#[test]
fn a_tone_with_too_big_a_shift_is_limited_and_stays_clean() {
    let n = 2 * 48000;
    // only one note allowed, far from the input
    let x = sine(150.0, 0.1, SR, n);
    let mut d = fresh("pitchfix speed=0 scale=custom note_c=1 note_cs=0 note_d=0 note_ds=0 note_e=0 note_f=0 note_fs=0 note_g=0 note_gs=0 note_a=0 note_as=0 note_b=0");
    let y = run(d.as_mut(), &x, SR);
    assert!(all_finite(&y) && peak(&y[0]) < 0.3, "peak {}", peak(&y[0]));
}

#[test]
fn silence_and_noise_are_left_alone() {
    let n = 48000;
    let mut d = fresh("pitchfix speed=0");
    let lat = d.latency() as usize;
    let y = run(d.as_mut(), &silence(n), SR);
    assert!(y[0].iter().chain(y[1].iter()).all(|v| *v == 0.0), "silence came out as sound");
    for x in [noise(0.1, 3, n), noise(1.0, 4, n)] {
        let mut d = fresh("pitchfix speed=0");
        let y = run(d.as_mut(), &x, SR);
        assert!(all_finite(&y));
        // noise has no pitch: the output is the input, delayed
        let mut err = 0f64;
        let mut sig = 0f64;
        for i in 8000..n - lat {
            err += (y[0][i + lat] - x[0][i]) as f64 * (y[0][i + lat] - x[0][i]) as f64;
            sig += (x[0][i] as f64) * (x[0][i] as f64);
        }
        let r = 10.0 * (err / sig).log10();
        println!("noise through unchanged, residual {r:.1} dB");
        assert!(r < -40.0, "noise changed: {r} dB");
    }
}

#[test]
fn voice_on_off_and_held_pitch_do_not_click() {
    // a tone that fades out, stays silent, comes back and jumps to a new note with a continuous phase
    let n = 2 * 48000;
    let mut x = silence(n);
    let two_pi = 2.0 * std::f64::consts::PI;
    let mut ph = 0.0f64;
    for i in 0..n {
        let f = if i < 62000 { 450.0 } else { 610.0 };
        ph += two_pi * f / SR;
        let env = if i < 24000 {
            1.0
        } else if i < 28800 {
            1.0 - (i - 24000) as f64 / 4800.0
        } else if i < 48000 {
            0.0
        } else if i < 52800 {
            (i - 48000) as f64 / 4800.0
        } else {
            1.0
        };
        x[0][i] = (ph.sin() * env * 0.1) as f32;
        x[1][i] = x[0][i];
    }
    let dry = max_step(&x[0]) as f64;
    let mut d = fresh("pitchfix speed=0");
    let y = run(d.as_mut(), &x, SR);
    let step = max_step(&y[0]) as f64;
    println!("largest step {step:.4}, input's own {dry:.4}");
    assert!(step < dry * 3.0, "{step} against {dry}");
    assert!(all_finite(&y));
}
