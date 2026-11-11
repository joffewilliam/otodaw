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
use crate::wavetable::Frames;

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
pub(super) unsafe fn wavetable_with<const SIMD: bool>(os: &mut OscV, fr: &Frames, dpm: f64) -> (f32, f32, f32) {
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
pub(super) fn wavetable(os: &mut OscV, fr: &Frames, dpm: f64) -> (f32, f32, f32) {
    let (mut al, mut ar, mut mono) = (0f32, 0f32, 0f32);
    wavetable_each(os, fr, dpm, |_, val, g| {
        al += val * g[0];
        ar += val * g[1];
        mono += val;
    });
    (al, ar, mono)
}

/// `wavetable`'s phase steps, handing each voice's (index, value, gains) to `f` in voice order.
#[inline(always)]
pub(super) fn wavetable_each(os: &mut OscV, fr: &Frames, dpm: f64, mut f: impl FnMut(usize, f32, &[f32; 4])) {
    for u in 0..os.n {
        let e1 = os.e[u] + os.inc[u] + dpm;
        let q = wrap(e1);
        let val = fr.read(q);
        os.e[u] = q;
        os.inc[u] += os.inc_step[u];
        f(u, val, &os.g[u]);
    }
}

/// Saw oscillator (`classic_fix` and `classic` for shape 2, written out): moves the phases one
/// frame, writes the band-limited steps into `ring` and returns the (left, right, mono) sums.
#[inline(always)]
pub(super) fn saw(os: &mut OscV, ring: &mut impl StepSink, dpm: f64, lev: f32) -> (f32, f32, f32) {
    let (mut al, mut ar, mut mono) = (0f32, 0f32, 0f32);
    saw_each(os, ring, dpm, lev, |_, val, g| {
        al += val * g[0];
        ar += val * g[1];
        mono += val;
    });
    (al, ar, mono)
}

/// `saw`'s phase steps and band-limited steps, handing each voice's (index, value, gains) to
/// `f` in voice order.
#[inline(always)]
pub(super) fn saw_each(os: &mut OscV, ring: &mut impl StepSink, dpm: f64, lev: f32, mut f: impl FnMut(usize, f32, &[f32; 4])) {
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
        f(u, val, &os.g[u]);
    }
}

/// The AVX2 versions. Every function here is `unsafe`: call it only from code compiled with
/// AVX2 enabled, on a CPU that has it (`Synth::render` checks both).
#[cfg(target_arch = "x86_64")]
pub(super) mod avx2 {
    use super::super::{cross, OscV};
    use super::StepSink;
    use crate::params::CONTROL;
    use crate::wavetable::Frames;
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
    pub unsafe fn wavetable(os: &mut OscV, fr: &Frames, dpm: f64) -> (f32, f32, f32) {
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

    /// Phases, rates and ramps of an oscillator's 8 unison voices in registers.
    struct Lanes {
        e: [__m256d; 2],
        inc: [__m256d; 2],
        step: [__m256d; 2],
    }

    impl Lanes {
        #[inline(always)]
        unsafe fn load(os: &OscV) -> Lanes {
            let l = |a: &[f64; 8], c: usize| _mm256_loadu_pd(a.as_ptr().add(4 * c));
            Lanes { e: [l(&os.e, 0), l(&os.e, 1)], inc: [l(&os.inc, 0), l(&os.inc, 1)], step: [l(&os.inc_step, 0), l(&os.inc_step, 1)] }
        }
        #[inline(always)]
        unsafe fn store(&self, os: &mut OscV) {
            for c in 0..2 {
                _mm256_storeu_pd(os.e.as_mut_ptr().add(4 * c), self.e[c]);
                _mm256_storeu_pd(os.inc.as_mut_ptr().add(4 * c), self.inc[c]);
            }
        }
    }

    /// `super::wavetable` over a stretch of `frames` frames, with the oscillator's per-frame
    /// steps of the stretch loop in `Synth::render_with` (phase modulation 0, level, position and
    /// FM ramps): writes (left, right) times the level for each frame into `add` and returns the
    /// mono sum of the last frame. The phases stay in registers; every value is the one
    /// `wavetable` gives frame by frame. WIDE: keep each voice's values and sum them at the end
    /// (`sums`), quicker from 4 voices on; otherwise sum each frame as it is made.
    #[inline(always)]
    pub unsafe fn wavetable_stretch<const WIDE: bool>(os: &mut OscV, table: &crate::wavetable::Wavetable, frames: usize, add: &mut [[f32; 2]; CONTROL]) -> f32 {
        let n = os.n;
        let want = (1u32 << n) - 1;
        let groups = n.div_ceil(4);
        let mut s = Lanes::load(os);
        let mut fb = [[0f32; 8]; CONTROL];
        let mut levs = [0f32; CONTROL];
        let mut mono = 0.0;
        // a position and a copy mix that hold still read the same frames all stretch (adding a
        // zero step can only turn -0 into 0, which picks the same frame)
        let still = os.pos_step == 0.0 && os.mipw_step == 0.0;
        let fr_still = table.frames_mix(os.mip, os.mipw, os.pos);
        for k in 0..frames {
            let pm = 0.0;
            let dpm = pm - os.pm_prev;
            os.pm_prev = pm;
            levs[k] = os.level;
            let fr_moving;
            let fr = if still {
                &fr_still
            } else {
                fr_moving = table.frames_mix(os.mip, os.mipw, os.pos);
                &fr_moving
            };
            let dv = _mm256_set1_pd(dpm);
            let x = [_mm256_add_pd(_mm256_add_pd(s.e[0], s.inc[0]), dv), _mm256_add_pd(_mm256_add_pd(s.e[1], s.inc[1]), dv)];
            if (within(x[0], 0.0, 2.0) | within(x[1], 0.0, 2.0) << 4) & want != want {
                s.store(os);
                if WIDE {
                    let row = &mut fb[k];
                    super::wavetable_each(os, fr, dpm, |u, val, _| row[u] = val);
                } else {
                    let (al, ar, mo) = super::wavetable(os, fr, dpm);
                    add[k] = [al * levs[k], ar * levs[k]];
                    mono = mo;
                }
                s = Lanes::load(os);
            } else {
                let mut acc = _mm_setzero_ps();
                for c in 0..groups {
                    let lanes = (n - 4 * c).min(4);
                    let q = wrap2(x[c]);
                    s.e[c] = q;
                    s.inc[c] = _mm256_add_pd(s.inc[c], s.step[c]);
                    if lanes == 1 {
                        // a single voice is quicker the plain way, with the same operations
                        let val = fr.read(_mm256_cvtsd_f64(q));
                        if WIDE {
                            fb[k][4 * c] = val;
                        } else {
                            acc = _mm_add_ps(acc, _mm_mul_ps(_mm_set1_ps(val), _mm_loadu_ps(os.g[4 * c].as_ptr())));
                        }
                    } else if WIDE {
                        _mm_storeu_ps(fb[k].as_mut_ptr().add(4 * c), fr.read4(q));
                    } else {
                        acc = sum(os, c, lanes, fr.read4(q), acc);
                    }
                }
                if !WIDE {
                    let (al, ar, mo) = split(acc);
                    add[k] = [al * levs[k], ar * levs[k]];
                    mono = mo;
                }
            }
            os.level += os.level_step;
            os.pos += os.pos_step;
            os.fm += os.fm_step;
            os.mipw += os.mipw_step;
        }
        s.store(os);
        if WIDE {
            sums(os, &fb, &levs, frames, add)
        } else {
            mono
        }
    }

    /// `super::saw` over a stretch, like `wavetable_stretch`; the band-limited steps go into
    /// `steps` in the order the frame-by-frame code makes them.
    #[inline(always)]
    pub unsafe fn saw_stretch<const WIDE: bool>(os: &mut OscV, steps: &mut super::Steps, frames: usize, add: &mut [[f32; 2]; CONTROL]) -> f32 {
        let n = os.n;
        let want = (1u32 << n) - 1;
        let groups = n.div_ceil(4);
        let mut s = Lanes::load(os);
        let mut fb = [[0f32; 8]; CONTROL];
        let mut levs = [0f32; CONTROL];
        let mut mono = 0.0;
        for k in 0..frames {
            let pm = 0.0;
            let dpm = pm - os.pm_prev;
            os.pm_prev = pm;
            let lev = os.level;
            levs[k] = lev;
            steps.k = k as u32;
            let dv = _mm256_set1_pd(dpm);
            let d = [_mm256_add_pd(s.inc[0], dv), _mm256_add_pd(s.inc[1], dv)];
            let x = [_mm256_add_pd(s.e[0], d[0]), _mm256_add_pd(s.e[1], d[1])];
            if (within(x[0], 0.0, 2.0) | within(x[1], 0.0, 2.0) << 4) & want != want {
                s.store(os);
                if WIDE {
                    let row = &mut fb[k];
                    super::saw_each(os, steps, dpm, lev, |u, val, _| row[u] = val);
                } else {
                    let (al, ar, mo) = super::saw(os, steps, dpm, lev);
                    add[k] = [al * lev, ar * lev];
                    mono = mo;
                }
                s = Lanes::load(os);
            } else {
                let mut acc = _mm_setzero_ps();
                for c in 0..groups {
                    let lanes = (n - 4 * c).min(4);
                    let check = !(within(s.e[c], 0.0, 1.0) & within(x[c], 0.0, 1.0)) & ((1u32 << lanes) - 1);
                    if check != 0 {
                        let (mut ev, mut xv, mut dvv) = ([0f64; 4], [0f64; 4], [0f64; 4]);
                        _mm256_storeu_pd(ev.as_mut_ptr(), s.e[c]);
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
                                    steps.step(a, -2.0 * sgn, g[0] * lev, g[1] * lev);
                                }
                            }
                        }
                    }
                    let q = wrap2(x[c]);
                    s.e[c] = q;
                    s.inc[c] = _mm256_add_pd(s.inc[c], s.step[c]);
                    // 2 * (q as f32) - 1
                    let vals = _mm_sub_ps(_mm_mul_ps(_mm256_cvtpd_ps(q), _mm_set1_ps(2.0)), _mm_set1_ps(1.0));
                    if WIDE {
                        _mm_storeu_ps(fb[k].as_mut_ptr().add(4 * c), vals);
                    } else {
                        acc = sum(os, c, lanes, vals, acc);
                    }
                }
                if !WIDE {
                    let (al, ar, mo) = split(acc);
                    add[k] = [al * lev, ar * lev];
                    mono = mo;
                }
            }
            os.level += os.level_step;
            os.pos += os.pos_step;
            os.fm += os.fm_step;
            os.mipw += os.mipw_step;
        }
        s.store(os);
        if WIDE {
            sums(os, &fb, &levs, frames, add)
        } else {
            mono
        }
    }

    /// The sums of a stretch from each voice's value at each frame (`fb[k][u]`, voice u at frame
    /// k): for each frame, value times left gain and value times right gain of voices 0..n
    /// added one voice after another onto 0, times the frame's level (`levs`), into `add`.
    /// Returns the mono sum of the last frame. Each frame gets the operations of `sum`, `split`
    /// and the level, in the same order; the frames run eight at a time.
    #[inline(always)]
    unsafe fn sums(os: &OscV, fb: &[[f32; 8]; CONTROL], levs: &[f32; CONTROL], frames: usize, add: &mut [[f32; 2]; CONTROL]) -> f32 {
        let n = os.n;
        if frames == 0 {
            return 0.0;
        }
        // voice by voice: vb[u][k], from 4 x 4 transposes of fb
        let mut vb = [[0f32; CONTROL]; 8];
        for c in 0..n.div_ceil(4) {
            for b in 0..frames.div_ceil(4) {
                let r = |i: usize| _mm_loadu_ps(fb[4 * b + i].as_ptr().add(4 * c));
                let (r0, r1, r2, r3) = (r(0), r(1), r(2), r(3));
                let t0 = _mm_unpacklo_ps(r0, r1);
                let t1 = _mm_unpacklo_ps(r2, r3);
                let t2 = _mm_unpackhi_ps(r0, r1);
                let t3 = _mm_unpackhi_ps(r2, r3);
                _mm_storeu_ps(vb[4 * c].as_mut_ptr().add(4 * b), _mm_movelh_ps(t0, t1));
                _mm_storeu_ps(vb[4 * c + 1].as_mut_ptr().add(4 * b), _mm_movehl_ps(t1, t0));
                _mm_storeu_ps(vb[4 * c + 2].as_mut_ptr().add(4 * b), _mm_movelh_ps(t2, t3));
                _mm_storeu_ps(vb[4 * c + 3].as_mut_ptr().add(4 * b), _mm_movehl_ps(t3, t2));
            }
        }
        let out = add.as_mut_ptr() as *mut f32;
        for h in 0..frames.div_ceil(8) {
            let mut l = _mm256_setzero_ps();
            let mut r = _mm256_setzero_ps();
            for u in 0..n {
                let x = _mm256_loadu_ps(vb[u].as_ptr().add(8 * h));
                l = _mm256_add_ps(l, _mm256_mul_ps(x, _mm256_set1_ps(os.g[u][0])));
                r = _mm256_add_ps(r, _mm256_mul_ps(x, _mm256_set1_ps(os.g[u][1])));
            }
            let lv = _mm256_loadu_ps(levs.as_ptr().add(8 * h));
            l = _mm256_mul_ps(l, lv);
            r = _mm256_mul_ps(r, lv);
            // (l, r) pairs of the 8 frames; frames past `frames` are written but not used
            let lo = _mm256_unpacklo_ps(l, r);
            let hi = _mm256_unpackhi_ps(l, r);
            _mm256_storeu_ps(out.add(16 * h), _mm256_permute2f128_ps::<0x20>(lo, hi));
            _mm256_storeu_ps(out.add(16 * h + 8), _mm256_permute2f128_ps::<0x31>(lo, hi));
        }
        let last = &fb[frames - 1];
        let mut m = 0f32;
        for u in 0..n {
            m += last[u] * os.g[u][2];
        }
        m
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
