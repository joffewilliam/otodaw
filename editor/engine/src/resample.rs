//! Sample-rate conversion from the player's 48 kHz to the sound device's rate. Windows runs a
//! shared-mode device at one fixed rate (often 44.1 or 96 kHz), so the player converts.
//!
//! A streaming polyphase Kaiser-windowed sinc: output frame n is the input at time n*from/to.
//! It pulls input in fixed blocks from a callback and never allocates after `new`, so it is safe
//! in the device callback.

use crate::limiter::bessel_i0;

/// Input frames pulled from the source at a time.
const BLOCK: usize = 256;
/// Taps on each side of the output point when the band is not narrowed.
const HALF: f64 = 32.0;
const BETA: f64 = 8.6;

pub struct Resampler {
    /// Output phases per input step (to / gcd).
    l: usize,
    /// Input frames per l outputs (from / gcd).
    m: usize,
    taps: usize,
    /// Filter taps, `taps` per phase.
    table: Vec<f32>,
    /// Input history: buf[r] is the first input frame under the filter.
    buf: Vec<[f32; 2]>,
    r: usize,
    w: usize,
    phase: usize,
    block: Vec<f32>,
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 { a } else { gcd(b, a % b) }
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Resampler {
        let (from, to) = (from as usize, to as usize);
        let g = gcd(from, to);
        let (l, m) = (to / g, from / g);
        // pass up to 92% of the lower Nyquist (22.1 kHz at 48 kHz, 20.3 kHz at 44.1 kHz)
        let cutoff = 0.92 * from.min(to) as f64 / 2.0;
        // cutoff in units where the input Nyquist is 1
        let fc = cutoff / (from as f64 / 2.0);
        let half = (HALF / fc).ceil() as usize;
        let taps = 2 * half;
        let mut table = Vec::with_capacity(l * taps);
        for p in 0..l {
            let frac = p as f64 / l as f64;
            let mut row: Vec<f64> = (0..taps)
                .map(|j| {
                    let x = j as f64 - (half as f64 - 1.0) - frac;
                    let y = fc * x;
                    let sinc = if y.abs() < 1e-12 { 1.0 } else { (std::f64::consts::PI * y).sin() / (std::f64::consts::PI * y) };
                    let u = x / half as f64;
                    let win = if u.abs() >= 1.0 { 0.0 } else { bessel_i0(BETA * (1.0 - u * u).sqrt()) / bessel_i0(BETA) };
                    fc * sinc * win
                })
                .collect();
            let sum: f64 = row.iter().sum();
            for v in row.iter_mut() {
                *v /= sum;
            }
            table.extend(row.iter().map(|&v| v as f32));
        }
        // zeros before the first input, so output 0 is input 0
        let buf = vec![[0f32; 2]; taps + 2 * BLOCK];
        let w = half - 1;
        Resampler { l, m, taps, table, buf, r: 0, w, phase: 0, block: vec![0.0; 2 * BLOCK] }
    }

    /// Input frames the filter reaches ahead of the output point.
    pub fn lookahead(&self) -> usize {
        self.taps / 2
    }

    fn fill(&mut self, pull: &mut impl FnMut(&mut [f32])) {
        if self.w + BLOCK > self.buf.len() {
            self.buf.copy_within(self.r..self.w, 0);
            self.w -= self.r;
            self.r = 0;
        }
        pull(&mut self.block);
        for (i, f) in self.block.chunks_exact(2).enumerate() {
            self.buf[self.w + i] = [f[0], f[1]];
        }
        self.w += BLOCK;
    }

    /// Fill `out` (interleaved, `ch` channels) with converted audio. `pull` fills interleaved
    /// stereo input at the source rate. A mono device gets the mean of left and right; channels
    /// past the second get silence.
    pub fn process(&mut self, out: &mut [f32], ch: usize, mut pull: impl FnMut(&mut [f32])) {
        for f in out.chunks_exact_mut(ch) {
            while self.w - self.r < self.taps {
                self.fill(&mut pull);
            }
            let h = &self.table[self.phase * self.taps..(self.phase + 1) * self.taps];
            let x = &self.buf[self.r..self.r + self.taps];
            let (mut a, mut b) = (0f32, 0f32);
            for (hj, xj) in h.iter().zip(x) {
                a += hj * xj[0];
                b += hj * xj[1];
            }
            if ch == 1 {
                f[0] = 0.5 * (a + b);
            } else {
                f[0] = a;
                f[1] = b;
                f[2..].fill(0.0);
            }
            self.phase += self.m;
            while self.phase >= self.l {
                self.phase -= self.l;
                self.r += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stereo source: left `f(n)`, right `-f(n)`.
    fn source(f: impl Fn(usize) -> f32) -> impl FnMut(&mut [f32]) {
        let mut n = 0usize;
        move |buf: &mut [f32]| {
            for fr in buf.chunks_exact_mut(2) {
                let v = f(n);
                fr[0] = v;
                fr[1] = -v;
                n += 1;
            }
        }
    }

    fn sine(hz: f64, sr: f64) -> impl Fn(usize) -> f32 {
        move |n| (0.5 * (2.0 * std::f64::consts::PI * hz * n as f64 / sr).sin()) as f32
    }

    fn run(from: u32, to: u32, frames: usize, block: usize, f: impl Fn(usize) -> f32) -> Vec<f32> {
        let mut rs = Resampler::new(from, to);
        let mut src = source(f);
        let mut out = vec![0f32; 2 * frames];
        for c in out.chunks_mut(2 * block) {
            rs.process(c, 2, &mut src);
        }
        out
    }

    #[test]
    fn a_tone_comes_out_at_the_device_rate() {
        for &(to, hz) in &[(96000u32, 1000.0), (44100, 1000.0), (88200, 1000.0), (44100, 17000.0), (96000, 19000.0)] {
            let out = run(48000, to, to as usize / 4, 512, sine(hz, 48000.0));
            let want = sine(hz, to as f64);
            let mut err = 0f32;
            // skip the start, where the filter still sees the zeros before the first input
            for n in 200..out.len() / 2 {
                err = err.max((out[2 * n] - want(n)).abs()).max((out[2 * n + 1] + want(n)).abs());
            }
            assert!(err < 2e-4, "48000 -> {to}, {hz} Hz: max error {err}");
        }
    }

    #[test]
    fn block_size_does_not_change_the_output() {
        let noise = |n: usize| (n.wrapping_mul(2654435761) % 10007) as f32 / 10007.0 - 0.5;
        for &to in &[96000u32, 44100] {
            let a = run(48000, to, 9000, 1, noise);
            let b = run(48000, to, 9000, 37, noise);
            let c = run(48000, to, 9000, 1024, noise);
            assert_eq!(a, b);
            assert_eq!(a, c);
        }
    }

    #[test]
    fn tones_above_the_device_band_are_removed() {
        // 23 kHz is over 44.1 kHz's Nyquist: it must not fold back into the audio
        let out = run(48000, 44100, 22050, 512, sine(23000.0, 48000.0));
        let peak = out[400..].iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(peak < 0.5 * 1e-3, "23 kHz leaks at {peak} (input 0.5)");
    }

    #[test]
    fn a_mono_device_gets_the_mean_of_left_and_right() {
        // left = right: the mono output is the same tone as the stereo left
        let stereo = run(48000, 44100, 4410, 333, sine(1000.0, 48000.0));
        let mut rs = Resampler::new(48000, 44100);
        let mut n = 0usize;
        let s = sine(1000.0, 48000.0);
        let mut src = |buf: &mut [f32]| {
            for fr in buf.chunks_exact_mut(2) {
                fr[0] = s(n);
                fr[1] = 0.5 * s(n);
                n += 1;
            }
        };
        let mut mono = vec![0f32; 4410];
        for c in mono.chunks_mut(333) {
            rs.process(c, 1, &mut src);
        }
        for i in 0..4410 {
            assert!((mono[i] - 0.75 * stereo[2 * i]).abs() < 1e-6, "frame {i}: {} vs {}", mono[i], 0.75 * stereo[2 * i]);
        }
    }

    #[test]
    fn channels_past_the_second_are_silent() {
        let stereo = run(48000, 96000, 2000, 480, sine(1000.0, 48000.0));
        let mut rs = Resampler::new(48000, 96000);
        let mut src = source(sine(1000.0, 48000.0));
        let mut out = vec![1f32; 6 * 2000];
        for c in out.chunks_mut(6 * 441) {
            rs.process(c, 6, &mut src);
        }
        for i in 0..2000 {
            assert_eq!(&out[6 * i..6 * i + 2], &stereo[2 * i..2 * i + 2]);
            assert_eq!(&out[6 * i + 2..6 * i + 6], &[0.0; 4]);
        }
    }

    #[test]
    fn same_rate_passes_audio_through() {
        let out = run(48000, 48000, 4800, 100, sine(1000.0, 48000.0));
        let want = sine(1000.0, 48000.0);
        for n in 100..4800 {
            assert!((out[2 * n] - want(n)).abs() < 2e-4);
        }
    }
}
