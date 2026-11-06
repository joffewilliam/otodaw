//! Level: peak, RMS (`normalize` and `drive` use them) and the loudest 3 s window in LUFS
//! (`sample_analysis.short_term_lufs`, K-weighted with the BS.1770 filters of that file).

/// Largest |x| over both channels.
pub fn peak(ch: [&[f32]; 2]) -> f32 {
    ch[0].iter().chain(ch[1]).fold(0f32, |m, v| m.max(v.abs()))
}

/// 20*log10(peak), floored at 1e-12 (rs_bridge.peak_db).
pub fn peak_db(ch: [&[f32]; 2]) -> f64 {
    20.0 * (peak(ch) as f64).max(1e-12).log10()
}

/// RMS over both channels, in f64 (`sqrt(mean(x**2))` of the (2, n) array).
pub fn rms(ch: [&[f32]; 2]) -> f64 {
    let n = ch[0].len() + ch[1].len();
    if n == 0 {
        return 0.0;
    }
    let s: f64 = ch[0].iter().chain(ch[1]).map(|v| (*v as f64) * (*v as f64)).sum();
    (s / n as f64).sqrt()
}

pub fn rms_db(ch: [&[f32]; 2]) -> f64 {
    20.0 * rms(ch).max(1e-10).log10()
}

/// `sample_analysis.k_weight_filters`: high shelf, then high pass, as second-order sections
/// (b0, b1, b2, a1, a2), a0 = 1.
pub fn k_weight(sr: f64) -> [[f64; 5]; 2] {
    let (g, q, fc) = (3.99984385397f64, 0.7071752369554193f64, 1681.9744509555319f64);
    let k = (std::f64::consts::PI * fc / sr).tan();
    let vh = 10f64.powf(g / 20.0);
    let vb = vh.powf(0.4996667741545416);
    let a0 = 1.0 + k / q + k * k;
    let shelf = [(vh + vb * k / q + k * k) / a0, 2.0 * (k * k - vh) / a0, (vh - vb * k / q + k * k) / a0, 2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0];
    let (q2, fc2) = (0.5003270373253953f64, 38.13547087613982f64);
    let k2 = (std::f64::consts::PI * fc2 / sr).tan();
    let a02 = 1.0 + k2 / q2 + k2 * k2;
    let hp = [1.0, -2.0, 1.0, 2.0 * (k2 * k2 - 1.0) / a02, (1.0 - k2 / q2 + k2 * k2) / a02];
    [shelf, hp]
}

/// scipy.signal.sosfilt (direct form II transposed per section) of one channel.
pub fn sosfilt(sos: &[[f64; 5]], x: &[f32]) -> Vec<f64> {
    let mut y: Vec<f64> = x.iter().map(|v| *v as f64).collect();
    for s in sos {
        let (b0, b1, b2, a1, a2) = (s[0], s[1], s[2], s[3], s[4]);
        let (mut z1, mut z2) = (0f64, 0f64);
        for v in y.iter_mut() {
            let xi = *v;
            let yi = b0 * xi + z1;
            z1 = b1 * xi - a1 * yi + z2;
            z2 = b2 * xi - a2 * yi;
            *v = yi;
        }
    }
    y
}

/// `sample_analysis.short_term_lufs`: the loudest `window_s` window (0.5 s steps), K-weighted,
/// ungated; the whole file when it is shorter. Silence gives -120.
pub fn short_term_lufs(ch: [&[f32]; 2], sr: f64, window_s: f64) -> f64 {
    let sos = k_weight(sr);
    let l = sosfilt(&sos, ch[0]);
    let r = sosfilt(&sos, ch[1]);
    let ms: Vec<f64> = l.iter().zip(&r).map(|(a, b)| a * a + b * b).collect();
    let n = ms.len();
    let w = (window_s * sr) as usize;
    let m = if n == 0 {
        0.0
    } else if n <= w {
        ms.iter().sum::<f64>() / n as f64
    } else {
        let mut c = vec![0f64; n + 1];
        for i in 0..n {
            c[i + 1] = c[i] + ms[i];
        }
        let step = ((0.5 * sr) as usize).max(1);
        let mut best = f64::NEG_INFINITY;
        let mut s = 0;
        while s + w <= n {
            best = best.max((c[s + w] - c[s]) / w as f64);
            s += step;
        }
        best
    };
    if m <= 1e-14 {
        return -120.0;
    }
    -0.691 + 10.0 * m.log10()
}
