//! Sample data for the samplers, with band-limited reading at any pitch.
//!
//! A `SampleBuf` keeps the sample and copies of it at 1/2, 1/4, ... of its rate (each low
//! passed before it is halved). Reading at a pitch ratio r (source frames per output frame) picks
//! the copy where the ratio left is under 2, then reads it through a Kaiser-windowed sinc whose
//! cutoff is lowered by that ratio. So nothing above the output's Nyquist frequency is read, and
//! pitching up doesn't alias. Pitching down reads the full sample with the same kernel at its
//! fixed cutoff.
//!
//! The kernel has 16 zero crossings each side and Kaiser beta 9 (about -90 dB stop band). Its
//! cutoff is 0.45 of the rate at the recorded pitch and below, and 0.42 of the output rate when
//! pitching up. Building a `SampleBuf` allocates; do it off the audio
//! thread.

use std::sync::OnceLock;

/// Zero crossings of the kernel on each side.
pub const ZC: usize = 16;
/// Cutoff in cycles per sample at ratio 1 and below (0.5 is Nyquist).
pub const CUT: f64 = 0.45;
/// Cutoff times the ratio when pitching up: low enough that the kernel's transition band ends
/// at the output's Nyquist frequency, so nothing folds back.
pub const CUT_UP: f64 = 0.42;
const KRES: usize = 512;
const BETA: f64 = 9.0;
/// Copies at lower rates (the highest pitch-up read without aliasing is 2^LEVELS).
pub const LEVELS: usize = 8;
/// Zeros before and after each copy, enough for the widest kernel.
pub const GUARD: usize = (ZC as f64 / CUT_UP) as usize + 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Interp {
    /// Straight-line between neighbours: cheap, aliases on pitch-up, dulls the top.
    Linear,
    /// The band-limited kernel above.
    #[default]
    Sinc,
}

fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0;
    let mut term = 1.0;
    let q = x * x / 4.0;
    for k in 1..50 {
        term *= q / (k * k) as f64;
        sum += term;
        if term < sum * 1e-17 {
            break;
        }
    }
    sum
}

/// K(u) = sinc(u) * kaiser(u / ZC), u in zero crossings, 0..=ZC, KRES points per unit.
fn kernel() -> &'static [f32] {
    static K: OnceLock<Vec<f32>> = OnceLock::new();
    K.get_or_init(|| {
        let n = ZC * KRES;
        let i0b = bessel_i0(BETA);
        (0..=n + 1)
            .map(|j| {
                let u = j as f64 / KRES as f64;
                if u >= ZC as f64 {
                    return 0.0;
                }
                let s = if u == 0.0 { 1.0 } else { (std::f64::consts::PI * u).sin() / (std::f64::consts::PI * u) };
                let t = u / ZC as f64;
                let w = bessel_i0(BETA * (1.0 - t * t).max(0.0).sqrt()) / i0b;
                (s * w) as f32
            })
            .collect()
    })
}

/// Weight of a tap `d` samples from the read point for cutoff `fc` (cycles per sample).
#[inline]
fn weight(k: &[f32], d: f64, fc: f64) -> f32 {
    let u = (d.abs() * 2.0 * fc) * KRES as f64;
    let i = u as usize;
    if i >= ZC * KRES {
        return 0.0;
    }
    let f = (u - i as f64) as f32;
    let a = k[i];
    (2.0 * fc) as f32 * (a + (k[i + 1] - a) * f)
}

/// Low pass `x` at `fc` and keep every second frame (offline).
fn halve(x: &[f32]) -> Vec<f32> {
    let k = kernel();
    let fc = CUT * 0.5;
    let w = (ZC as f64 / (2.0 * fc)).ceil() as isize;
    let n = x.len().div_ceil(2);
    (0..n)
        .map(|j| {
            let c = 2 * j as isize;
            let mut acc = 0f64;
            for t in (c - w + 1).max(0)..=(c + w).min(x.len() as isize - 1) {
                acc += x[t as usize] as f64 * weight(k, (c - t) as f64, fc) as f64;
            }
            acc as f32
        })
        .collect()
}

#[derive(Clone, Debug)]
pub struct SampleBuf {
    /// Rate the sample was recorded at.
    pub rate: f64,
    frames: usize,
    /// levels[l][ch]: the copy at 1/2^l of the rate, with GUARD zeros on both sides.
    levels: Vec<Vec<Vec<f32>>>,
}

impl SampleBuf {
    /// One or two channels of the same length.
    pub fn new(channels: Vec<Vec<f32>>, rate: f64) -> SampleBuf {
        assert!(!channels.is_empty() && channels.len() <= 2, "one or two channels");
        let frames = channels[0].len();
        assert!(channels.iter().all(|c| c.len() == frames), "channels must be the same length");
        let mut chans = channels;
        if chans.len() == 2 && chans[0] == chans[1] {
            chans.truncate(1);
        }
        let pad = |x: &[f32]| {
            let mut v = vec![0f32; x.len() + 2 * GUARD];
            v[GUARD..GUARD + x.len()].copy_from_slice(x);
            v
        };
        let mut levels = vec![chans.iter().map(|c| pad(c)).collect::<Vec<_>>()];
        let mut cur = chans;
        for _ in 1..LEVELS {
            if cur[0].len() < 4 {
                break;
            }
            cur = cur.iter().map(|c| halve(c)).collect();
            levels.push(cur.iter().map(|c| pad(c)).collect());
        }
        SampleBuf { rate, frames, levels }
    }

    pub fn mono(x: Vec<f32>, rate: f64) -> SampleBuf {
        SampleBuf::new(vec![x], rate)
    }

    /// From the engine's sample data (at `rate`).
    pub fn from_audio(d: &engine::AudioData, rate: f64) -> SampleBuf {
        SampleBuf::new(vec![d.left().to_vec(), d.right().to_vec()], rate)
    }

    pub fn read_wav(path: &std::path::Path) -> Result<SampleBuf, String> {
        let (d, sr) = engine::AudioData::read_wav(path)?;
        Ok(SampleBuf::from_audio(&d, sr as f64))
    }

    pub fn frames(&self) -> usize {
        self.frames
    }
    pub fn channels(&self) -> usize {
        self.levels[0].len()
    }
    /// The original data of channel `ch` (0 or 1; a mono sample gives the same for both).
    pub fn data(&self, ch: usize) -> &[f32] {
        let c = &self.levels[0][ch.min(self.channels() - 1)];
        &c[GUARD..GUARD + self.frames]
    }

    /// Stereo value at `pos` (frames of the original, may be fractional) read at `ratio` source
    /// frames per output frame. Outside the sample it reads silence. Audio thread safe.
    #[inline]
    pub fn read(&self, pos: f64, ratio: f64, interp: Interp) -> (f32, f32) {
        match interp {
            Interp::Linear => self.read_linear(pos),
            Interp::Sinc => self.read_sinc(pos, ratio.abs()),
        }
    }

    #[inline]
    fn read_linear(&self, pos: f64) -> (f32, f32) {
        let lv = &self.levels[0];
        let x = pos + GUARD as f64;
        if x < 0.0 || x >= (lv[0].len() - 1) as f64 {
            return (0.0, 0.0);
        }
        let i = x as usize;
        let f = (x - i as f64) as f32;
        let l = lv[0][i] + (lv[0][i + 1] - lv[0][i]) * f;
        if lv.len() == 1 {
            (l, l)
        } else {
            (l, lv[1][i] + (lv[1][i + 1] - lv[1][i]) * f)
        }
    }

    #[inline]
    fn read_sinc(&self, pos: f64, ratio: f64) -> (f32, f32) {
        // at the recorded pitch on a whole frame: the frame itself
        if ratio == 1.0 && pos.fract() == 0.0 {
            let lv = &self.levels[0];
            let x = pos + GUARD as f64;
            if x < 0.0 || x >= lv[0].len() as f64 {
                return (0.0, 0.0);
            }
            let i = x as usize;
            return (lv[0][i], lv[lv.len() - 1][i]);
        }
        let mut level = 0usize;
        let mut r = ratio.max(1e-6);
        while r >= 2.0 && level + 1 < self.levels.len() {
            r *= 0.5;
            level += 1;
        }
        let scale = (1u64 << level) as f64;
        // past the last copy the ratio can stay above 2; keep the kernel inside the guard
        let fc = if r > 1.0 { (CUT_UP / r).max(CUT_UP * 0.5) } else { CUT };
        let x = pos / scale + GUARD as f64;
        let lv = &self.levels[level];
        let len = lv[0].len() as isize;
        let w = (ZC as f64 / (2.0 * fc)).ceil() as isize;
        let c = x.floor() as isize;
        let lo = (c - w + 1).max(0);
        let hi = (c + w).min(len - 1);
        if lo > hi {
            return (0.0, 0.0);
        }
        let k = kernel();
        let a = &lv[0];
        if lv.len() == 1 {
            let mut acc = 0f32;
            for t in lo..=hi {
                acc += a[t as usize] * weight(k, x - t as f64, fc);
            }
            (acc, acc)
        } else {
            let b = &lv[1];
            let (mut sl, mut sr) = (0f32, 0f32);
            for t in lo..=hi {
                let wt = weight(k, x - t as f64, fc);
                sl += a[t as usize] * wt;
                sr += b[t as usize] * wt;
            }
            (sl, sr)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sinc_read_at_whole_frames_returns_the_samples() {
        let x: Vec<f32> = (0..200).map(|i| ((i as f32) * 0.37).sin()).collect();
        let b = SampleBuf::mono(x.clone(), 48000.0);
        for i in 40..160 {
            let (v, _) = b.read(i as f64, 1.0, Interp::Sinc);
            // cutoff 0.45 passes this 0.059 cycles/sample sine unchanged
            assert!((v - x[i]).abs() < 2e-3, "at {i}: {v} vs {}", x[i]);
        }
    }

    #[test]
    fn halved_copy_keeps_low_content() {
        let x: Vec<f32> = (0..4000).map(|i| (2.0 * std::f32::consts::PI * 0.01 * i as f32).sin()).collect();
        let b = SampleBuf::mono(x.clone(), 48000.0);
        // ratio 2 reads the first copy; frame 2000 of the original
        let (v, _) = b.read(2000.0, 2.0, Interp::Sinc);
        assert!((v - x[2000]).abs() < 5e-3, "{v} vs {}", x[2000]);
    }
}
