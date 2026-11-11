//! Band-limited steps and ramps for the classic oscillator shapes.
//!
//! A saw or square has jumps; a triangle has corners. Drawn naively, each jump puts energy at
//! every frequency, and the part above Nyquist folds back as aliasing. Here each jump is
//! corrected with a table of the difference between a band-limited step and a hard step (a
//! "BLEP" residual), placed at the jump's exact sub-sample time; corners get the integral of
//! that (a "BLAMP" residual).
//!
//! The band-limited step comes from a Kaiser-windowed sinc, 48 zero crossings each side, with
//! its cutoff a little under Nyquist (`CUT`), so that it is more than 80 dB down from Nyquist on:
//! harmonics above Nyquist are removed instead of folding back. It is flat to 0.44 of the sample
//! rate (-0.7 dB at 20 kHz for 44.1 kHz, flat at 20 kHz for 48 kHz). That is linear phase, so the
//! residual starts before the jump: the oscillators write into a short ring and read it `DELAY`
//! frames late. The synth reports that as its latency, so the engine's delay compensation lines
//! it up.
//!
//! The tables are stored as rows: row p holds the residual of a jump p / OVS frames before the
//! current frame, one value per ring frame it touches. Whether the hard step has happened at a
//! ring frame depends only on which frame it is, never on a rounded time, so a jump that lands
//! on a frame (or a hair before one) gets the right value on every frame.

use std::sync::OnceLock;

/// Half width of the residual in frames, and the oscillator delay.
pub const DELAY: usize = 48;
/// Ring length (a power of two above 2 * DELAY + 1).
pub const RING: usize = 128;
/// Frames one residual touches.
const WIDTH: usize = 2 * DELAY;
/// Rows per frame of jump time.
const OVS: usize = 256;
/// Cutoff of the band-limited step, in cycles per frame.
const CUT: f64 = 0.468;
const BETA: f64 = 10.0;

pub struct Tables {
    /// row p (0..=OVS), tap j (0..WIDTH): band-limited step minus hard step at
    /// tau = j - DELAY + p / OVS frames after the jump
    pub step: Vec<f32>,
    /// ramp residual, same layout
    pub ramp: Vec<f32>,
}

fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0;
    let mut term = 1.0;
    let q = x * x / 4.0;
    for k in 1..60 {
        term *= q / (k * k) as f64;
        sum += term;
        if term < sum * 1e-17 {
            break;
        }
    }
    sum
}

pub fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| {
        let d = DELAY as f64;
        let n = 2 * DELAY * OVS;
        // fine grid for integration
        let sub = 16;
        let m = n * sub;
        let i0b = bessel_i0(BETA);
        let h = |tau: f64| -> f64 {
            let x = 2.0 * CUT * std::f64::consts::PI * tau;
            let s = if x.abs() < 1e-12 { 1.0 } else { x.sin() / x };
            let t = tau / d;
            if t.abs() >= 1.0 {
                return 0.0;
            }
            s * bessel_i0(BETA * (1.0 - t * t).sqrt()) / i0b
        };
        let dt = 2.0 * d / m as f64;
        // cumulative integral (trapezoid), sampled every `sub` points
        let mut cum = vec![0f64; n + 1];
        let mut acc = 0.0;
        let mut prev = h(-d);
        for j in 1..=m {
            let x = -d + j as f64 * dt;
            let v = h(x);
            acc += 0.5 * (prev + v) * dt;
            prev = v;
            if j % sub == 0 {
                cum[j / sub] = acc;
            }
        }
        let total = acc;
        // the band-limited step itself (continuous, 0 to 1); the hard step is taken off at lookup
        let bl: Vec<f64> = (0..=n).map(|i| cum[i] / total).collect();
        // ramp residual: integral of the band-limited step minus the hard ramp max(tau, 0)
        let mut ramp = vec![0f64; n + 1];
        let mut a = 0.0;
        for i in 1..=n {
            a += 0.5 * (bl[i - 1] + bl[i]) / OVS as f64;
            let tau = -d + i as f64 / OVS as f64;
            ramp[i] = a - tau.max(0.0);
        }
        // rows: tap j of row p is the fine-grid point j * OVS + p
        let rows = |f: &dyn Fn(usize, usize) -> f64| -> Vec<f32> {
            let mut out = Vec::with_capacity((OVS + 1) * WIDTH);
            for p in 0..=OVS {
                for j in 0..WIDTH {
                    out.push(f(j, j * OVS + p) as f32);
                }
            }
            out
        };
        // the hard step has happened from tap DELAY on, in every row: in the last row (a jump
        // one frame ago) tap DELAY - 1 is the frame of the jump itself, whose plain value is
        // still the one before the jump
        let step = rows(&|j, i| bl[i] - if j >= DELAY { 1.0 } else { 0.0 });
        let ramp = rows(&|_, i| ramp[i]);
        Tables { step, ramp }
    })
}

/// A stereo ring the oscillators of one voice write into, read `DELAY` frames late.
#[derive(Clone, Copy)]
pub struct Ring {
    l: [f32; RING],
    r: [f32; RING],
    /// index of the current frame
    w: usize,
}

impl Default for Ring {
    fn default() -> Self {
        Ring { l: [0.0; RING], r: [0.0; RING], w: 0 }
    }
}

impl Ring {
    /// Add the plain value of the current frame.
    #[inline]
    pub fn add(&mut self, l: f32, r: f32) {
        self.l[self.w] += l;
        self.r[self.w] += r;
    }

    /// A jump of `height` that happened `ago` frames before the current frame (0 <= ago <= 1),
    /// with stereo gains.
    #[inline]
    pub fn step(&mut self, ago: f32, height: f32, gl: f32, gr: f32) {
        let t = &tables().step;
        self.residual(t, ago, height, gl, gr);
    }

    /// A slope change of `dslope` (per frame) `ago` frames before the current frame.
    #[inline]
    pub fn ramp(&mut self, ago: f32, dslope: f32, gl: f32, gr: f32) {
        let t = &tables().ramp;
        self.residual(t, ago, dslope, gl, gr);
    }

    #[inline]
    fn residual(&mut self, t: &[f32], ago: f32, h: f32, gl: f32, gr: f32) {
        // ring frames n - DELAY ..= n + DELAY - 1 (n the current frame) get taps 0..WIDTH
        let (hl, hr) = (h * gl, h * gr);
        let x = ago.clamp(0.0, 1.0) * OVS as f32;
        let p = (x as usize).min(OVS - 1);
        let f = x - p as f32;
        let r0: &[f32; WIDTH] = t[p * WIDTH..(p + 1) * WIDTH].try_into().unwrap();
        let r1: &[f32; WIDTH] = t[(p + 1) * WIDTH..(p + 2) * WIDTH].try_into().unwrap();
        let start = (self.w + RING - DELAY) % RING;
        // two runs without a wrap inside
        let first = WIDTH.min(RING - start);
        for j in 0..first {
            let v = r0[j] + (r1[j] - r0[j]) * f;
            self.l[start + j] += v * hl;
            self.r[start + j] += v * hr;
        }
        for j in first..WIDTH {
            let v = r0[j] + (r1[j] - r0[j]) * f;
            self.l[j - first] += v * hl;
            self.r[j - first] += v * hr;
        }
    }

    /// Finish the current frame: return the frame `DELAY` back, clear it, move on.
    #[inline]
    pub fn take(&mut self) -> (f32, f32) {
        let i = (self.w + RING - DELAY) % RING;
        let out = (self.l[i], self.r[i]);
        self.l[i] = 0.0;
        self.r[i] = 0.0;
        self.w = (self.w + 1) % RING;
        out
    }

    /// The index of the current frame, for `take_at`.
    #[inline]
    pub fn now(&self) -> usize {
        self.w
    }

    /// Move on to the next frame without taking one. Writing a stretch of frames with `next`
    /// and then taking each with `take_at` gives the same values as `take` after each frame,
    /// for stretches up to `DELAY` frames: a frame's writes reach `DELAY` frames back at most,
    /// so no frame of the stretch writes into a frame taken before it.
    #[inline]
    pub fn next(&mut self) {
        self.w = (self.w + 1) % RING;
    }

    /// `take` for the frame that was current at index `w` (from `now`), after `next` moved on.
    #[inline]
    pub fn take_at(&mut self, w: usize) -> (f32, f32) {
        self.take_late(w, 0)
    }

    /// `take_at`, `extra` frames later still: the frame `DELAY + extra` back from index `w`.
    /// `extra` plus the frames written ahead (`next`) must stay under `RING - 2 * DELAY`.
    #[inline]
    pub fn take_late(&mut self, w: usize, extra: usize) -> (f32, f32) {
        let i = (w + 2 * RING - DELAY - extra) % RING;
        let out = (self.l[i], self.r[i]);
        self.l[i] = 0.0;
        self.r[i] = 0.0;
        out
    }

    /// Add a value to the frame `back` frames before the current one (`back` <= DELAY, so the
    /// frame has not been taken yet).
    #[inline]
    pub fn add_back(&mut self, back: usize, l: f32, r: f32) {
        debug_assert!(back <= DELAY);
        let i = (self.w + RING - back) % RING;
        self.l[i] += l;
        self.r[i] += r;
    }

    pub fn clear(&mut self) {
        *self = Ring::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn residuals_vanish_at_the_ends() {
        let t = tables();
        // first and last tap of every row
        for p in 0..=OVS {
            let row = &t.step[p * WIDTH..(p + 1) * WIDTH];
            assert!(row[0].abs() < 1e-5 && row[WIDTH - 1].abs() < 1e-5, "step row {p}");
            let row = &t.ramp[p * WIDTH..(p + 1) * WIDTH];
            assert!(row[0].abs() < 1e-5 && row[WIDTH - 1].abs() < 1e-4, "ramp row {p}");
        }
        // the band-limited step crosses half way at the jump: -0.5 once the hard step is off
        assert!((t.step[DELAY] + 0.5).abs() < 1e-3);
    }

    /// A jump exactly one frame ago is a jump at the previous frame whose plain value was still
    /// the one before the jump; a jump at the current frame (ago 0) has its plain value after
    /// the jump. So the two residuals are the same but for the hard step at that one frame.
    #[test]
    fn a_jump_on_a_frame_is_right_from_either_side() {
        let mut a = Ring::default();
        a.next();
        a.step(1.0, 1.0, 1.0, 1.0);
        let mut b = Ring::default();
        b.step(0.0, 1.0, 1.0, 1.0);
        for i in 0..RING {
            let want = if i == 0 { 1.0 } else { 0.0 };
            assert!((a.l[i] - b.l[i] - want).abs() < 1e-6, "frame {i}: {} against {}", a.l[i], b.l[i]);
        }
    }
}
