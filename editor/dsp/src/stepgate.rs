//! Step gate: a pattern of 1 to 32 steps opens and closes the sound in time with the song.
//!
//! The pattern is text, `x` for a step that plays and `-` for one that is off (`x-xx----`). Each
//! step is `note` long (in beats, so it follows the tempo). The step at any moment comes from the
//! song position, `floor(beat / note) mod steps`, read from the transport at each block, so the
//! pattern stays in time after a seek, a loop, a tempo change or a tempo ramp, and the same
//! position always gives the same step. While the transport is stopped the position runs free.
//!
//! An off step plays at `level` (-80 dB is silence). The gain moves to its target in a straight
//! line: from off to on over `attack`, from on to off over `release` (the time for the whole
//! 0 to 1 move), so the steps never click. The shortest move is 0.5 ms: `attack` and `release`
//! under that (the range goes down to 0.1 ms, for songs saved with it) act as 0.5 ms, since a
//! full-scale gain step in less clicks on a low tone. The pattern is set with `set_pattern`, or `pattern=` in
//! the effect text; it is not a number, so it is not automated.

use crate::common::{Bank, Core, Fx, PDef};
use crate::lfofx::BeatClock;
use engine::device::ProcessCtx;

pub const NOTE: usize = 0;
pub const LEVEL: usize = 1;
pub const ATTACK: usize = 2;
pub const RELEASE: usize = 3;

pub const MAX_STEPS: usize = 32;
/// The shortest gain move from off to on or back, ms.
pub const MIN_RAMP_MS: f32 = 0.5;
/// The pattern a new step gate has.
pub const DEFAULT_PATTERN: &str = "x-x-x-x-";

static DEFS: [PDef; 4] = [
    PDef::new("note", "beats", 1.0 / 16.0, 4.0, 0.25).log().smooth(20.0),
    PDef::new("level", "dB", -80.0, 0.0, -80.0),
    PDef::new("attack", "ms", 0.1, 50.0, 1.0),
    PDef::new("release", "ms", 0.1, 200.0, 10.0),
];

/// A pattern: bit `k` is step `k`, `len` steps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pattern {
    pub bits: u32,
    pub len: u8,
}

/// Read a pattern text: 1 to 32 characters, `x` (plays) or `-` (off).
pub fn parse_pattern(text: &str) -> Result<Pattern, String> {
    let n = text.chars().count();
    if n == 0 || n > MAX_STEPS || !text.chars().all(|c| c == 'x' || c == '-') {
        return Err(format!("stepgate pattern '{text}': use 1 to {MAX_STEPS} steps, x for a step that plays and - for one that is off"));
    }
    let mut bits = 0u32;
    for (k, c) in text.chars().enumerate() {
        if c == 'x' {
            bits |= 1 << k;
        }
    }
    Ok(Pattern { bits, len: n as u8 })
}

pub struct StepGateCore {
    sr: f64,
    pattern: Pattern,
    clock: BeatClock,
    g: f32,
    /// No frame yet since a reset: the gain starts at its target.
    fresh: bool,
}

impl StepGateCore {
    pub fn set_pattern(&mut self, text: &str) -> Result<(), String> {
        self.pattern = parse_pattern(text)?;
        Ok(())
    }
    pub fn pattern(&self) -> Pattern {
        self.pattern
    }
}

impl Core for StepGateCore {
    const NAME: &'static str = "Step Gate";
    const TAG: [u8; 4] = *b"DSGT";
    fn defs() -> &'static [PDef] {
        &DEFS
    }
    fn create() -> Self {
        StepGateCore { sr: 48000.0, pattern: parse_pattern(DEFAULT_PATTERN).unwrap(), clock: BeatClock::default(), g: 1.0, fresh: true }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        self.sr = sr;
    }
    fn reset(&mut self) {
        self.clock.clear();
        self.g = 1.0;
        self.fresh = true;
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        self.clock.begin(ctx.transport, ctx.frames, self.sr);
        let n = self.pattern.len as i64;
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            bank.clean();
            let beat = self.clock.next();
            // a hair ahead: a frame on a step edge is in the new step however the blocks were cut
            let step = ((beat / bank.get(NOTE).max(1e-3) as f64 + 1e-9).floor() as i64).rem_euclid(n);
            let on = self.pattern.bits >> step & 1 == 1;
            let level = bank.get(LEVEL);
            let off = if level <= -79.99 { 0.0 } else { (level * 0.115_129_25).exp() };
            let want = if on { 1.0 } else { off };
            if self.fresh {
                self.g = want;
                self.fresh = false;
            }
            // a straight line: the whole 0..1 move takes `attack` (up) or `release` (down)
            let ms = if want > self.g { bank.get(ATTACK) } else { bank.get(RELEASE) };
            let step_g = (1000.0 / (ms.max(MIN_RAMP_MS) as f64 * self.sr)) as f32;
            let d = want - self.g;
            self.g = if d.abs() <= step_g { want } else { self.g + step_g * d.signum() };
            ol[i] = il[i] * self.g;
            or[i] = ir[i] * self.g;
        }
    }
}

pub type StepGateFx = Fx<StepGateCore>;
