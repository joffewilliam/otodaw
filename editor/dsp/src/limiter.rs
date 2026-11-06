//! Limiter: the engine's true-peak limiter (8x oversampled peak detection, look-ahead gain,
//! 60 ms release; the same code as the master stage), with an input `gain` and a `ceiling`.
//!
//! The engine's limiter is built for a fixed ceiling of 0 dBTP here. The input is divided by the
//! ceiling and the output multiplied by it, so the true peak never passes `ceiling`, quiet
//! signals pass unchanged, and a ceiling move is a smooth gain move. The limiter works 0.25 dB
//! under the ceiling to cover the peaks between samples.

use crate::common::{db2a, Bank, Core, Fx, PDef};
use engine::device::{ProcessCtx, Tail};
use engine::limiter::Limiter;

pub const GAIN: usize = 0;
pub const CEILING: usize = 1;

static DEFS: [PDef; 2] = [PDef::new("gain", "dB", 0.0, 24.0, 0.0), PDef::new("ceiling", "dB", -24.0, 0.0, -1.0)];

pub struct LimiterCore {
    lim: Option<Limiter>,
    lat: usize,
}

impl Core for LimiterCore {
    const NAME: &'static str = "Limiter";
    const TAG: [u8; 4] = *b"DLIM";
    fn defs() -> &'static [PDef] {
        &DEFS
    }
    fn create() -> Self {
        LimiterCore { lim: None, lat: 0 }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        let l = Limiter::new(sr.round() as u32, 0.0);
        self.lat = l.latency();
        self.lim = Some(l);
    }
    fn latency(&self, _bank: &Bank) -> u32 {
        self.lat as u32
    }
    fn tail(&self, _bank: &Bank) -> Tail {
        Tail::Frames(self.lat as u64)
    }
    fn reset(&mut self) {
        // The engine's limiter has no reset: push silence through it, which empties the
        // look-ahead window and delay (the gain follower recovers by its own release).
        if let Some(l) = &mut self.lim {
            for _ in 0..(2 * self.lat + 8) {
                l.process(0.0, 0.0);
            }
        }
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        let Some(lim) = self.lim.as_mut() else {
            ol[..ctx.frames].copy_from_slice(&il[..ctx.frames]);
            or[..ctx.frames].copy_from_slice(&ir[..ctx.frames]);
            return;
        };
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            let c = db2a(bank.get(CEILING));
            let g = db2a(bank.get(GAIN)) / c;
            let (a, b) = lim.process(il[i] * g, ir[i] * g);
            ol[i] = a * c;
            or[i] = b * c;
        }
        bank.clean();
    }
}

pub type LimiterFx = Fx<LimiterCore>;
