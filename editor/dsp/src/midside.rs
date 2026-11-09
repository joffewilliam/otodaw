//! Mid/side: the mid `(L + R) / 2` and the side `(L - R) / 2` get their own gains, and `width`
//! scales the side again. `L = mid + side` and `R = mid - side` are put back together.
//!
//! The gains are written as changes to the input, `out = in + (gm - 1) mid +- (gs w - 1) side`, so
//! at the unity settings (both gains 0 dB, width 1) the added parts are exactly zero and the output
//! is the input, bit for bit. The gains move in dB over the usual 10 ms ramp.

use crate::common::{db2a, Bank, Core, Fx, PDef};
use engine::device::ProcessCtx;

pub const MID: usize = 0;
pub const SIDE: usize = 1;
pub const WIDTH: usize = 2;

static DEFS: [PDef; 3] = [
    PDef::new("mid", "dB", -60.0, 12.0, 0.0),
    PDef::new("side", "dB", -60.0, 12.0, 0.0),
    PDef::new("width", "x", 0.0, 2.0, 1.0),
];

pub struct MidSideCore;

/// The gain of a dB value; the bottom of the range is silence.
#[inline(always)]
fn gain(db: f32) -> f32 {
    if db <= -59.99 {
        0.0
    } else if db == 0.0 {
        1.0
    } else {
        db2a(db)
    }
}

impl Core for MidSideCore {
    const NAME: &'static str = "Mid/Side";
    const TAG: [u8; 4] = *b"DMSD";
    fn defs() -> &'static [PDef] {
        &DEFS
    }
    fn create() -> Self {
        MidSideCore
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
            let dm = gain(bank.get(MID)) - 1.0;
            let ds = gain(bank.get(SIDE)) * bank.get(WIDTH) - 1.0;
            let (l, r) = (il[i], ir[i]);
            let mid = 0.5 * (l + r);
            let side = 0.5 * (l - r);
            ol[i] = l + dm * mid + ds * side;
            or[i] = r + dm * mid - ds * side;
        }
    }
}

pub type MidSideFx = Fx<MidSideCore>;
