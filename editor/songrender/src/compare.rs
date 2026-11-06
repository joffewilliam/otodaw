//! Figures for comparing two renders of the same thing: level, loudness, true peak, octave band
//! levels and how deep the difference nulls.

use crate::master::lufs;
use crate::resample::true_peak_db;

/// Octave band centres in Hz.
pub const BANDS: [f64; 10] = [31.5, 63.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0];

#[derive(Clone, Debug, Default)]
pub struct Figures {
    pub rms_db: f64,
    pub lufs: f64,
    pub true_peak: f64,
    pub bands_db: Vec<f64>,
}

pub fn rms_db(ch: [&[f32]; 2]) -> f64 {
    let n = ch[0].len() * 2;
    if n == 0 {
        return -240.0;
    }
    let s: f64 = ch[0].iter().chain(ch[1]).map(|v| (*v as f64) * (*v as f64)).sum();
    10.0 * (s / n as f64).max(1e-24).log10()
}

/// Level in each octave band (a 2-pole band pass per band, one octave wide), dB.
pub fn bands_db(ch: [&[f32]; 2], sr: f64) -> Vec<f64> {
    BANDS
        .iter()
        .map(|&f| {
            if f >= sr * 0.45 {
                return -240.0;
            }
            // RBJ band pass, constant 0 dB peak, one octave: Q = sqrt(2)
            let q = std::f64::consts::SQRT_2;
            let w = 2.0 * std::f64::consts::PI * f / sr;
            let al = w.sin() / (2.0 * q);
            let (b0, b2) = (al, -al);
            let (a0, a1, a2) = (1.0 + al, -2.0 * w.cos(), 1.0 - al);
            let (b0, b2, a1, a2) = (b0 / a0, b2 / a0, a1 / a0, a2 / a0);
            let mut e = 0.0;
            let mut n = 0usize;
            for x in ch {
                let (mut z1, mut z2) = (0.0f64, 0.0f64);
                for v in x {
                    let v = *v as f64;
                    let y = b0 * v + z1;
                    z1 = -a1 * y + z2;
                    z2 = b2 * v - a2 * y;
                    e += y * y;
                    n += 1;
                }
            }
            10.0 * (e / n.max(1) as f64).max(1e-24).log10()
        })
        .collect()
}

pub fn figures(ch: [&[f32]; 2], sr: f64) -> Figures {
    Figures { rms_db: rms_db(ch), lufs: lufs(ch), true_peak: true_peak_db(ch), bands_db: bands_db(ch, sr) }
}

/// Difference ours - theirs, in dB relative to theirs (RMS of the difference over RMS of theirs).
/// -60 or lower is the same waveform; near 0 or above, the waveforms differ.
pub fn null_db(ours: [&[f32]; 2], theirs: [&[f32]; 2]) -> f64 {
    let n = ours[0].len().min(theirs[0].len());
    let mut d = 0f64;
    let mut t = 0f64;
    for c in 0..2 {
        for i in 0..n {
            let a = ours[c][i] as f64;
            let b = theirs[c][i] as f64;
            d += (a - b) * (a - b);
            t += b * b;
        }
    }
    if t <= 0.0 {
        return if d <= 0.0 { -240.0 } else { 240.0 };
    }
    10.0 * (d / t).max(1e-24).log10()
}

/// The largest band difference ours - theirs, over bands within 50 dB of the loudest band of theirs.
pub fn band_max_diff(ours: &[f64], theirs: &[f64]) -> f64 {
    let top = theirs.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    ours.iter().zip(theirs).filter(|(_, t)| **t > top - 50.0).map(|(o, t)| o - t).fold(0.0, |m: f64, d| if d.abs() > m.abs() { d } else { m })
}
