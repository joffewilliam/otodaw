//! Integrated loudness (ITU-R BS.1770-4), the same filters and gates as pyloudnorm, which the
//! Python side uses (analysis.lufs).

/// The range of the gain before the master's clipper and limiter, in dB. The offline loudness
/// search and the live player both use it, so a song gets the same gain in both. A song that
/// would need more stays at the limit and comes out quieter than its target.
/// `tools/music/daw/render.py` has the same two numbers (`MASTER_GAIN_LIMITS_DB`).
pub const MASTER_GAIN_MIN_DB: f64 = -60.0;
pub const MASTER_GAIN_MAX_DB: f64 = 24.0;

/// `db` inside the master gain range. A gain that isn't a number (0 / 0 from a broken measurement)
/// is 0 dB.
pub fn limit_master_gain(db: f64) -> f64 {
    if db.is_nan() {
        0.0
    } else {
        db.clamp(MASTER_GAIN_MIN_DB, MASTER_GAIN_MAX_DB)
    }
}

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

/// Momentary loudness (BS.1770-4: a 400 ms window, read every 100 ms) of a stream, for the
/// mixer's master meter. Allocation free, so the audio thread can run it.
pub struct Momentary {
    f: [(Biquad, Biquad); 2],
    step: usize,
    n: usize,
    acc: f64,
    ring: [f64; 4],
    at: usize,
}

impl Momentary {
    pub fn new(sr: u32) -> Momentary {
        let (a1, a2) = k_filters(sr as f64);
        let (b1, b2) = k_filters(sr as f64);
        Momentary { f: [(a1, a2), (b1, b2)], step: (sr as usize / 10).max(1), n: 0, acc: 0.0, ring: [0.0; 4], at: 0 }
    }

    /// Feed interleaved stereo. Returns the loudness in LUFS (-inf for silence) when a 100 ms
    /// step ended inside this block; the last one if several did.
    pub fn push(&mut self, lr: &[f32]) -> Option<f64> {
        let mut out = None;
        for fr in lr.chunks_exact(2) {
            for (ch, x) in fr.iter().enumerate() {
                let (s1, hp) = &mut self.f[ch];
                let y = hp.run(s1.run(*x as f64));
                self.acc += y * y;
            }
            self.n += 1;
            if self.n == self.step {
                self.ring[self.at] = self.acc;
                self.at = (self.at + 1) % 4;
                self.acc = 0.0;
                self.n = 0;
                let z = self.ring.iter().sum::<f64>() / (4 * self.step) as f64;
                let l = if z > 0.0 { -0.691 + 10.0 * z.log10() } else { f64::NEG_INFINITY };
                // under -70 LUFS is silence (the standard's absolute gate): filter tails don't read as sound
                out = Some(if l < -70.0 { f64::NEG_INFINITY } else { l });
            }
        }
        out
    }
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
    fn momentary_reads_the_same_as_integrated_on_a_steady_tone() {
        let sr = 48000;
        let lr: Vec<f32> = (0..sr * 2)
            .flat_map(|i| {
                let s = 0.25 * (2.0 * std::f64::consts::PI * 997.0 * i as f64 / sr as f64).sin() as f32;
                [s, s]
            })
            .collect();
        let want = integrated_lufs(&lr, sr as u32);
        let mut m = Momentary::new(sr as u32);
        // uneven blocks, as an audio callback delivers them
        let mut got = None;
        for c in lr.chunks(2 * 333) {
            got = m.push(c).or(got);
        }
        let got = got.unwrap();
        assert!((got - want).abs() < 0.1, "momentary {got} integrated {want}");
        // the sine at 0.25 is 12 dB under full scale: about -12 LUFS
        assert!((got + 12.04).abs() < 0.15, "{got}");
        // a second of silence pushes the tone out of the 400 ms window
        let mut last = None;
        for c in vec![0.0f32; sr * 2].chunks(2 * 1024) {
            last = m.push(c).or(last);
        }
        assert_eq!(last, Some(f64::NEG_INFINITY));
    }

    #[test]
    fn the_master_gain_limit_holds_both_ways() {
        assert_eq!(limit_master_gain(410.0), MASTER_GAIN_MAX_DB);
        assert_eq!(limit_master_gain(-500.0), MASTER_GAIN_MIN_DB);
        assert_eq!(limit_master_gain(3.25), 3.25);
        assert_eq!(limit_master_gain(f64::NAN), 0.0);
        assert_eq!(limit_master_gain(f64::INFINITY), MASTER_GAIN_MAX_DB);
    }

    #[test]
    fn silence_is_minus_infinity() {
        assert_eq!(integrated_lufs(&vec![0.0; 96000 * 2], 48000), f64::NEG_INFINITY);
    }
}
