//! Tremolo and auto-pan: a low-frequency oscillator (LFO) moves the gain or the pan position.
//!
//! The LFO runs at `rate` Hz, or, with `sync` on, one cycle per `note` of the song's tempo, locked
//! to the song position: at each block the phase is `beat / note` from the transport, so a seek
//! lands on the same phase every time and a tempo ramp stretches the cycles with the tempo. With
//! `sync` off the phase runs free from the start of the sound.
//!
//! Shapes: sine, triangle and square, all starting at 0 and rising. The gain (tremolo) or the pan
//! position (auto-pan) goes through a short one-pole smoother (0.7 ms), so a square wave has
//! soft edges, and a seek, a shape change or a jump of the rate can't click.
//!
//! Tremolo: `gain = 1 - depth * (1 - lfo) / 2`, from `1 - depth` to 1, so the effect never adds
//! level. `phase` offsets the right channel's LFO by 0 to 180 degrees.
//!
//! Auto-pan: the position `x = depth * lfo` (-1 left, 1 right) goes through a constant-power law,
//! `gl = sqrt(2) cos((x + 1) pi / 4)`, `gr = sqrt(2) sin((x + 1) pi / 4)`. So `gl^2 + gr^2 = 2`
//! at every position: the sum of the two channels' power of a centred (mono) sound stays steady,
//! and at the centre both gains are 1. It is a balance control: it moves each channel's own level
//! and does not mix one channel into the other.

use crate::common::{one_pole_coef, Bank, Core, Fx, PDef};
use engine::device::ProcessCtx;
use engine::time::Transport;
use std::f64::consts::PI;

pub const SINE: u8 = 0;
pub const TRIANGLE: u8 = 1;
pub const SQUARE: u8 = 2;

/// An LFO wave at phase `p` (cycles), -1 to 1, starting at 0 and rising.
#[inline(always)]
pub fn wave(shape: u8, p: f64) -> f32 {
    // a hair ahead, so a frame that falls exactly on an edge of the square (or the wrap) is on the
    // same side however the song was cut into blocks (the positions differ by ~1e-13)
    let p = (p + 1e-9).rem_euclid(1.0);
    match shape {
        TRIANGLE => (4.0 * ((p + 0.75).fract() - 0.5).abs() - 1.0) as f32,
        SQUARE => {
            if p < 0.5 {
                1.0
            } else {
                -1.0
            }
        }
        _ => (2.0 * PI * p).sin() as f32,
    }
}

/// The song position in beats at each frame of a block. While the song plays it is the tempo
/// map's own beat for that frame (`Transport::beat_at`), so it is the same however the song is cut
/// into blocks, across tempo steps and ramps, and after a seek. While the transport is stopped
/// the position runs free at the block's tempo, so a device previewed without a playing song
/// still moves.
#[derive(Clone, Copy, Default)]
pub struct BeatClock {
    t: Transport,
    /// The free-running position at the block start, and its step per frame.
    base: f64,
    dbeat: f64,
    k: u64,
    follow: bool,
    free: f64,
    started: bool,
}

impl BeatClock {
    pub fn begin(&mut self, t: &Transport, frames: usize, sr: f64) {
        let bpm = if t.bpm.is_finite() { t.bpm.clamp(10.0, 999.0) } else { 120.0 };
        self.t = *t;
        self.dbeat = bpm / 60.0 / sr;
        self.follow = (t.playing || !self.started) && t.beat.is_finite();
        self.base = if self.follow { t.beat } else { self.free };
        self.free = if self.follow { t.beat_at(frames) } else { self.base + frames as f64 * self.dbeat };
        self.started = true;
        self.k = 0;
    }
    /// The beat of the next frame.
    #[inline(always)]
    pub fn next(&mut self) -> f64 {
        let b = if self.follow { self.t.beat_at(self.k as usize) } else { self.base + self.k as f64 * self.dbeat };
        self.k += 1;
        b
    }
    pub fn clear(&mut self) {
        *self = BeatClock::default();
    }
}

/// The phase of an LFO (cycles), free or locked to the song.
#[derive(Clone, Copy, Default)]
pub struct Lfo {
    phase: f64,
    clock: BeatClock,
}

impl Lfo {
    pub fn begin(&mut self, t: &Transport, frames: usize, sr: f64) {
        self.clock.begin(t, frames, sr);
    }
    /// The phase for the next frame.
    #[inline(always)]
    pub fn next(&mut self, sync: bool, rate_hz: f32, note_beats: f32, sr: f64) -> f64 {
        if sync {
            let b = self.clock.next();
            self.phase = (b / note_beats.max(1e-3) as f64).rem_euclid(1.0);
        } else {
            self.clock.next();
            self.phase += rate_hz as f64 / sr;
            if self.phase >= 1.0 {
                self.phase -= self.phase.floor();
            }
        }
        self.phase
    }
    pub fn clear(&mut self) {
        *self = Lfo::default();
    }
}

const SMOOTH_MS: f32 = 0.7;

// ------------------------------------------------------------------------------------ tremolo

pub mod tremolo {
    pub const RATE: usize = 0;
    pub const SYNC: usize = 1;
    pub const NOTE: usize = 2;
    pub const DEPTH: usize = 3;
    pub const SHAPE: usize = 4;
    pub const PHASE: usize = 5;
}

static TREMOLO_DEFS: [PDef; 6] = [
    PDef::new("rate", "Hz", 0.05, 20.0, 4.0).log(),
    PDef::new("sync", "choice", 0.0, 1.0, 0.0).stepped(2),
    PDef::new("note", "beats", 1.0 / 16.0, 8.0, 0.5).log().smooth(20.0),
    PDef::new("depth", "frac", 0.0, 1.0, 0.5),
    PDef::new("shape", "choice", 0.0, 2.0, 0.0).stepped(3),
    PDef::new("phase", "deg", 0.0, 180.0, 0.0),
];

pub struct TremoloCore {
    sr: f64,
    lfo: Lfo,
    g: [f32; 2],
    coef: f32,
}

impl Core for TremoloCore {
    const NAME: &'static str = "Tremolo";
    const TAG: [u8; 4] = *b"DTRM";
    fn defs() -> &'static [PDef] {
        &TREMOLO_DEFS
    }
    fn create() -> Self {
        TremoloCore { sr: 48000.0, lfo: Lfo::default(), g: [1.0; 2], coef: 0.1 }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        self.sr = sr;
        self.coef = one_pole_coef(SMOOTH_MS, sr);
    }
    fn reset(&mut self) {
        self.lfo.clear();
        self.g = [1.0; 2];
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        use tremolo::*;
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        self.lfo.begin(ctx.transport, ctx.frames, self.sr);
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            bank.clean();
            let ph = self.lfo.next(bank.get(SYNC) >= 0.5, bank.get(RATE), bank.get(NOTE), self.sr);
            let shape = bank.get(SHAPE).round() as u8;
            let depth = bank.get(DEPTH);
            let off = bank.get(PHASE) as f64 / 360.0;
            let want = [1.0 - depth * (1.0 - wave(shape, ph)) * 0.5, 1.0 - depth * (1.0 - wave(shape, ph + off)) * 0.5];
            self.g[0] += (want[0] - self.g[0]) * self.coef;
            self.g[1] += (want[1] - self.g[1]) * self.coef;
            ol[i] = il[i] * self.g[0];
            or[i] = ir[i] * self.g[1];
        }
    }
}

pub type TremoloFx = Fx<TremoloCore>;

// ------------------------------------------------------------------------------------ auto-pan

pub mod autopan {
    pub const RATE: usize = 0;
    pub const SYNC: usize = 1;
    pub const NOTE: usize = 2;
    pub const DEPTH: usize = 3;
    pub const SHAPE: usize = 4;
}

static AUTOPAN_DEFS: [PDef; 5] = [
    PDef::new("rate", "Hz", 0.05, 20.0, 1.0).log(),
    PDef::new("sync", "choice", 0.0, 1.0, 0.0).stepped(2),
    PDef::new("note", "beats", 1.0 / 16.0, 8.0, 1.0).log().smooth(20.0),
    PDef::new("depth", "frac", 0.0, 1.0, 0.5),
    PDef::new("shape", "choice", 0.0, 2.0, 0.0).stepped(3),
];

pub struct AutoPanCore {
    sr: f64,
    lfo: Lfo,
    x: f32,
    coef: f32,
}

impl Core for AutoPanCore {
    const NAME: &'static str = "Auto Pan";
    const TAG: [u8; 4] = *b"DAPN";
    fn defs() -> &'static [PDef] {
        &AUTOPAN_DEFS
    }
    fn create() -> Self {
        AutoPanCore { sr: 48000.0, lfo: Lfo::default(), x: 0.0, coef: 0.1 }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        self.sr = sr;
        self.coef = one_pole_coef(SMOOTH_MS, sr);
    }
    fn reset(&mut self) {
        self.lfo.clear();
        self.x = 0.0;
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        use autopan::*;
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        self.lfo.begin(ctx.transport, ctx.frames, self.sr);
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            bank.clean();
            let ph = self.lfo.next(bank.get(SYNC) >= 0.5, bank.get(RATE), bank.get(NOTE), self.sr);
            let want = bank.get(DEPTH) * wave(bank.get(SHAPE).round() as u8, ph);
            self.x += (want - self.x) * self.coef;
            let a = (self.x as f64 + 1.0) * (PI / 4.0);
            let k = std::f64::consts::SQRT_2;
            ol[i] = il[i] * (k * a.cos()) as f32;
            or[i] = ir[i] * (k * a.sin()) as f32;
        }
    }
}

pub type AutoPanFx = Fx<AutoPanCore>;
