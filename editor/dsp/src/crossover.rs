//! The band split shared by `multiband` and `splitter`: Linkwitz-Riley 4th-order crossovers in a
//! tree, each crossover two cascaded Butterworth state-variable filters. A state-variable filter
//! stays stable and quiet when its frequency moves, so a crossover can move while audio runs.
//!
//! The tree: crossover 1 splits the input into a low and a high; crossover 2 splits that high;
//! crossover 3 splits its high. The low outputs then pass allpass filters of the crossovers above
//! them, so the four bands add up to the input through three allpasses: a flat magnitude to the
//! precision of the math.
//!
//! A crossover not in use (fewer bands asked for) glides to the top of the audio range, so the
//! band it would split off is empty. Changing the band count moves that glide and never switches
//! the tree, so it never clicks.

use crate::common::{flush64, one_pole_coef};
use std::f64::consts::PI;

pub const BANDS: usize = 4;
pub const CROSSOVERS: usize = 3;

/// The time constant of a crossover move, ms.
const GLIDE_MS: f32 = 15.0;

#[derive(Clone, Copy)]
struct Coef {
    k: f64,
    a1: f64,
    a2: f64,
    a3: f64,
}

impl Coef {
    const NONE: Coef = Coef { k: 0.0, a1: 1.0, a2: 0.0, a3: 0.0 };

    fn at(f: f64, sr: f64) -> Coef {
        let g = (PI * f / sr).tan();
        let k = std::f64::consts::SQRT_2;
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        Coef { k, a1, a2, a3: g * a2 }
    }
}

/// One Butterworth state-variable filter (topology-preserving transform). Returns low, band, high.
#[derive(Clone, Copy, Default)]
struct Svf {
    s1: f64,
    s2: f64,
}

impl Svf {
    #[inline(always)]
    fn run(&mut self, c: &Coef, x: f64) -> (f64, f64, f64) {
        let v3 = x - self.s2;
        let v1 = c.a1 * self.s1 + c.a2 * v3;
        let v2 = self.s2 + c.a2 * self.s1 + c.a3 * v3;
        self.s1 = flush64(2.0 * v1 - self.s1);
        self.s2 = flush64(2.0 * v2 - self.s2);
        (v2, v1, x - c.k * v1 - v2)
    }

    /// Second-order allpass with this filter's poles: `input - 2 k band`.
    #[inline(always)]
    fn allpass(&mut self, c: &Coef, x: f64) -> f64 {
        let (_, b, _) = self.run(c, x);
        x - 2.0 * c.k * b
    }
}

#[derive(Clone, Copy, Default)]
struct Split {
    /// The first stage, shared by the low and the high.
    first: Svf,
    low2: Svf,
    high2: Svf,
}

impl Split {
    #[inline(always)]
    fn run(&mut self, c: &Coef, x: f64) -> (f64, f64) {
        let (lp, _, hp) = self.first.run(c, x);
        let (low, _, _) = self.low2.run(c, lp);
        let (_, _, high) = self.high2.run(c, hp);
        (low, high)
    }
}

#[derive(Clone, Copy, Default)]
struct Channel {
    split: [Split; CROSSOVERS],
    /// The lowest band's allpasses of crossovers 2 and 3, and the next band's of crossover 3.
    low_ap: [Svf; 2],
    next_ap: Svf,
}

/// The tree for both channels.
pub struct Crossover {
    sr: f64,
    top: f64,
    glide: f64,
    /// Log of each crossover frequency: where it is and where it is going.
    at: [f64; CROSSOVERS],
    to: [f64; CROSSOVERS],
    coef: [Coef; CROSSOVERS],
    ch: [Channel; 2],
    /// After a reset the first `set` jumps instead of gliding.
    fresh: bool,
}

impl Crossover {
    pub fn new() -> Crossover {
        Crossover { sr: 48000.0, top: 20000.0, glide: 0.0, at: [0.0; CROSSOVERS], to: [0.0; CROSSOVERS], coef: [Coef::NONE; CROSSOVERS], ch: [Channel::default(); 2], fresh: true }
    }

    pub fn prepare(&mut self, sr: f64) {
        self.sr = sr;
        self.top = (sr * 0.45).min(20000.0);
        self.glide = one_pole_coef(GLIDE_MS, sr) as f64;
    }

    pub fn reset(&mut self) {
        self.ch = [Channel::default(); 2];
        self.fresh = true;
    }

    /// The frequencies to reach for `bands` bands (2 to 4) with these crossover settings. They are
    /// kept rising, so crossover 2 never goes below crossover 1.
    pub fn set(&mut self, bands: usize, f: [f32; CROSSOVERS]) {
        let mut low = 10.0f64;
        for k in 0..CROSSOVERS {
            let v = if k + 1 < bands { (f[k] as f64).max(low).min(self.top) } else { self.top };
            low = (v * 1.05).min(self.top);
            self.to[k] = v.ln();
        }
        if self.fresh {
            self.fresh = false;
            for k in 0..CROSSOVERS {
                self.at[k] = self.to[k];
                self.coef[k] = Coef::at(self.at[k].exp(), self.sr);
            }
        }
    }

    /// One frame of the frequency glides. Call once per frame, before `split`.
    #[inline]
    pub fn glide(&mut self) {
        for k in 0..CROSSOVERS {
            if self.at[k] != self.to[k] {
                self.at[k] += (self.to[k] - self.at[k]) * self.glide;
                if (self.to[k] - self.at[k]).abs() < 1e-6 {
                    self.at[k] = self.to[k];
                }
                self.coef[k] = Coef::at(self.at[k].exp(), self.sr);
            }
        }
    }

    /// The four bands of one channel's sample `x`.
    #[inline(always)]
    pub fn split(&mut self, channel: usize, x: f64) -> [f64; BANDS] {
        let c = &self.coef;
        let s = &mut self.ch[channel];
        let (low1, high1) = s.split[0].run(&c[0], x);
        let (low2, high2) = s.split[1].run(&c[1], high1);
        let (low3, high3) = s.split[2].run(&c[2], high2);
        let b0 = s.low_ap[0].allpass(&c[1], low1);
        let b0 = s.low_ap[1].allpass(&c[2], b0);
        let b1 = s.next_ap.allpass(&c[2], low2);
        [b0, b1, low3, high3]
    }
}

impl Default for Crossover {
    fn default() -> Self {
        Crossover::new()
    }
}
