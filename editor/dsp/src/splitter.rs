//! `splitter`: splits the sound into 2 or 3 frequency bands through the same Linkwitz-Riley
//! crossovers as `multiband` (`crossover.rs`), with a level and a mute per band, and adds them back
//! up. It is an insert, not a router: the bands stay on this track. Level and mute move through a
//! short ramp, so they do not click.

use crate::common::{db2a, one_pole_coef, Bank, Core, Fx, PDef};
use crate::crossover::{Crossover, BANDS};
use engine::device::{ProcessCtx, Tail};

const COUNT: usize = 0;
const CROSS: [usize; 2] = [1, 2];
const LEVEL: [usize; 3] = [3, 4, 5];
const MUTE: [usize; 3] = [6, 7, 8];

/// The time constant of the band gain ramp, ms.
const RAMP_MS: f32 = 3.0;

static DEFS: [PDef; 9] = [
    PDef::new("bands", "", 2.0, 3.0, 2.0).stepped(2),
    PDef::new("cross1", "Hz", 20.0, 20000.0, 250.0).log(),
    PDef::new("cross2", "Hz", 20.0, 20000.0, 2500.0).log(),
    PDef::new("b1_level", "dB", -60.0, 12.0, 0.0),
    PDef::new("b2_level", "dB", -60.0, 12.0, 0.0),
    PDef::new("b3_level", "dB", -60.0, 12.0, 0.0),
    PDef::new("b1_mute", "", 0.0, 1.0, 0.0).stepped(2),
    PDef::new("b2_mute", "", 0.0, 1.0, 0.0).stepped(2),
    PDef::new("b3_mute", "", 0.0, 1.0, 0.0).stepped(2),
];

pub struct SplitterCore {
    sr: f64,
    cross: Crossover,
    bands: usize,
    gain: [f32; BANDS],
    ramp: f32,
}

impl Core for SplitterCore {
    const NAME: &'static str = "Splitter";
    const TAG: [u8; 4] = *b"DSPL";
    fn defs() -> &'static [PDef] {
        &DEFS
    }
    fn create() -> Self {
        SplitterCore { sr: 48000.0, cross: Crossover::new(), bands: 2, gain: [1.0; BANDS], ramp: 1.0 }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        self.sr = sr;
        self.cross.prepare(sr);
        self.ramp = one_pole_coef(RAMP_MS, sr);
    }
    fn tail(&self, _bank: &Bank) -> Tail {
        Tail::Frames((self.sr * 0.05) as u64)
    }
    fn reset(&mut self) {
        self.cross.reset();
        self.gain = [1.0; BANDS];
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            if bank.dirty_any() {
                if bank.is_dirty(COUNT) || CROSS.iter().any(|&k| bank.is_dirty(k)) {
                    self.bands = bank.get(COUNT).round() as usize;
                    self.cross.set(self.bands, [bank.get(CROSS[0]), bank.get(CROSS[1]), 20000.0]);
                }
                bank.clean();
            }
            self.cross.glide();
            let a = self.cross.split(0, il[i] as f64);
            let b = self.cross.split(1, ir[i] as f64);
            let n = self.bands;
            let mut out = [0f64; 2];
            for k in 0..BANDS {
                let band = k.min(n - 1);
                let t = if bank.get(MUTE[band]) >= 0.5 { 0.0 } else { db2a(bank.get(LEVEL[band])) };
                self.gain[k] += (t - self.gain[k]) * self.ramp;
                out[0] += a[k] * self.gain[k] as f64;
                out[1] += b[k] * self.gain[k] as f64;
            }
            ol[i] = out[0] as f32;
            or[i] = out[1] as f32;
        }
    }
}

pub type SplitterFx = Fx<SplitterCore>;
