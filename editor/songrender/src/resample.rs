//! Polyphase resampling as `scipy.signal.resample_poly` does it (Kaiser window, beta 5, 10 zero
//! crossings per side of the lower rate), so oversampled peaks, the bus clipper and sample-rate
//! changes give the numbers the Python tools give. Work is done in f64.

pub(crate) fn bessel_i0(x: f64) -> f64 {
    // power series; converges fast for the beta used here
    let mut sum = 1.0;
    let mut term = 1.0;
    let q = x * x / 4.0;
    for k in 1..200 {
        term *= q / (k as f64 * k as f64);
        sum += term;
        if term < sum * 1e-17 {
            break;
        }
    }
    sum
}

pub(crate) fn sinc(x: f64) -> f64 {
    if x == 0.0 {
        1.0
    } else {
        let y = std::f64::consts::PI * x;
        y.sin() / y
    }
}

/// scipy.signal.firwin(numtaps, cutoff, window=('kaiser', beta)): low pass, cutoff relative to
/// Nyquist, scaled to unit gain at DC.
pub fn firwin_kaiser(numtaps: usize, cutoff: f64, beta: f64) -> Vec<f64> {
    let alpha = 0.5 * (numtaps as f64 - 1.0);
    let i0b = bessel_i0(beta);
    let mut h: Vec<f64> = (0..numtaps)
        .map(|n| {
            let m = n as f64 - alpha;
            let r = if alpha > 0.0 { m / alpha } else { 0.0 };
            let w = bessel_i0(beta * (1.0 - r * r).max(0.0).sqrt()) / i0b;
            cutoff * sinc(cutoff * m) * w
        })
        .collect();
    let s: f64 = h.iter().sum();
    for v in &mut h {
        *v /= s;
    }
    h
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

/// The filter and offsets resample_poly uses for up/down.
pub struct Poly {
    pub up: usize,
    pub down: usize,
    /// The padded filter (n_pre_pad zeros in front).
    pub h: Vec<f64>,
    pub pre_remove: usize,
}

fn out_len(len_h: usize, n_in: usize, up: usize, down: usize) -> usize {
    ((n_in - 1) * up + len_h - 1) / down + 1
}

impl Poly {
    pub fn new(up: usize, down: usize, n_in: usize) -> Poly {
        let g = gcd(up, down);
        let (up, down) = (up / g, down / g);
        let max_rate = up.max(down);
        let f_c = 1.0 / max_rate as f64;
        let half_len = 10 * max_rate;
        let mut h = firwin_kaiser(2 * half_len + 1, f_c, 5.0);
        for v in &mut h {
            *v *= up as f64;
        }
        let n_pre_pad = down - half_len % down;
        let pre_remove = (half_len + n_pre_pad) / down;
        let n_out = Self::n_out(n_in, up, down);
        let mut post = 0;
        while n_in > 0 && out_len(h.len() + n_pre_pad + post, n_in, up, down) < n_out + pre_remove {
            post += 1;
        }
        let mut hp = vec![0.0; n_pre_pad];
        hp.extend_from_slice(&h);
        hp.extend(std::iter::repeat(0.0).take(post));
        Poly { up, down, h: hp, pre_remove }
    }

    pub fn n_out(n_in: usize, up: usize, down: usize) -> usize {
        let n = n_in * up;
        n / down + usize::from(n % down != 0)
    }

    /// Output sample k (0-based, after the removal of the filter delay) of x resampled.
    #[inline]
    pub fn at(&self, x: &dyn Fn(usize) -> f64, n_in: usize, k: usize) -> f64 {
        // y_full[q] = sum_j h[j] * xup[q*down - j], xup nonzero at multiples of up
        let q = (k + self.pre_remove) * self.down;
        let lh = self.h.len();
        // i: input index with j = q - up*i in [0, lh)
        let i_hi = q / self.up; // j >= 0
        let i_lo = if q + 1 > lh { (q + 1 - lh + self.up - 1) / self.up } else { 0 };
        let mut acc = 0.0;
        let hi = i_hi.min(n_in.saturating_sub(1));
        if n_in == 0 || i_lo > hi {
            return 0.0;
        }
        for i in i_lo..=hi {
            acc += self.h[q - self.up * i] * x(i);
        }
        acc
    }
}

/// resample_poly(x, up, down) of one channel.
pub fn resample_poly(x: &[f64], up: usize, down: usize) -> Vec<f64> {
    let g = gcd(up, down);
    if up / g == 1 && down / g == 1 {
        return x.to_vec();
    }
    let p = Poly::new(up, down, x.len());
    let n_out = Poly::n_out(x.len(), p.up, p.down);
    let f = |i: usize| x[i];
    par_map(n_out, |k| p.at(&f, x.len(), k))
}

/// out[k] = f(k) for k in 0..n, on all cores.
pub fn par_map(n: usize, f: impl Fn(usize) -> f64 + Sync) -> Vec<f64> {
    let mut out = vec![0.0; n];
    let threads = std::thread::available_parallelism().map(|t| t.get()).unwrap_or(4).clamp(1, 16);
    if n < 1 << 14 || threads == 1 {
        for (k, o) in out.iter_mut().enumerate() {
            *o = f(k);
        }
        return out;
    }
    let chunk = n.div_ceil(threads);
    std::thread::scope(|s| {
        for (c, part) in out.chunks_mut(chunk).enumerate() {
            let f = &f;
            s.spawn(move || {
                for (j, o) in part.iter_mut().enumerate() {
                    *o = f(c * chunk + j);
                }
            });
        }
    });
    out
}

/// Per input frame: the largest |x| over both channels and the `os` sub-samples of each channel
/// upsampled by resample_poly (analysis.oversampled_peaks).
pub fn oversampled_peaks(ch: [&[f32]; 2], os: usize) -> Vec<f64> {
    let n = ch[0].len();
    let p = Poly::new(os, 1, n);
    let fs: [Box<dyn Fn(usize) -> f64 + Sync>; 2] = [Box::new(move |i| ch[0][i] as f64), Box::new(move |i| ch[1][i] as f64)];
    par_map(n, |i| {
        let mut m = 0f64;
        for f in &fs {
            for s in 0..os {
                let v = p.at(f.as_ref(), n, i * os + s).abs();
                if v > m {
                    m = v;
                }
            }
        }
        m
    })
}

/// analysis.true_peak_db: 4x oversampled true peak of both channels, in dBTP.
pub fn true_peak_db(ch: [&[f32]; 2]) -> f64 {
    let pk = oversampled_peaks(ch, 4).into_iter().fold(0f64, f64::max);
    let raw = ch[0].iter().chain(ch[1].iter()).fold(0f32, |m, v| m.max(v.abs())) as f64;
    20.0 * pk.max(raw).max(1e-12).log10()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn firwin_matches_scipy() {
        // scipy.signal.firwin(81, 0.25, window=('kaiser', 5.0))[[0, 20, 40]]
        let h = firwin_kaiser(81, 0.25, 5.0);
        assert!((h[40] - 0.2500_f64).abs() < 0.01, "{}", h[40]);
        let s: f64 = h.iter().sum();
        assert!((s - 1.0).abs() < 1e-12);
        // symmetric
        for k in 0..40 {
            assert!((h[k] - h[80 - k]).abs() < 1e-15);
        }
    }

    #[test]
    fn upsampled_sine_keeps_its_shape() {
        let n = 4800;
        let x: Vec<f64> = (0..n).map(|i| (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / 48000.0).sin()).collect();
        let y = resample_poly(&x, 4, 1);
        assert_eq!(y.len(), 4 * n);
        // in the middle, y[4i] = x[i] and y is a sine at a quarter of the frequency per sample
        for i in 1000..1100 {
            assert!((y[4 * i] - x[i]).abs() < 1e-3, "{} {}", y[4 * i], x[i]);
            let t = (4 * i + 2) as f64 / 4.0;
            let want = (2.0 * std::f64::consts::PI * 1000.0 * t / 48000.0).sin();
            assert!((y[4 * i + 2] - want).abs() < 1e-3);
        }
        let d = resample_poly(&y, 1, 4);
        assert_eq!(d.len(), n);
        for i in 1000..1100 {
            assert!((d[i] - x[i]).abs() < 1e-3);
        }
    }
}
