//! Signal helpers that reproduce the NumPy and SciPy calls used by `sample_analysis.py`.
//! Everything works in `f64` except where the Python code deliberately rounds to `f32`.
use rustfft::{num_complex::Complex, FftPlanner};
use std::f64::consts::PI;

/// Python's `round(value, digits)`: the correctly rounded decimal, ties to even.
pub fn round_py(v: f64, digits: usize) -> f64 {
    if !v.is_finite() { return v; }
    format!("{:.*}", digits, v).parse().unwrap_or(v)
}

/// `np.hanning(n)` (symmetric Hann window).
pub fn hanning(n: usize) -> Vec<f64> {
    if n == 1 { return vec![1.0]; }
    (0..n).map(|k| 0.5 - 0.5 * (2.0 * PI * k as f64 / (n as f64 - 1.0)).cos()).collect()
}

/// Windowed frames like `sample_analysis.frames_of`: the signal is zero-padded to one frame, frames start
/// every `hop` samples, and the product with the window is rounded to `f32` as NumPy does for `float32` input.
pub fn frames_of(x: &[f32], n: usize, hop: usize) -> Vec<Vec<f64>> {
    let win: Vec<f32> = hanning(n).into_iter().map(|w| w as f32).collect();
    let padded: Vec<f32>;
    let x = if x.len() < n { padded = x.iter().copied().chain(std::iter::repeat(0.0)).take(n).collect(); &padded[..] } else { x };
    (0..=(x.len() - n)).step_by(hop).map(|s| (0..n).map(|i| (x[s + i] * win[i]) as f64).collect()).collect()
}

/// Magnitudes of the first `n/2 + 1` bins of the FFT of each real frame.
pub struct RealFft { n: usize, fft: std::sync::Arc<dyn rustfft::Fft<f64>>, buf: Vec<Complex<f64>>, scratch: Vec<Complex<f64>> }
impl RealFft {
    /// Plans a transform of length `n`.
    pub fn new(n: usize) -> Self {
        let fft = FftPlanner::new().plan_fft_forward(n);
        let scratch = vec![Complex::new(0.0, 0.0); fft.get_inplace_scratch_len()];
        Self { n, fft, buf: vec![Complex::new(0.0, 0.0); n], scratch }
    }
    /// Magnitude spectrum (`n/2 + 1` values) of one real frame.
    pub fn magnitudes(&mut self, frame: &[f64]) -> Vec<f64> {
        for (b, &v) in self.buf.iter_mut().zip(frame) { *b = Complex::new(v, 0.0); }
        for b in self.buf.iter_mut().skip(frame.len()) { *b = Complex::new(0.0, 0.0); }
        self.fft.process_with_scratch(&mut self.buf, &mut self.scratch);
        self.buf[..self.n / 2 + 1].iter().map(|c| c.norm()).collect()
    }
}

/// `np.fft.rfftfreq(n, 1/rate)`.
pub fn rfftfreq(n: usize, rate: f64) -> Vec<f64> {
    let val = 1.0 / (n as f64 * (1.0 / rate));
    (0..=n / 2).map(|k| k as f64 * val).collect()
}

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, q) = (1.0, 1.0, x * x / 4.0);
    for k in 1..200 { term *= q / (k * k) as f64; sum += term; if term < sum * 1e-17 { break; } }
    sum
}

/// `scipy.signal.firwin(numtaps, cutoff, window=("kaiser", beta))` for a low-pass with `cutoff` relative to Nyquist.
fn firwin_kaiser(numtaps: usize, cutoff: f64, beta: f64) -> Vec<f64> {
    let m = numtaps as f64 - 1.0;
    let sinc = |x: f64| if x == 0.0 { 1.0 } else { (PI * x).sin() / (PI * x) };
    let mut h: Vec<f64> = (0..numtaps).map(|i| {
        let t = i as f64 - m / 2.0;
        let r = 2.0 * i as f64 / m - 1.0;
        let win = bessel_i0(beta * (1.0 - r * r).max(0.0).sqrt()) / bessel_i0(beta);
        cutoff * sinc(cutoff * t) * win
    }).collect();
    let s: f64 = h.iter().sum();
    for v in &mut h { *v /= s; }
    h
}

/// `scipy.signal.resample_poly(x, 1, down)` with the default Kaiser window (beta 5).
/// The output sample `j` is the filter centred on input sample `j * down`.
pub fn resample_poly_down(x: &[f32], down: usize) -> Vec<f32> {
    if down == 1 { return x.to_vec(); }
    let half = 10 * down;
    let h = firwin_kaiser(2 * half + 1, 1.0 / down as f64, 5.0);
    let n_out = x.len().div_ceil(down);
    (0..n_out).map(|j| {
        let centre = j * down;
        // y[j] = sum_i h[i] * x[centre + half - i]
        let lo = (centre + half).saturating_sub(x.len() - 1).min(h.len());
        let hi = (centre + half + 1).min(h.len());
        let mut acc = 0.0f64;
        for i in lo..hi { acc += h[i] * x[centre + half - i] as f64; }
        acc as f32
    }).collect()
}

/// `decimate_to`: integer-factor decimation so the rate lands near `target`. Returns the signal and its new rate.
pub fn decimate_to(x: &[f32], sr: f64, target: f64) -> (Vec<f32>, f64) {
    let f = ((sr / target).round_ties_even() as usize).max(1);
    if f == 1 { return (x.to_vec(), sr); }
    (resample_poly_down(x, f), sr / f as f64)
}
