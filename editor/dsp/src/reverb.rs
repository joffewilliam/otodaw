//! Reverb: a feedback delay network of 8 lines with a Householder mixing matrix, four allpass
//! diffusers on the input, a one-pole damper in every line (the highs die faster than the
//! lows), slow modulation of the line lengths against metallic ringing, and decorrelated
//! stereo taps.
//!
//! The parameters are those of the Python `reverb` (`size`, `wet`, `damping`, `predelay`,
//! `lowcut`, `highcut`, `width`) and the wet and dry mix is a cross-fade, `out = (1 - wet) * in +
//! wet * reverb`. As in the Python effect, the wet signal is scaled so its energy equals the
//! (filtered) input's energy at the mid frequencies, so the reverb never adds level: with a
//! damper, bright input comes out quieter than it went in, never louder.
//!
//! `size` sets both the room (the line lengths) and the decay time: 0.05 gives a decay of about
//! 0.4 s, 0.5 about 1.5 s, 0.85 about 4.5 s (60 dB, at the mid frequencies).

use crate::biquad::{rbj, Coef, Kind, State};
use crate::common::{flush, Bank, Core, Fx, PDef, Ring};
use engine::device::{ProcessCtx, Tail};

pub const SIZE: usize = 0;
pub const WET: usize = 1;
pub const DAMPING: usize = 2;
pub const PREDELAY: usize = 3;
pub const LOWCUT: usize = 4;
pub const HIGHCUT: usize = 5;
pub const WIDTH: usize = 6;

static DEFS: [PDef; 7] = [
    PDef::new("size", "frac", 0.05, 0.85, 0.5).smooth(150.0),
    PDef::new("wet", "frac", 0.0, 1.0, 0.2),
    PDef::new("damping", "frac", 0.2, 1.0, 0.5).smooth(50.0),
    PDef::new("predelay", "ms", 0.0, 200.0, 10.0).smooth(50.0),
    PDef::new("lowcut", "Hz", 80.0, 2000.0, 200.0).log(),
    PDef::new("highcut", "Hz", 1000.0, 20000.0, 9000.0).log(),
    PDef::new("width", "frac", 0.0, 1.0, 1.0),
];

const N: usize = 8;
/// Line lengths in ms at size 1.0 of the scale (mutually prime-ish when rounded to samples).
const LINE_MS: [f32; N] = [29.7, 37.1, 41.1, 43.7, 53.1, 59.3, 67.9, 73.1];
/// Allpass diffuser delays in ms, left and right.
const AP_L: [f32; 4] = [5.1, 7.7, 11.9, 16.3];
const AP_R: [f32; 4] = [5.7, 8.3, 12.7, 17.9];
const AP_G: f32 = 0.6;
/// Orthogonal sign patterns (rows of a Hadamard matrix): input injection and output taps.
const INJ_L: [f32; N] = [1.0, 1.0, -1.0, -1.0, 1.0, 1.0, -1.0, -1.0];
const INJ_R: [f32; N] = [1.0, -1.0, -1.0, 1.0, 1.0, -1.0, -1.0, 1.0];
const OUT_L: [f32; N] = [1.0, -1.0, 1.0, -1.0, 1.0, -1.0, 1.0, -1.0];
const OUT_R: [f32; N] = [1.0, 1.0, 1.0, 1.0, -1.0, -1.0, -1.0, -1.0];

struct Line {
    ring: Ring,
    len: f32,
    g: f32,
    lp: f32,
    phase: f32,
    rate: f32,
}

struct Allpass {
    ring: Ring,
    d: usize,
}

impl Allpass {
    fn new(ms: f32, sr: f64) -> Allpass {
        let d = ((ms as f64 * 0.001 * sr).round() as usize).max(2);
        Allpass { ring: Ring::new(d + 2), d }
    }
    #[inline(always)]
    fn run(&mut self, x: f32) -> f32 {
        let z = self.ring.tap(self.d - 1);
        let w = x - AP_G * z;
        self.ring.push(flush(w));
        z + AP_G * w
    }
}

pub struct ReverbCore {
    sr: f64,
    lines: Vec<Line>,
    ap: [Vec<Allpass>; 2],
    pre: [Ring; 2],
    hp: Coef,
    lp: Coef,
    hp_s: [State; 2],
    lp_s: [State; 2],
    k_out: f32,
    t60: f64,
    damp: f32,
    wet_scale_len: f32,
}

fn t60_of(size: f64) -> f64 {
    0.35 * (4.5f64 / 0.35).powf((size - 0.05) / 0.8)
}

impl ReverbCore {
    fn update_size(&mut self, size: f64) {
        let scale = (0.5 + 1.5 * size) as f32;
        let mut sum_len = 0.0;
        for (i, l) in self.lines.iter_mut().enumerate() {
            l.len = LINE_MS[i] * 0.001 * scale * self.sr as f32;
            sum_len += l.len as f64;
        }
        self.t60 = t60_of(size);
        let mean_len = sum_len / N as f64;
        for l in self.lines.iter_mut() {
            // 60 dB in t60 seconds: the gain per pass through this line
            l.g = 10f64.powf(-3.0 * (l.len as f64 / self.sr) / self.t60) as f32;
        }
        // wet energy = input energy at the mid frequencies (see the module notes)
        self.k_out = ((4.0 * 13.8155 * mean_len) / (self.t60 * self.sr)).sqrt() as f32;
        self.wet_scale_len = mean_len as f32;
    }
}

impl Core for ReverbCore {
    const NAME: &'static str = "Reverb";
    const TAG: [u8; 4] = *b"DRVB";
    fn defs() -> &'static [PDef] {
        &DEFS
    }
    fn create() -> Self {
        ReverbCore {
            sr: 48000.0,
            lines: vec![],
            ap: [vec![], vec![]],
            pre: [Ring::new(16), Ring::new(16)],
            hp: Coef::THRU,
            lp: Coef::THRU,
            hp_s: [State::default(); 2],
            lp_s: [State::default(); 2],
            k_out: 1.0,
            t60: 1.0,
            damp: 0.3,
            wet_scale_len: 1.0,
        }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        self.sr = sr;
        // room for the longest line at the largest size, plus modulation
        let max_len = (LINE_MS[N - 1] as f64 * 0.001 * 2.0 * 1.1 * sr) as usize + 64;
        self.lines = (0..N)
            .map(|i| Line { ring: Ring::new(max_len), len: 1000.0, g: 0.5, lp: 0.0, phase: i as f32 * 0.7, rate: 0.11 + 0.037 * i as f32 })
            .collect();
        self.ap = [AP_L.iter().map(|&m| Allpass::new(m, sr)).collect(), AP_R.iter().map(|&m| Allpass::new(m, sr)).collect()];
        let pre = (0.2 * sr) as usize + 8;
        self.pre = [Ring::new(pre), Ring::new(pre)];
        self.update_size(0.5);
    }
    fn tail(&self, bank: &Bank) -> Tail {
        let t = t60_of(bank.target(SIZE)) + bank.target(PREDELAY) * 0.001;
        Tail::Frames((t * self.sr) as u64)
    }
    fn reset(&mut self) {
        for l in self.lines.iter_mut() {
            l.ring.clear();
            l.lp = 0.0;
        }
        for c in self.ap.iter_mut() {
            for a in c.iter_mut() {
                a.ring.clear();
            }
        }
        self.pre[0].clear();
        self.pre[1].clear();
        self.hp_s = [State::default(); 2];
        self.lp_s = [State::default(); 2];
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        if self.lines.is_empty() {
            return;
        }
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        let two_pi_over_sr = (2.0 * std::f64::consts::PI / self.sr) as f32;
        let mod_depth = (0.0004 * self.sr) as f32; // 0.4 ms
        let norm = 1.0 / (N as f32).sqrt();
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            if bank.dirty_any() {
                if bank.is_dirty(SIZE) {
                    self.update_size(bank.get(SIZE) as f64);
                }
                if bank.is_dirty(DAMPING) {
                    self.damp = (bank.get(DAMPING) * 0.7).min(0.9);
                }
                if bank.is_dirty(LOWCUT) {
                    self.hp = rbj(Kind::HighPass, bank.get(LOWCUT) as f64, 0.0, 0.7071, self.sr);
                }
                if bank.is_dirty(HIGHCUT) {
                    self.lp = rbj(Kind::LowPass, bank.get(HIGHCUT) as f64, 0.0, 0.7071, self.sr);
                }
                bank.clean();
            }
            let (xl, xr) = (il[i], ir[i]);
            // pre-delay and input filters
            let pd = (bank.get(PREDELAY) as f64 * 0.001 * self.sr) as usize;
            self.pre[0].push(xl);
            self.pre[1].push(xr);
            let mut inp = [self.pre[0].tap(pd), self.pre[1].tap(pd)];
            for ch in 0..2 {
                let h = self.hp_s[ch].run(&self.hp, inp[ch] as f64);
                inp[ch] = self.lp_s[ch].run(&self.lp, h) as f32;
            }
            // diffusion
            let mut dl = inp[0];
            for a in self.ap[0].iter_mut() {
                dl = a.run(dl);
            }
            let mut dr = inp[1];
            for a in self.ap[1].iter_mut() {
                dr = a.run(dr);
            }
            // the lines: read, damp, gain
            let d = self.damp;
            let mut y = [0f32; N];
            let mut sum = 0.0;
            for (k, l) in self.lines.iter_mut().enumerate() {
                l.phase += l.rate * two_pi_over_sr;
                if l.phase > std::f32::consts::TAU {
                    l.phase -= std::f32::consts::TAU;
                }
                let dd = (l.len + mod_depth * l.phase.sin() - 1.0).max(2.0);
                let v = l.ring.read_cubic(dd);
                l.lp = flush((1.0 - d) * v + d * l.lp);
                y[k] = l.g * l.lp;
                sum += y[k];
            }
            // Householder feedback plus the injected input
            let h = 2.0 / N as f32 * sum;
            let (mut ol_s, mut or_s) = (0.0, 0.0);
            for (k, l) in self.lines.iter_mut().enumerate() {
                let inj = 0.5 * (INJ_L[k] * dl + INJ_R[k] * dr);
                l.ring.push(flush(y[k] - h + inj));
                ol_s += OUT_L[k] * y[k];
                or_s += OUT_R[k] * y[k];
            }
            let (wl, wr) = (ol_s * norm * self.k_out, or_s * norm * self.k_out);
            // width: scale the side
            let w = bank.get(WIDTH);
            let (m, s) = (0.5 * (wl + wr), 0.5 * (wl - wr));
            let (wl, wr) = (m + w * s, m - w * s);
            let wet = bank.get(WET);
            ol[i] = xl + (wl - xl) * wet;
            or[i] = xr + (wr - xr) * wet;
        }
    }
}

pub type ReverbFx = Fx<ReverbCore>;
