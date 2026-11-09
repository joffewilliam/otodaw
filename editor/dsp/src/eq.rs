//! Parametric EQ: 8 bands. Each band is a bell, low or high shelf, notch, or a low or high cut
//! with a slope of 12, 24, 36 or 48 dB per octave (Butterworth sections). Minimum phase, no
//! latency. Band 1 has the parameters of the Python `eq` effect (`mode`, `freq`, `gain`, `q`,
//! `slope`); bands 2 to 8 repeat them as `b2_mode`, `b2_freq` and so on. Each band also has `on`.
//!
//! Modes: 0 lowcut, 1 highcut, 2 bell, 3 lowshelf, 4 highshelf, 5 notch.

use crate::biquad::{butter_q, rbj, Coef, Kind, State};
use crate::common::{Bank, Core, Fx, PDef};
use engine::device::{ProcessCtx, Tail};

pub const BANDS: usize = 8;
pub const PER_BAND: usize = 6;

pub const MODE: usize = 0;
pub const FREQ: usize = 1;
pub const GAIN: usize = 2;
pub const Q: usize = 3;
pub const SLOPE: usize = 4;
pub const ON: usize = 5;

macro_rules! bands {
    ($(($p:literal, $f:expr, $mode:expr, $on:expr)),* $(,)?) => {
        [$(
            PDef::new(concat!($p, "mode"), "choice", 0.0, 5.0, $mode).stepped(6),
            PDef::new(concat!($p, "freq"), "Hz", 20.0, 20000.0, $f).log().smooth(15.0),
            PDef::new(concat!($p, "gain"), "dB", -24.0, 18.0, 0.0).smooth(15.0),
            PDef::new(concat!($p, "q"), "", 0.1, 10.0, 0.7071).smooth(15.0),
            PDef::new(concat!($p, "slope"), "", 12.0, 48.0, 24.0).stepped(4),
            PDef::new(concat!($p, "on"), "", 0.0, 1.0, $on).smooth(10.0),
        )*]
    };
}

static DEFS: [PDef; BANDS * PER_BAND] = bands![
    ("", 1000.0, 2.0, 1.0),
    ("b2_", 80.0, 3.0, 0.0),
    ("b3_", 250.0, 2.0, 0.0),
    ("b4_", 600.0, 2.0, 0.0),
    ("b5_", 1500.0, 2.0, 0.0),
    ("b6_", 3500.0, 2.0, 0.0),
    ("b7_", 8000.0, 2.0, 0.0),
    ("b8_", 12000.0, 4.0, 0.0),
];

#[derive(Clone, Copy)]
struct Band {
    nsec: usize,
    c: [Coef; 4],
}

pub struct EqCore {
    sr: f64,
    bands: [Band; BANDS],
    st: [[[State; 4]; BANDS]; 2],
}

impl EqCore {
    fn update_band(&mut self, b: usize, bank: &Bank) {
        let o = b * PER_BAND;
        let mode = bank.get(o + MODE).round() as i32;
        let f = bank.get(o + FREQ) as f64;
        let g = bank.get(o + GAIN) as f64;
        let q = bank.get(o + Q) as f64;
        let slope = bank.get(o + SLOPE) as f64;
        let band = &mut self.bands[b];
        match mode {
            0 | 1 => {
                let sections = ((slope / 12.0).round() as usize).clamp(1, 4);
                let kind = if mode == 0 { Kind::HighPass } else { Kind::LowPass };
                band.nsec = sections;
                for k in 0..sections {
                    band.c[k] = rbj(kind, f, 0.0, butter_q(sections, k), self.sr);
                }
            }
            _ => {
                let kind = match mode {
                    2 => Kind::Bell,
                    3 => Kind::LowShelf,
                    4 => Kind::HighShelf,
                    _ => Kind::Notch,
                };
                band.nsec = 1;
                band.c[0] = rbj(kind, f, g, q, self.sr);
            }
        }
    }
}

impl Core for EqCore {
    const NAME: &'static str = "EQ";
    const TAG: [u8; 4] = *b"DEQ8";
    fn defs() -> &'static [PDef] {
        &DEFS
    }
    fn create() -> Self {
        EqCore { sr: 48000.0, bands: [Band { nsec: 1, c: [Coef::THRU; 4] }; BANDS], st: [[[State::default(); 4]; BANDS]; 2] }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        self.sr = sr;
    }
    fn tail(&self, _bank: &Bank) -> Tail {
        Tail::Frames((self.sr * 1.0) as u64)
    }
    fn reset(&mut self) {
        for ch in self.st.iter_mut() {
            for b in ch.iter_mut() {
                for s in b.iter_mut() {
                    s.clear();
                }
            }
        }
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            if bank.dirty_any() {
                let m = bank.dirty_mask();
                for b in 0..BANDS {
                    if (m >> (b * PER_BAND)) & 0x3f != 0 {
                        self.update_band(b, bank);
                    }
                }
                bank.clean();
            }
            let mut x = [il[i] as f64, ir[i] as f64];
            for b in 0..BANDS {
                let amt = bank.get(b * PER_BAND + ON);
                if amt <= 0.0 {
                    continue;
                }
                let band = &self.bands[b];
                for ch in 0..2 {
                    let mut y = x[ch];
                    for s in 0..band.nsec {
                        y = self.st[ch][b][s].run(&band.c[s], y);
                    }
                    x[ch] = if amt < 1.0 { x[ch] + (y - x[ch]) * amt as f64 } else { y };
                }
            }
            ol[i] = x[0] as f32;
            or[i] = x[1] as f32;
        }
    }
}

pub type ParametricEq = Fx<EqCore>;
