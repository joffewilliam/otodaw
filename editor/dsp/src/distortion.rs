//! Clipper and saturation. Both run their curve at a higher rate (4x and 2x, linear-phase
//! halfband stages) so the harmonics above the band don't fold back; the stages' delay is the
//! device's latency.
//!
//! Clipper (`clip`): `u = in * drive`; hard clip at the ceiling; `soft` blends in
//! `ceiling * tanh(u / ceiling)`; then `trim`.
//!
//! The down-sampling filter rings on a clipped edge, so the plain clipper can pass its ceiling by up
//! to about 3 dB in true peak on dense clipping (about 1 dB on a clipped sine). With `true_peak`
//! on, the clipped signal goes through the engine's true-peak limiter (8x oversampled detector,
//! look-ahead) set to the ceiling, which takes the overshoot away: the true peak never passes the
//! ceiling. Clipping an oversampled signal again does not do it: every pass leaves a smaller
//! overshoot of the same kind, and it takes many passes. The limiter adds its delay to the
//! latency; the latency is the same with the switch off (a plain delay stands in for it), because
//! a graph reads it once. Switching on first empties the limiter and fills its look-ahead from the
//! last frames, so the switch does not click.
//!
//! Saturation (`sat`): `curve` 0 is `tanh(u g) / g` (the Python `sat`), 1 a softer, tape-like
//! curve (arctangent) that also loses a little treble as the drive rises, 2 a tube-like asymmetric
//! curve that adds even harmonics (the DC it makes is removed). Each has gain 1 for small signals.
//! With `level_match` the output level follows the input level (slow RMS), as the Python `sat`
//! does; without it the effect is the Python `drive` (set `trim` to bring the level down).

use crate::biquad::OnePoleHp;
use crate::common::{db2a, flush, one_pole_coef, Bank, Core, Fx, PDef, Ring};
use crate::oversample::Oversampler;
use engine::device::{ProcessCtx, Tail};
use engine::limiter::Limiter;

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

pub struct ClipCore {
    os: Option<Oversampler>,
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

#[inline(always)]
fn clip_shape(u: f32, g: f32, c: f32, s: f32) -> f32 {
    let u = u * g;
    let hard = u.clamp(-c, c);
    if s <= 0.0 {
        hard
    } else {
        (1.0 - s) * hard + s * c * (u / c).tanh()
    }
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
        self.os = Some(Oversampler::new(4, sr, max_block));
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
            os.process(l, r, |a, b| {
                for (j, (x, y)) in a.iter_mut().zip(b.iter_mut()).enumerate() {
                    let k = j / 4;
                    *x = clip_shape(*x, g[k], c[k], s[k]);
                    *y = clip_shape(*y, g[k], c[k], s[k]);
                }
            });
            // The ceiling holds in the oversampled signal. The down-sampling filter rings a little
            // on a clipped edge, so the plain clipper can pass the ceiling by up to about 1.1 dB;
            // a hard clip on the output would fold that back as aliasing. With `true_peak` on, the
            // true-peak limiter takes the overshoot away; with it off a delay of the same length
            // keeps the latency.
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

pub struct SatCore {
    os: Option<Oversampler>,
    max_block: usize,
    sr: f64,
    g: Vec<f32>,
    curve: Vec<u8>,
    mix: Vec<f32>,
    trim: Vec<f32>,
    matched: Vec<bool>,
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

#[inline(always)]
fn sat_shape(x: f32, g: f32, curve: u8, norm: bool) -> f32 {
    // every curve has slope 1 at zero, so `1 / g` (norm) gives the small-signal gain 1
    let y = match curve {
        1 => (1.0 / HALF_PI) * (HALF_PI * x * g).atan(),
        2 => {
            let sech2 = 1.0 - TUBE_BIAS.tanh().powi(2);
            ((x * g + TUBE_BIAS).tanh() - TUBE_BIAS.tanh()) / sech2
        }
        _ => (x * g).tanh(),
    };
    if norm {
        y / g
    } else {
        y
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
            max_block: 0,
            sr: 48000.0,
            g: vec![],
            curve: vec![],
            mix: vec![],
            trim: vec![],
            matched: vec![],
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
        let os = Oversampler::new(2, sr, max_block);
        self.lat = os.latency().round() as usize;
        self.os = Some(os);
        self.max_block = max_block;
        self.sr = sr;
        self.g = vec![1.0; max_block];
        self.curve = vec![0; max_block];
        self.mix = vec![1.0; max_block];
        self.trim = vec![1.0; max_block];
        self.matched = vec![true; max_block];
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
                self.curve[k] = bank.get(sat::CURVE).round() as u8;
                self.mix[k] = bank.get(sat::MIX);
                self.trim[k] = db2a(bank.get(sat::TRIM));
                self.matched[k] = bank.get(sat::LEVEL_MATCH) >= 0.5;
            }
            bank.clean();
            let (l, r) = (&mut ol[start..start + n], &mut or[start..start + n]);
            l.copy_from_slice(&il[start..start + n]);
            r.copy_from_slice(&ir[start..start + n]);
            let (g, cv, mt) = (&self.g, &self.curve, &self.matched);
            os.process(l, r, |a, b| {
                for (j, (x, y)) in a.iter_mut().zip(b.iter_mut()).enumerate() {
                    let k = j / 2;
                    *x = sat_shape(*x, g[k], cv[k], mt[k]);
                    *y = sat_shape(*y, g[k], cv[k], mt[k]);
                }
            });
            // per-frame tail: curve-specific filtering, level match, mix, trim
            for k in 0..n {
                let i = start + k;
                let (xl, xr) = (il[i], ir[i]);
                self.dry[0].push(xl);
                self.dry[1].push(xr);
                let (dl, dr) = (self.dry[0].tap(self.lat), self.dry[1].tap(self.lat));
                let (mut yl, mut yr) = (l[k], r[k]);
                match self.curve[k] {
                    1 => {
                        // tape: the treble falls from 20 kHz as the drive goes up
                        let drive_lin = self.g[k];
                        let fc = (20000.0 / (1.0 + 0.25 * (drive_lin - 1.0))).clamp(3000.0, 20000.0) as f64;
                        let a = (1.0 - (-2.0 * std::f64::consts::PI * fc / self.sr).exp()) as f32;
                        self.lp[0] += (yl - self.lp[0]) * a;
                        self.lp[1] += (yr - self.lp[1]) * a;
                        self.lp[0] = flush(self.lp[0]);
                        self.lp[1] = flush(self.lp[1]);
                        yl = self.lp[0];
                        yr = self.lp[1];
                    }
                    2 => {
                        yl = self.dc[0].run(yl);
                        yr = self.dc[1].run(yr);
                    }
                    _ => {}
                }
                if self.matched[k] {
                    // follow the input (delayed like the output) and output power; hold the gain while the input is quiet
                    self.px += (0.5 * (dl * dl + dr * dr) - self.px) * self.pc;
                    self.py += (0.5 * (yl * yl + yr * yr) - self.py) * self.pc;
                    self.px = flush(self.px);
                    self.py = flush(self.py);
                    let (ex, ey) = (self.px.sqrt(), self.py.sqrt());
                    if ex >= 1e-5 {
                        self.gm = if ey > 1e-7 { (ex / ey).clamp(0.0, 8.0) } else { 1.0 };
                    }
                    yl *= self.gm;
                    yr *= self.gm;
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
