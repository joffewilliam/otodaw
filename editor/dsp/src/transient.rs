//! Transient shaper (`transient`): attack and sustain shaping, the Python `transient`.
//!
//! A fast and a slow level follower read the peak of both channels (held over the last 16 samples,
//! as the Python side reads 16-sample blocks). Where the fast one leads by 6 dB or more (the start
//! of a note) the gain moves by `attack`; where the slow one leads (the decay) by `sustain`; in
//! between the two blend. The gain in dB then moves with a 1 ms attack and 5 ms release, so it
//! never steps. No latency: the peak window includes the current sample.
//!
//! `attack` -12 to +4 dB, `sustain` -12 to +3 dB, as in the Python effect.

use crate::common::{db2a, flush, Bank, Core, Fx, PDef};
use engine::device::{ProcessCtx, Tail};

pub const ATTACK: usize = 0;
pub const SUSTAIN: usize = 1;

static DEFS: [PDef; 2] = [PDef::new("attack", "dB", -12.0, 4.0, 0.0), PDef::new("sustain", "dB", -12.0, 3.0, 0.0)];

const WIN: usize = 16;
/// Followers: (attack ms when the level rises, release ms when it falls).
const FAST: (f64, f64) = (0.3, 30.0);
const SLOW: (f64, f64) = (15.0, 120.0);
/// The gain smoother: attack when the gain falls, release when it rises.
const GAIN: (f64, f64) = (1.0, 5.0);

#[inline]
fn coef(ms: f64, sr: f64) -> f32 {
    (-1.0 / (sr * ms * 0.001)).exp() as f32
}

#[inline(always)]
fn db_of(a: f32) -> f32 {
    20.0 * a.max(1e-12).log10()
}

pub struct TransientCore {
    win: [f32; WIN],
    pos: usize,
    fast: f32,
    slow: f32,
    g_db: f32,
    c: [f32; 6],
}

impl Core for TransientCore {
    const NAME: &'static str = "Transient";
    const TAG: [u8; 4] = *b"DTRN";
    fn defs() -> &'static [PDef] {
        &DEFS
    }
    fn create() -> Self {
        TransientCore { win: [0.0; WIN], pos: 0, fast: 0.0, slow: 0.0, g_db: 0.0, c: [0.0; 6] }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        self.c = [
            coef(FAST.0, sr),
            coef(FAST.1, sr),
            coef(SLOW.0, sr),
            coef(SLOW.1, sr),
            coef(GAIN.0, sr),
            coef(GAIN.1, sr),
        ];
    }
    fn tail(&self, _bank: &Bank) -> Tail {
        Tail::None
    }
    fn reset(&mut self) {
        self.win = [0.0; WIN];
        self.pos = 0;
        self.fast = 0.0;
        self.slow = 0.0;
        self.g_db = 0.0;
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            bank.clean();
            let (xl, xr) = (il[i], ir[i]);
            self.win[self.pos] = xl.abs().max(xr.abs());
            self.pos = (self.pos + 1) % WIN;
            let lv = self.win.iter().fold(0.0f32, |m, &v| m.max(v));
            // level followers: the attack time when the level rises, the release time otherwise
            let (fa, fr) = (self.c[0], self.c[1]);
            let c = if lv > self.fast { fa } else { fr };
            self.fast = flush(c * self.fast + (1.0 - c) * lv);
            let (sa, sr) = (self.c[2], self.c[3]);
            let c = if lv > self.slow { sa } else { sr };
            self.slow = flush(c * self.slow + (1.0 - c) * lv);
            let diff = db_of(self.fast) - db_of(self.slow);
            let target = if lv > 1e-6 {
                bank.get(ATTACK) * (diff / 6.0).clamp(0.0, 1.0) + bank.get(SUSTAIN) * (-diff / 6.0).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let c = if target < self.g_db { self.c[4] } else { self.c[5] };
            self.g_db = flush(c * self.g_db + (1.0 - c) * target);
            let g = db2a(self.g_db);
            ol[i] = xl * g;
            or[i] = xr * g;
        }
    }
}

pub type TransientFx = Fx<TransientCore>;
