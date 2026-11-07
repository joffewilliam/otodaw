//! Modulation effects: chorus, flanger and phaser. The flanger and phaser run a sine LFO per
//! channel, with the right channel a quarter turn behind the left, for a wide image. The chorus
//! follows Pedalboard's (see `ChorusCore`): one LFO for both channels. The mix is a cross-fade
//! (`out = (1 - mix) * in + mix * wet`), as in the Python `chorus`.
//!
//! Chorus: `rate`, `depth`, `delay` (centre delay, ms), `feedback`, `mix`: the Python chorus
//! parameters. The delay swings by `depth * 10 ms` either side of the centre delay.
//! Flanger: `rate`, `depth`, `delay` (centre, 0.1 to 10 ms), `feedback` (negative values give the
//! hollow, metallic sound), `mix`. The delay swings up to two octaves up and down with depth.
//! Phaser: `rate`, `depth`, `center` (Hz), `feedback`, `stages` (2 to 12 allpass sections), `mix`.
//! The notches sweep up to two octaves either side of the centre.

use crate::common::{flush, Bank, Core, Fx, PDef, Ring};
use engine::device::{ProcessCtx, Tail};
use std::f32::consts::TAU;

#[inline(always)]
fn lfo(phase: f32) -> f32 {
    (phase * TAU).sin()
}

#[inline(always)]
fn wrap(p: f32) -> f32 {
    if p >= 1.0 {
        p - 1.0
    } else {
        p
    }
}

// ---------------------------------------------------------------------------------- chorus

pub mod chorus {
    pub const RATE: usize = 0;
    pub const DEPTH: usize = 1;
    pub const DELAY: usize = 2;
    pub const FEEDBACK: usize = 3;
    pub const MIX: usize = 4;
}

static CHORUS_DEFS: [PDef; 5] = [
    PDef::new("rate", "Hz", 0.05, 5.0, 0.8).log(),
    PDef::new("depth", "frac", 0.0, 1.0, 0.25),
    PDef::new("delay", "ms", 1.0, 30.0, 7.0).log().smooth(250.0),
    PDef::new("feedback", "frac", 0.0, 0.5, 0.0),
    PDef::new("mix", "frac", 0.0, 0.5, 0.3),
];

/// How far the LFO swings the delay at depth 1, in ms (measured on Pedalboard's Chorus: the
/// delay swings by `depth * 10 ms` either side of the centre delay, not by a share of the centre).
const CHORUS_SWING_MS: f32 = 10.0;
/// The shortest delay Pedalboard's Chorus lets the LFO reach, in ms (it clamps there).
const CHORUS_MIN_MS: f32 = 1.0;

/// The Python chorus is Pedalboard's `Chorus`, and this follows what that does, as measured from
/// impulses and noise (nothing of its code is used):
///   - one LFO for both channels, a sine that starts at phase 0 and first moves the delay
///     *shorter*: `delay(n) = centre - depth * 10 ms * sin(2 pi rate n / sr)`, at least 1 ms,
///     with the phase added up in f32 (see `phase`);
///   - the delay line is read with linear interpolation;
///   - feedback goes back into the line with the sign flipped and one frame late:
///     `line(n) = in(n) - feedback * wet(n - 1)`.
/// The wet is the delayed signal alone; the cross-fade with the dry is `mix`.
pub struct ChorusCore {
    sr: f64,
    ring: [Ring; 2],
    /// LFO phase in radians, accumulated in f32 on purpose: Pedalboard's LFO does that, and its
    /// rounding makes the LFO run about 0.005% slow at 2 Hz. Doing the same keeps the two in step
    /// over a whole song (an exact LFO drifts by a tenth of a cycle in 3 minutes).
    phase: f32,
    /// The previous wet output of each channel, for the feedback.
    last: [f32; 2],
}

impl Core for ChorusCore {
    const NAME: &'static str = "Chorus";
    const TAG: [u8; 4] = *b"DCHO";
    fn defs() -> &'static [PDef] {
        &CHORUS_DEFS
    }
    fn create() -> Self {
        ChorusCore { sr: 48000.0, ring: [Ring::new(16), Ring::new(16)], phase: 0.0, last: [0.0; 2] }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        self.sr = sr;
        let n = (sr * 0.056) as usize + 16;
        self.ring = [Ring::new(n), Ring::new(n)];
        self.last = [0.0; 2];
    }
    fn tail(&self, bank: &Bank) -> Tail {
        let fb = bank.target(chorus::FEEDBACK);
        let reps = if fb < 1e-3 { 1.0 } else { ((1e-3f64).ln() / fb.ln()).ceil() + 1.0 };
        let longest_ms = (bank.target(chorus::DELAY) + CHORUS_SWING_MS as f64 * bank.target(chorus::DEPTH)).min(50.0);
        Tail::Frames((longest_ms * 0.001 * reps * self.sr) as u64 + 64)
    }
    fn reset(&mut self) {
        self.ring[0].clear();
        self.ring[1].clear();
        self.last = [0.0; 2];
        self.phase = 0.0;
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        let ms = (self.sr * 0.001) as f32;
        let longest = (self.sr * 0.05) as f32;
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            bank.clean();
            let centre = bank.get(chorus::DELAY);
            let swing = CHORUS_SWING_MS * bank.get(chorus::DEPTH);
            let fb = bank.get(chorus::FEEDBACK);
            let mix = bank.get(chorus::MIX);
            // the LFO at this frame, then one step on
            let lfo_now = self.phase.sin();
            self.phase += (TAU as f64 * bank.get(chorus::RATE) as f64 / self.sr) as f32;
            if self.phase >= TAU {
                self.phase -= TAU;
            }
            let d = ((centre - swing * lfo_now).max(CHORUS_MIN_MS) * ms).clamp(2.0, longest);
            let x = [il[i], ir[i]];
            let mut y = [0f32; 2];
            for ch in 0..2 {
                let wet = self.ring[ch].read_lin(d - 1.0);
                self.ring[ch].push(flush(x[ch] - fb * self.last[ch]));
                self.last[ch] = wet;
                y[ch] = x[ch] + (wet - x[ch]) * mix;
            }
            ol[i] = y[0];
            or[i] = y[1];
        }
    }
}

pub type ChorusFx = Fx<ChorusCore>;

// ---------------------------------------------------------------------------------- flanger

pub mod flanger {
    pub const RATE: usize = 0;
    pub const DEPTH: usize = 1;
    pub const DELAY: usize = 2;
    pub const FEEDBACK: usize = 3;
    pub const MIX: usize = 4;
}

static FLANGER_DEFS: [PDef; 5] = [
    PDef::new("rate", "Hz", 0.02, 5.0, 0.25).log(),
    PDef::new("depth", "frac", 0.0, 1.0, 0.7),
    PDef::new("delay", "ms", 0.1, 10.0, 2.0).log().smooth(250.0),
    PDef::new("feedback", "frac", -0.9, 0.9, 0.5),
    PDef::new("mix", "frac", 0.0, 1.0, 0.5),
];

pub struct FlangerCore {
    sr: f64,
    ring: [Ring; 2],
    phase: f32,
}

impl Core for FlangerCore {
    const NAME: &'static str = "Flanger";
    const TAG: [u8; 4] = *b"DFLG";
    fn defs() -> &'static [PDef] {
        &FLANGER_DEFS
    }
    fn create() -> Self {
        FlangerCore { sr: 48000.0, ring: [Ring::new(16), Ring::new(16)], phase: 0.0 }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        self.sr = sr;
        let n = (sr * 0.042) as usize + 16;
        self.ring = [Ring::new(n), Ring::new(n)];
    }
    fn tail(&self, bank: &Bank) -> Tail {
        // a comb with feedback rings for as long as it takes to fall 60 dB
        let fb = (bank.target(flanger::FEEDBACK) as f64).abs();
        let reps = if fb < 1e-3 { 1.0 } else { ((1e-3f64).ln() / fb.ln()).ceil() + 1.0 };
        Tail::Frames((bank.target(flanger::DELAY) * 4.0 * 0.001 * reps * self.sr) as u64 + 64)
    }
    fn reset(&mut self) {
        self.ring[0].clear();
        self.ring[1].clear();
        self.phase = 0.0;
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        let ms = (self.sr * 0.001) as f32;
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            bank.clean();
            self.phase = wrap(self.phase + bank.get(flanger::RATE) / self.sr as f32);
            let centre = bank.get(flanger::DELAY);
            let depth = bank.get(flanger::DEPTH);
            let fb = bank.get(flanger::FEEDBACK);
            let mix = bank.get(flanger::MIX);
            let x = [il[i], ir[i]];
            let mut y = [0f32; 2];
            for ch in 0..2 {
                let ph = wrap(self.phase + 0.25 * ch as f32);
                let d = (centre * (2.0 * depth * lfo(ph)).exp2() * ms).clamp(2.0, (0.04 * self.sr) as f32);
                let wet = self.ring[ch].read_cubic(d - 1.0);
                self.ring[ch].push(flush(x[ch] + fb * wet));
                y[ch] = x[ch] + (wet - x[ch]) * mix;
            }
            ol[i] = y[0];
            or[i] = y[1];
        }
    }
}

pub type FlangerFx = Fx<FlangerCore>;

// ---------------------------------------------------------------------------------- phaser

pub mod phaser {
    pub const RATE: usize = 0;
    pub const DEPTH: usize = 1;
    pub const CENTER: usize = 2;
    pub const FEEDBACK: usize = 3;
    pub const STAGES: usize = 4;
    pub const MIX: usize = 5;
}

static PHASER_DEFS: [PDef; 6] = [
    PDef::new("rate", "Hz", 0.05, 5.0, 0.4).log(),
    PDef::new("depth", "frac", 0.0, 1.0, 0.6),
    PDef::new("center", "Hz", 100.0, 8000.0, 1000.0).log().smooth(100.0),
    PDef::new("feedback", "frac", -0.9, 0.9, 0.3),
    PDef::new("stages", "", 2.0, 12.0, 4.0).stepped(6),
    PDef::new("mix", "frac", 0.0, 1.0, 0.5),
];

pub struct PhaserCore {
    sr: f64,
    phase: f32,
    z: [[f32; 12]; 2],
    fbk: [f32; 2],
}

impl Core for PhaserCore {
    const NAME: &'static str = "Phaser";
    const TAG: [u8; 4] = *b"DPHA";
    fn defs() -> &'static [PDef] {
        &PHASER_DEFS
    }
    fn create() -> Self {
        PhaserCore { sr: 48000.0, phase: 0.0, z: [[0.0; 12]; 2], fbk: [0.0; 2] }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        self.sr = sr;
    }
    fn tail(&self, bank: &Bank) -> Tail {
        let fb = (bank.target(phaser::FEEDBACK)).abs();
        let reps = if fb < 1e-3 { 0.1 } else { ((1e-3f64).ln() / fb.ln()).ceil() * 0.02 };
        Tail::Frames(((0.05 + reps) * self.sr) as u64)
    }
    fn reset(&mut self) {
        self.z = [[0.0; 12]; 2];
        self.fbk = [0.0; 2];
        self.phase = 0.0;
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        let sr = self.sr as f32;
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            bank.clean();
            self.phase = wrap(self.phase + bank.get(phaser::RATE) / sr);
            let centre = bank.get(phaser::CENTER);
            let depth = bank.get(phaser::DEPTH);
            let fb = bank.get(phaser::FEEDBACK);
            let mix = bank.get(phaser::MIX);
            let stages = bank.get(phaser::STAGES).round() as usize;
            let x = [il[i], ir[i]];
            let mut y = [0f32; 2];
            for ch in 0..2 {
                let ph = wrap(self.phase + 0.25 * ch as f32);
                let f = (centre * (2.0 * depth * lfo(ph)).exp2()).clamp(20.0, sr * 0.45);
                let t = (std::f32::consts::PI * f / sr).tan();
                let a = (t - 1.0) / (t + 1.0);
                let mut v = x[ch] + fb * self.fbk[ch];
                for s in 0..stages {
                    // first-order allpass: y = a x + z; z = x - a y
                    let out = a * v + self.z[ch][s];
                    self.z[ch][s] = flush(v - a * out);
                    v = out;
                }
                self.fbk[ch] = flush(v);
                y[ch] = x[ch] + (v - x[ch]) * mix;
            }
            ol[i] = y[0];
            or[i] = y[1];
        }
    }
}

pub type PhaserFx = Fx<PhaserCore>;
