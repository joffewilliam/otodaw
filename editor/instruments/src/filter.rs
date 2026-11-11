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
        self.tick_with(x, &LadderCoef::new(g, k), &Drive::new(drive))
    }
    /// `tick` with the values worked out from g, k and the drive by the caller (once for both
    /// channels, or once for many frames when they hold still).
    #[inline(always)]
    pub fn tick_with(&mut self, x: f32, c: &LadderCoef, d: &Drive) -> f32 {
        let (gg, one) = (c.gg, c.one);
        // the loop's output for zero input to the first stage, from the states
        let sig = self.s[3] * one + gg * (self.s[2] * one + gg * (self.s[1] * one + gg * self.s[0] * one));
        // y4 = g4 * u + sig, u = x - k * y4  =>  y4 = (g4 * x + sig) / (1 + k g4)
        let xin = x * c.comp;
        let y4 = (c.g4 * xin + sig) * c.inv;
        let u = d.post * fast_tanh(d.half * (xin - c.k * y4));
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

/// What the ladder works out from g and k (`Ladder::k_of`).
#[derive(Clone, Copy, Debug, Default)]
pub struct LadderCoef {
    gg: f32,
    one: f32,
    g4: f32,
    /// 1 / (1 + k g4)
    inv: f32,
    /// keeps the pass band level when resonance rises
    comp: f32,
    k: f32,
}

impl LadderCoef {
    #[inline(always)]
    pub fn new(g: f32, k: f32) -> LadderCoef {
        let gg = g / (1.0 + g);
        let g2 = gg * gg;
        let g4 = g2 * g2;
        LadderCoef { gg, one: 1.0 - gg, g4, inv: 1.0 / (1.0 + k * g4), comp: 1.0 + 0.5 * k, k }
    }
}

/// The ladder's input stage for a drive d (1 = clean-ish): 2 tanh(0.5 d x) / sqrt(d).
#[derive(Clone, Copy, Debug)]
pub struct Drive {
    /// the drive itself, at least 1
    pub d: f32,
    half: f32,
    post: f32,
}

impl Drive {
    pub const ONE: Drive = Drive { d: 1.0, half: 0.5, post: 2.0 };
    #[inline(always)]
    pub fn new(drive: f32) -> Drive {
        let d = drive.max(1.0);
        Drive { d, half: 0.5 * d, post: 2.0 / d.sqrt() }
    }
}

/// What a filter of any `Mode` works out from g and the resonance, for `StereoFilter::tick_coef`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Coef {
    k: f32,
    a: (f32, f32, f32),
    /// second state variable filter of high 24
    k2: f32,
    a2: (f32, f32, f32),
    lad: LadderCoef,
}

impl Coef {
    #[inline(always)]
    pub fn new(mode: Mode, g: f32, res: f32) -> Coef {
        let mut c = Coef::default();
        match mode {
            Mode::Off => {}
            Mode::Low24 => c.lad = LadderCoef::new(g, Ladder::k_of(res)),
            Mode::High24 => {
                let (k1, k2) = StereoFilter::high24_k(res);
                c.k = k1;
                c.a = Svf::coefs(g, k1);
                c.k2 = k2;
                c.a2 = Svf::coefs(g, k2);
            }
            _ => {
                c.k = Svf::k_of(res);
                c.a = Svf::coefs(g, c.k);
            }
        }
        c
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
                let (k1, k2) = StereoFilter::high24_k(res);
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

    /// The k of the two state variable filters of high 24 (Butterworth-ish 4-pole, resonance
    /// on the second).
    #[inline(always)]
    fn high24_k(res: f32) -> (f32, f32) {
        (1.8478, 0.7654 * (1.0 - res.clamp(0.0, 1.0)) + 0.02 * res.clamp(0.0, 1.0))
    }

    /// `tick` with the coefficients worked out by the caller (`Coef::new` for this mode) and the
    /// drive as a `Drive`. The same filter; used where it runs above the sample rate.
    #[inline(always)]
    pub fn tick_coef(&mut self, mode: Mode, x: [f32; 2], c: &Coef, d: &Drive) -> [f32; 2] {
        let mut y = x;
        match mode {
            Mode::Off => {}
            Mode::Low24 => {
                for ch in 0..2 {
                    y[ch] = self.lad[ch].tick_with(x[ch], &c.lad, d);
                }
            }
            Mode::High24 => {
                for ch in 0..2 {
                    let xi = if d.d > 1.0 { fast_tanh(x[ch] * d.d) } else { x[ch] };
                    let (_, _, h) = self.svf[ch].tick_with(xi, c.k, c.a);
                    let (_, _, h2) = self.svf2[ch].tick_with(h, c.k2, c.a2);
                    y[ch] = h2;
                }
            }
            _ => y = self.tick_svf(mode, x, c.k, c.a, d.d),
        }
        y
    }

    /// The drive of a mode other than `Low24` on its own (`tick_coef` is this, then the filter
    /// with `Drive::ONE`): the filter after it does not bend, so it can run elsewhere.
    #[inline(always)]
    pub fn drive_only(mode: Mode, x: [f32; 2], d: &Drive) -> [f32; 2] {
        if mode == Mode::Off || d.d <= 1.0 {
            return x;
        }
        [fast_tanh(x[0] * d.d), fast_tanh(x[1] * d.d)]
    }

    /// Whether `mode` bends the signal even without drive (the ladder's loop has a tanh).
    pub fn bends(mode: Mode) -> bool {
        mode == Mode::Low24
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

    /// The state of both channels of the first state variable filter, for `SvfPair`.
    #[cfg(target_arch = "x86_64")]
    #[inline(always)]
    pub fn svf_pair(&self) -> SvfPair {
        use std::arch::x86_64::_mm_set_ps;
        let [a, b] = self.svf;
        // SAFETY: SSE is part of x86_64
        unsafe { SvfPair { ic1: _mm_set_ps(0.0, 0.0, b.ic1, a.ic1), ic2: _mm_set_ps(0.0, 0.0, b.ic2, a.ic2) } }
    }

    /// Put back the state from `svf_pair`.
    #[cfg(target_arch = "x86_64")]
    #[inline(always)]
    pub fn set_svf_pair(&mut self, p: SvfPair) {
        let (i1, i2) = (lanes2(p.ic1), lanes2(p.ic2));
        for c in 0..2 {
            self.svf[c] = Svf { ic1: i1[c], ic2: i2[c] };
        }
    }
}

/// Lanes 0 and 1 of an SSE register.
#[cfg(target_arch = "x86_64")]
#[inline(always)]
pub fn lanes2(x: std::arch::x86_64::__m128) -> [f32; 2] {
    let mut o = [0f32; 4];
    // SAFETY: SSE is part of x86_64; `o` holds 4 floats
    unsafe { std::arch::x86_64::_mm_storeu_ps(o.as_mut_ptr(), x) };
    [o[0], o[1]]
}

/// Both channels of a state variable filter in lanes 0 and 1 of SSE registers (lanes 2 and 3
/// are unused). Each lane does `Svf::tick_with`'s operations in the same order, with no fused
/// multiply-adds, so it gives the same values bit for bit.
#[cfg(target_arch = "x86_64")]
#[derive(Clone, Copy)]
pub struct SvfPair {
    ic1: std::arch::x86_64::__m128,
    ic2: std::arch::x86_64::__m128,
}

#[cfg(target_arch = "x86_64")]
impl SvfPair {
    /// The state after `StereoFilter::reset`.
    #[inline(always)]
    pub fn zero() -> SvfPair {
        // SAFETY: SSE is part of x86_64
        unsafe { SvfPair { ic1: std::arch::x86_64::_mm_setzero_ps(), ic2: std::arch::x86_64::_mm_setzero_ps() } }
    }

    /// `StereoFilter::tick_svf` for both channels: x is the input after drive, k from
    /// `Svf::k_of` and a1, a2, a3 from `Svf::coefs`, each in every lane.
    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    pub fn tick(&mut self, mode: Mode, x: std::arch::x86_64::__m128, k: std::arch::x86_64::__m128, a1: std::arch::x86_64::__m128, a2: std::arch::x86_64::__m128, a3: std::arch::x86_64::__m128) -> std::arch::x86_64::__m128 {
        use std::arch::x86_64::*;
        // SAFETY: SSE is part of x86_64
        unsafe {
            let v3 = _mm_sub_ps(x, self.ic2);
            let v1 = _mm_add_ps(_mm_mul_ps(a1, self.ic1), _mm_mul_ps(a2, v3));
            let v2 = _mm_add_ps(_mm_add_ps(self.ic2, _mm_mul_ps(a2, self.ic1)), _mm_mul_ps(a3, v3));
            let two = _mm_set1_ps(2.0);
            self.ic1 = _mm_sub_ps(_mm_mul_ps(two, v1), self.ic1);
            self.ic2 = _mm_sub_ps(_mm_mul_ps(two, v2), self.ic2);
            match mode {
                Mode::Low12 => v2,
                Mode::Band12 => _mm_mul_ps(v1, k),
                Mode::High12 => _mm_sub_ps(_mm_sub_ps(x, _mm_mul_ps(k, v1)), v2),
                _ => _mm_add_ps(v2, _mm_sub_ps(_mm_sub_ps(x, _mm_mul_ps(k, v1)), v2)),
            }
        }
    }
}

/// `Svf::k_of` and `Svf::coefs` for `CONTROL` frames of a g that starts at `g` and moves by `gs`
/// each frame and a resonance that starts at `res` and moves by `rs` (each added one frame after
/// another, as the voice does), in arrays the compiler can vectorize.
#[derive(Clone, Copy)]
pub struct CoefRun {
    pub k: [f32; crate::params::CONTROL],
    pub a1: [f32; crate::params::CONTROL],
    pub a2: [f32; crate::params::CONTROL],
    pub a3: [f32; crate::params::CONTROL],
}

impl CoefRun {
    pub const ZERO: CoefRun = CoefRun { k: [0.0; crate::params::CONTROL], a1: [0.0; crate::params::CONTROL], a2: [0.0; crate::params::CONTROL], a3: [0.0; crate::params::CONTROL] };

    #[inline(always)]
    pub fn new(g: f32, gs: f32, res: f32, rs: f32) -> CoefRun {
        const N: usize = crate::params::CONTROL;
        let mut gv = [0f32; N];
        let mut kv = [0f32; N];
        let (mut x, mut r) = (g, res);
        for j in 0..N {
            gv[j] = x;
            kv[j] = Svf::k_of(r);
            x += gs;
            r += rs;
        }
        let mut out = CoefRun { k: kv, a1: [0.0; N], a2: [0.0; N], a3: [0.0; N] };
        for j in 0..N {
            let (a1, a2, a3) = Svf::coefs(gv[j], kv[j]);
            out.a1[j] = a1;
            out.a2[j] = a2;
            out.a3[j] = a3;
        }
        out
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

    /// The filter gives the same response when it runs at 4 times the rate with g for that
    /// rate (how the voice runs it when a stage bends the signal).
    #[test]
    fn coefficient_ticks_match_plain_ticks() {
        for mode in Mode::ALL {
            let (mut a, mut b) = (StereoFilter::default(), StereoFilter::default());
            let g = g_of(1500.0, 48000.0);
            let c = Coef::new(mode, g, 0.6);
            let d = Drive::new(2.5);
            for n in 0..2000 {
                let x = ((n as f32) * 0.07).sin() * 0.7;
                let (ya, yb) = (a.tick(mode, [x, -x], g, 0.6, 2.5), b.tick_coef(mode, [x, -x], &c, &d));
                assert!((ya[0] - yb[0]).abs() < 1e-5 && (ya[1] - yb[1]).abs() < 1e-5, "{mode:?} frame {n}");
            }
        }
    }
}
