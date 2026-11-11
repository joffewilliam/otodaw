//! Sample-rate conversion from the player's 48 kHz to the sound device's rate. Windows runs a
//! shared-mode device at one fixed rate (often 44.1 or 96 kHz), so the player converts.
//!
//! A streaming polyphase Kaiser-windowed sinc: output frame n is the input at time n*from/to.
//! It is flat within 0.1 dB to 20 kHz and about 100 dB down from the lower Nyquist (158 taps and
//! 1.6 ms of look-ahead for 48 kHz to a 44.1 kHz device). It pulls input in fixed blocks from a
//! callback and never allocates after `new`, so it is safe in the device callback.

use crate::limiter::bessel_i0;

/// Input frames pulled from the source at a time.
const BLOCK: usize = 256;
/// The pass band ends here (or at 20/22.05 of the lower Nyquist when that is lower): flat within
/// 0.1 dB up to it. The stop band starts at the lower Nyquist.
const PASS_HZ: f64 = 20000.0;
/// The stop band, dB down (the design figure of the Kaiser window).
const STOP_DB: f64 = 104.0;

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
        // pass to 20 kHz, stop from the lower Nyquist (22.05 kHz for a 44.1 kHz device), in units
        // where the input Nyquist is 1; the cutoff is half way
        let ny_low = from.min(to) as f64 / 2.0;
        let stop = ny_low / (from as f64 / 2.0);
        let pass = stop * (PASS_HZ / ny_low).min(PASS_HZ / 22050.0);
        let fc = 0.5 * (pass + stop);
        // Kaiser's formulas for the window and the length that give STOP_DB over that width
        let beta = 0.1102 * (STOP_DB - 8.7);
        let half = ((STOP_DB - 7.95) / (2.285 * std::f64::consts::PI * (stop - pass)) / 2.0).ceil() as usize;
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
                    let win = if u.abs() >= 1.0 { 0.0 } else { bessel_i0(beta * (1.0 - u * u).sqrt()) / bessel_i0(beta) };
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

    /// Amplitude of the component of the left channel at `hz`, over `n` frames from `skip`.
    fn amp_at(out: &[f32], sr: f64, hz: f64, skip: usize, n: usize) -> f64 {
        // a Hann window keeps a strong tone elsewhere in the band out of the figure
        let (mut a, mut b, mut wsum) = (0f64, 0f64, 0f64);
        for i in 0..n {
            let w = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / n as f64).cos();
            let w = w * w;
            let p = 2.0 * std::f64::consts::PI * hz * i as f64 / sr;
            let v = out[2 * (skip + i)] as f64 * w;
            a += v * p.cos();
            b += v * p.sin();
            wsum += w;
        }
        2.0 * (a * a + b * b).sqrt() / wsum
    }

    fn db(a: f64) -> f64 {
        20.0 * a.max(1e-30).log10()
    }

    #[test]
    fn the_pass_band_is_flat_to_20_khz() {
        // it was 3.3 dB down at 20 kHz for a 44.1 kHz device
        for &(from, to) in &[(48000u32, 44100u32), (48000, 96000), (48000, 88200), (44100, 48000), (96000, 48000)] {
            for hz in [1000.0, 10000.0, 16000.0, 19000.0, 20000.0] {
                let out = run(from, to, 12000, 512, sine(hz, from as f64));
                let g = db(amp_at(&out, to as f64, hz, 2000, 8192) / 0.5);
                assert!(g.abs() < 0.1, "{from} -> {to}, {hz} Hz: {g:+.3} dB");
            }
        }
    }

    #[test]
    fn what_would_fold_or_image_is_100_db_down() {
        // down: a tone over the new Nyquist folds to (to - hz). It was 87 dB down.
        for hz in [22200.0, 22700.0, 23500.0] {
            let out = run(48000, 44100, 12000, 512, sine(hz, 48000.0));
            let left = db(amp_at(&out, 44100.0, 44100.0 - hz, 2000, 8192) / 0.5);
            assert!(left < -100.0, "48000 -> 44100, {hz} Hz folds to {} Hz at {left:.1} dB", 44100.0 - hz);
        }
        for (hz, to) in [(26000.0, 48000.0), (40000.0, 48000.0)] {
            let out = run(96000, 48000, 12000, 512, sine(hz, 96000.0));
            let left = db(amp_at(&out, to, to - hz, 2000, 8192) / 0.5);
            assert!(left < -100.0, "96000 -> 48000, {hz} Hz folds at {left:.1} dB");
        }
        // up: a tone has an image at (from - hz)
        for (from, to, hz) in [(48000u32, 96000u32, 1000.0), (48000, 96000, 15000.0), (48000, 96000, 20000.0), (44100, 48000, 20000.0), (48000, 88200, 18000.0)] {
            let out = run(from, to, 12000, 512, sine(hz, from as f64));
            let image = db(amp_at(&out, to as f64, from as f64 - hz, 2000, 8192) / 0.5);
            assert!(image < -100.0, "{from} -> {to}, {hz} Hz: image at {} Hz is {image:.1} dB", from as f64 - hz);
        }
    }

    #[test]
    fn the_look_ahead_stays_short() {
        // input frames the filter reaches ahead: 1.6 ms for a 44.1 kHz device, under 1 ms at 96 kHz
        assert_eq!(Resampler::new(48000, 44100).lookahead(), 79);
        assert_eq!(Resampler::new(48000, 96000).lookahead(), 41);
        assert_eq!(Resampler::new(44100, 48000).lookahead(), 72);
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
