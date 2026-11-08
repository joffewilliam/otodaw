//! Bitcrush: sample-rate reduction (sample and hold at `rate` Hz) and bit-depth reduction
//! (`bits`: steps of 2^-bits, as the Pedalboard Bitcrush the Python `crush` uses; at 16 the signal is left alone), then a cross-fade
//! with the dry signal (`mix`). Same parameters as the Python `crush`. There is no filtering and
//! no oversampling: the aliasing is the sound.

use crate::common::{Bank, Core, Fx, PDef};
use engine::device::ProcessCtx;

pub const BITS: usize = 0;
pub const RATE: usize = 1;
pub const MIX: usize = 2;

static DEFS: [PDef; 3] = [
    PDef::new("bits", "", 2.0, 16.0, 8.0),
    PDef::new("rate", "Hz", 1000.0, 48000.0, 48000.0).log(),
    PDef::new("mix", "frac", 0.0, 1.0, 1.0),
];

pub struct CrushCore {
    sr: f64,
    phase: f64,
    hold: [f32; 2],
}

impl Core for CrushCore {
    const NAME: &'static str = "Bitcrush";
    const TAG: [u8; 4] = *b"DCRU";
    fn defs() -> &'static [PDef] {
        &DEFS
    }
    fn create() -> Self {
        CrushCore { sr: 48000.0, phase: 1.0, hold: [0.0; 2] }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        self.sr = sr;
    }
    fn reset(&mut self) {
        self.phase = 1.0;
        self.hold = [0.0; 2];
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            bank.clean();
            let x = [il[i], ir[i]];
            let rate = bank.get(RATE) as f64;
            let mut y = x;
            if rate < self.sr - 1.0 {
                // the sample is taken before the phase moves on, so the first frame is held
                // and, for a whole-number step, every step-th one after it (0, 4, 8 at 12 kHz),
                // as the Python effect's floor(n / step) does
                if self.phase >= 1.0 {
                    self.phase -= 1.0;
                    self.hold = x;
                }
                self.phase += rate / self.sr;
                y = self.hold;
            }
            let bits = bank.get(BITS);
            if bits < 16.0 {
                let lv = bits.exp2();
                y[0] = (y[0] * lv).round() / lv;
                y[1] = (y[1] * lv).round() / lv;
            }
            let m = bank.get(MIX);
            ol[i] = x[0] + (y[0] - x[0]) * m;
            or[i] = x[1] + (y[1] - x[1]) * m;
        }
    }
}

pub type BitcrushFx = Fx<CrushCore>;
