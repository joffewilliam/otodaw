//! Measurements of one struck or held note, the same for a recording and for a model's output:
//! attack time, the main modes (frequency, level, decay time), spectral centroid over time, the
//! share of energy outside the modes, and the overall decay. Off the audio thread (it allocates).
//!
//! The models in this folder are fitted against these numbers taken from recordings of real
//! instruments (`examples/measure_percussion_keys.rs`), and the tests keep them in tolerance.

use crate::fft::fft;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mode {
    pub hz: f64,
    /// Level at the onset, dB (a full-scale sine is 0).
    pub db: f64,
    /// Seconds to fall 60 dB at the rate measured over the first part of the decay.
    pub t60: f64,
}

/// Starts (ms after the onset) and lengths (ms) of the windows the centroid is read in.
pub const CENTROID_WINDOWS: [(f64, f64); 4] = [(0.0, 30.0), (50.0, 100.0), (200.0, 200.0), (500.0, 500.0)];

#[derive(Clone, Debug)]
pub struct Measurement {
    /// Largest sample, dB.
    pub peak_db: f64,
    /// From 10 % to 90 % of the peak, ms.
    pub attack_ms: f64,
    /// The strongest modes, strongest first.
    pub modes: Vec<Mode>,
    /// Spectral centroid in each of `CENTROID_WINDOWS`, Hz (0 where the note has ended).
    pub centroid: [f64; 4],
    /// Share of the energy of the first 300 ms that lies outside the modes, 0..1.
    pub noise: f64,
    /// Seconds for the level to fall 20 dB and 40 dB from its peak (the length of the audio when
    /// it never falls that far).
    pub fall20: f64,
    pub fall40: f64,
}

impl Measurement {
    /// The mode nearest `hz` within `cents`.
    pub fn mode_near(&self, hz: f64, cents: f64) -> Option<Mode> {
        self.modes
            .iter()
            .filter(|m| (1200.0 * (m.hz / hz).log2()).abs() <= cents)
            .min_by(|a, b| (a.hz / hz).ln().abs().partial_cmp(&(b.hz / hz).ln().abs()).unwrap())
            .copied()
    }
}

/// First frame louder than 5 % of the peak.
pub fn onset(x: &[f32]) -> usize {
    let peak = x.iter().fold(0f32, |m, v| m.max(v.abs()));
    x.iter().position(|v| v.abs() > 0.05 * peak).unwrap_or(0)
}

fn pow2_at_least(n: usize) -> usize {
    n.next_power_of_two()
}

/// Magnitude spectrum of `x` under the window `w(i)`, zero-padded to `size` (a power of two);
/// scaled so a sine of amplitude 1 held through the window reads 1.
fn spectrum(x: &[f32], size: usize, w: impl Fn(usize, usize) -> f64) -> Vec<f64> {
    let n = x.len().min(size);
    let mut re = vec![0.0; size];
    let mut im = vec![0.0; size];
    let mut sum = 0.0;
    for i in 0..n {
        let g = w(i, n);
        sum += g;
        re[i] = x[i] as f64 * g;
    }
    fft(&mut re, &mut im);
    let k = 2.0 / sum.max(1e-12);
    (0..size / 2).map(|i| (re[i] * re[i] + im[i] * im[i]).sqrt() * k).collect()
}

fn hann(i: usize, n: usize) -> f64 {
    0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / n as f64).cos()
}

/// Magnitude-weighted mean frequency of `x` (20 Hz and up).
pub fn centroid(x: &[f32], sr: f64) -> f64 {
    if x.len() < 16 {
        return 0.0;
    }
    let size = pow2_at_least(x.len());
    let s = spectrum(x, size, hann);
    let hz = sr / size as f64;
    let lo = (20.0 / hz).ceil() as usize;
    let (mut a, mut b) = (0.0, 0.0);
    for (i, m) in s.iter().enumerate().skip(lo) {
        a += m * i as f64 * hz;
        b += m;
    }
    if b > 0.0 {
        a / b
    } else {
        0.0
    }
}

/// Amplitude of `x` at `hz` under a Hann window (complex demodulation).
pub fn level_at(x: &[f32], sr: f64, hz: f64) -> f64 {
    let n = x.len();
    let dw = 2.0 * std::f64::consts::PI * hz / sr;
    let (c, s) = (dw.cos(), dw.sin());
    let (mut cr, mut ci) = (1.0f64, 0.0f64);
    let (mut re, mut im, mut sum) = (0.0, 0.0, 0.0);
    for (i, v) in x.iter().enumerate() {
        let g = hann(i, n);
        re += *v as f64 * g * cr;
        im += *v as f64 * g * ci;
        sum += g;
        let t = cr * c - ci * s;
        ci = cr * s + ci * c;
        cr = t;
    }
    2.0 * (re * re + im * im).sqrt() / sum.max(1e-12)
}

/// Level at the onset (dB) and 60 dB decay time of the partial at `hz`, from a line fitted to its
/// level over time (down to 35 dB under its start, or to the noise floor).
pub fn track_mode(x: &[f32], sr: f64, hz: f64) -> (f64, f64) {
    // long enough to hold 12 periods and at least 15 ms; hop a quarter of that
    let len = ((12.0 * sr / hz).max(0.015 * sr) as usize).min(x.len() / 2).max(32);
    let hop = (len / 4).max(1);
    let mut pts: Vec<(f64, f64)> = vec![];
    let mut at = 0;
    while at + len <= x.len() {
        let a = level_at(&x[at..at + len], sr, hz);
        pts.push(((at + len / 2) as f64 / sr, 20.0 * a.max(1e-9).log10()));
        at += hop;
    }
    if pts.is_empty() {
        return (-180.0, 0.0);
    }
    // from the loudest point on, until 35 dB down or the level stops falling
    let top = pts.iter().enumerate().fold(0, |m, (i, p)| if p.1 > pts[m].1 { i } else { m });
    let top = top.min(3);
    let start = pts[top].1;
    let mut end = top + 1;
    let mut low = start;
    while end < pts.len() {
        let v = pts[end].1;
        if v < start - 35.0 || v > low + 6.0 {
            break;
        }
        low = low.min(v);
        end += 1;
    }
    let used = &pts[top..end];
    if used.len() < 3 {
        return (start, 0.0);
    }
    let n = used.len() as f64;
    let mt = used.iter().map(|p| p.0).sum::<f64>() / n;
    let mv = used.iter().map(|p| p.1).sum::<f64>() / n;
    let num: f64 = used.iter().map(|p| (p.0 - mt) * (p.1 - mv)).sum();
    let den: f64 = used.iter().map(|p| (p.0 - mt) * (p.0 - mt)).sum();
    let slope = if den > 0.0 { num / den } else { 0.0 };
    let at0 = mv - slope * mt;
    let t60 = if slope < -0.5 { -60.0 / slope } else { 120.0 };
    (at0.min(start + 12.0), t60)
}

/// Seconds for the 10 ms level to fall `db` under its peak; the time left when it never does.
pub fn fall_time(x: &[f32], sr: f64, db: f64) -> f64 {
    let w = (0.010 * sr) as usize;
    if x.len() < 2 * w {
        return 0.0;
    }
    let lv: Vec<f64> = x.chunks(w).map(|c| 10.0 * (c.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / c.len() as f64).max(1e-18).log10()).collect();
    let top = lv.iter().enumerate().fold(0, |m, (i, v)| if *v > lv[m] { i } else { m });
    for (i, v) in lv.iter().enumerate().skip(top) {
        if *v < lv[top] - db {
            return (i - top) as f64 * 0.010;
        }
    }
    (lv.len() - top) as f64 * 0.010
}

/// 10 % to 90 % rise time of the peak level, ms.
pub fn attack_ms(x: &[f32], sr: f64) -> f64 {
    let peak = x.iter().fold(0f32, |m, v| m.max(v.abs()));
    if peak <= 0.0 {
        return 0.0;
    }
    let a = x.iter().position(|v| v.abs() >= 0.1 * peak).unwrap_or(0);
    let b = x.iter().position(|v| v.abs() >= 0.9 * peak).unwrap_or(a);
    (b - a) as f64 / sr * 1000.0
}

/// The `count` strongest spectral peaks of the first `secs` after the onset: (Hz, amplitude).
/// Peaks closer than `apart` (a frequency ratio above 1, and at least 12 Hz) count as one.
pub fn peaks(x: &[f32], sr: f64, secs: f64, count: usize, apart: f64, min_hz: f64) -> Vec<(f64, f64)> {
    let n = ((secs * sr) as usize).min(x.len());
    if n < 64 {
        return vec![];
    }
    let size = pow2_at_least(n).max(16384);
    // a window that rises in 30 ms and falls over the rest: the start counts most, so short
    // modes still show, without the wide skirt a sudden start would give every peak
    let rise = ((0.03 * sr) as usize).min(n / 4).max(1);
    let s = spectrum(&x[..n], size, |i, n| {
        if i < rise {
            0.5 - 0.5 * (std::f64::consts::PI * i as f64 / rise as f64).cos()
        } else {
            0.5 + 0.5 * (std::f64::consts::PI * (i - rise) as f64 / (n - rise) as f64).cos()
        }
    });
    let hz = sr / size as f64;
    let mut cand: Vec<(usize, f64, f64)> = vec![];
    let lo = ((min_hz / hz) as usize).max(2);
    for i in lo..s.len() - 2 {
        if s[i] > s[i - 1] && s[i] >= s[i + 1] {
            let (a, b, c) = (s[i - 1].max(1e-12).ln(), s[i].max(1e-12).ln(), s[i + 1].max(1e-12).ln());
            let d = 0.5 * (a - c) / (a - 2.0 * b + c);
            cand.push((i, (i as f64 + d) * hz, (b - 0.25 * (a - c) * d).exp()));
        }
    }
    cand.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap());
    let mut out: Vec<(usize, f64, f64)> = vec![];
    for c in cand {
        if out.len() >= count {
            break;
        }
        // a peak of its own: apart from every stronger one, with a dip of 9 dB or more between
        // them (bumps on the skirt of a strong peak don't count)
        let own = out.iter().all(|o| {
            let (a, b) = (c.0.min(o.0), c.0.max(o.0));
            let dip = s[a..=b].iter().fold(f64::INFINITY, |m, v| m.min(*v));
            (c.1 / o.1).max(o.1 / c.1) > apart && (c.1 - o.1).abs() > 12.0 && dip < c.2 * 0.355
        });
        if own {
            out.push(c);
        }
    }
    out.into_iter().map(|c| (c.1, c.2)).collect()
}

/// Measure one note. The `max_modes` strongest modes within 50 dB of the strongest are kept;
/// modes under `min_hz` are ignored (rumble), and modes closer than the ratio `apart` count as
/// one (1.1 suits bars and strings, 1.03 drums and cymbals).
pub fn measure(x: &[f32], sr: f64, max_modes: usize, min_hz: f64, apart: f64) -> Measurement {
    let peak = x.iter().fold(0f32, |m, v| m.max(v.abs())) as f64;
    let on = onset(x).saturating_sub((0.001 * sr) as usize);
    let y = &x[on..];
    let pk = peaks(y, sr, 0.6, max_modes, apart, min_hz);
    let strongest = pk.first().map(|p| p.1).unwrap_or(0.0);
    let mut modes: Vec<Mode> = pk
        .iter()
        .filter(|p| p.1 > strongest * 10f64.powf(-50.0 / 20.0))
        .map(|&(hz, _)| {
            let (db, t60) = track_mode(y, sr, hz);
            Mode { hz, db, t60 }
        })
        .collect();
    modes.sort_by(|a, b| b.db.partial_cmp(&a.db).unwrap());
    let mut cen = [0.0; 4];
    for (k, (start, len)) in CENTROID_WINDOWS.iter().enumerate() {
        let a = (start / 1000.0 * sr) as usize;
        let b = a + (len / 1000.0 * sr) as usize;
        if b <= y.len() {
            let seg = &y[a..b];
            let rms = (seg.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / seg.len() as f64).sqrt();
            if rms > peak * 10f64.powf(-66.0 / 20.0) {
                cen[k] = centroid(seg, sr);
            }
        }
    }
    Measurement { peak_db: 20.0 * peak.max(1e-9).log10(), attack_ms: attack_ms(x, sr), noise: noise_share(y, sr, &modes), modes, centroid: cen, fall20: fall_time(x, sr, 20.0), fall40: fall_time(x, sr, 40.0) }
}

/// Share of the energy of the first 300 ms outside narrow bands (±2 %, at least ±12 Hz) around
/// the modes.
pub fn noise_share(y: &[f32], sr: f64, modes: &[Mode]) -> f64 {
    let n = ((0.3 * sr) as usize).min(y.len());
    if n < 64 {
        return 0.0;
    }
    let size = pow2_at_least(n);
    let s = spectrum(&y[..n], size, hann);
    let hz = sr / size as f64;
    let (mut inside, mut total) = (0.0, 0.0);
    for (i, m) in s.iter().enumerate().skip((20.0 / hz).ceil() as usize) {
        let f = i as f64 * hz;
        let e = m * m;
        total += e;
        if modes.iter().any(|md| (f - md.hz).abs() <= (0.02 * md.hz).max(12.0)) {
            inside += e;
        }
    }
    if total > 0.0 {
        1.0 - inside / total
    } else {
        0.0
    }
}

/// Fundamental of a pitched note near `guess` (within a semitone), Hz, to a fraction of a cent:
/// the peak of a long Hann-windowed transform, refined by golden-section search.
pub fn pitch_near(x: &[f32], sr: f64, guess: f64) -> f64 {
    let (mut a, mut b) = (guess * 0.944, guess * 1.059);
    // coarse scan, then narrow around the best point
    let steps = 80;
    let mut best = (guess, 0.0);
    for k in 0..=steps {
        let f = a * (b / a).powf(k as f64 / steps as f64);
        let m = level_at(x, sr, f);
        if m > best.1 {
            best = (f, m);
        }
    }
    let span = (b / a).powf(1.0 / steps as f64);
    a = best.0 / span;
    b = best.0 * span;
    let g = 0.618_033_988_75;
    let (mut c, mut d) = (b - g * (b - a), a + g * (b - a));
    let (mut fc, mut fd) = (level_at(x, sr, c), level_at(x, sr, d));
    for _ in 0..40 {
        if fc > fd {
            b = d;
            d = c;
            fd = fc;
            c = b - g * (b - a);
            fc = level_at(x, sr, c);
        } else {
            a = c;
            c = d;
            fc = fd;
            d = a + g * (b - a);
            fd = level_at(x, sr, d);
        }
    }
    0.5 * (a + b)
}
