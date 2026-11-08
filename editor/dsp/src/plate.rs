//! Plate reverb: the figure-eight "tank" of Jon Dattorro's 1997 AES paper ("Effect Design, part 1",
//! a published algorithm). The input is the mono sum of both channels, filtered by `lowcut` and
//! `highcut` (6 dB per octave), delayed by `predelay`, and spread by four series allpass filters.
//! Two branches follow, each: a modulated allpass, a delay, a damping low-pass, a gain of `decay`,
//! an allpass and a second delay. Each branch feeds the other. The stereo output is the sum and
//! difference of 14 taps into the delays, so the sound is dense from the first milliseconds and
//! has no flutter. The delay lengths are the paper's for 29761 Hz and scale with the sample rate.
//!
//! `decay` is the gain of each branch per pass (the reverb time grows with it), `damping` is how
//! much of the highs each pass takes away. `wet` is a cross-fade, as for `reverb`.

use crate::biquad::OnePole;
use crate::common::{flush, Bank, Core, Fx, PDef, Ring};
use engine::device::{ProcessCtx, Tail};

pub const DECAY: usize = 0;
pub const DAMPING: usize = 1;
pub const WET: usize = 2;
pub const PREDELAY: usize = 3;
pub const LOWCUT: usize = 4;
pub const HIGHCUT: usize = 5;
pub const WIDTH: usize = 6;

static DEFS: [PDef; 7] = [
    PDef::new("decay", "frac", 0.05, 0.85, 0.5).smooth(100.0),
    PDef::new("damping", "frac", 0.0, 1.0, 0.4).smooth(50.0),
    PDef::new("wet", "frac", 0.0, 1.0, 0.25),
    PDef::new("predelay", "ms", 0.0, 200.0, 0.0).smooth(50.0),
    PDef::new("lowcut", "Hz", 20.0, 2000.0, 100.0).log(),
    PDef::new("highcut", "Hz", 1000.0, 20000.0, 10000.0).log(),
    PDef::new("width", "frac", 0.0, 1.0, 1.0),
];

const DESIGN_RATE: f64 = 29761.0;
/// Input diffusion allpass lengths and gains.
const IN_AP: [(usize, f32); 4] = [(142, 0.75), (107, 0.75), (379, 0.625), (277, 0.625)];
/// Per branch: modulated allpass, delay 1, allpass, delay 2.
const LEFT: [usize; 4] = [672, 4453, 1800, 3720];
const RIGHT: [usize; 4] = [908, 4217, 2656, 2111];
const TANK_AP1_GAIN: f32 = 0.7;
/// Modulation: excursion in samples at the design rate, and rate in Hz.
const MOD_DEPTH: f64 = 16.0;
const MOD_RATE: [f64; 2] = [1.0, 0.85];
/// Output taps (delay index 0..4 as the branch's four stages, offset), with signs: left output.
const TAPS_L: [(usize, usize, usize, f32); 7] = [(1, 1, 266, 1.0), (1, 1, 2974, 1.0), (1, 3, 1913, -1.0), (1, 4, 1996, 1.0), (0, 1, 1990, -1.0), (0, 3, 187, -1.0), (0, 4, 1066, -1.0)];
const TAPS_R: [(usize, usize, usize, f32); 7] = [(0, 1, 353, 1.0), (0, 1, 3627, 1.0), (0, 3, 1228, -1.0), (0, 4, 2673, 1.0), (1, 1, 2111, -1.0), (1, 3, 335, -1.0), (1, 4, 121, -1.0)];
/// Gain from the 14 taps to the output, so that a wet signal carries about the energy of the input at the default settings.
const OUT_GAIN: f32 = 0.915;

fn scaled(len: usize, sr: f64) -> usize {
    ((len as f64 * sr / DESIGN_RATE).round() as usize).max(2)
}

/// A delay of `len` samples with taps.
struct Dl {
    ring: Ring,
    len: usize,
}

impl Dl {
    fn new(len: usize, extra: usize) -> Dl {
        Dl { ring: Ring::new(len + extra), len }
    }
    #[inline(always)]
    fn out(&self) -> f32 {
        self.ring.tap(self.len - 1)
    }
    #[inline(always)]
    fn tap(&self, off: usize) -> f32 {
        self.ring.tap(off.min(self.len) - 1)
    }
    fn clear(&mut self) {
        self.ring.clear();
    }
}

/// Schroeder allpass with an optional fractional (modulated) read.
struct Ap {
    d: Dl,
}

impl Ap {
    #[inline(always)]
    fn run(&mut self, x: f32, g: f32, wiggle: f32) -> f32 {
        let held = if wiggle == 0.0 { self.d.out() } else { self.d.ring.read_lin((self.d.len as f32 - 1.0 + wiggle).max(0.0)) };
        let v = flush(x - g * held);
        self.d.ring.push(v);
        held + g * v
    }
}

struct Branch {
    ap1: Ap,
    d1: Dl,
    ap2: Ap,
    d2: Dl,
    damp: f32,
}

impl Branch {
    fn new(lens: &[usize; 4], sr: f64) -> Branch {
        let depth = (MOD_DEPTH * sr / DESIGN_RATE).ceil() as usize + 4;
        Branch {
            ap1: Ap { d: Dl::new(scaled(lens[0], sr), depth) },
            d1: Dl::new(scaled(lens[1], sr), 4),
            ap2: Ap { d: Dl::new(scaled(lens[2], sr), 4) },
            d2: Dl::new(scaled(lens[3], sr), 4),
            damp: 0.0,
        }
    }
    fn clear(&mut self) {
        self.ap1.d.clear();
        self.d1.clear();
        self.ap2.d.clear();
        self.d2.clear();
        self.damp = 0.0;
    }
    /// One sample: `x` is the diffused input plus the other branch's output.
    #[inline(always)]
    fn run(&mut self, x: f32, wiggle: f32, decay: f32, damping: f32, g2: f32) -> f32 {
        let a = self.ap1.run(x, TANK_AP1_GAIN, wiggle);
        self.d1.ring.push(a);
        let o = self.d1.out();
        self.damp = flush(o * (1.0 - damping) + self.damp * damping);
        let b = self.ap2.run(self.damp * decay, g2, 0.0);
        self.d2.ring.push(b);
        self.d2.out()
    }
    /// The delay stages by index, for the output taps: 1 = delay 1, 3 = the allpass, 4 = delay 2.
    #[inline(always)]
    fn tap(&self, stage: usize, off: usize) -> f32 {
        match stage {
            1 => self.d1.tap(off),
            3 => self.ap2.d.tap(off),
            _ => self.d2.tap(off),
        }
    }
}

pub struct PlateCore {
    sr: f64,
    hp: [OnePole; 2],
    lp: [OnePole; 2],
    pre: Ring,
    diffusers: Vec<Ap>,
    branches: [Branch; 2],
    /// Each branch's last output, which the other takes in.
    last: [f32; 2],
    phase: [f64; 2],
    wet1: f32,
    wet2: f32,
    taps_l: [(usize, usize, usize, f32); 7],
    taps_r: [(usize, usize, usize, f32); 7],
}

fn scale_taps(t: &[(usize, usize, usize, f32); 7], sr: f64) -> [(usize, usize, usize, f32); 7] {
    let mut o = *t;
    for x in o.iter_mut() {
        x.2 = scaled(x.2, sr);
    }
    o
}

impl PlateCore {
    fn update_width(&mut self, width: f32) {
        self.wet1 = OUT_GAIN * (width * 0.5 + 0.5);
        self.wet2 = OUT_GAIN * (1.0 - width) * 0.5;
    }
    /// Seconds one trip round the figure eight takes.
    fn loop_seconds(&self) -> f64 {
        let l: usize = self.branches.iter().map(|b| b.ap1.d.len + b.d1.len + b.ap2.d.len + b.d2.len).sum();
        l as f64 / self.sr
    }
}

impl Core for PlateCore {
    const NAME: &'static str = "Plate Reverb";
    const TAG: [u8; 4] = *b"DPLT";
    fn defs() -> &'static [PDef] {
        &DEFS
    }
    fn create() -> Self {
        let mut c = PlateCore {
            sr: 48000.0,
            hp: [OnePole::default(); 2],
            lp: [OnePole::default(); 2],
            pre: Ring::new(16),
            diffusers: vec![],
            branches: [Branch::new(&LEFT, 48000.0), Branch::new(&RIGHT, 48000.0)],
            last: [0.0; 2],
            phase: [0.0, 0.25],
            wet1: 0.0,
            wet2: 0.0,
            taps_l: scale_taps(&TAPS_L, 48000.0),
            taps_r: scale_taps(&TAPS_R, 48000.0),
        };
        c.update_width(1.0);
        c
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        self.sr = sr;
        self.pre = Ring::new((0.2 * sr) as usize + 8);
        self.diffusers = IN_AP.iter().map(|&(l, _)| Ap { d: Dl::new(scaled(l, sr), 4) }).collect();
        self.branches = [Branch::new(&LEFT, sr), Branch::new(&RIGHT, sr)];
        self.taps_l = scale_taps(&TAPS_L, sr);
        self.taps_r = scale_taps(&TAPS_R, sr);
        self.update_width(1.0);
    }
    fn tail(&self, bank: &Bank) -> Tail {
        // each trip round the loop passes both decay gains: 60 dB is ln(0.001) / ln(decay^2) trips
        let d = bank.target(DECAY).clamp(0.05, 0.99);
        let trips = (1e-3f64).ln() / (d * d).ln();
        let pre = bank.target(PREDELAY) * 0.001;
        Tail::Frames(((trips * self.loop_seconds() + pre + 0.2) * self.sr) as u64)
    }
    fn reset(&mut self) {
        for k in 0..2 {
            self.hp[k].clear();
            self.lp[k].clear();
            self.branches[k].clear();
        }
        self.pre.clear();
        for a in self.diffusers.iter_mut() {
            a.d.clear();
        }
        self.last = [0.0; 2];
        self.phase = [0.0, 0.25];
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        if self.diffusers.is_empty() {
            return;
        }
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        let depth = (MOD_DEPTH * self.sr / DESIGN_RATE) as f32;
        let step = [MOD_RATE[0] / self.sr, MOD_RATE[1] / self.sr];
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            if bank.dirty_any() {
                if bank.is_dirty(WIDTH) {
                    self.update_width(bank.get(WIDTH));
                }
                if bank.is_dirty(LOWCUT) {
                    for f in self.hp.iter_mut() {
                        f.design(true, bank.get(LOWCUT) as f64, self.sr);
                    }
                }
                if bank.is_dirty(HIGHCUT) {
                    for f in self.lp.iter_mut() {
                        f.design(false, bank.get(HIGHCUT) as f64, self.sr);
                    }
                }
                bank.clean();
            }
            let (xl, xr) = (il[i], ir[i]);
            let fl = self.lp[0].run(self.hp[0].run(xl as f64)) as f32;
            let fr = self.lp[1].run(self.hp[1].run(xr as f64)) as f32;
            self.pre.push(0.5 * (fl + fr));
            let pd = (bank.get(PREDELAY) as f64 * 0.001 * self.sr) as usize;
            let mut d = self.pre.tap(pd);
            for (a, &(_, g)) in self.diffusers.iter_mut().zip(IN_AP.iter()) {
                d = a.run(d, g, 0.0);
            }
            let decay = bank.get(DECAY);
            let g2 = (decay + 0.15).clamp(0.25, 0.5);
            let damping = bank.get(DAMPING) * 0.95;
            let mut wig = [0f32; 2];
            for k in 0..2 {
                self.phase[k] += step[k];
                if self.phase[k] >= 1.0 {
                    self.phase[k] -= 1.0;
                }
                wig[k] = depth * (self.phase[k] * std::f64::consts::TAU).sin() as f32;
            }
            let (ll, lr) = (self.last[0], self.last[1]);
            let new_l = self.branches[0].run(d + lr * decay, wig[0], decay, damping, g2);
            let new_r = self.branches[1].run(d + ll * decay, wig[1], decay, damping, g2);
            self.last = [new_l, new_r];
            let (mut yl, mut yr) = (0f32, 0f32);
            for &(b, s, off, sign) in &self.taps_l {
                yl += sign * self.branches[b].tap(s, off);
            }
            for &(b, s, off, sign) in &self.taps_r {
                yr += sign * self.branches[b].tap(s, off);
            }
            let wl = yl * self.wet1 + yr * self.wet2;
            let wr = yr * self.wet1 + yl * self.wet2;
            let wet = bank.get(WET);
            ol[i] = xl * (1.0 - wet) + wl * wet;
            or[i] = xr * (1.0 - wet) + wr * wet;
        }
    }
}

pub type PlateFx = Fx<PlateCore>;
