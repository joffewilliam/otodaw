//! The unison voices of one oscillator for one frame: the plain code, and the same steps four
//! voices at a time with AVX2.
//!
//! Both give the same values bit for bit. Each AVX2 lane does the plain code's operations in the
//! same order (no fused multiply-adds, the same conversions), and the voices are still summed one
//! after another in voice order: each voice adds (value * left gain, value * right gain, value)
//! to one 4-lane sum, so every lane of the sum is the plain code's running sum. A frame whose
//! phases leave 0..2 (only possible with strong FM) runs the plain code instead.

use super::{cross, wrap, OscV};
use crate::blep::Ring;
use crate::params::CONTROL;
use crate::wavetable::FramePair;

/// Where the saw's band-limited steps go: straight into the ring, or into a list that is played
/// into the ring later in the same order (`Steps`).
pub(super) trait StepSink {
    fn step(&mut self, ago: f32, height: f32, gl: f32, gr: f32);
}

impl StepSink for Ring {
    #[inline(always)]
    fn step(&mut self, ago: f32, height: f32, gl: f32, gr: f32) {
        Ring::step(self, ago, height, gl, gr);
    }
}

/// One band-limited step of an oscillator, at frame `k` of a stretch.
#[derive(Clone, Copy, Default)]
pub(super) struct Step {
    pub k: u32,
    pub ago: f32,
    pub height: f32,
    pub gl: f32,
    pub gr: f32,
}

/// The steps of one oscillator over a stretch of at most `CONTROL` frames, in the order they
/// happened (at most one per unison voice per frame).
#[derive(Clone, Copy)]
pub(super) struct Steps {
    pub list: [Step; CONTROL * super::MAX_UNISON],
    pub count: usize,
    /// frame the next steps belong to
    pub k: u32,
}

impl Default for Steps {
    fn default() -> Self {
        Steps { list: [Step::default(); CONTROL * super::MAX_UNISON], count: 0, k: 0 }
    }
}

impl StepSink for Steps {
    #[inline(always)]
    fn step(&mut self, ago: f32, height: f32, gl: f32, gr: f32) {
        self.list[self.count] = Step { k: self.k, ago, height, gl, gr };
        self.count += 1;
    }
}

/// `wavetable`, with AVX2 when SIMD.
///
/// # Safety
/// SIMD only in code compiled with AVX2, on a CPU that has it.
#[inline(always)]
pub(super) unsafe fn wavetable_with<const SIMD: bool>(os: &mut OscV, fr: &FramePair, dpm: f64) -> (f32, f32, f32) {
    #[cfg(target_arch = "x86_64")]
    if SIMD {
        return avx2::wavetable(os, fr, dpm);
    }
    wavetable(os, fr, dpm)
}

/// `saw`, with AVX2 when SIMD.
///
/// # Safety
/// As `wavetable_with`.
#[inline(always)]
pub(super) unsafe fn saw_with<const SIMD: bool>(os: &mut OscV, sink: &mut impl StepSink, dpm: f64, lev: f32) -> (f32, f32, f32) {
    #[cfg(target_arch = "x86_64")]
    if SIMD {
        return avx2::saw(os, sink, dpm, lev);
    }
    saw(os, sink, dpm, lev)
}

/// Wavetable oscillator: moves the phases one frame and returns the (left, right, mono) sums.
#[inline(always)]
pub(super) fn wavetable(os: &mut OscV, fr: &FramePair, dpm: f64) -> (f32, f32, f32) {
    let (mut al, mut ar, mut mono) = (0f32, 0f32, 0f32);
    for u in 0..os.n {
        let e1 = os.e[u] + os.inc[u] + dpm;
        let q = wrap(e1);
        let val = fr.read(q);
        os.e[u] = q;
        os.inc[u] += os.inc_step[u];
        al += val * os.g[u][0];
        ar += val * os.g[u][1];
        mono += val;
    }
    (al, ar, mono)
}

/// Saw oscillator (`classic_fix` and `classic` for shape 2, written out): moves the phases one
/// frame, writes the band-limited steps into `ring` and returns the (left, right, mono) sums.
#[inline(always)]
pub(super) fn saw(os: &mut OscV, ring: &mut impl StepSink, dpm: f64, lev: f32) -> (f32, f32, f32) {
    let (mut al, mut ar, mut mono) = (0f32, 0f32, 0f32);
    for u in 0..os.n {
        let d = os.inc[u] + dpm;
        let e0 = os.e[u];
        let e1 = e0 + d;
        let q = wrap(e1);
        if d.abs() < 0.5 && d != 0.0 {
            if let Some(a) = cross(e0, e1, d, 0.0) {
                let sgn = if d > 0.0 { 1.0 } else { -1.0 };
                ring.step(a, -2.0 * sgn, os.g[u][0] * lev, os.g[u][1] * lev);
            }
        }
        let val = 2.0 * q as f32 - 1.0;
        os.e[u] = q;
        os.inc[u] += os.inc_step[u];
        al += val * os.g[u][0];
        ar += val * os.g[u][1];
        mono += val;
    }
    (al, ar, mono)
}

/// The AVX2 versions. Every function here is `unsafe`: call it only from code compiled with
/// AVX2 enabled, on a CPU that has it (`Synth::render` checks both).
#[cfg(target_arch = "x86_64")]
pub(super) mod avx2 {
    use super::super::{cross, OscV};
    use super::StepSink;
    use crate::wavetable::FramePair;
    use std::arch::x86_64::*;

    /// Bit per lane: lo <= x < hi (false for NaN).
    #[inline(always)]
    unsafe fn within(x: __m256d, lo: f64, hi: f64) -> u32 {
        let a = _mm256_cmp_pd::<_CMP_GE_OQ>(x, _mm256_set1_pd(lo));
        let b = _mm256_cmp_pd::<_CMP_LT_OQ>(x, _mm256_set1_pd(hi));
        _mm256_movemask_pd(_mm256_and_pd(a, b)) as u32
    }

    /// `wrap` for phases in 0..2: x, or x - 1 from 1 on.
    #[inline(always)]
    unsafe fn wrap2(x: __m256d) -> __m256d {
        let one = _mm256_set1_pd(1.0);
        _mm256_blendv_pd(x, _mm256_sub_pd(x, one), _mm256_cmp_pd::<_CMP_GE_OQ>(x, one))
    }

    /// Stores `q` as the phases of group `c` and adds the ramp steps to its rates, in all four
    /// lanes: the phases of voices that are off are kept in `OscV::parked`, and their rates are
    /// set again before they are used.
    #[inline(always)]
    unsafe fn advance(os: &mut OscV, c: usize, q: __m256d) {
        _mm256_storeu_pd(os.e.as_mut_ptr().add(4 * c), q);
        let ip = os.inc.as_mut_ptr().add(4 * c);
        _mm256_storeu_pd(ip, _mm256_add_pd(_mm256_loadu_pd(ip), _mm256_loadu_pd(os.inc_step.as_ptr().add(4 * c))));
    }

    /// Adds (value * left gain, value * right gain, value) of voices `4c..4c + lanes` to `acc`,
    /// one voice after another.
    #[inline(always)]
    unsafe fn sum(os: &OscV, c: usize, lanes: usize, vals: __m128, mut acc: __m128) -> __m128 {
        let mut v = [0f32; 4];
        _mm_storeu_ps(v.as_mut_ptr(), vals);
        for j in 0..lanes {
            let g = _mm_loadu_ps(os.g[4 * c + j].as_ptr());
            acc = _mm_add_ps(acc, _mm_mul_ps(_mm_broadcast_ss(&v[j]), g));
        }
        acc
    }

    #[inline(always)]
    unsafe fn split(acc: __m128) -> (f32, f32, f32) {
        let mut v = [0f32; 4];
        _mm_storeu_ps(v.as_mut_ptr(), acc);
        (v[0], v[1], v[2])
    }

    /// `super::wavetable`, four voices at a time.
    #[inline(always)]
    pub unsafe fn wavetable(os: &mut OscV, fr: &FramePair, dpm: f64) -> (f32, f32, f32) {
        let n = os.n;
        let dv = _mm256_set1_pd(dpm);
        let x = [
            _mm256_add_pd(_mm256_add_pd(_mm256_loadu_pd(os.e.as_ptr()), _mm256_loadu_pd(os.inc.as_ptr())), dv),
            _mm256_add_pd(_mm256_add_pd(_mm256_loadu_pd(os.e.as_ptr().add(4)), _mm256_loadu_pd(os.inc.as_ptr().add(4))), dv),
        ];
        let want = (1u32 << n) - 1;
        if (within(x[0], 0.0, 2.0) | within(x[1], 0.0, 2.0) << 4) & want != want {
            return super::wavetable(os, fr, dpm);
        }
        let mut acc = _mm_setzero_ps();
        for c in 0..n.div_ceil(4) {
            let lanes = (n - 4 * c).min(4);
            if lanes == 1 {
                // a single voice is quicker the plain way, with the same operations
                let u = 4 * c;
                let q = super::super::wrap(os.e[u] + os.inc[u] + dpm);
                let val = fr.read(q);
                os.e[u] = q;
                os.inc[u] += os.inc_step[u];
                acc = _mm_add_ps(acc, _mm_mul_ps(_mm_set1_ps(val), _mm_loadu_ps(os.g[u].as_ptr())));
                continue;
            }
            let q = wrap2(x[c]);
            advance(os, c, q);
            acc = sum(os, c, lanes, fr.read4(q), acc);
        }
        split(acc)
    }

    /// `super::saw`, four voices at a time; the band-limited steps go into `ring` in voice order.
    #[inline(always)]
    pub unsafe fn saw(os: &mut OscV, ring: &mut impl StepSink, dpm: f64, lev: f32) -> (f32, f32, f32) {
        let n = os.n;
        let dv = _mm256_set1_pd(dpm);
        let d = [_mm256_add_pd(_mm256_loadu_pd(os.inc.as_ptr()), dv), _mm256_add_pd(_mm256_loadu_pd(os.inc.as_ptr().add(4)), dv)];
        let e0 = [_mm256_loadu_pd(os.e.as_ptr()), _mm256_loadu_pd(os.e.as_ptr().add(4))];
        let x = [_mm256_add_pd(e0[0], d[0]), _mm256_add_pd(e0[1], d[1])];
        let want = (1u32 << n) - 1;
        if (within(x[0], 0.0, 2.0) | within(x[1], 0.0, 2.0) << 4) & want != want {
            return super::saw(os, ring, dpm, lev);
        }
        let mut acc = _mm_setzero_ps();
        for c in 0..n.div_ceil(4) {
            let lanes = (n - 4 * c).min(4);
            // a phase that starts and ends inside 0..1 crosses nothing; the others are checked
            // as in the plain code
            let check = !(within(e0[c], 0.0, 1.0) & within(x[c], 0.0, 1.0)) & ((1u32 << lanes) - 1);
            if check != 0 {
                let (mut ev, mut xv, mut dvv) = ([0f64; 4], [0f64; 4], [0f64; 4]);
                _mm256_storeu_pd(ev.as_mut_ptr(), e0[c]);
                _mm256_storeu_pd(xv.as_mut_ptr(), x[c]);
                _mm256_storeu_pd(dvv.as_mut_ptr(), d[c]);
                for j in 0..lanes {
                    if check & (1 << j) == 0 {
                        continue;
                    }
                    let d = dvv[j];
                    if d.abs() < 0.5 && d != 0.0 {
                        if let Some(a) = cross(ev[j], xv[j], d, 0.0) {
                            let sgn = if d > 0.0 { 1.0 } else { -1.0 };
                            let g = &os.g[4 * c + j];
                            ring.step(a, -2.0 * sgn, g[0] * lev, g[1] * lev);
                        }
                    }
                }
            }
            let q = wrap2(x[c]);
            advance(os, c, q);
            // 2 * (q as f32) - 1
            let vals = _mm_sub_ps(_mm_mul_ps(_mm256_cvtpd_ps(q), _mm_set1_ps(2.0)), _mm_set1_ps(1.0));
            acc = sum(os, c, lanes, vals, acc);
        }
        split(acc)
    }
}
