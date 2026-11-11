//! Delay: tempo-synced (the time is in beats, from the transport tempo), with feedback, a
//! ping-pong blend, and low-cut and high-cut filters on the wet signal. As in the Python `delay`
//! the loop itself is unfiltered (every repeat is the previous one times `feedback`) and the
//! echo is filtered once, outside the loop, by a 6 dB/oct high-pass and a 6 dB/oct low-pass
//! (the same first-order filters as Pedalboard's). So all repeats get the same filter, and a
//! repeat is not darker than the first. The wet and dry mix is a cross-fade, as in the Python
//! `delay`: `out = (1 - wet) * in + wet * echo`.
//!
//! The delay time, frame by frame:
//!
//! - Target: the time in frames, cut down to a whole frame from the exact time as Pedalboard's
//!   delay does (the time is first rounded to f32, which matters for times such as 0.45 s that
//!   are not exact in f32). The longest delay is 12 s; at a tempo too slow for the time, the
//!   delay stops at 12 s.
//! - A jump: the target moves by more than `JUMP` frames (1.3 ms at 48 kHz) from one frame to the
//!   next (a new note value, a set value, a step in a lane, a tempo change). The output
//!   cross-fades from the old delay to the new one over 30 ms, so it neither clicks nor bends
//!   pitch.
//! - Anything slower (an automated sweep, a tempo ramp) glides: the delay follows the target
//!   through two one-pole smoothers in series (2 ms each), which turn the whole-frame steps of the
//!   target into a smooth curve, and the line is read between frames with six-point Lagrange
//!   interpolation. The pitch bends as on a tape delay, and the level stays.
//! - When the delay comes within 0.001 frame of a still target it lands on it exactly, so a
//!   steady delay is a whole number of frames and reads the line without interpolation (the same
//!   output as Pedalboard's).
//!
//! `time` has no ramp of its own (`smooth` 0): a jump is a cross-fade and a sweep is a glide, so
//! a ramp would only turn jumps into fast pitch bends.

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
/// A move of the target larger than this many frames in one frame is a jump.
const JUMP: f64 = 64.0;
const FADE_MS: f64 = 30.0;
const GLIDE_MS: f64 = 2.0;
/// The shortest delay, frames (the Lagrange read needs two frames on each side).
const MIN_D: f64 = 3.0;

static DEFS: [PDef; 6] = [
    PDef::new("time", "beats", 1.0 / 16.0, 8.0, 0.5).log().smooth(0.0),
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
    /// The target of the last frame.
    target: f64,
    /// The glide: two one-pole stages, the delay is the second.
    g1: f64,
    d: f64,
    glide_c: f64,
    /// A jump: the delay faded to, and how far the fade is (0 to 1).
    d_new: f64,
    fade: f32,
    fading: bool,
    /// A fade has just ended: the target may have moved on while it ran.
    faded: bool,
    fade_step: f32,
    d_init: bool,
    hp: [OnePole; 2],
    lp: [OnePole; 2],
}

/// Read `ring` `d` frames back (`d` >= 3; the read happens before this frame's push).
#[inline(always)]
fn read(ring: &Ring, d: f64) -> f32 {
    let r = d - 1.0;
    let i = r as usize;
    ring.read_lag6_at(i, (r - i as f64) as f32)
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
            target: 0.0,
            g1: 0.0,
            d: 0.0,
            glide_c: 1.0,
            d_new: 0.0,
            fade: 0.0,
            fading: false,
            faded: false,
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
        self.fade_step = (1.0 / (FADE_MS * 0.001 * sr)) as f32;
        self.glide_c = 1.0 - (-1.0 / (GLIDE_MS * 0.001 * sr)).exp();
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
        self.faded = false;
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
            // the target in whole frames (as Pedalboard's: the time as f32, times the rate, cut down)
            let sec = beats_to_s(bank.get(TIME) as f64, self.bpm).min(MAX_S) as f32;
            let want = (sec as f64 * self.sr).floor().max(MIN_D);
            if !self.d_init {
                self.d = want;
                self.g1 = want;
                self.target = want;
                self.d_init = true;
            }
            let jumped = (want - self.target).abs() > JUMP;
            self.target = want;
            if !self.fading {
                let moved_on = std::mem::take(&mut self.faded) && (want - self.d).abs() > JUMP;
                if jumped || moved_on {
                    // a jump, or a target that moved on while a fade ran: fade to it
                    self.fading = true;
                    self.fade = 0.0;
                    self.d_new = want;
                } else if (want - self.d).abs() < 1e-3 && (want - self.g1).abs() < 1e-3 {
                    self.d = want;
                    self.g1 = want;
                } else {
                    self.g1 += (want - self.g1) * self.glide_c;
                    self.d += (self.g1 - self.d) * self.glide_c;
                }
            }
            let (xl, xr) = (il[i], ir[i]);
            let mut e = [read(&self.ring[0], self.d), read(&self.ring[1], self.d)];
            if self.fading {
                // raised-cosine weight of the new delay
                let f = self.fade * self.fade * (3.0 - 2.0 * self.fade);
                for ch in 0..2 {
                    let nb = read(&self.ring[ch], self.d_new);
                    e[ch] += (nb - e[ch]) * f;
                }
                self.fade += self.fade_step;
                if self.fade >= 1.0 {
                    self.d = self.d_new;
                    self.g1 = self.d_new;
                    self.fading = false;
                    self.faded = true;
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
