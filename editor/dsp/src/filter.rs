//! Filter: low-pass, high-pass, band-pass and notch with resonance, in two designs (`type`).
//!
//! `type` 0 is the ladder: four one-pole stages in series with feedback from the fourth stage to
//! the input and a tanh at the input and in the feedback, as in the Python `filter` (which runs
//! Pedalboard's ladder filter), so a song that used `filter` sounds the same. It is built as a
//! zero-delay-feedback (trapezoidal) ladder: the feedback loop is solved in the same sample, with
//! three Newton steps for the tanh in the loop. The stage frequency, the feedback and the input
//! gain come from a table (`ladder_table.rs`, made by `tools/fit_ladder.py`) that fits this
//! structure to the Python filter's response at each cutoff and resonance. Its cutoff is the
//! corner of the four poles, about -8 dB at the cutoff for 24 dB, and the passband drops as the
//! resonance rises. The modes are the Python ones: 24 dB `lp`, `hp`, `bp` take the fourth stage,
//! 12 dB `lp12`, `hp12`, `bp12` the second.
//!
//! `type` 1 is the state variable filter: Butterworth (-3 dB at the cutoff, flat passband),
//! 12 or 24 dB per octave. Trapezoidal stages, stable under fast cutoff changes. A 24 dB filter is
//! two stages with Butterworth Qs; the resonance raises the Q of the sharper stage.
//!
//! `mode`: 0 lp, 1 hp, 2 bp (24 dB), 3 lp12, 4 hp12, 5 bp12 (these six are the Python `filter`
//! modes, in its order), 6 notch12, 7 notch24 (the ladder has no notch, so these two always use
//! the state variable filter). `res` 0 to 0.4 as in the Python filter. State is f64, so a 20 Hz
//! cutoff at 96 kHz is clean.

use crate::common::{Bank, Core, Fx, PDef};
use crate::ladder_table as lt;
use engine::device::{ProcessCtx, Tail};
use std::f64::consts::PI;

pub const MODE: usize = 0;
pub const CUTOFF: usize = 1;
pub const RES: usize = 2;
pub const TYPE: usize = 3;

static DEFS: [PDef; 4] = [
    PDef::new("mode", "choice", 0.0, 7.0, 0.0).stepped(8),
    PDef::new("cutoff", "Hz", 20.0, 20000.0, 1000.0).log().smooth(10.0),
    PDef::new("res", "", 0.0, 0.4, 0.1).smooth(10.0),
    PDef::new("type", "choice", 0.0, 1.0, 0.0).stepped(2),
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

/// Output weights on the input of stage 1 and the outputs of stages 1 to 4, per mode 0 to 5.
const LADDER_OUT: [[f64; 5]; 6] = [
    [0.0, 0.0, 0.0, 0.0, 1.0],   // lp
    [1.0, -4.0, 6.0, -4.0, 1.0], // hp
    [0.0, 0.0, 1.0, -2.0, 1.0],  // bp
    [0.0, 0.0, 1.0, 0.0, 0.0],   // lp12
    [1.0, -2.0, 1.0, 0.0, 0.0],  // hp12
    [0.0, 0.0, -1.0, 1.0, 0.0],  // bp12
];

/// The ladder's coefficients for one cutoff and resonance.
#[derive(Clone, Copy)]
struct Ladder {
    /// Stage gain g / (1 + g) of the trapezoidal one-pole.
    gl: f64,
    /// Feedback.
    k: f64,
    /// Input gain.
    h: f64,
    w: [f64; 5],
}

impl Ladder {
    const fn unity() -> Ladder {
        Ladder { gl: 0.1, k: 0.4, h: 1.44, w: [0.0, 0.0, 0.0, 0.0, 1.0] }
    }

    /// Look the fit up for a cutoff and resonance (bilinear in log cutoff and resonance).
    fn new(mode: usize, fc: f64, res: f64, sr: f64) -> Ladder {
        let fcn = (fc / sr).clamp(lt::FC_LO, lt::FC_HI);
        let pos = ((fcn / lt::FC_LO).ln() / (lt::FC_HI / lt::FC_LO).ln() * (lt::N_FC - 1) as f64).clamp(0.0, (lt::N_FC - 1) as f64);
        let i0 = (pos.floor() as usize).min(lt::N_FC - 2);
        let fi = pos - i0 as f64;
        let rp = (res / 0.1).clamp(0.0, 3.999_999);
        let j0 = rp.floor() as usize;
        let fj = rp - j0 as f64;
        let tab = &lt::TABLE[mode % 3];
        let mut t = [0.0; 3];
        for (c, v) in t.iter_mut().enumerate() {
            let a = tab[i0][j0][c] * (1.0 - fj) + tab[i0][j0 + 1][c] * fj;
            let b = tab[i0 + 1][j0][c] * (1.0 - fj) + tab[i0 + 1][j0 + 1][c] * fj;
            *v = a * (1.0 - fi) + b * fi;
        }
        let fp = (fc * t[0]).min(sr * 0.49);
        let g = (PI * fp / sr).tan();
        let kref = 4.0 * (0.1 + 0.9 * res);
        let hp = mode == 1 || mode == 4;
        // the Python filter's input gain: 1.2 + 0.6 k for lp and bp, 1.2 for hp
        let h = if hp { 1.2 * t[2] } else { (1.2 + 0.6 * kref) * t[2] };
        Ladder { gl: g / (1.0 + g), k: kref * t[1], h, w: LADDER_OUT[mode] }
    }
}

pub struct FilterCore {
    sr: f64,
    stages: [Stage; 2],
    n: usize,
    out: Out,
    s: [[[f64; 2]; 2]; 2], // [channel][stage][ic1, ic2]
    ladder: Ladder,
    use_ladder: bool,
    z: [[f64; 4]; 2], // [channel][stage] trapezoidal states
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
        self.use_ladder = bank.get(TYPE) < 0.5 && mode < 6;
        if self.use_ladder {
            self.ladder = Ladder::new(mode as usize, fc, res, self.sr);
            return;
        }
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

    /// One sample through the ladder (one channel).
    #[inline(always)]
    fn ladder_sample(l: &Ladder, z: &mut [f64; 4], x: f64) -> f64 {
        let g = l.gl;
        let r = 1.0 - g;
        let t = x.tanh();
        // y4 = g^4 u + sc, with u = h t - k tanh(y4): solve for y4
        let g2 = g * g;
        let g4 = g2 * g2;
        let sc = r * (g2 * g * z[0] + g2 * z[1] + g * z[2] + z[3]);
        let mut y = (g4 * l.h * t + sc) / (1.0 + g4 * l.k);
        for _ in 0..3 {
            let th = y.tanh();
            let f = y - g4 * (l.h * t - l.k * th) - sc;
            y -= f / (1.0 + g4 * l.k * (1.0 - th * th));
        }
        let u = l.h * t - l.k * y.tanh();
        let mut prev = u;
        let mut out = l.w[0] * u;
        for st in 0..4 {
            let yi = g * prev + r * z[st];
            z[st] = flush(2.0 * yi - z[st]);
            out += l.w[st + 1] * yi;
            prev = yi;
        }
        out
    }
}

#[inline(always)]
fn flush(x: f64) -> f64 {
    if x.abs() < 1e-200 {
        0.0
    } else {
        x
    }
}

impl Core for FilterCore {
    const NAME: &'static str = "Filter";
    const TAG: [u8; 4] = *b"DFLT";
    fn defs() -> &'static [PDef] {
        &DEFS
    }
    fn create() -> Self {
        FilterCore {
            sr: 48000.0,
            stages: [Stage::default(); 2],
            n: 2,
            out: Out::Lp,
            s: [[[0.0; 2]; 2]; 2],
            ladder: Ladder::unity(),
            use_ladder: true,
            z: [[0.0; 4]; 2],
        }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        self.sr = sr;
    }
    fn tail(&self, _bank: &Bank) -> Tail {
        Tail::Frames((self.sr * 0.5) as u64)
    }
    fn reset(&mut self) {
        self.s = [[[0.0; 2]; 2]; 2];
        self.z = [[0.0; 4]; 2];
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
            if self.use_ladder {
                for ch in 0..2 {
                    y[ch] = Self::ladder_sample(&self.ladder, &mut self.z[ch], x[ch]);
                }
            } else {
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
            }
            ol[i] = y[0] as f32;
            or[i] = y[1] as f32;
        }
    }
}

pub type FilterFx = Fx<FilterCore>;
