//! Linear-phase oversampling by 2, 4, 8 or 16 with halfband FIR stages (Kaiser windowed, 100 dB).
//! Used by the clipper, the saturation and the tape so the nonlinear part works far above the
//! audio rate and its harmonics don't fold back into the band. The stages add a fixed latency,
//! a whole number of frames at the base rate, reported by `latency()`.
//!
//! The stages, by the rate a stage starts from (a device at 96 kHz starts at the second one, with
//! half the factor, so the nonlinear part runs at the same rate as at 48 kHz):
//!
//! | from      | taps | pass band      | stop band from | stop band |
//! |-----------|------|----------------|----------------|-----------|
//! | 44.1/48 k | 79   | 20 kHz at 48 k | 28 kHz at 48 k | -100 dB   |
//! | 88.2/96 k | 27   | 24 kHz         | 72 kHz         | -100 dB   |
//! | 192 k     | 19   | 24 kHz         | 168 kHz        | -100 dB   |
//! | 384 k     | 15   | 24 kHz         | 360 kHz        | -100 dB   |
//!
//! Up and down together are flat within 0.01 dB to 20 kHz at 48 kHz (to 18.4 kHz at 44.1 kHz).
//! Every second tap of a halfband filter is zero, so one of the two phases of a stage is a single
//! tap and the other a dense run of taps over a contiguous history.
//!
//! `Oversampler::for_adaa` is for a nonlinear part that uses first-order antiderivative
//! anti-aliasing (`F(x1) - F(x0)) / (x1 - x0)`). That form delays the signal by half a sample at
//! the high rate and droops like `cos(w / 2)`. The last stage down is then a filter of even length
//! with the opposite droop built in, so the half samples add up to whole ones and the response
//! stays flat.

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    while term > 1e-14 * sum {
        term *= (x / (2.0 * k)) * (x / (2.0 * k));
        sum += term;
        k += 1.0;
    }
    sum
}

fn kaiser(u: f64, beta: f64) -> f64 {
    bessel_i0(beta * (1.0 - u * u).max(0.0).sqrt()) / bessel_i0(beta)
}

/// Halfband taps: length `n` = 4 k + 3, the cutoff at a quarter of the stage's output rate; every
/// second tap from the centre is zero. The centre tap is 0.5 and the others sum to 0.5.
fn halfband(n: usize, beta: f64) -> Vec<f64> {
    assert!(n % 4 == 3);
    let c = (n - 1) / 2;
    let mut h: Vec<f64> = (0..n)
        .map(|j| {
            let m = j as f64 - c as f64;
            if j == c {
                return 0.5;
            }
            if (j as isize - c as isize) % 2 == 0 {
                return 0.0;
            }
            let a = std::f64::consts::PI * m / 2.0;
            0.5 * a.sin() / a * kaiser(m / (c as f64 + 1.0), beta)
        })
        .collect();
    let s: f64 = h.iter().sum::<f64>() - 0.5;
    for (j, v) in h.iter_mut().enumerate() {
        if j != c {
            *v *= 0.5 / s;
        }
    }
    h
}

/// A low-pass of even length `l + 2` with the cutoff at a quarter of the rate, centred half a
/// sample off the grid, with the inverse of the `cos(w / 2)` droop of first-order antiderivative
/// anti-aliasing in its pass band. The taps sum to 1.
fn shifted_lowpass(l: usize) -> Vec<f64> {
    assert!(l % 2 == 0);
    let c = (l as f64 - 1.0) / 2.0;
    let mut h: Vec<f64> = (0..l)
        .map(|j| {
            let m = j as f64 - c;
            let a = std::f64::consts::PI * m / 2.0;
            0.5 * a.sin() / a * kaiser(m / (c + 0.5), 11.2)
        })
        .collect();
    let s: f64 = h.iter().sum();
    h.iter_mut().for_each(|v| *v /= s);
    // 1 + (1 - cos w) / 4 is 1 / cos(w / 2) to within 0.003 dB up to 20 kHz at 384 kHz
    let mut g = vec![0.0; l + 2];
    for (j, v) in h.iter().enumerate() {
        g[j] += -0.125 * v;
        g[j + 1] += 1.25 * v;
        g[j + 2] += -0.125 * v;
    }
    g
}

/// The sum of products, in a fixed order (eight running sums, so the compiler can use vector
/// code and the result does not depend on anything but the two slices).
#[inline(always)]
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len().min(b.len());
    let (a, b) = (&a[..n], &b[..n]);
    let mut acc = [0f32; 8];
    let (ca, cb) = (a.chunks_exact(8), b.chunks_exact(8));
    let (ra, rb) = (ca.remainder(), cb.remainder());
    for (x, y) in ca.zip(cb) {
        for i in 0..8 {
            acc[i] += x[i] * y[i];
        }
    }
    let mut s = ((acc[0] + acc[4]) + (acc[2] + acc[6])) + ((acc[1] + acc[5]) + (acc[3] + acc[7]));
    for (x, y) in ra.iter().zip(rb) {
        s += x * y;
    }
    s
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
        let n = n.max(1);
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
    /// The newest `len` samples, newest first.
    #[inline(always)]
    fn newest(&self, len: usize) -> &[f32] {
        &self.b[self.p..self.p + len]
    }
    fn clear(&mut self) {
        self.b.iter_mut().for_each(|v| *v = 0.0);
    }
}

/// One stage up: one sample in, two out.
#[derive(Clone)]
struct Up {
    /// The dense phase, times 2 (the gain of the interpolation).
    taps: Vec<f32>,
    /// The other phase is the input, this many samples late.
    thru: usize,
    h: Hist,
}

impl Up {
    fn new((n, beta): (usize, f64)) -> Up {
        let h = halfband(n, beta);
        let c = (n - 1) / 2;
        let taps: Vec<f32> = h.iter().step_by(2).map(|v| (2.0 * v) as f32).collect();
        Up { h: Hist::new(taps.len()), taps, thru: (c - 1) / 2 }
    }
    #[inline]
    fn run(&mut self, x: &[f32], out: &mut [f32]) {
        let k = self.taps.len();
        for (i, &v) in x.iter().enumerate() {
            self.h.push(v);
            out[2 * i] = dot(&self.taps, self.h.newest(k));
            out[2 * i + 1] = self.h.at(self.thru);
        }
    }
}

/// One stage down: two samples in, one out.
#[derive(Clone)]
struct Down {
    taps: Vec<f32>,
    /// Halfband: the odd samples' single tap is this many pairs back. Not used when `shifted`.
    thru: usize,
    /// The even-length filter of `for_adaa`: one history of all samples.
    shifted: bool,
    he: Hist,
    ho: Hist,
}

impl Down {
    fn new((n, beta): (usize, f64), shifted: bool) -> Down {
        if shifted {
            let taps: Vec<f32> = shifted_lowpass(n + 1).iter().map(|v| *v as f32).collect();
            return Down { he: Hist::new(taps.len()), ho: Hist::new(1), taps, thru: 0, shifted };
        }
        let h = halfband(n, beta);
        let c = (n - 1) / 2;
        let taps: Vec<f32> = h.iter().step_by(2).map(|v| *v as f32).collect();
        let thru = (c + 1) / 2;
        Down { he: Hist::new(taps.len()), ho: Hist::new(thru + 1), taps, thru, shifted }
    }
    /// The delay in samples at the stage's high rate (for `shifted`, with the half sample of the
    /// antiderivative form counted in).
    fn delay(&self, n: usize) -> usize {
        if self.shifted {
            self.taps.len() / 2 - 1
        } else {
            (n - 1) / 2
        }
    }
    #[inline(always)]
    fn step(&mut self, e: f32, o: f32) -> f32 {
        let k = self.taps.len();
        if self.shifted {
            self.he.push(e);
            self.he.push(o);
            dot(&self.taps, self.he.newest(k))
        } else {
            self.he.push(e);
            self.ho.push(o);
            dot(&self.taps, self.he.newest(k)) + 0.5 * self.ho.at(self.thru)
        }
    }
    /// `buf[..2 n]` down to `buf[..n]`.
    #[inline]
    fn run_in_place(&mut self, buf: &mut [f32], n: usize) {
        for m in 0..n {
            let (e, o) = (buf[2 * m], buf[2 * m + 1]);
            buf[m] = self.step(e, o);
        }
    }
    #[inline]
    fn run(&mut self, inp: &[f32], out: &mut [f32]) {
        for (m, y) in out.iter_mut().enumerate() {
            *y = self.step(inp[2 * m], inp[2 * m + 1]);
        }
    }
}

struct Chan {
    up: Vec<Up>,
    down: Vec<Down>,
    /// A delay at the high rate that makes the latency a whole number of frames.
    pad: Vec<f32>,
    pad_at: usize,
}

impl Chan {
    fn clear(&mut self) {
        for u in self.up.iter_mut() {
            u.h.clear();
        }
        for d in self.down.iter_mut() {
            d.he.clear();
            d.ho.clear();
        }
        self.pad.iter_mut().for_each(|v| *v = 0.0);
        self.pad_at = 0;
    }
}

pub struct Oversampler {
    factor: usize,
    ch: [Chan; 2],
    buf: [Vec<f32>; 2],
    tmp: Vec<f32>,
    latency: usize,
    max_block: usize,
}

/// Taps and Kaiser beta of the stage that starts from `rate` Hz: the shortest that stop 100 dB
/// from the stop band edge in the table above.
fn stage_taps(rate: f64) -> (usize, f64) {
    if rate < 88000.0 {
        (79, 10.4)
    } else if rate < 176000.0 {
        (27, 11.1)
    } else if rate < 352000.0 {
        (19, 11.4)
    } else {
        (15, 9.7)
    }
}

impl Oversampler {
    /// `factor` 2, 4, 8 or 16. `max_block` is the longest chunk `process` gets.
    pub fn new(factor: usize, sr: f64, max_block: usize) -> Oversampler {
        Oversampler::build(factor, sr, max_block, false)
    }

    /// The factor that brings `sr` to `times` 48 kHz (44.1 kHz counts as 48): `factor_for(8, ..)` is
    /// 8x at 48 kHz, 4x at 96 kHz and 2x at 192 kHz.
    pub fn factor_for(times: usize, sr: f64) -> usize {
        let mut f = times;
        let mut r = sr;
        while r >= 88000.0 && f > 2 {
            f /= 2;
            r /= 2.0;
        }
        f
    }

    /// For a nonlinear part in first-order antiderivative form (see the module text). The high
    /// rate must be 4 times 48 kHz or more.
    pub fn for_adaa(factor: usize, sr: f64, max_block: usize) -> Oversampler {
        Oversampler::build(factor, sr, max_block, true)
    }

    fn build(factor: usize, sr: f64, max_block: usize, adaa: bool) -> Oversampler {
        assert!(matches!(factor, 2 | 4 | 8 | 16));
        let stages = factor.trailing_zeros() as usize;
        let kinds: Vec<(usize, f64)> = (0..stages).map(|s| stage_taps(sr * (1 << s) as f64)).collect();
        let lens: Vec<usize> = kinds.iter().map(|k| k.0).collect();
        let mk = || Chan {
            up: kinds.iter().map(|&k| Up::new(k)).collect(),
            down: kinds.iter().enumerate().map(|(s, &k)| Down::new(k, adaa && s + 1 == stages)).collect(),
            pad: vec![],
            pad_at: 0,
        };
        let mut ch = [mk(), mk()];
        // the delay of every stage, in samples at the highest rate
        let mut top = 0usize;
        for s in 0..stages {
            let scale = 1usize << (stages - 1 - s);
            top += ((lens[s] - 1) / 2 + ch[0].down[s].delay(lens[s])) * scale;
        }
        let pad = (factor - top % factor) % factor;
        for c in ch.iter_mut() {
            c.pad = vec![0.0; pad];
        }
        Oversampler {
            factor,
            ch,
            buf: [vec![0.0; max_block * factor], vec![0.0; max_block * factor]],
            tmp: vec![0.0; max_block * factor],
            latency: (top + pad) / factor,
            max_block,
        }
    }

    pub fn factor(&self) -> usize {
        self.factor
    }

    /// Latency in frames at the base rate (the stages' group delay up and down): a whole number.
    pub fn latency(&self) -> f64 {
        self.latency as f64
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
            let (buf, tmp) = (&mut self.buf[c], &mut self.tmp);
            let stages = ch.up.len();
            // the stages write to `buf` and `tmp` in turn, so that the last one writes to `buf`
            let mut in_buf = stages % 2 == 1;
            if in_buf {
                ch.up[0].run(x, &mut buf[..2 * n]);
            } else {
                ch.up[0].run(x, &mut tmp[..2 * n]);
            }
            for s in 1..stages {
                let li = n << s;
                if in_buf {
                    ch.up[s].run(&buf[..li], &mut tmp[..2 * li]);
                } else {
                    ch.up[s].run(&tmp[..li], &mut buf[..2 * li]);
                }
                in_buf = !in_buf;
            }
        }
        let (b0, b1) = self.buf.split_at_mut(1);
        f(&mut b0[0][..hn], &mut b1[0][..hn]);
        for c in 0..2 {
            let y: &mut [f32] = if c == 0 { l } else { r };
            let ch = &mut self.ch[c];
            let buf = &mut self.buf[c];
            let p = ch.pad.len();
            if p > 0 {
                for v in buf[..hn].iter_mut() {
                    std::mem::swap(v, &mut ch.pad[ch.pad_at]);
                    ch.pad_at = (ch.pad_at + 1) % p;
                }
            }
            let stages = ch.down.len();
            for s in (1..stages).rev() {
                ch.down[s].run_in_place(&mut buf[..n << (s + 1)], n << s);
            }
            ch.down[0].run(&buf[..2 * n], y);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(hz: f64, sr: f64, n: usize) -> Vec<f32> {
        (0..n).map(|i| (0.5 * (2.0 * std::f64::consts::PI * hz * i as f64 / sr).sin()) as f32).collect()
    }

    /// Magnitude of `h` at `f` cycles per sample.
    fn mag(h: &[f64], f: f64) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (j, v) in h.iter().enumerate() {
            let w = 2.0 * std::f64::consts::PI * f * j as f64;
            re += v * w.cos();
            im -= v * w.sin();
        }
        (re * re + im * im).sqrt()
    }

    #[test]
    fn every_stage_stops_100_db_from_its_stop_band_edge() {
        // (taps, the rate the stage starts from, pass band edge, stop band edge), Hz
        for (from, pass, stop) in [(48000.0, 20000.0, 28000.0), (96000.0, 24000.0, 72000.0), (192000.0, 24000.0, 168000.0), (384000.0, 24000.0, 360000.0)] {
            let (n, beta) = stage_taps(from);
            let h = halfband(n, beta);
            let rate = 2.0 * from;
            let mut worst = 0f64;
            let mut f = stop;
            while f <= from {
                worst = worst.max(mag(&h, f / rate));
                f += 100.0;
            }
            assert!(20.0 * worst.log10() < -100.0, "{n} taps: stop band {:.1} dB", 20.0 * worst.log10());
            let mut ripple = 0f64;
            let mut f = 0.0;
            while f <= pass {
                ripple = ripple.max((20.0 * mag(&h, f / rate).log10()).abs());
                f += 100.0;
            }
            assert!(ripple < 0.002, "{n} taps: pass band {ripple} dB");
        }
        // the even-length last stage of `for_adaa` at 384 kHz: with the droop of the antiderivative
        // form, flat to 20 kHz; stop band from 168 kHz
        let g = shifted_lowpass(20);
        for hz in [1000.0, 10000.0, 20000.0] {
            let w = 2.0 * std::f64::consts::PI * hz / 384000.0;
            let d = 20.0 * (mag(&g, hz / 384000.0) * (w / 2.0).cos()).log10();
            assert!(d.abs() < 0.005, "{hz} Hz: {d} dB");
        }
        let mut worst = 0f64;
        let mut f = 168000.0;
        while f <= 192000.0 {
            worst = worst.max(mag(&g, f / 384000.0));
            f += 100.0;
        }
        assert!(20.0 * worst.log10() < -100.0, "even-length stage: stop band {:.1} dB", 20.0 * worst.log10());
    }

    #[test]
    fn identity_through_the_stages_is_a_clean_delay() {
        for (sr, factor) in [(48000.0, 2), (48000.0, 4), (48000.0, 8), (48000.0, 16), (44100.0, 8), (96000.0, 2), (96000.0, 4), (96000.0, 8), (192000.0, 2)] {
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
            assert!(snr > 80.0, "sr {sr} x{factor}: round trip error {snr} dB below the signal");
        }
    }

    #[test]
    fn the_latencies_are_the_documented_ones() {
        for (sr, factor, want) in [(48000.0, 2, 39.0), (48000.0, 4, 46.0), (48000.0, 8, 48.0), (96000.0, 2, 13.0), (96000.0, 4, 18.0)] {
            assert_eq!(Oversampler::new(factor, sr, 16).latency(), want, "sr {sr} x{factor}");
        }
        assert_eq!(Oversampler::factor_for(8, 48000.0), 8);
        assert_eq!(Oversampler::factor_for(8, 44100.0), 8);
        assert_eq!(Oversampler::factor_for(8, 96000.0), 4);
        assert_eq!(Oversampler::factor_for(8, 192000.0), 2);
    }

    #[test]
    fn the_antiderivative_form_comes_back_whole_and_flat() {
        // the closure does what first-order antiderivative anti-aliasing does to a signal the
        // curve leaves alone: the mean of two neighbours
        for (sr, factor) in [(48000.0, 8), (96000.0, 4), (44100.0, 8)] {
            let n = 8192;
            for hz in [1000.0, 10000.0, 20000.0] {
                let mut o = Oversampler::for_adaa(factor, sr, n);
                let x = sine(hz, sr, n);
                let mut l = x.clone();
                let mut r = x.clone();
                let mut last = [0f32; 2];
                o.process(&mut l, &mut r, |a, b| {
                    for (c, s) in [a, b].into_iter().enumerate() {
                        for v in s.iter_mut() {
                            let y = 0.5 * (*v + last[c]);
                            last[c] = *v;
                            *v = y;
                        }
                    }
                });
                let lat = o.latency() as usize;
                let (mut err, mut refe) = (0f64, 0f64);
                for i in lat + 400..n {
                    let d = l[i] as f64 - x[i - lat] as f64;
                    err += d * d;
                    refe += (x[i - lat] as f64).powi(2);
                }
                let snr = 10.0 * (refe / err.max(1e-30)).log10();
                if sr < 48000.0 && hz > 18000.0 {
                    // above the pass band at 44.1 kHz
                    continue;
                }
                // 0.01 dB of level error is 59 dB below the signal
                assert!(snr > 62.0, "sr {sr} x{factor} {hz} Hz: error {snr} dB below the signal");
            }
        }
    }

    #[test]
    fn passband_is_flat_to_20k_at_48k() {
        let sr = 48000.0;
        for factor in [2, 4, 8] {
            let n = 8192;
            for hz in [100.0, 1000.0, 10000.0, 16000.0, 18000.0, 20000.0] {
                let mut o = Oversampler::new(factor, sr, n);
                let x = sine(hz, sr, n);
                let mut l = x.clone();
                let mut r = x.clone();
                o.process(&mut l, &mut r, |_, _| {});
                // 0.1 s: whole cycles of every tone
                let a: f64 = l[n - 4800..].iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / 4800.0;
                let a = (2.0 * a).sqrt() / 0.5;
                assert!((20.0 * a.log10()).abs() < 0.01, "x{factor} {hz} Hz: {}", 20.0 * a.log10());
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
