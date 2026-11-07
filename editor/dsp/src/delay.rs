//! Delay: tempo-synced (the time is in beats, from the transport tempo), with feedback, a
//! ping-pong blend, and low-cut and high-cut filters on the wet signal. As in the Python `delay`
//! the loop itself is unfiltered (every repeat is the previous one times `feedback`) and the
//! echo is filtered once, outside the loop, by a 6 dB/oct high-pass and a 6 dB/oct low-pass
//! (the same first-order filters as Pedalboard's). So all repeats get the same filter, and a
//! repeat is not darker than the first. The wet and dry mix is a cross-fade, as in the Python
//! `delay`: `out = (1 - wet) * in + wet * echo`.
//!
//! The delay is a whole number of frames, cut down from the exact time as Pedalboard's delay
//! does (the time is first rounded to f32, which matters for times such as 0.45 s that are not
//! exact in f32). A jump in the delay time (a new note value, a tempo change) cross-fades from
//! the old delay to the new one over 30 ms, so it neither clicks nor bends pitch. Small moves
//! (a tempo ramp, an automated time) glide at up to 5% pitch change. The longest delay is 12 s;
//! at a tempo too slow for the time, the delay stops at 12 s.

use crate::biquad::OnePole;
use crate::common::{beats_to_s, flush, Bank, Core, Fx, PDef, Ring};
use engine::device::{ProcessCtx, Tail};

pub const TIME: usize = 0;
pub const FEEDBACK: usize = 1;
pub const WET: usize = 2;
pub const LOWCUT: usize = 3;
pub const HIGHCUT: usize = 4;
pub const PINGPONG: usize = 5;

const MAX_S: f64 = 12.0;

static DEFS: [PDef; 6] = [
    PDef::new("time", "beats", 1.0 / 16.0, 8.0, 0.5).log().smooth(20.0),
    PDef::new("feedback", "frac", 0.0, 0.6, 0.3),
    PDef::new("wet", "frac", 0.0, 1.0, 0.25),
    PDef::new("lowcut", "Hz", 20.0, 2000.0, 200.0).log(),
    PDef::new("highcut", "Hz", 1000.0, 20000.0, 8000.0).log(),
    PDef::new("pingpong", "frac", 0.0, 1.0, 0.0),
];

pub struct DelayCore {
    sr: f64,
    bpm: f64,
    ring: [Ring; 2],
    d: f32,
    d_new: f32,
    fade: f32,
    fading: bool,
    fade_step: f32,
    d_init: bool,
    hp: [OnePole; 2],
    lp: [OnePole; 2],
}

impl Core for DelayCore {
    const NAME: &'static str = "Delay";
    const TAG: [u8; 4] = *b"DDLY";
    fn defs() -> &'static [PDef] {
        &DEFS
    }
    fn create() -> Self {
        DelayCore {
            sr: 48000.0,
            bpm: 120.0,
            ring: [Ring::new(16), Ring::new(16)],
            d: 0.0,
            d_new: 0.0,
            fade: 0.0,
            fading: false,
            fade_step: 0.0,
            d_init: false,
            hp: [OnePole::default(); 2],
            lp: [OnePole::default(); 2],
        }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        self.sr = sr;
        let n = (sr * MAX_S) as usize + 8;
        self.ring = [Ring::new(n), Ring::new(n)];
        self.fade_step = (1.0 / (0.030 * sr)) as f32;
        self.d_init = false;
    }
    fn tail(&self, bank: &Bank) -> Tail {
        let t = beats_to_s(bank.target(TIME), self.bpm).min(MAX_S);
        let fb = bank.target(FEEDBACK);
        let repeats = if fb < 1e-3 { 1.0 } else { ((1e-3f64).ln() / fb.ln()).ceil().max(1.0) + 1.0 };
        Tail::Frames(((t * repeats).min(60.0) * self.sr) as u64)
    }
    fn reset(&mut self) {
        self.ring[0].clear();
        self.ring[1].clear();
        for f in self.hp.iter_mut().chain(self.lp.iter_mut()) {
            f.clear();
        }
        self.d_init = false;
        self.fading = false;
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        self.bpm = ctx.transport.bpm.clamp(20.0, 999.0);
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            if bank.is_dirty(LOWCUT) {
                let fc = bank.get(LOWCUT) as f64;
                for f in self.hp.iter_mut() {
                    f.design(true, fc, self.sr);
                }
            }
            if bank.is_dirty(HIGHCUT) {
                let fc = bank.get(HIGHCUT) as f64;
                for f in self.lp.iter_mut() {
                    f.design(false, fc, self.sr);
                }
            }
            bank.clean();
            // delay in whole frames (as Pedalboard's: the time as f32, times the rate, cut down):
            // small moves glide, jumps cross-fade
            let sec = beats_to_s(bank.get(TIME) as f64, self.bpm).min(MAX_S) as f32;
            let want = ((sec as f64 * self.sr).floor() as f32).max(2.0);
            if !self.d_init {
                self.d = want;
                self.d_init = true;
            } else if !self.fading {
                let diff = want - self.d;
                if diff.abs() > 64.0 {
                    self.fading = true;
                    self.fade = 0.0;
                    self.d_new = want;
                } else if diff.abs() <= 0.05 {
                    self.d = want;
                } else {
                    self.d += diff.clamp(-0.05, 0.05);
                }
            }
            let (xl, xr) = (il[i], ir[i]);
            let mut e = [self.ring[0].read_cubic(self.d - 1.0), self.ring[1].read_cubic(self.d - 1.0)];
            if self.fading {
                let f = self.fade;
                for ch in 0..2 {
                    let nb = self.ring[ch].read_cubic(self.d_new - 1.0);
                    e[ch] += (nb - e[ch]) * f;
                }
                self.fade += self.fade_step;
                if self.fade >= 1.0 {
                    self.d = self.d_new;
                    self.fading = false;
                }
            }
            // the loop takes the echo as it is; only the wet output is filtered
            let fb = bank.get(FEEDBACK);
            let p = bank.get(PINGPONG);
            let xm = 0.5 * (xl + xr);
            let wl = (1.0 - p) * xl + p * xm + fb * ((1.0 - p) * e[0] + p * e[1]);
            let wr = (1.0 - p) * xr + fb * ((1.0 - p) * e[1] + p * e[0]);
            let mut f = [0f32; 2];
            for ch in 0..2 {
                let h = self.hp[ch].run(e[ch] as f64);
                f[ch] = self.lp[ch].run(h) as f32;
            }
            self.ring[0].push(flush(wl));
            self.ring[1].push(flush(wr));
            let w = bank.get(WET);
            ol[i] = xl + (f[0] - xl) * w;
            or[i] = xr + (f[1] - xr) * w;
        }
    }
}

pub type DelayFx = Fx<DelayCore>;
