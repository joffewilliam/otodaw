//! What `words place` reads from a cut: how loud the word is and where its stress falls. It is
//! measured from the audio when a word is placed, so sources cut before this existed need no new
//! work and the bank is only read.

use crate::analysis::level::{k_weight, peak_db, sosfilt};
use music_model::seams::WordMeasure;

/// Loudness is read over frames this long, in samples (10 ms at 48 kHz).
const FRAME: usize = 480;
/// One step of the stress envelope, in samples (1 ms at 48 kHz).
const HOP: usize = 48;
/// Frames this far below the loudest frame are the silence around the word.
const GATE_DB: f64 = 20.0;
/// The loudest frame must reach this, or the file counts as silent.
const SILENT: f64 = 1e-10;
/// Vowels carry the stress, so the stress envelope is low-passed at this frequency to keep an "s"
/// from reading as the strong part of the word.
const VOWEL_HZ: f64 = 1500.0;
/// The stress envelope is smoothed over this many 1 ms steps.
const SMOOTH_MS: usize = 15;
/// The stressed point is the first place the word reaches this share of its top energy (-6 dB): the
/// loudest syllable, or a syllable before it that is nearly as strong.
const RISE: f64 = 0.25;

/// K-weighted loudness of the frames that sound, in dB on the LUFS scale.
fn loudness(ch: [&[f32]; 2], rate: f64) -> Option<f64> {
    let sos = k_weight(rate);
    let (l, r) = (sosfilt(&sos, ch[0]), sosfilt(&sos, ch[1]));
    let e: Vec<f64> = l.chunks(FRAME).zip(r.chunks(FRAME)).map(|(a, b)| (a.iter().map(|v| v * v).sum::<f64>() + b.iter().map(|v| v * v).sum::<f64>()) / a.len() as f64).collect();
    let top = e.iter().copied().fold(0.0, f64::max);
    if top <= SILENT {
        return None;
    }
    let gate = top * 10f64.powf(-GATE_DB / 10.0);
    let (sum, n) = e.iter().filter(|v| **v >= gate).fold((0.0, 0usize), |(s, n), v| (s + v, n + 1));
    Some(-0.691 + 10.0 * (sum / n as f64).log10())
}

/// Seconds from the start of the audio to the rise of the first strong syllable.
fn stress(ch: [&[f32]; 2], rate: f64) -> f64 {
    let n = ch[0].len().min(ch[1].len());
    // two one-pole low-passes, one after the other
    let a = 1.0 - (-std::f64::consts::TAU * VOWEL_HZ / rate).exp();
    let (mut y1, mut y2) = (0.0f64, 0.0f64);
    let low: Vec<f64> = (0..n)
        .map(|i| {
            y1 += a * ((ch[0][i] + ch[1][i]) as f64 * 0.5 - y1);
            y2 += a * (y1 - y2);
            y2
        })
        .collect();
    let steps: Vec<f64> = low.chunks(HOP).map(|c| c.iter().map(|v| v * v).sum::<f64>() / c.len() as f64).collect();
    if steps.is_empty() {
        return 0.0;
    }
    let half = SMOOTH_MS / 2;
    let smooth: Vec<f64> = (0..steps.len())
        .map(|i| {
            let (a, b) = (i.saturating_sub(half), (i + half + 1).min(steps.len()));
            steps[a..b].iter().sum::<f64>() / (b - a) as f64
        })
        .collect();
    let floor = smooth.iter().copied().fold(0.0, f64::max) * RISE;
    smooth.iter().position(|v| *v >= floor).unwrap_or(0) as f64 * HOP as f64 / rate
}

/// The word's loudness, peak and stressed point. None for silence.
pub fn measure(ch: [&[f32]; 2], rate: f64) -> Option<WordMeasure> {
    let loudness_db = loudness(ch, rate)?;
    Some(WordMeasure { loudness_db, peak_db: peak_db(ch), stress: stress(ch, rate) })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 48000.0;

    /// `(from s, to s, amplitude, Hz)` tones in silence.
    fn tones(secs: f64, parts: &[(f64, f64, f32, f64)]) -> Vec<f32> {
        (0..(secs * RATE) as usize)
            .map(|i| {
                let t = i as f64 / RATE;
                parts.iter().filter(|p| t >= p.0 && t < p.1).map(|p| p.2 * ((t * p.3 * std::f64::consts::TAU).sin() as f32)).sum()
            })
            .collect()
    }

    #[test]
    fn words_loudness_ignores_the_silence_around_the_word() {
        let short = tones(0.5, &[(0.1, 0.3, 0.3, 500.0)]);
        let padded = tones(2.0, &[(0.1, 0.3, 0.3, 500.0)]);
        let a = measure([&short, &short], RATE).unwrap().loudness_db;
        let b = measure([&padded, &padded], RATE).unwrap().loudness_db;
        assert!((a - b).abs() < 0.2, "{a} against {b}");
    }

    #[test]
    fn words_loudness_follows_the_level_of_the_word() {
        let loud = tones(0.5, &[(0.1, 0.3, 0.4, 500.0)]);
        let soft = tones(0.5, &[(0.1, 0.3, 0.1, 500.0)]);
        let a = measure([&loud, &loud], RATE).unwrap();
        let b = measure([&soft, &soft], RATE).unwrap();
        assert!((a.loudness_db - b.loudness_db - 12.04).abs() < 0.2, "{a:?} {b:?}");
        assert!((a.peak_db - b.peak_db - 12.04).abs() < 0.2, "{a:?} {b:?}");
    }

    #[test]
    fn words_silence_has_no_measure() {
        let zero = vec![0.0f32; 24000];
        assert!(measure([&zero, &zero], RATE).is_none());
        assert!(measure([&[], &[]], RATE).is_none());
    }

    #[test]
    fn words_the_bank_measures_a_cut_without_changing_it() {
        use music_model::seams::{WordBank, WordTake};
        let root = std::env::temp_dir().join(format!("wb_measure_{}", std::process::id()));
        let words = root.join("src").join("words");
        std::fs::create_dir_all(&words).unwrap();
        let x = tones(0.4, &[(0.1, 0.3, 0.3, 500.0)]);
        let file = words.join("w00001.wav");
        crate::samples::write_wav(&file, [&x, &x], 24).unwrap();
        let before = std::fs::read(&file).unwrap();
        let take = WordTake { id: "w00001".into(), source: "src".into(), text: "x".into(), time: 0.0, length: 0.4, confidence: 0.9, pitch: None, clean: true };
        let got = super::super::Bank::quiet(&root).measure(&take).unwrap().unwrap();
        assert!((got.stress - 0.1).abs() < 0.015, "{got:?}");
        assert_eq!(std::fs::read(&file).unwrap(), before);
        assert_eq!(std::fs::read_dir(&words).unwrap().count(), 1, "nothing is written beside the cuts");
        std::fs::write(&file, b"not audio").unwrap();
        assert_eq!(super::super::Bank::quiet(&root).measure(&take).unwrap(), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn words_stress_is_the_rise_of_the_loudest_syllable() {
        // a soft first syllable, then a loud second one that starts at 0.200 s
        let x = tones(0.6, &[(0.02, 0.12, 0.05, 400.0), (0.2, 0.45, 0.4, 400.0)]);
        let m = measure([&x, &x], RATE).unwrap();
        assert!((m.stress - 0.2).abs() < 0.015, "{m:?}");
    }

    #[test]
    fn words_stress_is_the_first_of_two_strong_syllables() {
        let x = tones(0.6, &[(0.05, 0.2, 0.3, 400.0), (0.3, 0.5, 0.4, 400.0)]);
        let m = measure([&x, &x], RATE).unwrap();
        assert!((m.stress - 0.05).abs() < 0.015, "{m:?}");
    }

    #[test]
    fn words_stress_is_on_the_vowel_and_not_the_s_before_it() {
        // a hissy consonant at 7 kHz, as strong as the vowel that starts at 0.120 s
        let x = tones(0.5, &[(0.01, 0.12, 0.4, 7000.0), (0.12, 0.4, 0.4, 300.0)]);
        let m = measure([&x, &x], RATE).unwrap();
        assert!((m.stress - 0.12).abs() < 0.015, "{m:?}");
    }
}
