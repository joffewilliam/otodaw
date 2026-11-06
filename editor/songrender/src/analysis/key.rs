//! `sample_analysis.chroma_key`: the Krumhansl-Schmuckler key of a pitch-class vector made from
//! the summed, square-rooted magnitude spectrum (65 Hz to 1 kHz) of 8192-point Hann frames at
//! about 22 kHz.

use crate::resample::resample_poly;
use rustfft::{num_complex::Complex, FftPlanner};

const KS_MAJOR: [f64; 12] = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
const KS_MINOR: [f64; 12] = [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];

/// `sample_analysis.decimate_to`: integer-factor decimation so the rate lands near `target`.
pub fn decimate_to(x: &[f32], sr: f64, target: f64) -> (Vec<f32>, f64) {
    let f = py_round(sr / target).max(1.0) as usize;
    if f == 1 {
        return (x.to_vec(), sr);
    }
    let xd: Vec<f64> = x.iter().map(|v| *v as f64).collect();
    (resample_poly(&xd, 1, f).into_iter().map(|v| v as f32).collect(), sr / f as f64)
}

/// Python's round() to a whole number (half to even).
pub fn py_round(v: f64) -> f64 {
    let r = v.round();
    if (v - v.trunc()).abs() == 0.5 {
        2.0 * (v / 2.0).round()
    } else {
        r
    }
}

/// `np.hanning(n)` as float32.
pub fn hanning_f32(n: usize) -> Vec<f32> {
    if n == 1 {
        return vec![1.0];
    }
    (0..n).map(|k| (0.5 - 0.5 * (2.0 * std::f64::consts::PI * k as f64 / (n - 1) as f64).cos()) as f32).collect()
}

/// `|rfft(frame)|` of every Hann frame (`frames_of(x, n, hop)`), summed over the frames after
/// `post` (identity or square root).
pub fn summed_spectrum(x: &[f32], n: usize, hop: usize, post: fn(f64) -> f64) -> Vec<f64> {
    let mut xs = x.to_vec();
    if xs.len() < n {
        xs.resize(n, 0.0);
    }
    let win = hanning_f32(n);
    let fft = FftPlanner::<f64>::new().plan_fft_forward(n);
    let mut acc = vec![0f64; n / 2 + 1];
    let mut buf = vec![Complex::new(0.0, 0.0); n];
    let mut s = 0;
    while s + n <= xs.len() {
        for k in 0..n {
            buf[k] = Complex::new((xs[s + k] * win[k]) as f64, 0.0);
        }
        fft.process(&mut buf);
        for k in 0..=n / 2 {
            acc[k] += post(buf[k].norm());
        }
        s += hop;
    }
    acc
}

/// `np.fft.rfftfreq(n, 1 / rate)`.
pub fn rfftfreq(n: usize, rate: f64) -> Vec<f64> {
    let val = 1.0 / (n as f64 * (1.0 / rate));
    (0..=n / 2).map(|k| k as f64 * val).collect()
}

fn corrcoef(a: &[f64; 12], b: &[f64; 12]) -> f64 {
    let ma = a.iter().sum::<f64>() / 12.0;
    let mb = b.iter().sum::<f64>() / 12.0;
    let (mut sab, mut saa, mut sbb) = (0.0, 0.0, 0.0);
    for i in 0..12 {
        let (da, db) = (a[i] - ma, b[i] - mb);
        sab += da * db;
        saa += da * da;
        sbb += db * db;
    }
    (sab / (saa * sbb).sqrt()).clamp(-1.0, 1.0)
}

/// A key read from audio.
#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    /// Root pitch class 0-11 (C = 0), None when the spectrum is empty.
    pub pc: Option<i64>,
    /// "major", "minor" or "None".
    pub mode: String,
    pub corr: f64,
}

/// `sample_analysis.chroma_key(mono, sr)`, `mono` as the float32 channel mean.
pub fn chroma_key(mono: &[f32], sr: f64) -> Key {
    let (x, rate) = decimate_to(mono, sr, 22050.0);
    let n = 8192;
    let mag = summed_spectrum(&x, n, n / 2, f64::sqrt);
    let f = rfftfreq(n, rate);
    let mut ch = [0f64; 12];
    for k in 0..f.len() {
        if f[k] >= 65.0 && f[k] <= 1000.0 {
            let pc = ((py_round(12.0 * (f[k] / 440.0).log2()) as i64 + 9) % 12 + 12) % 12;
            ch[pc as usize] += mag[k];
        }
    }
    let sum: f64 = ch.iter().sum();
    let mean = sum / 12.0;
    let var = ch.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>() / 12.0;
    if sum <= 0.0 || var == 0.0 {
        return Key { pc: None, mode: "None".into(), corr: 0.0 };
    }
    let mut best = (-2.0f64, 0i64, "major");
    for (mode, prof) in [("major", KS_MAJOR), ("minor", KS_MINOR)] {
        for r in 0..12 {
            let mut rolled = [0f64; 12];
            for i in 0..12 {
                rolled[(i + r) % 12] = prof[i];
            }
            let c = corrcoef(&ch, &rolled);
            if c > best.0 {
                best = (c, r as i64, mode);
            }
        }
    }
    Key { pc: Some(best.1), mode: best.2.into(), corr: best.0.max(0.0) }
}
