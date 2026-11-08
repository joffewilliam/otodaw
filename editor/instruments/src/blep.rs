//! Band-limited steps and ramps for the classic oscillator shapes.
//!
//! A saw or square has jumps; a triangle has corners. Drawn naively, each jump puts energy at
//! every frequency, and the part above Nyquist folds back as aliasing. Here each jump is
//! corrected with a table of the difference between a band-limited step and a hard step (a
//! "BLEP" residual), placed at the jump's exact sub-sample time; corners get the integral of
//! that (a "BLAMP" residual).
//!
//! The band-limited step comes from a Kaiser-windowed sinc, cutoff at Nyquist, 16 zero crossings
//! each side. That is linear phase, so the residual starts before the jump: the oscillators write
//! into a short ring and read it `DELAY` frames late. The synth reports that as its latency, so
//! the engine's delay compensation lines it up.

use std::sync::OnceLock;

/// Half width of the residual in frames, and the oscillator delay.
pub const DELAY: usize = 16;
/// Ring length (a power of two above 2 * DELAY + 1).
pub const RING: usize = 64;
const OVS: usize = 128;
const BETA: f64 = 9.5;

pub struct Tables {
    /// the band-limited step at tau = -DELAY + i / OVS, i in 0..=2 * DELAY * OVS
    pub step: Vec<f32>,
    /// ramp residual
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
            let s = if tau.abs() < 1e-12 { 1.0 } else { (std::f64::consts::PI * tau).sin() / (std::f64::consts::PI * tau) };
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
        let step = bl;
        Tables { step: step.iter().map(|&v| v as f32).collect(), ramp: ramp.iter().map(|&v| v as f32).collect() }
    })
}

/// Look up a residual table at tau (frames from the jump), linear between points.
#[inline]
fn look(t: &[f32], tau: f32) -> f32 {
    let x = (tau + DELAY as f32) * OVS as f32;
    if x <= 0.0 {
        return 0.0;
    }
    let i = x as usize;
    if i + 1 >= t.len() {
        return *t.last().unwrap();
    }
    let f = x - i as f32;
    t[i] + (t[i + 1] - t[i]) * f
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

    /// A jump of `height` that happened `ago` frames before the current frame (0 <= ago < 1),
    /// with stereo gains.
    #[inline]
    pub fn step(&mut self, ago: f32, height: f32, gl: f32, gr: f32) {
        let t = &tables().step;
        self.residual(t, ago, height, gl, gr, true);
    }

    /// A slope change of `dslope` (per frame) `ago` frames before the current frame.
    #[inline]
    pub fn ramp(&mut self, ago: f32, dslope: f32, gl: f32, gr: f32) {
        let t = &tables().ramp;
        self.residual(t, ago, dslope, gl, gr, false);
    }

    #[inline]
    fn residual(&mut self, t: &[f32], ago: f32, h: f32, gl: f32, gr: f32, is_step: bool) {
        // frames m = n - DELAY ..= n + DELAY - 1, tau = m - (n - ago) = (m - n) + ago
        let (hl, hr) = (h * gl, h * gr);
        for j in 0..2 * DELAY {
            let off = j as isize - DELAY as isize;
            let tau = off as f32 + ago;
            let v = if is_step {
                // band-limited step minus the hard step (1 from the jump on)
                look(t, tau) - if tau >= 0.0 { 1.0 } else { 0.0 }
            } else {
                look(t, tau)
            };
            let idx = (self.w as isize + off).rem_euclid(RING as isize) as usize;
            self.l[idx] += v * hl;
            self.r[idx] += v * hr;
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
        let i = (w + RING - DELAY) % RING;
        let out = (self.l[i], self.r[i]);
        self.l[i] = 0.0;
        self.r[i] = 0.0;
        out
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
        assert!(t.step[0].abs() < 1e-6 && (t.step.last().unwrap() - 1.0).abs() < 1e-6);
        assert!(t.ramp[0].abs() < 1e-6 && t.ramp.last().unwrap().abs() < 1e-4, "{}", t.ramp.last().unwrap());
        // the band-limited step crosses half way at the jump
        let mid = t.step.len() / 2;
        assert!((t.step[mid] - 0.5).abs() < 1e-3);
    }
}
