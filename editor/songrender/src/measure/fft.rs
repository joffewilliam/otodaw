//! A real FFT in f64 for the genre check's power spectra (numpy's `rfft`, which the Python check
//! uses). Power of two sizes only: a complex FFT of half the size, then the real-signal split.

use std::f64::consts::PI;

type C = (f64, f64);

/// A planned real FFT of `n` points (a power of two, at least 4).
pub struct Rfft {
    n: usize,
    /// Twiddles of the n/2 point complex FFT: e^(-2 pi i k / (n/2)), k < n/4.
    tw: Vec<C>,
    /// e^(-2 pi i k / n), k <= n/2, for the split.
    split: Vec<C>,
    rev: Vec<u32>,
    work: Vec<C>,
}

impl Rfft {
    pub fn new(n: usize) -> Rfft {
        assert!(n >= 4 && n.is_power_of_two(), "Rfft size {n} must be a power of two of at least 4");
        let h = n / 2;
        let tw = (0..h / 2).map(|k| (-2.0 * PI * k as f64 / h as f64).sin_cos()).map(|(s, c)| (c, s)).collect();
        let split = (0..=h).map(|k| (-2.0 * PI * k as f64 / n as f64).sin_cos()).map(|(s, c)| (c, s)).collect();
        let bits = h.trailing_zeros();
        let rev = (0..h as u32).map(|i| if bits == 0 { 0 } else { i.reverse_bits() >> (32 - bits) }).collect();
        Rfft { n, tw, split, rev, work: vec![(0.0, 0.0); h] }
    }

    pub fn len(&self) -> usize {
        self.n
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    /// Power spectrum |X[k]|^2 for k = 0..=n/2 of `x` (n values).
    pub fn power(&mut self, x: &[f64], out: &mut [f64]) {
        let n = self.n;
        let h = n / 2;
        assert_eq!(x.len(), n);
        assert!(out.len() > h);
        for i in 0..h {
            self.work[self.rev[i] as usize] = (x[2 * i], x[2 * i + 1]);
        }
        let mut size = 2;
        while size <= h {
            let half = size / 2;
            let step = h / size;
            for start in (0..h).step_by(size) {
                for j in 0..half {
                    let w = self.tw[j * step];
                    let a = self.work[start + j];
                    let b = self.work[start + j + half];
                    let t = (b.0 * w.0 - b.1 * w.1, b.0 * w.1 + b.1 * w.0);
                    self.work[start + j] = (a.0 + t.0, a.1 + t.1);
                    self.work[start + j + half] = (a.0 - t.0, a.1 - t.1);
                }
            }
            size *= 2;
        }
        // X[k] = E[k] + e^(-2 pi i k / n) O[k], with E and O the spectra of the even and odd samples
        for k in 0..=h {
            let zk = self.work[k % h];
            let zc = self.work[(h - k) % h];
            let zc = (zc.0, -zc.1);
            let e = ((zk.0 + zc.0) * 0.5, (zk.1 + zc.1) * 0.5);
            // O = (zk - conj(z[h-k])) / (2i)
            let d = ((zk.0 - zc.0) * 0.5, (zk.1 - zc.1) * 0.5);
            let o = (d.1, -d.0);
            let w = self.split[k];
            let x = (e.0 + o.0 * w.0 - o.1 * w.1, e.1 + o.0 * w.1 + o.1 * w.0);
            out[k] = x.0 * x.0 + x.1 * x.1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_a_direct_dft() {
        let n = 64;
        let x: Vec<f64> = (0..n).map(|i| ((i * 7 % 13) as f64 - 6.0) * 0.1 + (i as f64 * 0.37).sin()).collect();
        let mut f = Rfft::new(n);
        let mut p = vec![0.0; n / 2 + 1];
        f.power(&x, &mut p);
        for k in 0..=n / 2 {
            let (mut re, mut im) = (0.0, 0.0);
            for (i, v) in x.iter().enumerate() {
                let a = -2.0 * PI * (k * i) as f64 / n as f64;
                re += v * a.cos();
                im += v * a.sin();
            }
            let want = re * re + im * im;
            assert!((p[k] - want).abs() <= 1e-9 * want.max(1.0), "bin {k}: {} vs {want}", p[k]);
        }
    }

    #[test]
    fn a_sine_lands_in_its_bin() {
        let n = 1024;
        let x: Vec<f64> = (0..n).map(|i| (2.0 * PI * 50.0 * i as f64 / n as f64).sin()).collect();
        let mut f = Rfft::new(n);
        let mut p = vec![0.0; n / 2 + 1];
        f.power(&x, &mut p);
        let top = p.iter().enumerate().max_by(|a, b| a.1.partial_cmp(b.1).unwrap()).unwrap().0;
        assert_eq!(top, 50);
    }
}
