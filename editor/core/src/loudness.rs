//! Integrated loudness (ITU-R BS.1770-4), the same filters and gates as pyloudnorm, which the
//! Python side uses (analysis.lufs).

struct Biquad {
    b: [f64; 3],
    a: [f64; 3],
    z: [f64; 2],
}

impl Biquad {
    fn run(&mut self, x: f64) -> f64 {
        // transposed direct form II
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[1] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[2] * y;
        y
    }
}

fn k_filters(sr: f64) -> (Biquad, Biquad) {
    // pyloudnorm's IIRfilter: high shelf G=4 dB Q=1/sqrt(2) fc=1500 Hz, high pass Q=0.5 fc=38 Hz
    let shelf = {
        let (g, q, fc) = (4.0f64, 1.0 / 2f64.sqrt(), 1500.0);
        let a = 10f64.powf(g / 40.0);
        let w0 = 2.0 * std::f64::consts::PI * fc / sr;
        let alpha = w0.sin() / (2.0 * q);
        let c = w0.cos();
        let sa = a.sqrt();
        let b0 = a * ((a + 1.0) + (a - 1.0) * c + 2.0 * sa * alpha);
        let b1 = -2.0 * a * ((a - 1.0) + (a + 1.0) * c);
        let b2 = a * ((a + 1.0) + (a - 1.0) * c - 2.0 * sa * alpha);
        let a0 = (a + 1.0) - (a - 1.0) * c + 2.0 * sa * alpha;
        let a1 = 2.0 * ((a - 1.0) - (a + 1.0) * c);
        let a2 = (a + 1.0) - (a - 1.0) * c - 2.0 * sa * alpha;
        Biquad { b: [b0 / a0, b1 / a0, b2 / a0], a: [1.0, a1 / a0, a2 / a0], z: [0.0; 2] }
    };
    let hp = {
        let (q, fc) = (0.5f64, 38.0);
        let w0 = 2.0 * std::f64::consts::PI * fc / sr;
        let alpha = w0.sin() / (2.0 * q);
        let c = w0.cos();
        let (b0, b1, b2) = ((1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0);
        let (a0, a1, a2) = (1.0 + alpha, -2.0 * c, 1.0 - alpha);
        Biquad { b: [b0 / a0, b1 / a0, b2 / a0], a: [1.0, a1 / a0, a2 / a0], z: [0.0; 2] }
    };
    (shelf, hp)
}

/// Integrated loudness in LUFS of interleaved stereo; -inf for silence.
pub fn integrated_lufs(lr: &[f32], sr: u32) -> f64 {
    let n = lr.len() / 2;
    let srf = sr as f64;
    let block = (0.4 * srf).round() as usize;
    let step = (0.1 * srf).round() as usize; // 75 % overlap
    if n < block {
        return f64::NEG_INFINITY;
    }
    // squared K-weighted samples, summed per 100 ms step, both channels (weight 1 each)
    let nsteps = n / step;
    let mut steps = vec![[0f64; 2]; nsteps + 1];
    for ch in 0..2 {
        let (mut s1, mut s2) = k_filters(srf);
        for i in 0..n {
            let y = s2.run(s1.run(lr[2 * i + ch] as f64));
            steps[i / step][ch] += y * y;
        }
    }
    // pyloudnorm's block starts: j * step for j in 0..round((n - block) / step) + 1 ... see below
    let nblocks = (((n - block) as f64 / step as f64).round() as usize) + 1;
    let per = block / step; // 4 steps a block
    let mut z: Vec<f64> = Vec::with_capacity(nblocks);
    for j in 0..nblocks {
        let mut e = 0.0;
        for ch in 0..2 {
            let mut s = 0.0;
            for k in 0..per {
                if j + k < steps.len() {
                    s += steps[j + k][ch];
                }
            }
            e += s / block as f64;
        }
        z.push(e);
    }
    let lk = |e: f64| -0.691 + 10.0 * e.log10();
    let abs: Vec<f64> = z.iter().copied().filter(|&e| lk(e) >= -70.0).collect();
    if abs.is_empty() {
        return f64::NEG_INFINITY;
    }
    let rel = lk(abs.iter().sum::<f64>() / abs.len() as f64) - 10.0;
    let gated: Vec<f64> = abs.iter().copied().filter(|&e| lk(e) > rel).collect();
    if gated.is_empty() {
        return f64::NEG_INFINITY;
    }
    lk(gated.iter().sum::<f64>() / gated.len() as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_scale_1k_sine_both_channels() {
        // BS.1770: a 0 dBFS 997 Hz sine in one channel reads -3.01 LUFS; in both, +0.0
        let sr = 48000;
        let lr: Vec<f32> = (0..sr * 5)
            .flat_map(|i| {
                let s = (2.0 * std::f64::consts::PI * 997.0 * i as f64 / sr as f64).sin() as f32;
                [s, s]
            })
            .collect();
        let l = integrated_lufs(&lr, sr as u32);
        assert!((l - 0.0).abs() < 0.05, "{l}");
        let half: Vec<f32> = lr.iter().enumerate().map(|(i, v)| if i % 2 == 0 { *v } else { 0.0 }).collect();
        let l1 = integrated_lufs(&half, sr as u32);
        assert!((l1 + 3.01).abs() < 0.05, "{l1}");
    }

    #[test]
    fn silence_is_minus_infinity() {
        assert_eq!(integrated_lufs(&vec![0.0; 96000 * 2], 48000), f64::NEG_INFINITY);
    }
}
