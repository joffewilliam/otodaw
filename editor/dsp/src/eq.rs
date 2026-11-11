//! Parametric EQ: 8 bands. Each band is a bell, low or high shelf, notch, or a low or high cut
//! with a slope of 12, 24, 36 or 48 dB per octave (Butterworth sections). Minimum phase, no
//! latency. Band 1 has the parameters of the Python `eq` effect (`mode`, `freq`, `gain`, `q`,
//! `slope`); bands 2 to 8 repeat them as `b2_mode`, `b2_freq` and so on. Each band also has `on`.
//!
//! Modes: 0 lowcut, 1 highcut, 2 bell, 3 lowshelf, 4 highshelf, 5 notch.
//!
//! The shapes are `biquad::matched`: they follow the analog shape up to the top of the band, where
//! the RBJ shapes of the Python `eq` squash (so above about a quarter of the sample rate the two
//! differ; below, they are the same within a small fraction of a dB).
//!
//! The sections are state-variable filters (`biquad::Svf`), so `freq`, `gain` and `q` can be
//! automated at any speed: the output stays bounded whatever the lane does. A change of `mode` or
//! `slope` runs the old and the new filter side by side for 8 ms and moves from one to the other.

use crate::biquad::{butter_q, matched, Kind, Svf, SvfState};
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
            PDef::new(concat!($p, "freq"), "Hz", 20.0, 20000.0, $f).log(),
            PDef::new(concat!($p, "gain"), "dB", -24.0, 18.0, 0.0),
            PDef::new(concat!($p, "q"), "", 0.1, 10.0, 0.7071),
            PDef::new(concat!($p, "slope"), "", 12.0, 48.0, 24.0).stepped(4),
            PDef::new(concat!($p, "on"), "", 0.0, 1.0, $on),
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

/// How long a change of `mode` or `slope` takes.
const SWITCH_MS: f64 = 8.0;

#[derive(Clone, Copy)]
struct Band {
    /// The mode and slope the coefficients are for; -1 before the first frame. A change waits
    /// for a running switch to end.
    mode: i32,
    slope: i32,
    nsec: usize,
    c: [Svf; 4],
    /// The filter before the last switch, while it fades out.
    old_nsec: usize,
    old_c: [Svf; 4],
    /// Frames left of the switch; 0: none.
    fade: u32,
}

const BAND0: Band = Band { mode: -1, slope: -1, nsec: 1, c: [Svf::THRU; 4], old_nsec: 1, old_c: [Svf::THRU; 4], fade: 0 };

pub struct EqCore {
    sr: f64,
    fade_len: u32,
    /// Look at every band's mode at the next frame (after a reset, or a switch has just ended).
    recheck: bool,
    bands: [Band; BANDS],
    st: [[[SvfState; 4]; BANDS]; 2],
    old_st: [[[SvfState; 4]; BANDS]; 2],
}

impl EqCore {
    fn update_band(&mut self, b: usize, bank: &Bank) {
        let o = b * PER_BAND;
        let mode = bank.get(o + MODE).round() as i32;
        let slope = bank.get(o + SLOPE).round() as i32;
        let band = &mut self.bands[b];
        if band.mode < 0 {
            band.mode = mode;
            band.slope = slope;
        } else if (mode != band.mode || slope != band.slope) && band.fade == 0 {
            band.old_nsec = band.nsec;
            band.old_c = band.c;
            for ch in 0..2 {
                // the new filter starts from the old one's state: its sections carry on
                self.old_st[ch][b] = self.st[ch][b];
            }
            band.fade = self.fade_len;
            band.mode = mode;
            band.slope = slope;
        }
        let f = bank.get(o + FREQ) as f64;
        let g = bank.get(o + GAIN) as f64;
        let q = bank.get(o + Q) as f64;
        match band.mode {
            0 | 1 => {
                let sections = ((band.slope as f64 / 12.0).round() as usize).clamp(1, 4);
                let kind = if band.mode == 0 { Kind::HighPass } else { Kind::LowPass };
                band.nsec = sections;
                for k in 0..sections {
                    band.c[k] = Svf::from_coef(&matched(kind, f, 0.0, butter_q(sections, k), self.sr));
                }
            }
            m => {
                let kind = match m {
                    2 => Kind::Bell,
                    3 => Kind::LowShelf,
                    4 => Kind::HighShelf,
                    _ => Kind::Notch,
                };
                band.nsec = 1;
                band.c[0] = Svf::from_coef(&matched(kind, f, g, q, self.sr));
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
        EqCore {
            sr: 48000.0,
            fade_len: 384,
            recheck: true,
            bands: [BAND0; BANDS],
            st: [[[SvfState::default(); 4]; BANDS]; 2],
            old_st: [[[SvfState::default(); 4]; BANDS]; 2],
        }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        self.sr = sr;
        self.fade_len = ((SWITCH_MS * 0.001 * sr).round() as u32).max(1);
    }
    fn tail(&self, _bank: &Bank) -> Tail {
        Tail::Frames((self.sr * 1.0) as u64)
    }
    fn reset(&mut self) {
        for ch in self.st.iter_mut().chain(self.old_st.iter_mut()) {
            for b in ch.iter_mut() {
                for s in b.iter_mut() {
                    s.clear();
                }
            }
        }
        for b in self.bands.iter_mut() {
            b.fade = 0;
            b.mode = -1;
        }
        self.recheck = true;
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            if bank.dirty_any() || self.recheck {
                let m = bank.dirty_mask();
                for b in 0..BANDS {
                    let o = b * PER_BAND;
                    let band = &self.bands[b];
                    let late = self.recheck && band.fade == 0 && (bank.get(o + MODE).round() as i32 != band.mode || bank.get(o + SLOPE).round() as i32 != band.slope);
                    if (m >> o) & 0x3f != 0 || late {
                        self.update_band(b, bank);
                    }
                }
                bank.clean();
                self.recheck = false;
            }
            let mut x = [il[i] as f64, ir[i] as f64];
            for b in 0..BANDS {
                let amt = bank.get(b * PER_BAND + ON);
                let band = &mut self.bands[b];
                if amt <= 0.0 {
                    if band.fade > 0 {
                        band.fade = 0;
                        self.recheck = true;
                    }
                    continue;
                }
                for ch in 0..2 {
                    let mut y = x[ch];
                    for s in 0..band.nsec {
                        y = self.st[ch][b][s].run(&band.c[s], y);
                    }
                    if band.fade > 0 {
                        let t = 1.0 - band.fade as f64 / self.fade_len as f64;
                        let mut y0 = x[ch];
                        for s in 0..band.old_nsec {
                            y0 = self.old_st[ch][b][s].run(&band.old_c[s], y0);
                        }
                        y = y0 + (y - y0) * t;
                    }
                    x[ch] = if amt < 1.0 { x[ch] + (y - x[ch]) * amt as f64 } else { y };
                }
                if band.fade > 0 {
                    band.fade -= 1;
                    self.recheck |= band.fade == 0;
                }
            }
            ol[i] = x[0] as f32;
            or[i] = x[1] as f32;
        }
    }
}

pub type ParametricEq = Fx<EqCore>;
