//! Multiband compressor, OTT style: three bands from Linkwitz-Riley 4th-order crossovers (the
//! low band goes through an allpass of the upper crossover, so the bands add back flat), each
//! with downward compression above `down_threshold` and upward compression below
//! `up_threshold`, scaled by `depth`. `time` scales the band attack and release times (low
//! 10/160 ms, mid 5/100 ms, high 2/60 ms at 1x). The output is level-matched to the input with a
//! slow (400 ms) RMS follower, as the Python `ott`, so it shapes without adding level.
//! Parameters as the Python `ott`, plus `mix`.

use crate::biquad::{rbj, Coef, Kind, State};
use crate::common::{db2a, flush, one_pole_coef, Bank, Core, Fx, PDef};
use crate::distortion::MATCH_MAX;
use engine::device::{ProcessCtx, Tail};

pub const DEPTH: usize = 0;
pub const TIME: usize = 1;
pub const LOW: usize = 2;
pub const HIGH: usize = 3;
pub const UP: usize = 4;
pub const DOWN: usize = 5;
pub const UP_THRESHOLD: usize = 6;
pub const DOWN_THRESHOLD: usize = 7;
pub const MIX: usize = 8;

static DEFS: [PDef; 9] = [
    PDef::new("depth", "frac", 0.0, 1.0, 0.35),
    PDef::new("time", "x", 0.1, 4.0, 1.0).log(),
    PDef::new("low", "Hz", 40.0, 500.0, 120.0).log(),
    PDef::new("high", "Hz", 1000.0, 10000.0, 2500.0).log(),
    PDef::new("up", "x", 1.0, 10.0, 3.0),
    PDef::new("down", "x", 1.0, 20.0, 4.0),
    PDef::new("up_threshold", "dB", -70.0, -10.0, -40.0),
    PDef::new("down_threshold", "dB", -40.0, 0.0, -24.0),
    PDef::new("mix", "frac", 0.0, 1.0, 1.0),
];

const BAND_MS: [(f32, f32); 3] = [(10.0, 160.0), (5.0, 100.0), (2.0, 60.0)];

/// A 4th-order Linkwitz-Riley filter: two Butterworth 2nd-order sections in series.
#[derive(Clone, Copy, Default)]
struct Lr {
    s1: State,
    s2: State,
}

impl Lr {
    #[inline(always)]
    fn run(&mut self, c: &Coef, x: f64) -> f64 {
        let y = self.s1.run(c, x);
        self.s2.run(c, y)
    }
}

#[derive(Clone, Copy, Default)]
struct Split {
    lp1: Lr,
    hp1: Lr,
    lp2: Lr,
    hp2: Lr,
    comp_lp: Lr,
    comp_hp: Lr,
}

pub struct MultibandCore {
    sr: f64,
    lp1: Coef,
    hp1: Coef,
    lp2: Coef,
    hp2: Coef,
    split: [Split; 2],
    /// Per band: power follower, gain in dB, attack and release coefficients.
    pw: [f32; 3],
    gdb: [f32; 3],
    ca: [f32; 3],
    cr: [f32; 3],
    cp: f32,
    // level match
    px: f32,
    py: f32,
    gm: f32,
    c_lm: f32,
}

impl Core for MultibandCore {
    const NAME: &'static str = "Multiband Compressor";
    const TAG: [u8; 4] = *b"DMBC";
    fn defs() -> &'static [PDef] {
        &DEFS
    }
    fn create() -> Self {
        MultibandCore {
            sr: 48000.0,
            lp1: Coef::THRU,
            hp1: Coef::THRU,
            lp2: Coef::THRU,
            hp2: Coef::THRU,
            split: [Split::default(); 2],
            pw: [0.0; 3],
            gdb: [0.0; 3],
            ca: [0.0; 3],
            cr: [0.0; 3],
            cp: 0.0,
            px: 0.0,
            py: 0.0,
            gm: 1.0,
            c_lm: 0.0,
        }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        self.sr = sr;
        self.cp = one_pole_coef(3.0, sr);
        self.c_lm = one_pole_coef(400.0, sr);
    }
    fn tail(&self, _bank: &Bank) -> Tail {
        Tail::Frames((self.sr * 0.3) as u64)
    }
    fn reset(&mut self) {
        for s in self.split.iter_mut() {
            *s = Split::default();
        }
        self.pw = [0.0; 3];
        self.gdb = [0.0; 3];
        self.px = 0.0;
        self.py = 0.0;
        self.gm = 1.0;
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            if bank.dirty_any() {
                if bank.is_dirty(LOW) {
                    let f = bank.get(LOW) as f64;
                    self.lp1 = rbj(Kind::LowPass, f, 0.0, 0.7071, self.sr);
                    self.hp1 = rbj(Kind::HighPass, f, 0.0, 0.7071, self.sr);
                }
                if bank.is_dirty(HIGH) {
                    let f = bank.get(HIGH) as f64;
                    self.lp2 = rbj(Kind::LowPass, f, 0.0, 0.7071, self.sr);
                    self.hp2 = rbj(Kind::HighPass, f, 0.0, 0.7071, self.sr);
                }
                if bank.is_dirty(TIME) {
                    let t = bank.get(TIME);
                    for b in 0..3 {
                        self.ca[b] = (-1.0 / (self.sr * (BAND_MS[b].0 * t) as f64 * 0.001)).exp() as f32;
                        self.cr[b] = (-1.0 / (self.sr * (BAND_MS[b].1 * t) as f64 * 0.001)).exp() as f32;
                    }
                }
                bank.clean();
            }
            let x = [il[i], ir[i]];
            // split both channels into three bands
            let mut bands = [[0f32; 2]; 3];
            for ch in 0..2 {
                let s = &mut self.split[ch];
                let xin = x[ch] as f64;
                let low0 = s.lp1.run(&self.lp1, xin);
                let rest = s.hp1.run(&self.hp1, xin);
                let mid = s.lp2.run(&self.lp2, rest);
                let high = s.hp2.run(&self.hp2, rest);
                let low = s.comp_lp.run(&self.lp2, low0) + s.comp_hp.run(&self.hp2, low0);
                bands[0][ch] = low as f32;
                bands[1][ch] = mid as f32;
                bands[2][ch] = high as f32;
            }
            let depth = bank.get(DEPTH);
            let (dt, ut) = (bank.get(DOWN_THRESHOLD), bank.get(UP_THRESHOLD));
            let (rd, ru) = (1.0 / bank.get(DOWN) - 1.0, 1.0 - 1.0 / bank.get(UP));
            let mut y = [0f32; 2];
            for b in 0..3 {
                let p = 0.5 * (bands[b][0] * bands[b][0] + bands[b][1] * bands[b][1]);
                self.pw[b] = flush(self.pw[b] + (p - self.pw[b]) * self.cp);
                let l_db = 10.0 * (self.pw[b] + 1e-12).log10();
                let mut t = 0.0;
                // as the Python ott: where the two ranges overlap, the upward rule wins
                if l_db > dt {
                    t = (l_db - dt) * rd;
                }
                if l_db < ut && l_db > -80.0 {
                    t = ((ut - l_db) * ru).min(24.0);
                }
                t *= depth;
                let c = if t < self.gdb[b] { self.ca[b] } else { self.cr[b] };
                self.gdb[b] = flush(c * self.gdb[b] + (1.0 - c) * t);
                let g = db2a(self.gdb[b]);
                y[0] += bands[b][0] * g;
                y[1] += bands[b][1] * g;
            }
            // level match to the input, slow; hold the gain while the input is quiet. The
            // followers read no sample as larger than +18 dBFS: one wild input sample would
            // otherwise fill the input's average for seconds while the compressed output's stays
            // low, and the gain would sit at its limit (+18 dB) until it had decayed
            let cap = |v: f32| v.clamp(-MATCH_MAX, MATCH_MAX);
            let (cx, cy) = ([cap(x[0]), cap(x[1])], [cap(y[0]), cap(y[1])]);
            self.px += (0.5 * (cx[0] * cx[0] + cx[1] * cx[1]) - self.px) * self.c_lm;
            self.py += (0.5 * (cy[0] * cy[0] + cy[1] * cy[1]) - self.py) * self.c_lm;
            self.px = flush(self.px);
            self.py = flush(self.py);
            let (ex, ey) = (self.px.sqrt(), self.py.sqrt());
            if ex >= 1e-5 {
                self.gm = if ey > 1e-7 { (ex / ey).clamp(0.0, 8.0) } else { 1.0 };
            }
            let m = bank.get(MIX);
            ol[i] = x[0] + (y[0] * self.gm - x[0]) * m;
            or[i] = x[1] + (y[1] * self.gm - x[1]) * m;
        }
    }
}

pub type MultibandFx = Fx<MultibandCore>;
