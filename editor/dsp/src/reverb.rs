//! Reverb: the Freeverb design, so the editor sounds like the Python effect (`fx.py`, which runs
//! Pedalboard's reverb). Per channel, 8 parallel feedback comb filters with a one-pole damper in the
//! loop, then 4 series allpass filters. The input is the mono sum of both channels. The right channel's
//! delay lengths are 23 samples longer (the stereo spread). `width` mixes the two channels' outputs.
//!
//! The design is the published Freeverb one (public domain): the delay lengths below are for 44.1 kHz
//! and scale with the sample rate, `feedback = 0.7 + 0.28 * size`, `damper = 0.4 * damping`, the
//! allpass feedback is 0.5 and the input gain is 0.015. Measured against Pedalboard's reverb, this
//! code matches its impulse response to -128 dB or better at 48 kHz (`tools/compare_reverb.py`).
//!
//! Around the reverb the Python effect does three more things, and so does this one:
//!
//! - the input goes through a 6 dB per octave high-pass (`lowcut`) and low-pass (`highcut`), then
//!   the pre-delay;
//! - the wet signal is scaled so it carries the energy of the input. Python measures that gain on
//!   noise for each setting; here the measured numbers are a table (`reverb_gain.rs`, made by
//!   `tools/gen_reverb_gain.py`) and the code interpolates it in `size` and `width`;
//! - the output is a cross-fade, `out = (1 - wet) * in + wet * reverb`.
//!
//! The decay time is Freeverb's, and `damping` shortens it for the highs. With `damping` 0.2, the
//! decay (60 dB from the Schroeder integral) is 0.6 s at `size` 0.05, 1.1 s at 0.5 and 2.9 s at 0.85.

use crate::common::{Bank, Core, Fx, PDef, Ring};
use crate::reverb_gain::{GAIN_DB, SIZES, SIZE_MIN, SIZE_STEP, WIDTHS, WIDTH_STEP};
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

/// Comb and allpass delay lengths in samples at 44.1 kHz (the Freeverb tunings).
const COMB_LEN: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
const ALLPASS_LEN: [usize; 4] = [556, 441, 341, 225];
/// Added to the right channel's lengths.
const SPREAD: usize = 23;
const ALLPASS_FEEDBACK: f32 = 0.5;
const INPUT_GAIN: f32 = 0.015;
const ROOM_SCALE: f32 = 0.28;
const ROOM_OFFSET: f32 = 0.7;
const DAMP_SCALE: f32 = 0.4;
/// Freeverb's own wet gain at a wet level of 1.
const WET_SCALE: f32 = 3.0;

/// Round to a multiple of 2^-27 (about 7.5e-9): add 0.1 and take it away in 32-bit arithmetic. Pedalboard's
/// reverb does this to every feedback state to keep denormals out, and the rounding leaves a constant
/// residue of about 1e-7 after the tail has died away (a feedback of 0.7 or more cannot round it down to
/// zero). The Python renders contain that residue, so this does too: without it, a silent tail is digital
/// silence here and -130 dBFS noise there, and `measure` counts a near-silent frame like a loud one when it
/// averages the band shares.
#[inline(always)]
fn undenormalise(x: f32) -> f32 {
    (x + 0.1) - 0.1
}

/// A feedback comb filter with a one-pole low-pass in the loop.
struct Comb {
    buf: Vec<f32>,
    pos: usize,
    store: f32,
}

impl Comb {
    fn new(len: usize) -> Comb {
        Comb { buf: vec![0.0; len.max(1)], pos: 0, store: 0.0 }
    }
    #[inline(always)]
    fn run(&mut self, x: f32, feedback: f32, damp: f32) -> f32 {
        let out = self.buf[self.pos];
        self.store = undenormalise(out * (1.0 - damp) + self.store * damp);
        self.buf[self.pos] = undenormalise(x + self.store * feedback);
        self.pos += 1;
        if self.pos == self.buf.len() {
            self.pos = 0;
        }
        out
    }
    fn clear(&mut self) {
        self.buf.iter_mut().for_each(|v| *v = 0.0);
        self.store = 0.0;
        self.pos = 0;
    }
}

struct Allpass {
    buf: Vec<f32>,
    pos: usize,
}

impl Allpass {
    fn new(len: usize) -> Allpass {
        Allpass { buf: vec![0.0; len.max(1)], pos: 0 }
    }
    #[inline(always)]
    fn run(&mut self, x: f32) -> f32 {
        let held = self.buf[self.pos];
        self.buf[self.pos] = undenormalise(x + held * ALLPASS_FEEDBACK);
        self.pos += 1;
        if self.pos == self.buf.len() {
            self.pos = 0;
        }
        held - x
    }
    fn clear(&mut self) {
        self.buf.iter_mut().for_each(|v| *v = 0.0);
        self.pos = 0;
    }
}

/// First-order filter by the bilinear transform with frequency pre-warping, 6 dB per octave
/// (what Pedalboard's `HighpassFilter` and `LowpassFilter` are).
#[derive(Clone, Copy, Default)]
struct OnePole {
    b0: f64,
    b1: f64,
    a1: f64,
    z: f64,
}

impl OnePole {
    fn design(&mut self, high_pass: bool, fc: f64, sr: f64) {
        let k = (std::f64::consts::PI * fc.min(sr * 0.49) / sr).tan();
        let n = 1.0 / (1.0 + k);
        self.a1 = (k - 1.0) * n;
        if high_pass {
            self.b0 = n;
            self.b1 = -n;
        } else {
            self.b0 = k * n;
            self.b1 = k * n;
        }
    }
    #[inline(always)]
    fn run(&mut self, x: f64) -> f64 {
        // transposed direct form II
        let y = self.b0 * x + self.z;
        self.z = self.b1 * x - self.a1 * y;
        if self.z.abs() < 1e-200 {
            self.z = 0.0;
        }
        y
    }
    fn clear(&mut self) {
        self.z = 0.0;
    }
}

pub struct ReverbCore {
    sr: f64,
    combs: [Vec<Comb>; 2],
    allpasses: [Vec<Allpass>; 2],
    pre: [Ring; 2],
    hp: [OnePole; 2],
    lp: [OnePole; 2],
    feedback: f32,
    damp: f32,
    /// Output weights: the channel's own reverb, and the other channel's.
    wet1: f32,
    wet2: f32,
    longest: usize,
}

/// Wet gain in dB for the energy match, interpolated in `size` and `width`.
fn gain_db(size: f32, width: f32) -> f32 {
    let s = ((size - SIZE_MIN) / SIZE_STEP).clamp(0.0, (SIZES - 1) as f32);
    let w = (width / WIDTH_STEP).clamp(0.0, (WIDTHS - 1) as f32);
    let (s0, w0) = ((s as usize).min(SIZES - 2), (w as usize).min(WIDTHS - 2));
    let (fs, fw) = (s - s0 as f32, w - w0 as f32);
    let row = |i: usize| GAIN_DB[i][w0] * (1.0 - fw) + GAIN_DB[i][w0 + 1] * fw;
    row(s0) * (1.0 - fs) + row(s0 + 1) * fs
}

fn scaled(len: usize, sr: f64) -> usize {
    (len as f64 * sr / 44100.0) as usize
}

/// Pre-delay in samples. Python hands the delay to Pedalboard as a 32-bit float of seconds and the
/// plugin cuts the product with the sample rate to whole samples, so 10 ms is 479 samples at 48 kHz.
fn predelay_samples(ms: f64, sr: f64) -> usize {
    let s = (ms / 1000.0) as f32;
    (s as f64 * sr) as usize
}

impl ReverbCore {
    fn update_wet(&mut self, size: f32, width: f32) {
        let g = 10f32.powf(gain_db(size, width) / 20.0) * WET_SCALE;
        self.wet1 = g * (width * 0.5 + 0.5);
        self.wet2 = g * (1.0 - width) * 0.5;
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
            combs: [vec![], vec![]],
            allpasses: [vec![], vec![]],
            pre: [Ring::new(16), Ring::new(16)],
            hp: [OnePole::default(); 2],
            lp: [OnePole::default(); 2],
            feedback: 0.84,
            damp: 0.2,
            wet1: 1.0,
            wet2: 0.0,
            longest: 1,
        }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        self.sr = sr;
        for ch in 0..2 {
            let spread = if ch == 1 { SPREAD } else { 0 };
            self.combs[ch] = COMB_LEN.iter().map(|&l| Comb::new(scaled(l + spread, sr))).collect();
            self.allpasses[ch] = ALLPASS_LEN.iter().map(|&l| Allpass::new(scaled(l + spread, sr))).collect();
        }
        self.longest = self.combs[1].iter().map(|c| c.buf.len()).max().unwrap_or(1);
        // room for 200 ms of pre-delay
        let pre = (0.2 * sr) as usize + 8;
        self.pre = [Ring::new(pre), Ring::new(pre)];
        self.feedback = 0.5 * ROOM_SCALE + ROOM_OFFSET;
        self.damp = 0.5 * DAMP_SCALE;
        self.update_wet(0.5, 1.0);
    }
    fn tail(&self, bank: &Bank) -> Tail {
        // the slowest part decays by `feedback` per pass through the longest comb; 60 dB
        let fb = (bank.target(SIZE) as f32 * ROOM_SCALE + ROOM_OFFSET).min(0.99) as f64;
        let passes = (1e-3f64).ln() / fb.ln();
        let allpass: usize = ALLPASS_LEN.iter().map(|&l| scaled(l + SPREAD, self.sr)).sum();
        let frames = passes * self.longest as f64 + allpass as f64 + bank.target(PREDELAY) * 0.001 * self.sr;
        Tail::Frames(frames as u64)
    }
    fn reset(&mut self) {
        for ch in 0..2 {
            self.combs[ch].iter_mut().for_each(Comb::clear);
            self.allpasses[ch].iter_mut().for_each(Allpass::clear);
            self.hp[ch].clear();
            self.lp[ch].clear();
            self.pre[ch].clear();
        }
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        if self.combs[0].is_empty() {
            return;
        }
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            if bank.dirty_any() {
                if bank.is_dirty(SIZE) {
                    self.feedback = bank.get(SIZE) * ROOM_SCALE + ROOM_OFFSET;
                }
                if bank.is_dirty(DAMPING) {
                    self.damp = bank.get(DAMPING) * DAMP_SCALE;
                }
                if bank.is_dirty(SIZE) || bank.is_dirty(WIDTH) {
                    self.update_wet(bank.get(SIZE), bank.get(WIDTH));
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
            // input filters, then pre-delay
            let fl = self.lp[0].run(self.hp[0].run(xl as f64)) as f32;
            let fr = self.lp[1].run(self.hp[1].run(xr as f64)) as f32;
            self.pre[0].push(fl);
            self.pre[1].push(fr);
            let pd = predelay_samples(bank.get(PREDELAY) as f64, self.sr);
            let mono = (self.pre[0].tap(pd) + self.pre[1].tap(pd)) * INPUT_GAIN;
            // the two reverbs
            let mut out = [0f32; 2];
            for ch in 0..2 {
                let mut acc = 0.0;
                for c in self.combs[ch].iter_mut() {
                    acc += c.run(mono, self.feedback, self.damp);
                }
                for a in self.allpasses[ch].iter_mut() {
                    acc = a.run(acc);
                }
                out[ch] = acc;
            }
            let wl = out[0] * self.wet1 + out[1] * self.wet2;
            let wr = out[1] * self.wet1 + out[0] * self.wet2;
            let wet = bank.get(WET);
            ol[i] = xl + (wl - xl) * wet;
            or[i] = xr + (wr - xr) * wet;
        }
    }
}

pub type ReverbFx = Fx<ReverbCore>;

#[cfg(test)]
mod tests {
    use super::gain_db;

    /// (size, damping, width, dB): `fx._verb_gain` of the Python effect at settings between the table points.
    /// The table has no damping axis; damping moves the gain by less than 0.01 dB in these.
    const PYTHON_GAIN: [(f32, f32, f32, f32); 10] = [
        (0.37, 0.5, 0.3, -6.441),
        (0.71, 0.5, 0.9, -7.317),
        (0.13, 0.5, 0.7, -6.394),
        (0.83, 0.5, 0.05, -7.328),
        (0.52, 0.5, 0.45, -6.589),
        (0.37, 1.0, 0.3, -6.446),
        (0.71, 0.2, 0.9, -7.312),
        (0.83, 0.2, 1.0, -8.582),
        (0.05, 1.0, 0.0, -6.325),
        (0.6125, 0.5, 0.3, -6.693),
    ];

    #[test]
    fn the_gain_table_follows_the_python_gain_between_its_points() {
        for (size, damping, width, want) in PYTHON_GAIN {
            let g = gain_db(size, width);
            assert!((g - want).abs() < 0.05, "size {size} damping {damping} width {width}: {g} against {want}");
        }
    }
}
