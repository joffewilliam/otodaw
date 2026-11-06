//! Stereo tools: width (mid/side, with mono below a frequency) and utility (gain, pan, mono,
//! phase invert, channel swap).

use crate::biquad::{rbj, Coef, Kind, State};
use crate::common::{db2a, Bank, Core, Fx, PDef};
use engine::device::{ProcessCtx, Tail};

// ------------------------------------------------------------------------------------ width

pub mod width {
    pub const AMOUNT: usize = 0;
    pub const ABOVE: usize = 1;
    pub const MONO_LOW: usize = 2;
}

static WIDTH_DEFS: [PDef; 3] = [
    PDef::new("amount", "x", 0.0, 1.5, 1.0),
    PDef::new("above", "Hz", 50.0, 2000.0, 200.0).log(),
    PDef::new("mono_low", "", 0.0, 1.0, 1.0),
];

/// Width: `mid = (L + R) / 2`, `side = (L - R) / 2`. The side is split at `above` with a
/// Linkwitz-Riley 4th-order crossover; the part above is scaled by `amount`, the part below by
/// `1 - mono_low` (so `mono_low` 1 makes everything under `above` mono). Same as the Python
/// `width`, with one addition: the low and high parts of a crossover add to an allpass of the
/// input, not the input itself, so the mid goes through the same allpass. Then `amount` 1 with
/// `mono_low` 0 returns the input with a phase shift that is the same in both channels.
pub struct WidthCore {
    sr: f64,
    lp: Coef,
    hp: Coef,
    /// [side, mid][section]
    lp_s: [[State; 2]; 2],
    hp_s: [[State; 2]; 2],
}

impl Core for WidthCore {
    const NAME: &'static str = "Stereo Width";
    const TAG: [u8; 4] = *b"DWID";
    fn defs() -> &'static [PDef] {
        &WIDTH_DEFS
    }
    fn create() -> Self {
        WidthCore { sr: 48000.0, lp: Coef::THRU, hp: Coef::THRU, lp_s: [[State::default(); 2]; 2], hp_s: [[State::default(); 2]; 2] }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        self.sr = sr;
    }
    fn tail(&self, _bank: &Bank) -> Tail {
        Tail::Frames((self.sr * 0.2) as u64)
    }
    fn reset(&mut self) {
        self.lp_s = [[State::default(); 2]; 2];
        self.hp_s = [[State::default(); 2]; 2];
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            if bank.is_dirty(width::ABOVE) {
                let f = bank.get(width::ABOVE) as f64;
                self.lp = rbj(Kind::LowPass, f, 0.0, 0.7071, self.sr);
                self.hp = rbj(Kind::HighPass, f, 0.0, 0.7071, self.sr);
            }
            bank.clean();
            let m0 = 0.5 * (il[i] + ir[i]) as f64;
            let s0 = 0.5 * (il[i] - ir[i]) as f64;
            let mut split = |k: usize, x: f64| {
                let lo = {
                    let t = self.lp_s[k][0].run(&self.lp, x);
                    self.lp_s[k][1].run(&self.lp, t)
                };
                let hi = {
                    let t = self.hp_s[k][0].run(&self.hp, x);
                    self.hp_s[k][1].run(&self.hp, t)
                };
                (lo, hi)
            };
            let (slo, shi) = split(0, s0);
            let (mlo, mhi) = split(1, m0);
            let m = (mlo + mhi) as f32;
            let s2 = (shi * bank.get(width::AMOUNT) as f64 + slo * (1.0 - bank.get(width::MONO_LOW) as f64)) as f32;
            ol[i] = m + s2;
            or[i] = m - s2;
        }
    }
}

pub type WidthFx = Fx<WidthCore>;

// ---------------------------------------------------------------------------------- utility

pub mod utility {
    pub const GAIN: usize = 0;
    pub const PAN: usize = 1;
    pub const MONO: usize = 2;
    pub const INVERT_L: usize = 3;
    pub const INVERT_R: usize = 4;
    pub const SWAP: usize = 5;
}

static UTILITY_DEFS: [PDef; 6] = [
    PDef::new("db", "dB", -60.0, 12.0, 0.0),
    PDef::new("pan", "", -1.0, 1.0, 0.0),
    PDef::new("mono", "", 0.0, 1.0, 0.0).smooth(5.0),
    PDef::new("invert_l", "", 0.0, 1.0, 0.0).smooth(5.0),
    PDef::new("invert_r", "", 0.0, 1.0, 0.0).smooth(5.0),
    PDef::new("swap", "", 0.0, 1.0, 0.0).smooth(5.0),
];

/// Utility: `db` is the gain (the Python `gain` effect's parameter), `pan` the balance with the
/// mixer's pan law (the louder side stays at unity, the other falls to zero at the extreme).
/// The switches `mono`, `invert_l`, `invert_r` and `swap` move over 5 ms, so a switch doesn't
/// click.
pub struct UtilityCore;

impl Core for UtilityCore {
    const NAME: &'static str = "Utility";
    const TAG: [u8; 4] = *b"DUTL";
    fn defs() -> &'static [PDef] {
        &UTILITY_DEFS
    }
    fn create() -> Self {
        UtilityCore
    }
    fn prepare(&mut self, _sr: f64, _max_block: usize, _bank: &Bank) {}
    fn reset(&mut self) {}
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            bank.clean();
            let (mut l, mut r) = (il[i], ir[i]);
            let sw = bank.get(utility::SWAP);
            if sw > 0.0 {
                let (a, b) = (l, r);
                l = a + (b - a) * sw;
                r = b + (a - b) * sw;
            }
            l *= 1.0 - 2.0 * bank.get(utility::INVERT_L);
            r *= 1.0 - 2.0 * bank.get(utility::INVERT_R);
            let mo = bank.get(utility::MONO);
            if mo > 0.0 {
                let m = 0.5 * (l + r);
                l += (m - l) * mo;
                r += (m - r) * mo;
            }
            let g = db2a(bank.get(utility::GAIN));
            let p = bank.get(utility::PAN);
            ol[i] = l * g * (1.0 - p).min(1.0);
            or[i] = r * g * (1.0 + p).min(1.0);
        }
    }
}

pub type UtilityFx = Fx<UtilityCore>;
