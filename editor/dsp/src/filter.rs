//! Filter: low-pass, high-pass, band-pass and notch, 12 or 24 dB per octave, with resonance.
//! Zero-delay-feedback (trapezoidal) state-variable stages, stable under fast cutoff changes.
//! A 24 dB filter is two stages with Butterworth Qs; the resonance raises the Q of the sharper
//! stage. f64 state, so a 20 Hz cutoff at 96 kHz is clean.
//!
//! `mode`: 0 lp, 1 hp, 2 bp (24 dB), 3 lp12, 4 hp12, 5 bp12 (these six are the Python `filter`
//! modes, in its order), 6 notch12, 7 notch24. `res` 0 to 0.4 as in the Python filter: at 0.4 a
//! 12 dB low-pass peaks about 9 dB and a 24 dB one about 4.5 dB.

use crate::common::{Bank, Core, Fx, PDef};
use engine::device::{ProcessCtx, Tail};
use std::f64::consts::PI;

pub const MODE: usize = 0;
pub const CUTOFF: usize = 1;
pub const RES: usize = 2;

static DEFS: [PDef; 3] = [
    PDef::new("mode", "choice", 0.0, 7.0, 0.0).stepped(8),
    PDef::new("cutoff", "Hz", 20.0, 20000.0, 1000.0).log().smooth(10.0),
    PDef::new("res", "", 0.0, 0.4, 0.1).smooth(10.0),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Out {
    Lp,
    Hp,
    Bp,
    Notch,
}

#[derive(Clone, Copy, Default)]
struct Stage {
    a1: f64,
    a2: f64,
    a3: f64,
    k: f64,
}

pub struct FilterCore {
    sr: f64,
    stages: [Stage; 2],
    n: usize,
    out: Out,
    s: [[[f64; 2]; 2]; 2], // [channel][stage][ic1, ic2]
}

impl FilterCore {
    fn stage(g: f64, q: f64) -> Stage {
        let k = 1.0 / q;
        let a1 = 1.0 / (1.0 + g * (g + k));
        Stage { a1, a2: g * a1, a3: g * g * a1, k }
    }

    fn update(&mut self, bank: &Bank) {
        let mode = bank.get(MODE).round() as i32;
        let fc = (bank.get(CUTOFF) as f64).clamp(5.0, self.sr * 0.49);
        let res = bank.get(RES) as f64;
        let m = res / 0.4; // 0..1
        let g = (PI * fc / self.sr).tan();
        let (n, out) = match mode {
            0 => (2, Out::Lp),
            1 => (2, Out::Hp),
            2 => (2, Out::Bp),
            3 => (1, Out::Lp),
            4 => (1, Out::Hp),
            5 => (1, Out::Bp),
            6 => (1, Out::Notch),
            _ => (2, Out::Notch),
        };
        self.n = n;
        self.out = out;
        if n == 1 {
            // 12 dB: Butterworth Q at rest, 4x that at res 0.4
            let q = std::f64::consts::FRAC_1_SQRT_2 * 4f64.powf(m);
            self.stages[0] = Self::stage(g, q);
        } else {
            // 24 dB: Butterworth pair; the resonance goes to the sharper stage
            self.stages[0] = Self::stage(g, 0.5412);
            self.stages[1] = Self::stage(g, 1.3066 * 1.95f64.powf(m));
        }
    }
}

impl Core for FilterCore {
    const NAME: &'static str = "Filter";
    const TAG: [u8; 4] = *b"DFLT";
    fn defs() -> &'static [PDef] {
        &DEFS
    }
    fn create() -> Self {
        FilterCore { sr: 48000.0, stages: [Stage::default(); 2], n: 2, out: Out::Lp, s: [[[0.0; 2]; 2]; 2] }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        self.sr = sr;
    }
    fn tail(&self, _bank: &Bank) -> Tail {
        Tail::Frames((self.sr * 0.5) as u64)
    }
    fn reset(&mut self) {
        self.s = [[[0.0; 2]; 2]; 2];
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
            let x = [il[i] as f64, ir[i] as f64];
            let mut y = [0f64; 2];
            for ch in 0..2 {
                let mut v = x[ch];
                for st in 0..self.n {
                    let c = self.stages[st];
                    let [ic1, ic2] = self.s[ch][st];
                    let v3 = v - ic2;
                    let v1 = c.a1 * ic1 + c.a2 * v3;
                    let v2 = ic2 + c.a2 * ic1 + c.a3 * v3;
                    let mut n1 = 2.0 * v1 - ic1;
                    let mut n2 = 2.0 * v2 - ic2;
                    if n1.abs() < 1e-200 {
                        n1 = 0.0;
                    }
                    if n2.abs() < 1e-200 {
                        n2 = 0.0;
                    }
                    self.s[ch][st] = [n1, n2];
                    v = match self.out {
                        Out::Lp => v2,
                        Out::Bp => c.k * v1,
                        Out::Hp => v - c.k * v1 - v2,
                        Out::Notch => v - c.k * v1,
                    };
                }
                y[ch] = v;
            }
            ol[i] = y[0] as f32;
            or[i] = y[1] as f32;
        }
    }
}

pub type FilterFx = Fx<FilterCore>;
