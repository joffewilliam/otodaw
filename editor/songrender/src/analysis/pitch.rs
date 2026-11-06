//! Root note: `analysis.yin_pitch` (YIN with parabolic refinement on one segment) and
//! `edit.measure_root` (three segments after the attack, the first with a pitch wins).

/// `analysis.mono`: the channel mean in f64.
pub fn mono(ch: [&[f32]; 2]) -> Vec<f64> {
    ch[0].iter().zip(ch[1]).map(|(a, b)| (*a as f64 + *b as f64) / 2.0).collect()
}

/// Python slice bounds `x[a:b]` for a list of length n (negative ends count from the end).
fn py_slice(n: usize, a: i64, b: i64) -> (usize, usize) {
    let fix = |v: i64| -> usize {
        let v = if v < 0 { v + n as i64 } else { v };
        v.clamp(0, n as i64) as usize
    };
    let (a, b) = (fix(a), fix(b));
    (a, b.max(a))
}

/// `analysis.yin_pitch(x, sr, fmin, fmax, start, length, threshold)` on a mono signal: the
/// fundamental in Hz, or None.
pub fn yin_pitch(x: &[f64], sr: f64, fmin: f64, fmax: f64, start: f64, length: f64, threshold: f64) -> Option<f64> {
    let n = x.len();
    let mx = x.iter().fold(0f64, |m, v| m.max(v.abs()));
    let thr = 0.1 * mx + 1e-12;
    let on0 = x.iter().position(|v| v.abs() > thr).unwrap_or(0);
    let a = on0 as i64 + (start * sr) as i64;
    let (s0, s1) = py_slice(n, a, a + (length * sr) as i64);
    let seg = &x[s0..s1];
    if seg.len() < 2048 || seg.iter().fold(0f64, |m, v| m.max(v.abs())) < 1e-5 {
        return None;
    }
    let mean = seg.iter().sum::<f64>() / seg.len() as f64;
    let seg: Vec<f64> = seg.iter().map(|v| v - mean).collect();
    let len = seg.len();
    let tau_max = ((sr / fmin) as usize).min(len / 2);
    let tau_min = ((sr / fmax) as usize).max(2);
    let w = len - tau_max;
    // d(tau) = e0 + e(tau) - 2 r(tau), r the windowed correlation
    let mut cs = vec![0f64; len + 1];
    for i in 0..len {
        cs[i + 1] = cs[i] + seg[i] * seg[i];
    }
    let e0 = cs[w];
    let mut d = vec![0f64; tau_max + 1];
    for tau in 1..=tau_max {
        let (p, q) = (&seg[..w], &seg[tau..tau + w]);
        let mut r = 0f64;
        for k in 0..w {
            r += p[k] * q[k];
        }
        d[tau] = e0 + (cs[tau + w] - cs[tau]) - 2.0 * r;
    }
    let mut cmnd = vec![1f64; tau_max + 1];
    let mut run = 0f64;
    for t in 1..=tau_max {
        run += d[t];
        cmnd[t] = d[t] * t as f64 / run.max(1e-12);
    }
    let mut tau: Option<usize> = None;
    let mut t = tau_min;
    while t + 1 < tau_max {
        if cmnd[t] < threshold {
            let mut u = t;
            while u + 1 < tau_max && cmnd[u + 1] < cmnd[u] {
                u += 1;
            }
            tau = Some(u);
            break;
        }
        t += 1;
    }
    let tau = match tau {
        Some(t) => t,
        None => {
            if tau_min >= tau_max {
                return None;
            }
            let mut best = tau_min;
            for t in tau_min..tau_max {
                if cmnd[t] < cmnd[best] {
                    best = t;
                }
            }
            if cmnd[best] > 0.4 {
                return None;
            }
            best
        }
    };
    let mut tf = tau as f64;
    if tau >= 1 && tau < cmnd.len() - 1 {
        let (y0, y1, y2) = (cmnd[tau - 1], cmnd[tau], cmnd[tau + 1]);
        let den = y0 - 2.0 * y1 + y2;
        tf += if den.abs() > 1e-12 { 0.5 * (y0 - y2) / den } else { 0.0 };
    }
    Some(sr / tf)
}

/// `edit.measure_root`: the measured fundamental as a MIDI number with cents, from the body of
/// the sound after the attack, or None when it has no clear pitch.
pub fn measure_root(ch: [&[f32]; 2], sr: f64) -> Option<f64> {
    let m = mono(ch);
    if m.len() < 4096 {
        return None;
    }
    for (start, length) in [(0.05, 0.35), (0.02, 0.2), (0.1, 0.6)] {
        let len = f64::min(length, m.len() as f64 / sr - start - 0.01);
        if let Some(f) = yin_pitch(&m, sr, 25.0, 2000.0, start, len, 0.12) {
            return Some(69.0 + 12.0 * (f / 440.0).log2());
        }
    }
    None
}

/// `analysis.cents(f, midi)`.
pub fn cents(f: f64, midi: f64) -> f64 {
    1200.0 * (f / (440.0 * 2f64.powf((midi - 69.0) / 12.0))).log2()
}
