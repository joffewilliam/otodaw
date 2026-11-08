//! Zero-delay-feedback filters (topology-preserving transform, after Zavalishin, "The Art of VA
//! Filter Design"): a state variable filter (12 dB/oct low, band, high pass and notch) and a
//! 4-pole ladder low pass (24 dB/oct) with drive.
//!
//! Coefficients come from `g = tan(pi * fc / sr)`. Callers compute g at control points and move
//! it linearly between them, so cutoff sweeps are smooth.

use crate::util::{fast_tanh, flush};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Off,
    Low12,
    Band12,
    High12,
    Notch,
    Low24,
    High24,
}

impl Mode {
    pub const ALL: [Mode; 7] = [Mode::Off, Mode::Low12, Mode::Band12, Mode::High12, Mode::Notch, Mode::Low24, Mode::High24];
    pub fn from_index(i: i32) -> Mode {
        Mode::ALL[(i.max(0) as usize).min(Mode::ALL.len() - 1)]
    }
    pub const NAMES: &'static str = "off, low 12, band 12, high 12, notch, low 24, high 24";
}

/// tan(pi * fc / sr), cutoff kept under 0.49 of the rate.
#[inline]
pub fn g_of(fc: f32, sr: f32) -> f32 {
    let w = (fc.clamp(5.0, 0.49 * sr) / sr) * std::f32::consts::PI;
    w.tan()
}

/// One channel of the state variable filter.
#[derive(Clone, Copy, Debug, Default)]
pub struct Svf {
    ic1: f32,
    ic2: f32,
}

impl Svf {
    /// k = 1/Q = 2 - 2*res (res 0..1, near 1 rings).
    #[inline]
    pub fn k_of(res: f32) -> f32 {
        2.0 - 1.98 * res.clamp(0.0, 1.0)
    }
    /// Returns (low, band, high).
    #[inline]
    pub fn tick(&mut self, x: f32, g: f32, k: f32) -> (f32, f32, f32) {
        self.tick_with(x, k, Svf::coefs(g, k))
    }
    /// The coefficients `tick` works out from g and k, for sharing between channels.
    #[inline]
    pub fn coefs(g: f32, k: f32) -> (f32, f32, f32) {
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        (a1, a2, g * a2)
    }
    /// `tick` with coefficients from `coefs`.
    #[inline]
    pub fn tick_with(&mut self, x: f32, k: f32, (a1, a2, a3): (f32, f32, f32)) -> (f32, f32, f32) {
        let v3 = x - self.ic2;
        let v1 = a1 * self.ic1 + a2 * v3;
        let v2 = self.ic2 + a2 * self.ic1 + a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        (v2, v1, x - k * v1 - v2)
    }
    pub fn flush(&mut self) {
        self.ic1 = flush(self.ic1);
        self.ic2 = flush(self.ic2);
    }
}

/// One channel of the 4-pole ladder (TPT one-pole stages, the feedback loop solved at once,
/// tanh on the input of the loop for drive and level control).
#[derive(Clone, Copy, Debug, Default)]
pub struct Ladder {
    s: [f32; 4],
}

impl Ladder {
    /// res 0..1 maps to loop gain 0..3.9 (self-oscillation starts near 4).
    #[inline]
    pub fn k_of(res: f32) -> f32 {
        3.9 * res.clamp(0.0, 1.0)
    }
    /// Low pass output. `drive` is the input gain (1 = clean-ish).
    #[inline]
    pub fn tick(&mut self, x: f32, g: f32, k: f32, drive: f32) -> f32 {
        let gg = g / (1.0 + g);
        let g2 = gg * gg;
        let g4 = g2 * g2;
        // the loop's output for zero input to the first stage, from the states
        let one = 1.0 - gg;
        let sig = self.s[3] * one + gg * (self.s[2] * one + gg * (self.s[1] * one + gg * self.s[0] * one));
        // y4 = g4 * u + sig, u = x - k * y4  =>  y4 = (g4 * x + sig) / (1 + k g4)
        let comp = 1.0 + 0.5 * k; // keep the pass band level when resonance rises
        let xin = x * comp;
        let y4 = (g4 * xin + sig) / (1.0 + k * g4);
        let d = drive.max(1.0);
        let u = 2.0 * fast_tanh(0.5 * d * (xin - k * y4)) / d.sqrt();
        let mut v = u;
        for st in self.s.iter_mut() {
            let t = (v - *st) * gg;
            let y = t + *st;
            *st = y + t;
            v = y;
        }
        v
    }
    pub fn flush(&mut self) {
        for s in self.s.iter_mut() {
            *s = flush(*s);
        }
    }
}

/// A stereo filter of any `Mode`, with drive.
#[derive(Clone, Copy, Debug, Default)]
pub struct StereoFilter {
    svf: [Svf; 2],
    svf2: [Svf; 2],
    lad: [Ladder; 2],
}

impl StereoFilter {
    pub fn reset(&mut self) {
        *self = StereoFilter::default();
    }

    #[inline(always)]
    pub fn tick(&mut self, mode: Mode, x: [f32; 2], g: f32, res: f32, drive: f32) -> [f32; 2] {
        let mut y = x;
        match mode {
            Mode::Off => {}
            Mode::Low24 => {
                let k = Ladder::k_of(res);
                for c in 0..2 {
                    y[c] = self.lad[c].tick(x[c], g, k, drive);
                }
            }
            Mode::High24 => {
                // two SVF high passes in series (Butterworth-ish 4-pole) with resonance on the second
                let k1 = 1.8478;
                let k2 = 0.7654 * (1.0 - res.clamp(0.0, 1.0)) + 0.02 * res.clamp(0.0, 1.0);
                for c in 0..2 {
                    let xi = if drive > 1.0 { fast_tanh(x[c] * drive) } else { x[c] };
                    let (_, _, h) = self.svf[c].tick(xi, g, k1);
                    let (_, _, h2) = self.svf2[c].tick(h, g, k2);
                    y[c] = h2;
                }
            }
            _ => {
                let k = Svf::k_of(res);
                y = self.tick_svf(mode, x, k, Svf::coefs(g, k), drive);
            }
        }
        y
    }

    /// Whether `mode` runs the state variable filter once (the modes `tick_svf` takes).
    pub fn is_svf(mode: Mode) -> bool {
        matches!(mode, Mode::Low12 | Mode::Band12 | Mode::High12 | Mode::Notch)
    }

    /// `tick` for the modes of `is_svf`, with k from `Svf::k_of(res)` and the coefficients from
    /// `Svf::coefs(g, k)` worked out by the caller (once for many frames when g holds still).
    #[inline(always)]
    pub fn tick_svf(&mut self, mode: Mode, x: [f32; 2], k: f32, a: (f32, f32, f32), drive: f32) -> [f32; 2] {
        let mut y = x;
        for c in 0..2 {
            let xi = if drive > 1.0 { fast_tanh(x[c] * drive) } else { x[c] };
            let (l, b, h) = self.svf[c].tick_with(xi, k, a);
            y[c] = match mode {
                Mode::Low12 => l,
                // band pass with unity peak gain
                Mode::Band12 => b * k,
                Mode::High12 => h,
                _ => l + h,
            };
        }
        y
    }

    pub fn flush(&mut self) {
        for c in 0..2 {
            self.svf[c].flush();
            self.svf2[c].flush();
            self.lad[c].flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gain_at(mode: Mode, fc: f32, f: f32, res: f32) -> f32 {
        let sr = 48000.0;
        let mut flt = StereoFilter::default();
        let g = g_of(fc, sr);
        let mut peak = 0f32;
        for n in 0..48000 {
            let x = (2.0 * std::f32::consts::PI * f * n as f32 / sr).sin() * 0.1;
            let y = flt.tick(mode, [x, x], g, res, 1.0)[0];
            if n > 24000 {
                peak = peak.max(y.abs());
            }
        }
        peak / 0.1
    }

    #[test]
    fn responses_have_the_right_shape() {
        // 12 dB/oct: one octave above cutoff about -12 dB; 24 dB/oct about -24 dB
        let l12 = gain_at(Mode::Low12, 1000.0, 4000.0, 0.0);
        assert!(l12 < 0.08 && l12 > 0.04, "low 12 two octaves up: {l12}");
        let l24 = gain_at(Mode::Low24, 1000.0, 4000.0, 0.0);
        assert!(l24 < 0.01, "low 24 two octaves up: {l24}");
        let pass = gain_at(Mode::Low24, 1000.0, 100.0, 0.0);
        assert!((pass - 1.0).abs() < 0.05, "low 24 pass band: {pass}");
        let h = gain_at(Mode::High12, 1000.0, 100.0, 0.0);
        assert!(h < 0.02, "high 12 stop band: {h}");
        let b = gain_at(Mode::Band12, 1000.0, 1000.0, 0.5);
        assert!((b - 1.0).abs() < 0.05, "band peak: {b}");
        let n = gain_at(Mode::Notch, 1000.0, 1000.0, 0.0);
        assert!(n < 0.05, "notch: {n}");
        let h24 = gain_at(Mode::High24, 1000.0, 10000.0, 0.0);
        assert!((h24 - 1.0).abs() < 0.1, "high 24 pass band: {h24}");
    }
}
