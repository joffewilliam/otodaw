//! Compressor and gate.
//!
//! Compressor: feed-forward, stereo-linked. The detector reads the key (the sidechain input when
//! the graph connects one, else the input) as peak or RMS; the static curve has a quadratic soft
//! knee (the Python `comp` formula); the gain reduction in dB moves with an attack when it grows
//! and a release when it falls (one-pole, the time is the time constant: 63% of the way).
//! An optional look-ahead delays the audio so the gain reduction is ready before the peak; it
//! costs that much latency. A change of look-ahead moves from the old delay to the new one over
//! 8 ms (a cross-fade of the two), so it does not click. The gate does the same.
//!
//! The peak detector is the Python one: the peak of 32 frames (Python reads the peak of each
//! 32-frame block), held for those 32 frames, in a window that ends 16 frames before the newest
//! key frame (no more than the look-ahead, so the window never ends before the frame it is
//! applied to). Like Python, the compressor starts at the gain reduction of its first frames
//! rather than at none: until the look-ahead has filled after a reset, the gain reduction follows
//! the curve at once. A 1 ms exponential peak follower and a start at no gain reduction read
//! about 1 dB lower than Python, which made a 10:1 setting +0.84 dB louder.

use crate::biquad::{rbj, Coef, Kind, State};
use crate::common::{a2db, db2a, flush, one_pole_coef, Bank, Core, Fx, PDef, Ring, TapFade};
use engine::device::{ProcessCtx, Tail};

// ---------------------------------------------------------------------------------- compressor

pub mod comp {
    pub const THRESHOLD: usize = 0;
    pub const RATIO: usize = 1;
    pub const ATTACK: usize = 2;
    pub const RELEASE: usize = 3;
    pub const KNEE: usize = 4;
    pub const MAKEUP: usize = 5;
    pub const MIX: usize = 6;
    pub const DETECT: usize = 7;
    pub const LOOKAHEAD: usize = 8;
    pub const SC_HP: usize = 9;
}

static COMP_DEFS: [PDef; 10] = [
    PDef::new("threshold", "dB", -60.0, 0.0, -18.0),
    PDef::new("ratio", "x", 1.0, 20.0, 4.0),
    PDef::new("attack", "ms", 0.1, 200.0, 5.0).log(),
    PDef::new("release", "ms", 5.0, 2000.0, 100.0).log(),
    PDef::new("knee", "dB", 0.0, 24.0, 6.0),
    PDef::new("makeup", "dB", -24.0, 3.0, 0.0),
    PDef::new("mix", "frac", 0.0, 1.0, 1.0),
    // 0 peak, 1 RMS
    PDef::new("detect", "choice", 0.0, 1.0, 0.0).stepped(2),
    // whole milliseconds of look-ahead, which is also the latency. 1 ms by default: the Python compressor reads each 32-sample block before it applies the gain, about the same look-ahead
    PDef::new("lookahead", "ms", 0.0, 10.0, 1.0).stepped(11),
    PDef::new("sc_hp", "Hz", 20.0, 1000.0, 20.0).log(),
];

/// A change of look-ahead takes this long, ms.
const LOOKAHEAD_SWITCH_MS: f64 = 8.0;

/// Frames in the peak window (the block of the Python compressor)
const PK_LEN: usize = 32;
/// Frames the peak window ends before the newest key frame (at most the look-ahead)
const PK_LAG: usize = 16;

/// The static curve: the gain change in dB (zero or negative) for a level `over` dB above the
/// threshold.
pub fn comp_curve(over: f32, ratio: f32, knee: f32) -> f32 {
    let slope = 1.0 / ratio - 1.0;
    if 2.0 * over < -knee {
        0.0
    } else if 2.0 * over.abs() <= knee {
        slope * (over + knee * 0.5).powi(2) / (2.0 * knee.max(1e-6))
    } else {
        slope * over
    }
}

pub struct CompCore {
    sr: f64,
    dl: Ring,
    dr: Ring,
    gr_db: f32,
    aa: f32,
    ar: f32,
    rms_p: f32,
    rms_c: f32,
    /// The peak of each key frame (both channels), for the 32-frame peak
    kpk: Ring,
    /// Frames processed since the last reset, counted up to the look-ahead plus one
    fresh: usize,
    hp: Coef,
    hp_on: bool,
    hp_st: [State; 2],
    /// The audio delay (the look-ahead) and its cross-fade on a change.
    tap: TapFade,
    tap_set: bool,
    fade_len: u32,
}

impl Core for CompCore {
    const NAME: &'static str = "Compressor";
    const TAG: [u8; 4] = *b"DCMP";
    const SIDECHAIN: bool = true;
    fn defs() -> &'static [PDef] {
        &COMP_DEFS
    }
    fn create() -> Self {
        CompCore {
            sr: 48000.0,
            dl: Ring::new(16),
            dr: Ring::new(16),
            gr_db: 0.0,
            aa: 0.0,
            ar: 0.0,
            rms_p: 0.0,
            rms_c: 0.0,
            kpk: Ring::new(PK_LEN + PK_LAG),
            fresh: 0,
            hp: Coef::THRU,
            hp_on: false,
            hp_st: [State::default(); 2],
            tap: TapFade::default(),
            tap_set: false,
            fade_len: 384,
        }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        self.sr = sr;
        let n = (sr * 0.011) as usize + 8;
        self.dl = Ring::new(n);
        self.dr = Ring::new(n);
        self.rms_c = one_pole_coef(10.0, sr);
        self.fade_len = ((LOOKAHEAD_SWITCH_MS * 0.001 * sr).round() as u32).max(1);
        self.tap_set = false;
    }
    fn latency(&self, bank: &Bank) -> u32 {
        (bank.target(comp::LOOKAHEAD) * 0.001 * self.sr).round() as u32
    }
    fn tail(&self, bank: &Bank) -> Tail {
        Tail::Frames(self.latency(bank) as u64)
    }
    fn reset(&mut self) {
        self.dl.clear();
        self.dr.clear();
        self.gr_db = 0.0;
        self.rms_p = 0.0;
        self.kpk.clear();
        self.fresh = 0;
        self.hp_st = [State::default(); 2];
        self.tap_set = false;
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        let sc = ctx.sidechain;
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            if bank.dirty_any() {
                if bank.is_dirty(comp::ATTACK) {
                    self.aa = (-1.0 / (self.sr * bank.get(comp::ATTACK) as f64 * 0.001)).exp() as f32;
                }
                if bank.is_dirty(comp::RELEASE) {
                    self.ar = (-1.0 / (self.sr * bank.get(comp::RELEASE) as f64 * 0.001)).exp() as f32;
                }
                if bank.is_dirty(comp::SC_HP) {
                    let f = bank.get(comp::SC_HP) as f64;
                    self.hp_on = f > 20.5;
                    self.hp = rbj(Kind::HighPass, f, 0.0, 0.7071, self.sr);
                }
                bank.clean();
            }
            let (xl, xr) = (il[i], ir[i]);
            let (mut kl, mut kr) = match sc {
                Some([sl, sr]) => (sl[i], sr[i]),
                None => (xl, xr),
            };
            if self.hp_on {
                kl = self.hp_st[0].run(&self.hp, kl as f64) as f32;
                kr = self.hp_st[1].run(&self.hp, kr as f64) as f32;
            }
            let la = (bank.target(comp::LOOKAHEAD) * 0.001 * self.sr).round() as usize;
            // the key peak is pushed for both detectors, so a change of detector finds it filled
            self.kpk.push(kl.abs().max(kr.abs()));
            let lvl = if bank.get(comp::DETECT) < 0.5 {
                let lag = la.min(PK_LAG);
                let mut m = 0.0f32;
                for d in lag..lag + PK_LEN {
                    m = m.max(self.kpk.tap(d));
                }
                m
            } else {
                self.rms_p += (0.5 * (kl * kl + kr * kr) - self.rms_p) * self.rms_c;
                self.rms_p = flush(self.rms_p);
                self.rms_p.sqrt()
            };
            let over = a2db(lvl) - bank.get(comp::THRESHOLD);
            let t = comp_curve(over, bank.get(comp::RATIO), bank.get(comp::KNEE));
            // gain reduction in dB: t is zero or negative; the attack applies as it grows
            if self.fresh <= la {
                // after a reset, until the first audio frame is out: start at the curve
                self.gr_db = self.gr_db.min(t);
                self.fresh += 1;
            } else {
                let c = if t < self.gr_db { self.aa } else { self.ar };
                self.gr_db = c * self.gr_db + (1.0 - c) * t;
            }
            self.gr_db = flush(self.gr_db);
            let g = db2a(self.gr_db + bank.get(comp::MAKEUP));
            // the audio, delayed by the look-ahead (cross-faded to a new look-ahead)
            if !self.tap_set {
                self.tap.snap(la);
                self.tap_set = true;
            }
            self.tap.want(la, self.fade_len);
            let tw = self.tap.step();
            self.dl.push(xl);
            self.dr.push(xr);
            let (dl, dr) = (self.tap.read(&self.dl, tw), self.tap.read(&self.dr, tw));
            let mix = bank.get(comp::MIX);
            if mix >= 1.0 {
                ol[i] = dl * g;
                or[i] = dr * g;
            } else {
                ol[i] = dl + (dl * g - dl) * mix;
                or[i] = dr + (dr * g - dr) * mix;
            }
        }
    }
}

pub type Compressor = Fx<CompCore>;

// --------------------------------------------------------------------------------------- gate

pub mod gate {
    pub const THRESHOLD: usize = 0;
    pub const ATTACK: usize = 1;
    pub const HOLD: usize = 2;
    pub const RELEASE: usize = 3;
    pub const FLOOR: usize = 4;
    pub const HYSTERESIS: usize = 5;
    pub const LOOKAHEAD: usize = 6;
    pub const SC_HP: usize = 7;
}

static GATE_DEFS: [PDef; 8] = [
    PDef::new("threshold", "dB", -80.0, 0.0, -40.0),
    PDef::new("attack", "ms", 0.1, 50.0, 0.5).log(),
    PDef::new("hold", "ms", 0.0, 500.0, 10.0).smooth(0.0),
    PDef::new("release", "ms", 1.0, 1000.0, 50.0).log(),
    PDef::new("floor", "dB", -80.0, 0.0, -80.0),
    PDef::new("hysteresis", "dB", 0.0, 12.0, 3.0),
    PDef::new("lookahead", "ms", 0.0, 10.0, 1.0).stepped(11),
    PDef::new("sc_hp", "Hz", 20.0, 1000.0, 20.0).log(),
];

pub struct GateCore {
    sr: f64,
    dl: Ring,
    dr: Ring,
    env: f32,
    env_r: f32,
    open: bool,
    hold_left: u32,
    g: f32,
    ca: f32,
    cr: f32,
    hp: Coef,
    hp_on: bool,
    hp_st: [State; 2],
    tap: TapFade,
    tap_set: bool,
    fade_len: u32,
}

impl Core for GateCore {
    const NAME: &'static str = "Gate";
    const TAG: [u8; 4] = *b"DGAT";
    const SIDECHAIN: bool = true;
    fn defs() -> &'static [PDef] {
        &GATE_DEFS
    }
    fn create() -> Self {
        GateCore {
            sr: 48000.0,
            dl: Ring::new(16),
            dr: Ring::new(16),
            env: 0.0,
            env_r: 0.0,
            open: false,
            hold_left: 0,
            g: 1.0,
            ca: 0.0,
            cr: 0.0,
            hp: Coef::THRU,
            hp_on: false,
            hp_st: [State::default(); 2],
            tap: TapFade::default(),
            tap_set: false,
            fade_len: 384,
        }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        self.sr = sr;
        let n = (sr * 0.011) as usize + 8;
        self.dl = Ring::new(n);
        self.dr = Ring::new(n);
        self.fade_len = ((LOOKAHEAD_SWITCH_MS * 0.001 * sr).round() as u32).max(1);
        self.tap_set = false;
        // the level follower: instant attack, 1 ms release, so a low tone doesn't chatter
        self.env_r = (-1.0 / (sr * 0.001)).exp() as f32;
    }
    fn latency(&self, bank: &Bank) -> u32 {
        (bank.target(gate::LOOKAHEAD) * 0.001 * self.sr).round() as u32
    }
    fn tail(&self, bank: &Bank) -> Tail {
        Tail::Frames(self.latency(bank) as u64)
    }
    fn reset(&mut self) {
        self.dl.clear();
        self.dr.clear();
        self.env = 0.0;
        self.open = false;
        self.hold_left = 0;
        self.g = 1.0;
        self.hp_st = [State::default(); 2];
        self.tap_set = false;
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        let sc = ctx.sidechain;
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            if bank.dirty_any() {
                if bank.is_dirty(gate::ATTACK) {
                    self.ca = (-1.0 / (self.sr * bank.get(gate::ATTACK) as f64 * 0.001)).exp() as f32;
                }
                if bank.is_dirty(gate::RELEASE) {
                    self.cr = (-1.0 / (self.sr * bank.get(gate::RELEASE) as f64 * 0.001)).exp() as f32;
                }
                if bank.is_dirty(gate::SC_HP) {
                    let f = bank.get(gate::SC_HP) as f64;
                    self.hp_on = f > 20.5;
                    self.hp = rbj(Kind::HighPass, f, 0.0, 0.7071, self.sr);
                }
                bank.clean();
            }
            let (xl, xr) = (il[i], ir[i]);
            let (mut kl, mut kr) = match sc {
                Some([sl, sr]) => (sl[i], sr[i]),
                None => (xl, xr),
            };
            if self.hp_on {
                kl = self.hp_st[0].run(&self.hp, kl as f64) as f32;
                kr = self.hp_st[1].run(&self.hp, kr as f64) as f32;
            }
            let a = kl.abs().max(kr.abs());
            self.env = if a > self.env { a } else { flush(a + (self.env - a) * self.env_r) };
            let lv = a2db(self.env);
            let thr = bank.get(gate::THRESHOLD);
            if lv > thr {
                self.open = true;
                self.hold_left = (bank.get(gate::HOLD) as f64 * 0.001 * self.sr) as u32;
            } else if self.open && lv < thr - bank.get(gate::HYSTERESIS) {
                if self.hold_left > 0 {
                    self.hold_left -= 1;
                } else {
                    self.open = false;
                }
            }
            let target = if self.open { 1.0 } else { db2a(bank.get(gate::FLOOR)) };
            let c = if target > self.g { self.ca } else { self.cr };
            self.g = flush(c * self.g + (1.0 - c) * target);
            let la = (bank.target(gate::LOOKAHEAD) * 0.001 * self.sr).round() as usize;
            if !self.tap_set {
                self.tap.snap(la);
                self.tap_set = true;
            }
            self.tap.want(la, self.fade_len);
            let tw = self.tap.step();
            self.dl.push(xl);
            self.dr.push(xr);
            ol[i] = self.tap.read(&self.dl, tw) * self.g;
            or[i] = self.tap.read(&self.dr, tw) * self.g;
        }
    }
}

pub type Gate = Fx<GateCore>;
