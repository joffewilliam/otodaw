//! Clipper and saturation. Both run their curve at 16 times 48 kHz (16x at 44.1 and 48 kHz, 8x at
//! 88.2 and 96 kHz, 4x at 192 kHz; linear-phase halfband stages, 100 dB) so the harmonics above
//! the band don't fold back: with 24 dB of drive on a 5 kHz sine, what folds below 20 kHz is
//! under -90 dBc. The stages' delay is the device's latency.
//!
//! Clipper (`clip`): `u = in * drive`; hard clip at the ceiling; `soft` blends in
//! `ceiling * tanh(u / ceiling)`; then `trim`. A clip has a corner, so its harmonics fall slowly
//! and oversampling alone leaves some folding. The curve is therefore computed in first-order
//! antiderivative form, `(F(u1) - F(u0)) / (u1 - u0)` with `F` the integral of the curve: the
//! curve applied to the straight line between two samples, averaged over it.
//!
//! The down-sampling filter rings on a clipped edge (it has to: a band-limited square wave passes
//! its own flat top), so the plain clipper passes its ceiling in true peak: by about 2 dB on a
//! clipped sine and by 4 to 5.5 dB on noise that is clipped hard (measured: 5.3 dB with 24 dB of
//! drive). With `true_peak`
//! on, the clipped signal goes through the engine's true-peak limiter (8x oversampled detector,
//! look-ahead) set to the ceiling, which takes the overshoot away: the true peak stays within
//! about 0.5 dB of the ceiling. Clipping an oversampled signal again does not do it: every pass
//! leaves a smaller overshoot of the same kind, and it takes many passes. The limiter adds its
//! delay to the latency; the latency is the same with the switch off (a plain delay stands in for
//! it), because a graph reads it once. Switching on first empties the limiter and fills its
//! look-ahead from the last frames, so the switch does not click.
//!
//! Saturation (`sat`): `curve` 0 is `tanh(u g) / g` (the Python `sat`), 1 a softer, tape-like
//! curve (arctangent) that also loses a little treble as the drive rises, 2 a tube-like asymmetric
//! curve that adds even harmonics (the DC it makes is removed). Each has gain 1 for small signals.
//! With `level_match` the output level follows the input level (slow RMS), as the Python `sat`
//! does; without it the effect is the Python `drive` (set `trim` to bring the level down).
//! A change of `curve` or `level_match` moves from the old sound to the new one over 8 ms.

use crate::biquad::OnePoleHp;
use crate::common::{db2a, flush, one_pole_coef, Bank, Core, Fade, Fx, PDef, Ring};
use crate::oversample::Oversampler;
use engine::device::{ProcessCtx, Tail};
use engine::limiter::Limiter;

/// The curves run at this many times 48 kHz.
const TIMES: usize = 16;
/// A change of a switch takes this long, ms.
const SWITCH_MS: f64 = 8.0;

// ----------------------------------------------------------------------------------- clipper

pub mod clip {
    pub const DRIVE: usize = 0;
    pub const TRIM: usize = 1;
    pub const SOFT: usize = 2;
    pub const CEILING: usize = 3;
    pub const TRUE_PEAK: usize = 4;
}

static CLIP_DEFS: [PDef; 5] = [
    PDef::new("drive", "dB", 0.0, 24.0, 0.0),
    PDef::new("trim", "dB", -24.0, 0.0, 0.0),
    PDef::new("soft", "frac", 0.0, 1.0, 0.0),
    PDef::new("ceiling", "dB", -24.0, 0.0, -0.1),
    // 0 off, 1 on
    PDef::new("true_peak", "", 0.0, 1.0, 0.0).stepped(2),
];

/// The clip curve at `u` (after the drive): ceiling `c`, soft share `s`.
#[inline(always)]
fn clip_curve(u: f64, c: f64, s: f64) -> f64 {
    let hard = u.clamp(-c, c);
    if s <= 0.0 {
        hard
    } else {
        (1.0 - s) * hard + s * c * (u / c).tanh()
    }
}

/// `ln(cosh(v))`, without overflow.
#[inline(always)]
fn ln_cosh(v: f64) -> f64 {
    let a = v.abs();
    a + (-2.0 * a).exp().ln_1p() - std::f64::consts::LN_2
}

/// The integral of `clip_curve` from 0 to `u`.
#[inline(always)]
fn clip_integral(u: f64, c: f64, s: f64) -> f64 {
    let a = u.abs();
    let hard = if a <= c { 0.5 * u * u } else { c * a - 0.5 * c * c };
    if s <= 0.0 {
        hard
    } else {
        (1.0 - s) * hard + s * c * c * ln_cosh(u / c)
    }
}

/// The clip curve in first-order antiderivative form, one channel.
#[derive(Clone, Copy)]
struct ClipAdaa {
    u: f64,
    f: f64,
    c: f64,
    s: f64,
}

impl ClipAdaa {
    const NEW: ClipAdaa = ClipAdaa { u: 0.0, f: 0.0, c: -1.0, s: -1.0 };
    #[inline(always)]
    fn run(&mut self, x: f32, g: f32, c: f32, s: f32) -> f32 {
        let (c, s) = (c as f64, s as f64);
        let u = x as f64 * g as f64;
        if c != self.c || s != self.s {
            // the last sample's integral, on the curve as it is now
            self.f = clip_integral(self.u, c, s);
            self.c = c;
            self.s = s;
        }
        let f = clip_integral(u, c, s);
        let d = u - self.u;
        // two samples too close for the quotient: the curve at their middle (the same value in the limit)
        let y = if d.abs() > 1e-6 * c { (f - self.f) / d } else { clip_curve(0.5 * (u + self.u), c, s) };
        self.u = u;
        self.f = f;
        y as f32
    }
}

pub struct ClipCore {
    os: Option<Oversampler>,
    factor: usize,
    adaa: [ClipAdaa; 2],
    /// The true-peak limiter (fixed 0 dBTP ceiling: the signal goes in divided by the ceiling).
    lim: Option<Limiter>,
    /// The clipped signal, kept for the delay that stands in for the limiter and for filling its
    /// look-ahead when the mode is switched on.
    hist: [Ring; 2],
    /// Delay of the limiter, frames.
    lat_extra: usize,
    /// Frames of silence that bring the limiter's gain back to 1 (6 release time constants).
    flush: usize,
    tp_on: bool,
    max_block: usize,
    // per-frame parameter tracks for the high-rate loop
    g: Vec<f32>,
    c: Vec<f32>,
    s: Vec<f32>,
    t: Vec<f32>,
}

impl Core for ClipCore {
    const NAME: &'static str = "Clipper";
    const TAG: [u8; 4] = *b"DCLP";
    fn defs() -> &'static [PDef] {
        &CLIP_DEFS
    }
    fn create() -> Self {
        ClipCore {
            os: None,
            factor: 1,
            adaa: [ClipAdaa::NEW; 2],
            lim: None,
            hist: [Ring::new(16), Ring::new(16)],
            lat_extra: 0,
            flush: 0,
            tp_on: false,
            max_block: 0,
            g: vec![],
            c: vec![],
            s: vec![],
            t: vec![],
        }
    }
    fn prepare(&mut self, sr: f64, max_block: usize, _bank: &Bank) {
        self.factor = Oversampler::factor_for(TIMES, sr);
        self.os = Some(Oversampler::for_adaa(self.factor, sr, max_block));
        let lim = Limiter::new(sr.round() as u32, 0.0);
        self.lat_extra = lim.latency();
        self.lim = Some(lim);
        self.flush = (6.0 * 0.060 * sr) as usize;
        self.hist = [Ring::new(self.lat_extra + 64), Ring::new(self.lat_extra + 64)];
        self.tp_on = false;
        self.max_block = max_block;
        self.g = vec![1.0; max_block];
        self.c = vec![1.0; max_block];
        self.s = vec![0.0; max_block];
        self.t = vec![1.0; max_block];
    }
    fn latency(&self, _bank: &Bank) -> u32 {
        self.os.as_ref().map_or(0, |o| o.latency().round() as u32) + self.lat_extra as u32
    }
    fn tail(&self, bank: &Bank) -> Tail {
        Tail::Frames(self.latency(bank) as u64)
    }
    fn reset(&mut self) {
        if let Some(o) = &mut self.os {
            o.reset();
        }
        self.adaa = [ClipAdaa::NEW; 2];
        if let Some(l) = &mut self.lim {
            // the engine's limiter has no reset: silence through it, as the limiter effect does
            for _ in 0..(2 * self.lat_extra + self.flush) {
                l.process(0.0, 0.0);
            }
        }
        self.hist[0].clear();
        self.hist[1].clear();
        self.tp_on = false;
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        let Some(os) = self.os.as_mut() else { return };
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        let mut start = 0;
        while start < ctx.frames {
            let n = (ctx.frames - start).min(self.max_block);
            for k in 0..n {
                bank.frame(start + k, &mut blk);
                self.g[k] = db2a(bank.get(clip::DRIVE));
                self.c[k] = db2a(bank.get(clip::CEILING));
                self.s[k] = bank.get(clip::SOFT);
                self.t[k] = db2a(bank.get(clip::TRIM));
            }
            bank.clean();
            let tp = bank.get(clip::TRUE_PEAK) >= 0.5;
            if tp && !self.tp_on {
                if let Some(lim) = self.lim.as_mut() {
                    // Switched on: empty the limiter (silence), then fill its look-ahead with the
                    // last frames that went out, so what comes out next is the signal already on
                    // its way and no break.
                    for _ in 0..(self.lat_extra + self.flush) {
                        lim.process(0.0, 0.0);
                    }
                    let cc = self.c[0];
                    for age in (0..self.lat_extra).rev() {
                        lim.process(self.hist[0].tap(age) / cc, self.hist[1].tap(age) / cc);
                    }
                }
            }
            self.tp_on = tp;
            let (l, r) = (&mut ol[start..start + n], &mut or[start..start + n]);
            l.copy_from_slice(&il[start..start + n]);
            r.copy_from_slice(&ir[start..start + n]);
            let (g, c, s) = (&self.g, &self.c, &self.s);
            let f = self.factor;
            let [al, ar] = &mut self.adaa;
            os.process(l, r, |a, b| {
                for (j, (x, y)) in a.iter_mut().zip(b.iter_mut()).enumerate() {
                    let k = j / f;
                    *x = al.run(*x, g[k], c[k], s[k]);
                    *y = ar.run(*y, g[k], c[k], s[k]);
                }
            });
            // The ceiling holds in the oversampled signal. The down-sampling filter rings on a
            // clipped edge, so the plain clipper passes the ceiling in true peak (see the module
            // text); a hard clip on the output would fold that back as aliasing. With `true_peak`
            // on, the true-peak limiter takes the overshoot away; with it off a delay of the same
            // length keeps the latency.
            for k in 0..n {
                self.hist[0].push(l[k]);
                self.hist[1].push(r[k]);
                match (tp, self.lim.as_mut()) {
                    (true, Some(lim)) => {
                        let c = self.c[k];
                        let (a, b) = lim.process(l[k] / c, r[k] / c);
                        l[k] = a * c;
                        r[k] = b * c;
                    }
                    _ => {
                        l[k] = self.hist[0].tap(self.lat_extra);
                        r[k] = self.hist[1].tap(self.lat_extra);
                    }
                }
            }
            for k in 0..n {
                l[k] *= self.t[k];
                r[k] *= self.t[k];
            }
            start += n;
        }
    }
}

pub type Clipper = Fx<ClipCore>;

// ------------------------------------------------------------------------------- saturation

pub mod sat {
    pub const DRIVE: usize = 0;
    pub const MIX: usize = 1;
    pub const CURVE: usize = 2;
    pub const LEVEL_MATCH: usize = 3;
    pub const TRIM: usize = 4;
}

static SAT_DEFS: [PDef; 5] = [
    PDef::new("drive", "dB", 0.0, 24.0, 6.0),
    PDef::new("mix", "frac", 0.0, 1.0, 1.0),
    // 0 tanh, 1 tape, 2 tube
    PDef::new("curve", "choice", 0.0, 2.0, 0.0).stepped(3),
    PDef::new("level_match", "", 0.0, 1.0, 1.0).stepped(2),
    PDef::new("trim", "dB", -24.0, 0.0, 0.0),
];

/// The level followers of `level_match` read no sample as larger than this (+18 dBFS). One wild
/// sample (a glitch of 80 dB over full scale, which the input guard lets through as 10000) would
/// otherwise sit in the 300 ms average for seconds: the curve holds the output down, so the
/// output's average never sees it, and the gain stayed at its limit of 8 until it had decayed.
pub(crate) const MATCH_MAX: f32 = 8.0;

pub struct SatCore {
    os: Option<Oversampler>,
    factor: usize,
    max_block: usize,
    sr: f64,
    g: Vec<f32>,
    mix: Vec<f32>,
    trim: Vec<f32>,
    /// The curve in use, the one it is fading from, and the weight of the one in use.
    cv: Vec<u8>,
    cv_old: Vec<u8>,
    cv_t: Vec<f32>,
    /// The share of the level-matched sound, 0 to 1.
    mw: Vec<f32>,
    curve: u8,
    curve_old: u8,
    curve_fade: Fade,
    match_w: f32,
    fade_len: u32,
    /// No frame yet since a reset: the switches start where they are set.
    fresh: bool,
    // dry path delayed by the latency, level match followers, tape treble, tube DC
    dry: [Ring; 2],
    lat: usize,
    px: f32,
    py: f32,
    gm: f32,
    pc: f32,
    lp: [f32; 2],
    dc: [OnePoleHp; 2],
}

const HALF_PI: f32 = std::f32::consts::FRAC_PI_2;
const TUBE_BIAS: f32 = 0.35;

/// The curve at `u` (after the drive). Every curve has slope 1 at zero, so the curve divided by
/// the drive has gain 1 for small signals.
#[inline(always)]
fn sat_curve(u: f32, curve: u8) -> f32 {
    match curve {
        1 => (1.0 / HALF_PI) * (HALF_PI * u).atan(),
        2 => {
            let sech2 = 1.0 - TUBE_BIAS.tanh().powi(2);
            ((u + TUBE_BIAS).tanh() - TUBE_BIAS.tanh()) / sech2
        }
        _ => u.tanh(),
    }
}

impl Core for SatCore {
    const NAME: &'static str = "Saturation";
    const TAG: [u8; 4] = *b"DSAT";
    fn defs() -> &'static [PDef] {
        &SAT_DEFS
    }
    fn create() -> Self {
        SatCore {
            os: None,
            factor: 1,
            max_block: 0,
            sr: 48000.0,
            g: vec![],
            mix: vec![],
            trim: vec![],
            cv: vec![],
            cv_old: vec![],
            cv_t: vec![],
            mw: vec![],
            curve: 0,
            curve_old: 0,
            curve_fade: Fade::default(),
            match_w: 1.0,
            fade_len: 384,
            fresh: true,
            dry: [Ring::new(8), Ring::new(8)],
            lat: 0,
            px: 0.0,
            py: 0.0,
            gm: 1.0,
            pc: 0.0,
            lp: [0.0; 2],
            dc: [OnePoleHp::default(); 2],
        }
    }
    fn prepare(&mut self, sr: f64, max_block: usize, _bank: &Bank) {
        self.factor = Oversampler::factor_for(TIMES, sr);
        let os = Oversampler::new(self.factor, sr, max_block);
        self.lat = os.latency().round() as usize;
        self.os = Some(os);
        self.max_block = max_block;
        self.sr = sr;
        self.g = vec![1.0; max_block];
        self.mix = vec![1.0; max_block];
        self.trim = vec![1.0; max_block];
        self.cv = vec![0; max_block];
        self.cv_old = vec![0; max_block];
        self.cv_t = vec![1.0; max_block];
        self.mw = vec![1.0; max_block];
        self.fade_len = ((SWITCH_MS * 0.001 * sr).round() as u32).max(1);
        self.dry = [Ring::new(self.lat + 4), Ring::new(self.lat + 4)];
        self.pc = one_pole_coef(300.0, sr);
        for d in self.dc.iter_mut() {
            d.set(10.0, sr);
        }
    }
    fn latency(&self, _bank: &Bank) -> u32 {
        self.lat as u32
    }
    fn tail(&self, _bank: &Bank) -> Tail {
        Tail::Frames(self.lat as u64)
    }
    fn reset(&mut self) {
        if let Some(o) = &mut self.os {
            o.reset();
        }
        self.dry[0].clear();
        self.dry[1].clear();
        self.px = 0.0;
        self.py = 0.0;
        self.gm = 1.0;
        self.lp = [0.0; 2];
        for d in self.dc.iter_mut() {
            d.clear();
        }
        self.curve_fade.stop();
        self.fresh = true;
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        let Some(os) = self.os.as_mut() else { return };
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        let mut start = 0;
        while start < ctx.frames {
            let n = (ctx.frames - start).min(self.max_block);
            for k in 0..n {
                bank.frame(start + k, &mut blk);
                self.g[k] = db2a(bank.get(sat::DRIVE));
                self.mix[k] = bank.get(sat::MIX);
                self.trim[k] = db2a(bank.get(sat::TRIM));
                let want = bank.get(sat::CURVE).round() as u8;
                let want_m = if bank.get(sat::LEVEL_MATCH) >= 0.5 { 1.0 } else { 0.0 };
                if self.fresh {
                    self.fresh = false;
                    self.curve = want;
                    self.match_w = want_m;
                } else if want != self.curve && !self.curve_fade.active() {
                    // both curves run until the new one has faded in; a further change waits
                    self.curve_old = self.curve;
                    self.curve = want;
                    self.curve_fade.start(self.fade_len);
                }
                let fading = self.curve_fade.active();
                self.cv[k] = self.curve;
                self.cv_t[k] = self.curve_fade.step();
                self.cv_old[k] = if fading { self.curve_old } else { self.curve };
                let step = 1.0 / self.fade_len as f32;
                self.match_w += (want_m - self.match_w).clamp(-step, step);
                self.mw[k] = self.match_w;
            }
            bank.clean();
            let (l, r) = (&mut ol[start..start + n], &mut or[start..start + n]);
            l.copy_from_slice(&il[start..start + n]);
            r.copy_from_slice(&ir[start..start + n]);
            let (g, cv, co, ct) = (&self.g, &self.cv, &self.cv_old, &self.cv_t);
            let f = self.factor;
            os.process(l, r, |a, b| {
                for (j, (x, y)) in a.iter_mut().zip(b.iter_mut()).enumerate() {
                    let k = j / f;
                    let (ul, ur) = (*x * g[k], *y * g[k]);
                    let (mut yl, mut yr) = (sat_curve(ul, cv[k]), sat_curve(ur, cv[k]));
                    if co[k] != cv[k] {
                        let t = ct[k];
                        yl = sat_curve(ul, co[k]) * (1.0 - t) + yl * t;
                        yr = sat_curve(ur, co[k]) * (1.0 - t) + yr * t;
                    }
                    *x = yl;
                    *y = yr;
                }
            });
            // per-frame tail: curve-specific filtering, level match, mix, trim
            for k in 0..n {
                let i = start + k;
                let (xl, xr) = (il[i], ir[i]);
                self.dry[0].push(xl);
                self.dry[1].push(xr);
                let (dl, dr) = (self.dry[0].tap(self.lat), self.dry[1].tap(self.lat));
                let (cur, old, t) = (self.cv[k], self.cv_old[k], self.cv_t[k]);
                let (mut yl, mut yr) = (l[k], r[k]);
                // tape: the treble falls from 20 kHz as the drive goes up. While the tape curve is
                // not in use its filter follows the signal, so it comes in without a jump
                if cur == 1 || old == 1 {
                    let drive_lin = self.g[k];
                    let fc = (20000.0 / (1.0 + 0.25 * (drive_lin - 1.0))).clamp(3000.0, 20000.0) as f64;
                    let a = (1.0 - (-2.0 * std::f64::consts::PI * fc / self.sr).exp()) as f32;
                    self.lp[0] = flush(self.lp[0] + (yl - self.lp[0]) * a);
                    self.lp[1] = flush(self.lp[1] + (yr - self.lp[1]) * a);
                } else {
                    self.lp = [yl, yr];
                }
                // tube: the DC the curve makes is removed (the filter runs all the time, so it is
                // settled when the curve comes in)
                let hp = [self.dc[0].run(yl), self.dc[1].run(yr)];
                let pick = |curve: u8, plain: f32, lp: f32, hp: f32| match curve {
                    1 => lp,
                    2 => hp,
                    _ => plain,
                };
                let (nl, nr) = (pick(cur, yl, self.lp[0], hp[0]), pick(cur, yr, self.lp[1], hp[1]));
                if old != cur {
                    yl = pick(old, yl, self.lp[0], hp[0]) * (1.0 - t) + nl * t;
                    yr = pick(old, yr, self.lp[1], hp[1]) * (1.0 - t) + nr * t;
                } else {
                    yl = nl;
                    yr = nr;
                }
                // level match: the curve over the drive has gain 1 for small signals; then follow
                // the input (delayed like the output) and output power, and hold the gain while
                // the input is quiet. The followers run with the switch off too, so the gain is
                // right when it comes on.
                let inv_g = 1.0 / self.g[k];
                let (ml, mr) = (yl * inv_g, yr * inv_g);
                let cap = |v: f32| v.clamp(-MATCH_MAX, MATCH_MAX);
                let (cl, cr, el, er) = (cap(dl), cap(dr), cap(ml), cap(mr));
                self.px += (0.5 * (cl * cl + cr * cr) - self.px) * self.pc;
                self.py += (0.5 * (el * el + er * er) - self.py) * self.pc;
                self.px = flush(self.px);
                self.py = flush(self.py);
                let (ex, ey) = (self.px.sqrt(), self.py.sqrt());
                if ex >= 1e-5 {
                    self.gm = if ey > 1e-7 { (ex / ey).clamp(0.0, 8.0) } else { 1.0 };
                }
                let w = self.mw[k];
                if w >= 1.0 {
                    yl = ml * self.gm;
                    yr = mr * self.gm;
                } else if w > 0.0 {
                    yl += (ml * self.gm - yl) * w;
                    yr += (mr * self.gm - yr) * w;
                }
                let (m, t) = (self.mix[k], self.trim[k]);
                l[k] = (dl + (yl - dl) * m) * t;
                r[k] = (dr + (yr - dr) * m) * t;
            }
            start += n;
        }
    }
}

pub type Saturation = Fx<SatCore>;
