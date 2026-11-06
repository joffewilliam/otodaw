//! Linear-phase oversampling by 2 or 4 with halfband FIR stages (Kaiser windowed). Used by the
//! clipper and the saturation so the nonlinear part works above the audio rate and its
//! harmonics don't fold back into the band. The stages add a fixed latency, reported by
//! `latency()` in frames at the base rate.

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    while term > 1e-14 * sum {
        term *= (x / (2.0 * k)) * (x / (2.0 * k));
        sum += term;
        k += 1.0;
    }
    sum
}

/// Halfband taps: length `n` (odd), the cutoff at a quarter of the stage rate; every second tap
/// from the centre is zero.
fn halfband(n: usize, beta: f64) -> Vec<f64> {
    let c = (n - 1) / 2;
    let mut h: Vec<f64> = (0..n)
        .map(|j| {
            let m = j as f64 - c as f64;
            let s = if m == 0.0 {
                0.5
            } else {
                // 0.5 * sinc(m / 2)
                let a = std::f64::consts::PI * m / 2.0;
                0.5 * a.sin() / a
            };
            let u = m / c as f64;
            s * bessel_i0(beta * (1.0 - u * u).max(0.0).sqrt()) / bessel_i0(beta)
        })
        .collect();
    // the "zero" taps are exactly zero (sin(pi k) rounding)
    for (j, v) in h.iter_mut().enumerate() {
        let m = j as isize - c as isize;
        if m != 0 && m % 2 == 0 {
            *v = 0.0;
        }
    }
    // unity gain at DC for the 2x-gain interpolation: sum of taps = 1
    let s: f64 = h.iter().sum();
    h.iter_mut().for_each(|v| *v /= s);
    h
}

/// Sparse polyphase kernels: (index k, tap) lists for the even and odd phases.
#[derive(Clone)]
struct Kernel {
    even: Vec<(usize, f32)>,
    odd: Vec<(usize, f32)>,
    /// Longest history needed.
    span: usize,
    centre: usize,
}

impl Kernel {
    fn new(n: usize, beta: f64) -> Kernel {
        let h = halfband(n, beta);
        let mut even = Vec::new();
        let mut odd = Vec::new();
        for (j, &v) in h.iter().enumerate() {
            if v == 0.0 {
                continue;
            }
            if j % 2 == 0 {
                even.push((j / 2, v as f32));
            } else {
                odd.push((j / 2, v as f32));
            }
        }
        let span = (n + 1) / 2 + 1;
        Kernel { even, odd, span, centre: (n - 1) / 2 }
    }
}

/// A history with contiguous reads: written twice.
#[derive(Clone)]
struct Hist {
    b: Vec<f32>,
    p: usize,
    n: usize,
}

impl Hist {
    fn new(n: usize) -> Hist {
        Hist { b: vec![0.0; 2 * n], p: 0, n }
    }
    #[inline(always)]
    fn push(&mut self, x: f32) {
        self.p = if self.p == 0 { self.n - 1 } else { self.p - 1 };
        self.b[self.p] = x;
        self.b[self.p + self.n] = x;
    }
    /// The k-th newest (0 = the latest).
    #[inline(always)]
    fn at(&self, k: usize) -> f32 {
        self.b[self.p + k]
    }
    fn clear(&mut self) {
        self.b.iter_mut().for_each(|v| *v = 0.0);
    }
}

#[derive(Clone)]
struct Up {
    k: Kernel,
    h: Hist,
}

impl Up {
    fn new(k: &Kernel) -> Up {
        Up { h: Hist::new(k.span), k: k.clone() }
    }
    /// One input in, two outputs (the even then the odd sample of the doubled rate).
    #[inline(always)]
    fn run(&mut self, x: f32) -> (f32, f32) {
        self.h.push(x);
        let mut a = 0.0;
        for &(k, t) in &self.k.even {
            a += t * self.h.at(k);
        }
        let mut b = 0.0;
        for &(k, t) in &self.k.odd {
            b += t * self.h.at(k);
        }
        (2.0 * a, 2.0 * b)
    }
}

#[derive(Clone)]
struct Down {
    k: Kernel,
    he: Hist,
    ho: Hist,
}

impl Down {
    fn new(k: &Kernel) -> Down {
        Down { he: Hist::new(k.span), ho: Hist::new(k.span), k: k.clone() }
    }
    /// Two inputs (even, odd) in, one output.
    #[inline(always)]
    fn run(&mut self, e: f32, o: f32) -> f32 {
        self.he.push(e);
        // the odd phase reads u_o[m-k-1]: the odd sample is pushed after use
        let mut y = 0.0;
        for &(k, t) in &self.k.even {
            y += t * self.he.at(k);
        }
        for &(k, t) in &self.k.odd {
            // u_o[m-k-1]: k+1-th newest odd sample before this one's push
            y += t * self.ho.at(k);
        }
        self.ho.push(o);
        y
    }
}

struct Chan {
    up1: Up,
    dn1: Down,
    up2: Option<Up>,
    dn2: Option<Down>,
}

impl Chan {
    fn clear(&mut self) {
        self.up1.h.clear();
        self.dn1.he.clear();
        self.dn1.ho.clear();
        if let Some(u) = &mut self.up2 {
            u.h.clear();
        }
        if let Some(d) = &mut self.dn2 {
            d.he.clear();
            d.ho.clear();
        }
    }
}

pub struct Oversampler {
    factor: usize,
    ch: [Chan; 2],
    buf: [Vec<f32>; 2],
    mid: Vec<f32>,
    c1: usize,
    c2: usize,
    max_block: usize,
}

impl Oversampler {
    /// `factor` 2 or 4. `max_block` is the longest chunk `process` gets.
    pub fn new(factor: usize, sr: f64, max_block: usize) -> Oversampler {
        assert!(factor == 2 || factor == 4);
        let high = sr >= 88000.0;
        let k1 = Kernel::new(if high { 27 } else { 51 }, 7.9);
        let k2 = Kernel::new(if high { 17 } else { 29 }, 6.0);
        let mk = || Chan {
            up1: Up::new(&k1),
            dn1: Down::new(&k1),
            up2: if factor == 4 { Some(Up::new(&k2)) } else { None },
            dn2: if factor == 4 { Some(Down::new(&k2)) } else { None },
        };
        Oversampler {
            factor,
            ch: [mk(), mk()],
            buf: [vec![0.0; max_block * factor], vec![0.0; max_block * factor]],
            mid: vec![0.0; 2 * max_block],
            c1: k1.centre,
            c2: k2.centre,
            max_block,
        }
    }

    pub fn factor(&self) -> usize {
        self.factor
    }

    /// Latency in frames at the base rate (the stages' group delay up and down).
    pub fn latency(&self) -> f64 {
        match self.factor {
            2 => self.c1 as f64,
            _ => self.c1 as f64 + self.c2 as f64 / 2.0,
        }
    }

    pub fn reset(&mut self) {
        self.ch[0].clear();
        self.ch[1].clear();
    }

    /// Run `f` on the signal at `factor` times the rate and write the result back at the base
    /// rate. `f` gets the left and right buffers at the high rate (`n * factor` samples).
    pub fn process<F: FnMut(&mut [f32], &mut [f32])>(&mut self, l: &mut [f32], r: &mut [f32], mut f: F) {
        let n = l.len();
        assert!(n <= self.max_block && r.len() == n);
        let hn = n * self.factor;
        for c in 0..2 {
            let x: &[f32] = if c == 0 { l } else { r };
            let ch = &mut self.ch[c];
            let out = &mut self.buf[c];
            if self.factor == 2 {
                for i in 0..n {
                    let (a, b) = ch.up1.run(x[i]);
                    out[2 * i] = a;
                    out[2 * i + 1] = b;
                }
            } else {
                let up2 = ch.up2.as_mut().unwrap();
                for i in 0..n {
                    let (a, b) = ch.up1.run(x[i]);
                    let (a0, a1) = up2.run(a);
                    let (b0, b1) = up2.run(b);
                    out[4 * i] = a0;
                    out[4 * i + 1] = a1;
                    out[4 * i + 2] = b0;
                    out[4 * i + 3] = b1;
                }
            }
        }
        let (b0, b1) = self.buf.split_at_mut(1);
        f(&mut b0[0][..hn], &mut b1[0][..hn]);
        for c in 0..2 {
            let y: &mut [f32] = if c == 0 { l } else { r };
            let ch = &mut self.ch[c];
            let inp = &self.buf[c];
            if self.factor == 2 {
                for i in 0..n {
                    y[i] = ch.dn1.run(inp[2 * i], inp[2 * i + 1]);
                }
            } else {
                let dn2 = ch.dn2.as_mut().unwrap();
                for i in 0..n {
                    let a = dn2.run(inp[4 * i], inp[4 * i + 1]);
                    let b = dn2.run(inp[4 * i + 2], inp[4 * i + 3]);
                    y[i] = ch.dn1.run(a, b);
                }
            }
        }
        let _ = &self.mid;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(hz: f64, sr: f64, n: usize) -> Vec<f32> {
        (0..n).map(|i| (0.5 * (2.0 * std::f64::consts::PI * hz * i as f64 / sr).sin()) as f32).collect()
    }

    #[test]
    fn identity_through_the_stages_is_a_clean_delay() {
        for (sr, factor) in [(48000.0, 2), (48000.0, 4), (96000.0, 2), (96000.0, 4)] {
            let n = 4096;
            let mut o = Oversampler::new(factor, sr, n);
            let x = sine(5000.0, sr, n);
            let mut l = x.clone();
            let mut r = x.clone();
            o.process(&mut l, &mut r, |_, _| {});
            let lat = o.latency();
            assert!((lat - lat.round()).abs() < 1e-9, "latency {lat} is not whole");
            let lat = lat.round() as usize;
            let mut err = 0f64;
            let mut refe = 0f64;
            for i in lat + 400..n {
                let d = l[i] as f64 - x[i - lat] as f64;
                err += d * d;
                refe += (x[i - lat] as f64).powi(2);
            }
            let snr = 10.0 * (refe / err.max(1e-30)).log10();
            assert!(snr > 60.0, "sr {sr} x{factor}: round trip error {snr} dB below the signal");
        }
    }

    #[test]
    fn passband_is_flat_to_18k_at_48k() {
        let sr = 48000.0;
        for factor in [2, 4] {
            let n = 8192;
            for hz in [100.0, 1000.0, 10000.0, 16000.0, 18000.0] {
                let mut o = Oversampler::new(factor, sr, n);
                let x = sine(hz, sr, n);
                let mut l = x.clone();
                let mut r = x.clone();
                o.process(&mut l, &mut r, |_, _| {});
                let a: f64 = l[2000..].iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / (n - 2000) as f64;
                let a = (2.0 * a).sqrt() / 0.5;
                assert!((20.0 * a.log10()).abs() < 0.1, "x{factor} {hz} Hz: {}", 20.0 * a.log10());
            }
        }
    }

    #[test]
    fn a_hard_clip_in_the_middle_aliases_far_less_than_without() {
        // 9 kHz sine clipped hard: without oversampling the 5th harmonic (45 kHz) folds to 3 kHz.
        let sr = 48000.0;
        let n = 16384;
        let x: Vec<f32> = sine(9000.0, sr, n).iter().map(|v| v * 4.0).collect();
        let clip = |b: &mut [f32]| b.iter_mut().for_each(|v| *v = v.clamp(-0.5, 0.5));
        let mut plain = x.clone();
        clip(&mut plain);
        let mut l = x.clone();
        let mut r = x.clone();
        let mut o = Oversampler::new(4, sr, n);
        o.process(&mut l, &mut r, |a, b| {
            clip(a);
            clip(b);
        });
        let amp = |y: &[f32], hz: f64| {
            let (mut re, mut im) = (0.0, 0.0);
            for (i, &v) in y.iter().enumerate().skip(1000) {
                let w = 2.0 * std::f64::consts::PI * hz * i as f64 / sr;
                re += v as f64 * w.cos();
                im += v as f64 * w.sin();
            }
            2.0 * (re * re + im * im).sqrt() / (y.len() - 1000) as f64
        };
        // the folded 5th harmonic: 45 kHz -> 3 kHz
        let a_plain = amp(&plain, 3000.0);
        let a_over = amp(&l, 3000.0);
        assert!(a_over < a_plain * 0.05, "plain {a_plain} oversampled {a_over}");
    }
}
