//! `multiband`: a compressor with 2 to 4 bands. The input goes through Linkwitz-Riley crossovers
//! (`crossover.rs`; the bands sum to a flat magnitude). Each band has its own threshold, ratio,
//! attack, release and makeup, with `solo` (only the soloed bands play) and `bypass` (that band
//! passes uncompressed). The compressor is feed-forward and stereo-linked: the peak of the band
//! goes through an attack and release follower, then the soft-knee curve of `comp`.
//!
//! There is no lookahead, so no latency. Band gains are ramped sample by sample, so solo, bypass
//! and level changes do not click.

use crate::common::{a2db, db2a, one_pole_coef, Bank, Core, Follower, Fx, PDef};
use crate::crossover::{Crossover, BANDS};
use crate::dynamics::comp_curve;
use engine::device::{ProcessCtx, Tail};

const COUNT: usize = 0;
const CROSS: [usize; 3] = [1, 2, 3];
const FIRST: usize = 4;
const PER_BAND: usize = 7;
const THRESHOLD: usize = 0;
const RATIO: usize = 1;
const ATTACK: usize = 2;
const RELEASE: usize = 3;
const MAKEUP: usize = 4;
const SOLO: usize = 5;
const BYPASS: usize = 6;

/// The soft knee, dB.
const KNEE: f32 = 6.0;
/// The time constant of the band gain ramp, ms.
const RAMP_MS: f32 = 2.0;

macro_rules! band {
    ($t:literal, $r:literal, $a:literal, $l:literal, $m:literal, $s:literal, $b:literal) => {
        [
            PDef::new($t, "dB", -60.0, 0.0, -18.0),
            PDef::new($r, "x", 1.0, 20.0, 4.0),
            PDef::new($a, "ms", 0.1, 200.0, 5.0).log(),
            PDef::new($l, "ms", 5.0, 2000.0, 100.0).log(),
            PDef::new($m, "dB", -24.0, 24.0, 0.0),
            PDef::new($s, "", 0.0, 1.0, 0.0).stepped(2),
            PDef::new($b, "", 0.0, 1.0, 0.0).stepped(2),
        ]
    };
}

const B1: [PDef; 7] = band!("b1_threshold", "b1_ratio", "b1_attack", "b1_release", "b1_makeup", "b1_solo", "b1_bypass");
const B2: [PDef; 7] = band!("b2_threshold", "b2_ratio", "b2_attack", "b2_release", "b2_makeup", "b2_solo", "b2_bypass");
const B3: [PDef; 7] = band!("b3_threshold", "b3_ratio", "b3_attack", "b3_release", "b3_makeup", "b3_solo", "b3_bypass");
const B4: [PDef; 7] = band!("b4_threshold", "b4_ratio", "b4_attack", "b4_release", "b4_makeup", "b4_solo", "b4_bypass");

static DEFS: [PDef; 32] = [
    PDef::new("bands", "", 2.0, 4.0, 3.0).stepped(3),
    PDef::new("cross1", "Hz", 20.0, 20000.0, 120.0).log(),
    PDef::new("cross2", "Hz", 20.0, 20000.0, 1000.0).log(),
    PDef::new("cross3", "Hz", 20.0, 20000.0, 6000.0).log(),
    B1[0], B1[1], B1[2], B1[3], B1[4], B1[5], B1[6],
    B2[0], B2[1], B2[2], B2[3], B2[4], B2[5], B2[6],
    B3[0], B3[1], B3[2], B3[3], B3[4], B3[5], B3[6],
    B4[0], B4[1], B4[2], B4[3], B4[4], B4[5], B4[6],
];

pub struct BandCompCore {
    sr: f64,
    cross: Crossover,
    bands: usize,
    env: [Follower; BANDS],
    /// The gain of each band of the tree, ramped sample by sample.
    gain: [f32; BANDS],
    ramp: f32,
    solo: [bool; BANDS],
    any_solo: bool,
    bypass: [bool; BANDS],
}

#[inline(always)]
fn id(band: usize, param: usize) -> usize {
    FIRST + band * PER_BAND + param
}

impl BandCompCore {
    fn update(&mut self, bank: &Bank) {
        if bank.is_dirty(COUNT) || CROSS.iter().any(|&k| bank.is_dirty(k)) {
            self.bands = bank.get(COUNT).round() as usize;
            self.cross.set(self.bands, [bank.get(CROSS[0]), bank.get(CROSS[1]), bank.get(CROSS[2])]);
        }
        for b in 0..BANDS {
            if bank.is_dirty(id(b, ATTACK)) || bank.is_dirty(id(b, RELEASE)) {
                self.env[b].set(bank.get(id(b, ATTACK)), bank.get(id(b, RELEASE)), self.sr);
            }
            self.solo[b] = bank.get(id(b, SOLO)) >= 0.5;
            self.bypass[b] = bank.get(id(b, BYPASS)) >= 0.5;
        }
        self.any_solo = self.solo[..self.bands].iter().any(|&s| s);
    }
}

impl Core for BandCompCore {
    const NAME: &'static str = "Multiband";
    const TAG: [u8; 4] = *b"DMBN";
    fn defs() -> &'static [PDef] {
        &DEFS
    }
    fn create() -> Self {
        BandCompCore {
            sr: 48000.0,
            cross: Crossover::new(),
            bands: 3,
            env: [Follower::default(); BANDS],
            gain: [1.0; BANDS],
            ramp: 1.0,
            solo: [false; BANDS],
            any_solo: false,
            bypass: [false; BANDS],
        }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        self.sr = sr;
        self.cross.prepare(sr);
        self.ramp = one_pole_coef(RAMP_MS, sr);
    }
    fn tail(&self, _bank: &Bank) -> Tail {
        // the filters ring out; the gain only matters while there is sound
        Tail::Frames((self.sr * 0.05) as u64)
    }
    fn reset(&mut self) {
        self.cross.reset();
        for e in self.env.iter_mut() {
            e.y = 0.0;
        }
        self.gain = [1.0; BANDS];
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            if bank.dirty_any() {
                self.update(bank);
                bank.clean();
            }
            self.cross.glide();
            let a = self.cross.split(0, il[i] as f64);
            let b = self.cross.split(1, ir[i] as f64);
            let n = self.bands;
            // bands past the last one in use belong to it
            let mut l = [0f64; BANDS];
            let mut r = [0f64; BANDS];
            for k in 0..BANDS {
                let t = k.min(n - 1);
                l[t] += a[k];
                r[t] += b[k];
            }
            let mut target = [0f32; BANDS];
            for k in 0..n {
                let level = self.env[k].up(l[k].abs().max(r[k].abs()) as f32);
                let over = a2db(level) - bank.get(id(k, THRESHOLD));
                let gr = comp_curve(over, bank.get(id(k, RATIO)), KNEE);
                let makeup = bank.get(id(k, MAKEUP));
                let g = if self.bypass[k] { 1.0 } else { db2a(gr + makeup) };
                target[k] = if self.any_solo && !self.solo[k] { 0.0 } else { g };
            }
            let mut out = [0f64; 2];
            for k in 0..BANDS {
                self.gain[k] += (target[k.min(n - 1)] - self.gain[k]) * self.ramp;
                out[0] += a[k] * self.gain[k] as f64;
                out[1] += b[k] * self.gain[k] as f64;
            }
            ol[i] = out[0] as f32;
            or[i] = out[1] as f32;
        }
    }
}

pub type BandCompFx = Fx<BandCompCore>;
