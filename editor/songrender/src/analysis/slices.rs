//! What each slice of a built sample measures: its level, where its energy sits and whether it
//! starts with an attack. The command layer turns these numbers into words (`SliceFacts`).
//!
//! The work per sample is bounded so a long file stays fast: the level and attack read each frame
//! once, and the spectrum uses at most `FFT_BUDGET` windows in total.

use music_model::seams::SliceFacts;
use rustfft::{num_complex::Complex, Fft, FftPlanner};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;

/// Level frames of 5 ms.
const FRAME_S: f64 = 0.005;
/// Five frames: the window of the loudest level (25 ms).
const LOUDEST_FRAMES: usize = 5;
/// Frames before a moment that give the level it rises from (20 ms).
const BEFORE_FRAMES: usize = 4;
/// Frames after a moment that give the level it rises to (15 ms).
const AFTER_FRAMES: usize = 3;
/// An attack has to reach within this of the slice's loudest frame.
const REACH_DB: f64 = 6.0;
/// Where a slice's attack can be: its first half, from 20 ms to 250 ms.
const ATTACK_ZONE_FRAMES: (usize, usize) = (4, 50);
/// The level floor, so silence has a finite number.
const FLOOR_DB: f64 = -240.0;
const FFT_SIZE: usize = 2048;
const FFT_BUDGET: usize = 2000;
/// Most spectrum windows for one slice.
const SLICE_WINDOWS: usize = 16;
/// The spectrum's lowest band edge, in Hz: what is below it is not heard as pitch.
const LOWEST_HZ: f64 = 20.0;
/// Bump when what is measured changes, so old cache files are measured again.
const CACHE_VERSION: i64 = 1;

fn db(power: f64) -> f64 {
    (10.0 * power.max(1e-30).log10()).max(FLOOR_DB)
}

/// Every slice of the audio, in order.
pub fn measure(left: &[f32], right: &[f32], sr: f64, slices: &[(usize, usize)]) -> Vec<SliceFacts> {
    let fft = FftPlanner::<f64>::new().plan_fft_forward(FFT_SIZE);
    let window: Vec<f64> = (0..FFT_SIZE).map(|k| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * k as f64 / (FFT_SIZE - 1) as f64).cos()).collect();
    let per_slice = (FFT_BUDGET / slices.len().max(1)).clamp(1, SLICE_WINDOWS);
    let n = left.len().min(right.len());
    slices.iter().map(|&(a, b)| one(left, right, sr, a.min(n), b.min(n), per_slice, &fft, &window)).collect()
}

#[allow(clippy::too_many_arguments)]
fn one(left: &[f32], right: &[f32], sr: f64, a: usize, b: usize, windows: usize, fft: &Arc<dyn Fft<f64>>, window: &[f64]) -> SliceFacts {
    let peak = (a..b).fold(0f32, |m, i| m.max(left[i].abs()).max(right[i].abs())) as f64;
    let (loudest, rise) = envelope(left, right, sr, a, b);
    SliceFacts {
        start_s: a as f64 / sr,
        peak_db: db(peak * peak),
        loudest_db: db(loudest),
        median_hz: median_frequency(left, right, sr, a, b, windows, fft, window),
        rise_db: rise,
    }
}

/// (the loudest 25 ms as power, the attack's rise in dB).
fn envelope(left: &[f32], right: &[f32], sr: f64, a: usize, b: usize) -> (f64, f64) {
    let hop = ((FRAME_S * sr).round() as usize).max(1);
    let power = |s: usize, e: usize| -> f64 {
        if e <= s {
            return 0.0;
        }
        let sum: f64 = (s..e).map(|i| ((left[i] as f64).powi(2) + (right[i] as f64).powi(2)) / 2.0).sum();
        sum / (e - s) as f64
    };
    let frames = ((b.saturating_sub(a)) / hop).max(1);
    let e: Vec<f64> = (0..frames).map(|k| power(a + k * hop, (a + (k + 1) * hop).min(b))).collect();
    // the frames just before the slice: a sound that goes on from before is not an attack
    let before: Vec<f64> = (1..=BEFORE_FRAMES).map(|k| if a >= k * hop { power(a - k * hop, a - (k - 1) * hop) } else { 0.0 }).collect();
    let run = LOUDEST_FRAMES.min(frames);
    let loudest = (0..=frames - run).map(|k| e[k..k + run].iter().sum::<f64>() / run as f64).fold(0.0, f64::max);
    let top = e.iter().cloned().fold(0.0, f64::max);
    let zone = (frames / 2).clamp(ATTACK_ZONE_FRAMES.0, ATTACK_ZONE_FRAMES.1).min(frames);
    let reach = top * 10f64.powf(-REACH_DB / 10.0);
    let mut rise: f64 = 0.0;
    for k in 0..zone {
        let after = e[k..(k + AFTER_FRAMES).min(frames)].iter().cloned().fold(0.0, f64::max);
        if after < reach || after <= 0.0 {
            continue;
        }
        let from: f64 = (1..=BEFORE_FRAMES).map(|j| if k >= j { e[k - j] } else { before[j - k - 1] }).sum::<f64>() / BEFORE_FRAMES as f64;
        rise = rise.max(db(after) - db(from));
    }
    (loudest, rise.clamp(0.0, 120.0))
}

/// The frequency with half of the slice's energy below it (0 for silence).
#[allow(clippy::too_many_arguments)]
fn median_frequency(left: &[f32], right: &[f32], sr: f64, a: usize, b: usize, windows: usize, fft: &Arc<dyn Fft<f64>>, window: &[f64]) -> f64 {
    if b <= a {
        return 0.0;
    }
    let hop = FFT_SIZE / 2;
    // the windows start half a window early, so the first frames of a slice count fully
    let count = (b - a + hop).div_ceil(hop);
    let picks: Vec<usize> = if count <= windows { (0..count).collect() } else { (0..windows).map(|k| k * count / windows).collect() };
    let mut spectrum = vec![0f64; FFT_SIZE / 2 + 1];
    let mut buf = vec![Complex::new(0.0, 0.0); FFT_SIZE];
    for p in picks {
        let first = (a + p * hop) as i64 - hop as i64;
        for (k, slot) in buf.iter_mut().enumerate() {
            let i = first + k as i64;
            let v = if i >= a as i64 && i < b as i64 { (left[i as usize] as f64 + right[i as usize] as f64) / 2.0 } else { 0.0 };
            *slot = Complex::new(v * window[k], 0.0);
        }
        fft.process(&mut buf);
        for k in 0..spectrum.len() {
            spectrum[k] += buf[k].norm_sqr();
        }
    }
    let bin = sr / FFT_SIZE as f64;
    let lowest = (LOWEST_HZ / bin).ceil() as usize;
    let total: f64 = spectrum[lowest..].iter().sum();
    if total <= 0.0 {
        return 0.0;
    }
    let mut sum = 0.0;
    for k in lowest..spectrum.len() {
        sum += spectrum[k];
        if sum >= total / 2.0 {
            return k as f64 * bin;
        }
    }
    0.0
}

/// The measurements in `file`, or None when it is missing, unreadable or from another version.
pub fn read_cache(file: &Path) -> Option<Vec<SliceFacts>> {
    let v: Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    if v["version"].as_i64() != Some(CACHE_VERSION) {
        return None;
    }
    v["slices"]
        .as_array()?
        .iter()
        .map(|row| {
            let n = |i: usize| row[i].as_f64();
            Some(SliceFacts { start_s: n(0)?, peak_db: n(1)?, loudest_db: n(2)?, median_hz: n(3)?, rise_db: n(4)? })
        })
        .collect()
}

/// Keep the measurements beside the built sample. A file that can't be written is only a slower
/// next listing, so a failure is ignored.
pub fn write_cache(file: &Path, facts: &[SliceFacts]) {
    let rows: Vec<Value> = facts.iter().map(|f| json!([f.start_s, f.peak_db, f.loudest_db, f.median_hz, f.rise_db])).collect();
    let text = json!({ "version": CACHE_VERSION, "slices": rows }).to_string();
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(file, text);
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f64 = 48000.0;

    fn sine(hz: f64, secs: f64, amp: f64, decay: f64) -> Vec<f32> {
        (0..(secs * SR) as usize)
            .map(|i| {
                let t = i as f64 / SR;
                (amp * (-t * decay).exp() * (2.0 * std::f64::consts::PI * hz * t).sin()) as f32
            })
            .collect()
    }

    fn silence(secs: f64) -> Vec<f32> {
        vec![0.0; (secs * SR) as usize]
    }

    fn two(x: &[f32], slices: &[(usize, usize)]) -> Vec<SliceFacts> {
        measure(x, x, SR, slices)
    }

    #[test]
    fn a_tone_measures_near_its_frequency() {
        for hz in [100.0, 1000.0, 6000.0] {
            let x = sine(hz, 0.2, 0.5, 0.0);
            let f = two(&x, &[(0, x.len())]);
            assert!((f[0].median_hz - hz).abs() < 60.0, "{hz}: {}", f[0].median_hz);
        }
    }

    #[test]
    fn peak_and_loudest_follow_the_level() {
        let x = sine(1000.0, 0.2, 0.5, 0.0);
        let f = two(&x, &[(0, x.len())]);
        assert!((f[0].peak_db - -6.02).abs() < 0.1, "{}", f[0].peak_db);
        // a sine's RMS is 3 dB under its peak
        assert!((f[0].loudest_db - -9.03).abs() < 0.2, "{}", f[0].loudest_db);
    }

    #[test]
    fn digital_silence_has_finite_numbers() {
        let x = silence(0.1);
        let f = two(&x, &[(0, x.len())]);
        assert_eq!((f[0].peak_db, f[0].loudest_db, f[0].median_hz, f[0].rise_db), (FLOOR_DB, FLOOR_DB, 0.0, 0.0));
    }

    #[test]
    fn a_sound_starting_at_the_slice_is_an_attack_and_its_decay_is_not() {
        let mut x = silence(0.1);
        let start = x.len();
        x.extend(sine(800.0, 0.4, 0.8, 8.0));
        let mid = start + (0.2 * SR) as usize;
        let f = two(&x, &[(start, mid), (mid, x.len())]);
        assert!(f[0].rise_db > 40.0, "{}", f[0].rise_db);
        assert!(f[1].rise_db < 3.0, "{}", f[1].rise_db);
    }

    #[test]
    fn a_slow_fade_in_is_not_an_attack() {
        let n = (0.5 * SR) as usize;
        let x: Vec<f32> = (0..n).map(|i| ((i as f64 / n as f64) * (2.0 * std::f64::consts::PI * 400.0 * i as f64 / SR).sin()) as f32).collect();
        let f = two(&x, &[(0, n)]);
        assert!(f[0].rise_db < 6.0, "{}", f[0].rise_db);
    }

    #[test]
    fn a_small_click_before_a_late_hit_is_not_the_attack() {
        let mut x = sine(1000.0, 0.01, 0.01, 0.0);
        x.extend(silence(0.3));
        x.extend(sine(1000.0, 0.1, 0.9, 0.0));
        let f = two(&x, &[(0, x.len())]);
        assert!(f[0].rise_db < 6.0, "{}", f[0].rise_db);
    }

    #[test]
    fn the_work_is_bounded_on_long_files_with_many_slices() {
        let x = sine(1000.0, 60.0, 0.5, 0.0);
        let slices: Vec<(usize, usize)> = (0..600).map(|i| (i * x.len() / 600, (i + 1) * x.len() / 600)).collect();
        let t = std::time::Instant::now();
        let f = two(&x, &slices);
        assert_eq!(f.len(), 600);
        assert!((f[300].median_hz - 1000.0).abs() < 60.0, "{}", f[300].median_hz);
        let took = t.elapsed().as_secs_f64();
        assert!(took < 20.0, "{took}");
    }

    #[test]
    fn the_cache_file_keeps_the_numbers_and_refuses_another_version() {
        let dir = std::env::temp_dir().join(format!("slice_facts_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.json");
        let facts = vec![SliceFacts { start_s: 0.25, peak_db: -3.5, loudest_db: -6.25, median_hz: 750.0, rise_db: 12.0 }];
        write_cache(&file, &facts);
        assert_eq!(read_cache(&file), Some(facts));
        std::fs::write(&file, "{\"version\":0,\"slices\":[]}").unwrap();
        assert_eq!(read_cache(&file), None);
        std::fs::write(&file, "not json").unwrap();
        assert_eq!(read_cache(&file), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
