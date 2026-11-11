//! `AudioData::resample_to` (pitched clips, `name^semis`): its images and aliases, measured with
//! single tones. With the Hann window it had before they were 44 dB down.

use engine::clip::AudioData;

const TAU: f64 = 2.0 * std::f64::consts::PI;

/// Amplitude of the component of `x` at `hz`, over 16384 frames from frame 3000 (a squared Hann
/// window, so a strong tone elsewhere in the band stays out of the figure).
fn amp_at(x: &[f32], sr: f64, hz: f64) -> f64 {
    let n = 16384;
    let (mut a, mut b, mut wsum) = (0f64, 0f64, 0f64);
    for i in 0..n {
        let w = (0.5 - 0.5 * (TAU * i as f64 / n as f64).cos()).powi(2);
        let p = TAU * hz * i as f64 / sr;
        let v = x[3000 + i] as f64 * w;
        a += v * p.cos();
        b += v * p.sin();
        wsum += w;
    }
    2.0 * (a * a + b * b).sqrt() / wsum
}

fn db(a: f64) -> f64 {
    20.0 * a.max(1e-30).log10()
}

/// A 0.5 tone at `hz`, long enough for 22000 frames at `to`, converted from `from` to `to`.
fn tone(hz: f64, from: u32, to: u32) -> Vec<f32> {
    let n = (22000.0 * from as f64 / to as f64) as usize + 10;
    let x: Vec<f32> = (0..n).map(|i| (0.5 * (TAU * hz * i as f64 / from as f64).sin()) as f32).collect();
    AudioData::mono(x).resample_to(from, to).left().to_vec()
}

#[test]
fn a_tone_keeps_its_level() {
    // +7 semitones (speed 1.4983), -5 semitones, an octave up and down, and 44.1 kHz
    for (from, to) in [(71919u32, 48000u32), (35959, 48000), (96000, 48000), (24000, 48000), (44100, 48000)] {
        let top = 0.85 * from.min(to) as f64 / 2.0;
        for hz in [100.0, 1000.0, 0.5 * top, top] {
            let y = tone(hz, from, to);
            let g = db(amp_at(&y, to as f64, hz) / 0.5);
            assert!(g.abs() < 0.01, "{from} -> {to}, {hz:.0} Hz: {g:+.4} dB");
        }
    }
}

#[test]
fn tones_over_the_new_nyquist_do_not_fold_back() {
    // pitched up: the source is read faster, and what lands over 24 kHz must go
    for (from, hz) in [(71919u32, 24500.0), (71919, 27000.0), (71919, 33000.0), (96000, 25000.0), (96000, 40000.0)] {
        let y = tone(hz, from, 48000);
        let folded = 48000.0 - hz;
        let left = db(amp_at(&y, 48000.0, folded.abs()) / 0.5);
        assert!(left < -90.0, "{from} -> 48000, {hz} Hz folds to {folded:.0} Hz at {left:.1} dB");
    }
}

#[test]
fn a_tone_leaves_no_image() {
    // pitched down: the source is read slower, and each tone has an image at (from - hz)
    for (from, hz) in [(35959u32, 1000.0), (35959, 12000.0), (35959, 15000.0), (24000, 1000.0), (24000, 10000.0), (44100, 18000.0)] {
        let y = tone(hz, from, 48000);
        let image = from as f64 - hz;
        // an image over 24 kHz shows at 48000 minus it
        let at = if image > 24000.0 { 48000.0 - image } else { image };
        let left = db(amp_at(&y, 48000.0, at) / 0.5);
        assert!(left < -90.0, "{from} -> 48000, {hz} Hz: image at {image:.0} Hz is {left:.1} dB");
    }
}
