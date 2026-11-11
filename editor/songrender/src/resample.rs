//! Polyphase resampling, in f64.
//!
//! - `resample_poly` and `Poly::new`: as `scipy.signal.resample_poly` does it (Kaiser window,
//!   beta 5, 10 zero crossings per side of the lower rate), so the oversampled peaks, the sample
//!   edits and the key analysis give the numbers the Python tools give. Its stop band is about
//!   -58 dB and it is 6 dB down at the lower Nyquist: not for audio that is kept.
//! - `resample_hq`: the converter for audio that is kept (export at another rate, samples loaded
//!   at another rate). Flat to 20 kHz, 120 dB down from the lower Nyquist.
//! - `ClipFilter`: the bus clipper's oversampling filter, shared by the offline master
//!   (`master::bus_clip`) and the live one (`editor_core::playback::master`).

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

/// Kaiser's beta for a stop band `att` dB down (over 50 dB).
pub fn kaiser_beta(att: f64) -> f64 {
    0.1102 * (att - 8.7)
}

/// Half the length (taps each side of the middle) of a Kaiser low pass whose transition band is
/// `width` wide (relative to Nyquist) and whose stop band is `att` dB down (Kaiser's formula).
pub fn kaiser_half_len(width: f64, att: f64) -> usize {
    (((att - 7.95) / (2.285 * std::f64::consts::PI * width)).ceil() as usize).div_ceil(2)
}

/// The pass band of the high-quality converter ends at 20 kHz, or lower in the same proportion
/// when the lower rate is under 44.1 kHz. Its stop band starts at the lower Nyquist.
pub const HQ_PASS_HZ: f64 = 20000.0;
/// The stop band of the high-quality converter, dB down (the design figure).
pub const HQ_STOP_DB: f64 = 120.0;

impl Poly {
    pub fn new(up: usize, down: usize, n_in: usize) -> Poly {
        let g = gcd(up, down);
        let (up, down) = (up / g, down / g);
        let max_rate = up.max(down);
        let f_c = 1.0 / max_rate as f64;
        let half_len = 10 * max_rate;
        let h = firwin_kaiser(2 * half_len + 1, f_c, 5.0);
        Poly::build(up, down, n_in, h, half_len)
    }

    /// The high-quality converter from `from` Hz to `to` Hz for `n_in` frames: the pass band is
    /// flat to `HQ_PASS_HZ` (or 20/22.05 of the lower Nyquist when that is lower), the stop band
    /// starts at the lower Nyquist and is `HQ_STOP_DB` down. Lengths and timing are as
    /// `resample_poly`'s: `ceil(n_in * to / from)` frames, the filter delay removed.
    pub fn hq(from: usize, to: usize, n_in: usize) -> Poly {
        let g = gcd(to, from);
        let (up, down) = (to / g, from / g);
        // everything relative to the Nyquist of the rate the filter runs at (from * up)
        let stop = 1.0 / up.max(down) as f64;
        let ny_low = from.min(to) as f64 / 2.0;
        let pass = stop * (HQ_PASS_HZ / ny_low).min(HQ_PASS_HZ / 22050.0);
        let half_len = kaiser_half_len(stop - pass, HQ_STOP_DB);
        let h = firwin_kaiser(2 * half_len + 1, 0.5 * (pass + stop), kaiser_beta(HQ_STOP_DB));
        Poly::build(up, down, n_in, h, half_len)
    }

    /// `h`: a low pass of `2 * half_len + 1` taps at `up` times the input rate, unit gain at DC.
    fn build(up: usize, down: usize, n_in: usize, mut h: Vec<f64>, half_len: usize) -> Poly {
        for v in h.iter_mut() {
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

impl Poly {
    /// `at` for a slice.
    #[inline]
    pub fn at_slice(&self, x: &[f64], k: usize) -> f64 {
        let q = (k + self.pre_remove) * self.down;
        let lh = self.h.len();
        let i_hi = q / self.up;
        let i_lo = if q + 1 > lh { (q + 1 - lh + self.up - 1) / self.up } else { 0 };
        if i_lo >= x.len() {
            return 0.0;
        }
        let hi = i_hi.min(x.len() - 1);
        if i_lo > hi {
            return 0.0;
        }
        let mut acc = 0.0;
        let mut j = q - self.up * i_lo;
        for v in &x[i_lo..=hi] {
            acc += self.h[j] * v;
            j = j.wrapping_sub(self.up);
        }
        acc
    }

    /// Every output frame of `x` through this converter (made for `x.len()` frames).
    pub fn run(&self, x: &[f64]) -> Vec<f64> {
        par_map(Poly::n_out(x.len(), self.up, self.down), |k| self.at_slice(x, k))
    }
}

/// One channel at `from` Hz converted to `to` Hz with the high-quality converter (`Poly::hq`).
pub fn resample_hq(x: &[f64], from: usize, to: usize) -> Vec<f64> {
    if from == to {
        return x.to_vec();
    }
    Poly::hq(from, to, x.len()).run(x)
}

/// The sum of `h[i] * x[i]`, in four running sums added in a fixed order: the live master and the
/// offline one both use it, so they give the same number.
#[inline]
pub fn dot(h: &[f64], x: &[f64]) -> f64 {
    let n = h.len().min(x.len());
    let (h, x) = (&h[..n], &x[..n]);
    let mut s = [0f64; 4];
    let mut hc = h.chunks_exact(4);
    let mut xc = x.chunks_exact(4);
    for (a, b) in (&mut hc).zip(&mut xc) {
        s[0] += a[0] * b[0];
        s[1] += a[1] * b[1];
        s[2] += a[2] * b[2];
        s[3] += a[3] * b[3];
    }
    let mut t = 0f64;
    for (a, b) in hc.remainder().iter().zip(xc.remainder()) {
        t += a * b;
    }
    (s[0] + s[1]) + (s[2] + s[3]) + t
}

/// The bus clipper's oversampling: how many times the rate, and the low pass used on the way up
/// and on the way down. It is flat to 20 kHz and over 100 dB down from 24 kHz, so the mix passes
/// unchanged when nothing clips, and what the clip puts over 24 kHz does not fold back.
pub struct ClipFilter {
    /// Frames of input each side of an output frame, for each of the two filters.
    pub half: usize,
    /// Per phase of the way up (`OS` of them), `2 * half + 1` taps over the input frames
    /// `b - half ..= b + half`, oldest first.
    pub up: Vec<Vec<f64>>,
    /// The way down: `2 * half * OS + 1` taps over the oversampled frames.
    pub down: Vec<f64>,
}

impl ClipFilter {
    /// The clipper runs at 8 times the rate.
    pub const OS: usize = 8;
    /// Frames of input each side, per filter.
    pub const HALF: usize = 44;

    pub fn new() -> ClipFilter {
        let (os, half) = (Self::OS, Self::HALF);
        // pass to 20 kHz, stop from 24 kHz, at 48 kHz times OS; 88 taps a phase give about 110 dB
        let h = firwin_kaiser(2 * half * os + 1, 22000.0 / (24000.0 * os as f64), kaiser_beta(110.0));
        let up = (0..os)
            .map(|p| {
                (0..=2 * half)
                    .map(|w| {
                        let j = p + os * (2 * half - w);
                        if j < h.len() {
                            os as f64 * h[j]
                        } else {
                            0.0
                        }
                    })
                    .collect()
            })
            .collect();
        ClipFilter { half, up, down: h }
    }

    /// Oversampled frame `m` (`OS * b + p`) from the input frames `b - half ..= b + half`.
    #[inline]
    pub fn up_at(&self, p: usize, window: &[f64]) -> f64 {
        dot(&self.up[p], window)
    }

    /// Output frame `k` from the oversampled frames `OS * (k - half) ..= OS * (k + half)`.
    #[inline]
    pub fn down_at(&self, window: &[f64]) -> f64 {
        dot(&self.down, window)
    }
}

impl Default for ClipFilter {
    fn default() -> Self {
        ClipFilter::new()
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
pub(crate) mod tests {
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

    /// Amplitude of the component of `x` at `hz`: 16384 frames from frame 4000 under a squared
    /// Hann window, so a strong tone elsewhere in the band stays out of the figure.
    pub(crate) fn amp_at(x: &[f64], sr: f64, hz: f64) -> f64 {
        let n = 16384;
        let tau = 2.0 * std::f64::consts::PI;
        let (mut a, mut b, mut wsum) = (0f64, 0f64, 0f64);
        for i in 0..n {
            let w = (0.5 - 0.5 * (tau * i as f64 / n as f64).cos()).powi(2);
            let p = tau * hz * i as f64 / sr;
            a += x[4000 + i] * w * p.cos();
            b += x[4000 + i] * w * p.sin();
            wsum += w;
        }
        2.0 * (a * a + b * b).sqrt() / wsum
    }

    pub(crate) fn db(a: f64) -> f64 {
        20.0 * a.max(1e-30).log10()
    }

    /// A 0.5 tone at `hz` and `from` Hz, 25000 frames at `to` Hz long, through `resample_hq` as
    /// the export and the sample loader call it (f32 in, f32 out).
    fn hq_tone(hz: f64, from: usize, to: usize) -> Vec<f64> {
        let n = 25000 * from / to + 10;
        let x: Vec<f64> = (0..n).map(|i| (0.5 * (2.0 * std::f64::consts::PI * hz * i as f64 / from as f64).sin()) as f32 as f64).collect();
        resample_hq(&x, from, to).into_iter().map(|v| v as f32 as f64).collect()
    }

    const PAIRS: [(usize, usize); 6] = [(48000, 44100), (44100, 48000), (48000, 88200), (88200, 48000), (48000, 96000), (96000, 48000)];

    #[test]
    fn hq_is_flat_to_20_khz() {
        // resample_poly is 0.83 dB down at 20 kHz between 44.1 and 48 kHz
        for (from, to) in PAIRS {
            for hz in [100.0, 1000.0, 10000.0, 18000.0, 20000.0] {
                let y = hq_tone(hz, from, to);
                let g = db(amp_at(&y, to as f64, hz) / 0.5);
                assert!(g.abs() < 0.01, "{from} -> {to}, {hz} Hz: {g:+.4} dB");
            }
        }
    }

    #[test]
    fn hq_leaves_no_alias_and_no_image_over_100_db_down() {
        // resample_poly leaves them 58 dB down
        for (from, to) in PAIRS {
            let (f, t) = (from as f64, to as f64);
            if to < from {
                // down: tones over the new Nyquist fold to (to - hz)
                for hz in [t / 2.0 + 150.0, t / 2.0 + 1000.0, 0.49 * f] {
                    let y = hq_tone(hz, from, to);
                    let left = db(amp_at(&y, t, t - hz) / 0.5);
                    assert!(left < -100.0, "{from} -> {to}: {hz:.0} Hz folds to {:.0} Hz at {left:.1} dB", t - hz);
                }
            } else {
                // up: a tone has an image at (from - hz), which shows at (to - that) when over the new Nyquist
                for hz in [1000.0, 12000.0, 20000.0, f / 2.0 - 150.0] {
                    let y = hq_tone(hz, from, to);
                    let image = f - hz;
                    let at = if image > t / 2.0 { t - image } else { image };
                    let left = db(amp_at(&y, t, at) / 0.5);
                    assert!(left < -100.0, "{from} -> {to}: {hz:.0} Hz has an image at {image:.0} Hz, {left:.1} dB");
                }
            }
        }
    }

    #[test]
    fn hq_keeps_the_length_and_the_timing_of_resample_poly() {
        for (from, to) in PAIRS {
            for n in [0usize, 1, 7, 480, 48001] {
                assert_eq!(resample_hq(&vec![0.0; n], from, to).len(), (n * to).div_ceil(from), "{n} frames {from} -> {to}");
            }
            // a click stays where it was
            let mut x = vec![0.0; 9600];
            x[4800] = 1.0;
            let y = resample_hq(&x, from, to);
            let at = (0..y.len()).max_by(|a, b| y[*a].abs().partial_cmp(&y[*b].abs()).unwrap()).unwrap();
            let want = 4800.0 * to as f64 / from as f64;
            assert!((at as f64 - want).abs() <= 0.5, "{from} -> {to}: the click is at {at}, wanted {want}");
        }
    }

    #[test]
    fn hq_takes_rates_that_share_no_factor() {
        // a sample at an odd rate: a long filter, but it must still work and stay clean
        let (from, to) = (44101usize, 48000usize);
        let y = hq_tone(1000.0, from, to);
        assert!(db(amp_at(&y, to as f64, 1000.0) / 0.5).abs() < 0.01);
        assert!(db(amp_at(&y, to as f64, 48000.0 - 43101.0) / 0.5) < -100.0);
    }

    #[test]
    fn the_clip_filter_is_flat_to_20_khz_and_100_db_down_from_24_khz() {
        let f = ClipFilter::new();
        let os = ClipFilter::OS as f64;
        let gain = |hz: f64| {
            let (mut a, mut b) = (0.0, 0.0);
            let mid = (f.down.len() - 1) as f64 / 2.0;
            for (i, h) in f.down.iter().enumerate() {
                let p = 2.0 * std::f64::consts::PI * hz * (i as f64 - mid) / (48000.0 * os);
                a += h * p.cos();
                b += h * p.sin();
            }
            db((a * a + b * b).sqrt())
        };
        for hz in [0.0, 1000.0, 10000.0, 20000.0] {
            assert!(gain(hz).abs() < 0.001, "{hz} Hz: {:+.5} dB", gain(hz));
        }
        let mut hz = 24000.0;
        while hz < 24000.0 * os {
            assert!(gain(hz) < -100.0, "{hz} Hz: {:.1} dB", gain(hz));
            hz += 137.0;
        }
        // the way up is the same filter, a phase at a time
        for p in 0..ClipFilter::OS {
            let s: f64 = f.up[p].iter().sum();
            assert!((s - 1.0).abs() < 1e-5, "phase {p} sums to {s}");
        }
    }

    #[test]
    fn dot_adds_every_product() {
        let h: Vec<f64> = (0..11).map(|i| i as f64).collect();
        let x: Vec<f64> = (0..11).map(|i| 1.0 + i as f64).collect();
        assert_eq!(dot(&h, &x), (0..11).map(|i| (i * (i + 1)) as f64).sum::<f64>());
        assert_eq!(dot(&[], &[]), 0.0);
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
