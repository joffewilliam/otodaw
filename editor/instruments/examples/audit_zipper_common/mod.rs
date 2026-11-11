//! Audit helpers (temporary, untracked): spectra of a 1 s sweep and step measures.
#![allow(dead_code)]
use engine::fft::Rfft;

pub const SR: f64 = 48000.0;
pub const NFFT: usize = 131072;

/// Power spectrum (bins 0..=NFFT/2) of `x` under a 4-term Blackman-Harris window (-92 dB side lobes).
pub fn spectrum(x: &[f32]) -> Vec<f64> {
    let n = x.len();
    assert!(n <= NFFT);
    let mut buf = vec![0f64; NFFT];
    let (a0, a1, a2, a3) = (0.35875, 0.48829, 0.14128, 0.01168);
    for i in 0..n {
        let p = 2.0 * std::f64::consts::PI * i as f64 / (n - 1) as f64;
        let w = a0 - a1 * p.cos() + a2 * (2.0 * p).cos() - a3 * (3.0 * p).cos();
        buf[i] = x[i] as f64 * w;
    }
    let mut out = vec![0f64; NFFT / 2 + 1];
    Rfft::new(NFFT).power(&buf, &mut out);
    out
}

pub fn bin(hz: f64) -> usize {
    (hz * NFFT as f64 / SR).round() as usize
}
pub fn hz(bin: usize) -> f64 {
    bin as f64 * SR / NFFT as f64
}
pub fn db(p: f64) -> f64 {
    10.0 * p.max(1e-300).log10()
}

/// Peak power within +-w Hz of f.
pub fn peak(sp: &[f64], f: f64, w: f64) -> f64 {
    if f <= 0.0 || f >= SR / 2.0 {
        return 0.0;
    }
    let (a, b) = (bin((f - w).max(0.0)), bin((f + w).min(SR / 2.0)));
    sp[a..=b].iter().cloned().fold(0.0, f64::max)
}

pub struct Report {
    /// Worst sideband at fc +- k*spacing, k = 1..=8, dB relative to the carrier peak.
    pub side_dbc: f64,
    pub side_at: f64,
    /// The same bins in the ideal sweep.
    pub ideal_dbc: f64,
    /// Power the actual has above the ideal, summed over every bin further than `guard` Hz from
    /// the carrier, relative to the total power, dB.
    pub added_db: f64,
    /// Worst single bin above the ideal (outside the guard): frequency, dBc.
    pub worst_hz: f64,
    pub worst_dbc: f64,
}

/// Compare a swept tone with its ideal: spurs at multiples of `spacing` Hz around `fc`.
pub fn compare(actual: &[f32], ideal: &[f32], fc: f64, spacing: f64) -> Report {
    let (sa, si) = (spectrum(actual), spectrum(ideal));
    let car = peak(&sa, fc, 30.0);
    let mut side = 0f64;
    let mut side_at = 0.0;
    let mut ideal_side = 0f64;
    for k in 1..=8 {
        for s in [-1.0, 1.0] {
            let f = fc + s * k as f64 * spacing;
            let p = peak(&sa, f, 3.0);
            if p > side {
                side = p;
                side_at = f;
                ideal_side = peak(&si, f, 3.0);
            }
        }
    }
    let total: f64 = sa.iter().sum();
    let guard = (0.4 * spacing).min(40.0).max(8.0);
    let mut added = 0f64;
    let mut worst = 0f64;
    let mut worst_hz = 0.0;
    for (k, (&a, &i)) in sa.iter().zip(&si).enumerate() {
        if (hz(k) - fc).abs() < guard {
            continue;
        }
        let d = a - i;
        if d > 0.0 {
            added += d;
            if d > worst {
                worst = d;
                worst_hz = hz(k);
            }
        }
    }
    Report { side_dbc: db(side / car), side_at, ideal_dbc: db(ideal_side / car), added_db: db(added / total), worst_hz, worst_dbc: db(worst / car) }
}

pub fn row(name: &str, r: &Report) {
    println!(
        "{name:<58} sideband {:>7.1} dBc @ {:>7.1} Hz (ideal {:>7.1}) | added {:>7.1} dB | worst bin {:>7.1} dBc @ {:>7.1} Hz",
        r.side_dbc, r.side_at, r.ideal_dbc, r.added_db, r.worst_dbc, r.worst_hz
    );
}

pub fn sine(hz: f64, amp: f64, n: usize) -> Vec<f32> {
    (0..n).map(|i| (amp * (2.0 * std::f64::consts::PI * hz * i as f64 / SR).sin()) as f32).collect()
}

/// Largest sample-to-sample step in x[a..b], and where.
pub fn max_step(x: &[f32], a: usize, b: usize) -> (f32, usize) {
    let mut m = 0f32;
    let mut at = a;
    for i in a.max(1)..b.min(x.len()) {
        let d = (x[i] - x[i - 1]).abs();
        if d > m {
            m = d;
            at = i;
        }
    }
    (m, at)
}

/// Largest second difference (a kink or a step shows here, a smooth sine stays small).
pub fn max_d2(x: &[f32], a: usize, b: usize) -> (f32, usize) {
    let mut m = 0f32;
    let mut at = a;
    for i in a.max(2)..b.min(x.len()) {
        let d = (x[i] - 2.0 * x[i - 1] + x[i - 2]).abs();
        if d > m {
            m = d;
            at = i;
        }
    }
    (m, at)
}

pub fn rms_db(x: &[f32]) -> f64 {
    db(x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len().max(1) as f64)
}

/// RMS of (a - b) relative to RMS of b, dB.
pub fn diff_db(a: &[f32], b: &[f32]) -> f64 {
    let d: f64 = a.iter().zip(b).map(|(x, y)| ((*x - *y) as f64).powi(2)).sum();
    let s: f64 = b.iter().map(|y| (*y as f64).powi(2)).sum();
    db(d / s.max(1e-300))
}
