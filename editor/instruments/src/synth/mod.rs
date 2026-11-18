//! The synth: three oscillators (classic shapes with band-limited jumps, or wavetables with
//! band-limited copies), unison, a sub oscillator and noise; two filters (state variable or
//! ladder) with a shaper between them; three envelopes, two LFOs with tempo sync, an 8-slot mod
//! matrix, phase-modulation FM between oscillators, glide, mono or poly with click-free stealing.
//!
//! Signal path per voice: oscillators, sub and noise -> ring (BLEP delay) -> filter 1 -> shaper
//! -> filter 2 -> amp (serial), or shaper -> filter 1 + filter 2 -> amp (parallel).
//!
//! Stages that bend the signal run above the sample rate, so the harmonics they make do not
//! fold back (see halfband.rs). When the patch has filter drive, a ladder filter or the shaper,
//! the filters and the shaper of each voice run at 4 times the rate (8 times for the hard and
//! fold shapers; half of that from 88.2 kHz on). When an oscillator is phase modulated by
//! another, the oscillators run at 4 times the rate (2 from 88.2 kHz on). A patch with neither
//! runs everything at the sample rate, as nothing in it bends the signal.
//!
//! Timing: oscillators write into a ring that is read `blep::DELAY` frames late (see blep.rs),
//! and the path after it takes `LAT_OS` frames more: the delay of going up to the higher rate and
//! back, or the same number of frames of plain delay when the path stays at the sample rate.
//! Envelopes, LFOs and note offs run on the same late clock, so a note's sound and its envelope
//! stay together, and `latency()` reports the delay (`LATENCY`) for the engine's compensation.

pub mod presets;
mod unison;

use crate::alloc::{self, NoteStack, VoiceSlot};
use crate::blep::{Ring, DELAY, RING};
use crate::env::{Adsr, AdsrTimes, MIN_EDGE_MS};
use crate::expr::{self, ChannelAction, Channels, Ranges, VoiceExpr};
use crate::filter::{g_of, Coef, CoefRun, Comb, CombBank, CombCoef, Drive, Mode, StereoFilter, Svf};
use crate::halfband::{Plan, Resampler, MAX_FACTOR};
#[cfg(target_arch = "x86_64")]
use crate::filter::{lanes2, SvfPair};
use crate::lfo::{self, LfoState};
use crate::params::{Params, CONTROL};
use crate::util::{db2a, fast_tanh, flush, key_hz, pan_gains, round_i32, Cursor, Rng};
use crate::wavetable::{self, Wavetable};
use engine::{Device, DeviceInfo, DeviceKind, Event, ParamInfo, ProcessCtx, Tail};

pub const MAX_VOICES: usize = 32;
/// Frames the path after the oscillator ring takes: the delay at low frequencies of going up to
/// 4 times the rate and back (`Plan::delay_both`), matched with plain delay where less is needed.
pub const LAT_OS: usize = 4;
/// The synth's latency in frames.
pub const LATENCY: usize = DELAY + LAT_OS;
/// Frames of the path at the sample rate kept for a change to the path above it mid-note: they
/// fill the way up and down as if it had run all along.
const HIST: usize = 32;
pub const MAX_UNISON: usize = 8;
/// Phase modulation depth at FM amount 1, in cycles.
pub const FM_MAX: f32 = 2.0;

/// Parameter ids. Oscillator parameters are `osc(o, KEY)` for o = 0 (A), 1 (B), 2 (C).
pub mod p {
    pub const OSC_N: u32 = 18;
    pub const ON: u32 = 0;
    pub const MODE: u32 = 1;
    pub const SHAPE: u32 = 2;
    pub const TABLE: u32 = 3;
    pub const POS: u32 = 4;
    pub const PW: u32 = 5;
    pub const OCT: u32 = 6;
    pub const SEMI: u32 = 7;
    pub const FINE: u32 = 8;
    pub const LEVEL: u32 = 9;
    pub const PAN: u32 = 10;
    pub const UNISON: u32 = 11;
    pub const DETUNE: u32 = 12;
    pub const SPREAD: u32 = 13;
    pub const PHASE: u32 = 14;
    pub const RANDOM: u32 = 15;
    pub const FM_FROM: u32 = 16;
    pub const FM: u32 = 17;
    pub const fn osc(o: u32, k: u32) -> u32 {
        o * OSC_N + k
    }
    pub const SUB_LEVEL: u32 = 54;
    pub const SUB_OCT: u32 = 55;
    pub const SUB_SHAPE: u32 = 56;
    pub const NOISE: u32 = 57;
    pub const NOISE_COLOR: u32 = 58;
    pub const F1_TYPE: u32 = 59;
    pub const F1_CUT: u32 = 60;
    pub const F1_RES: u32 = 61;
    pub const F1_DRIVE: u32 = 62;
    pub const F1_KEY: u32 = 63;
    pub const F1_ENV: u32 = 64;
    pub const F2_TYPE: u32 = 65;
    pub const F2_CUT: u32 = 66;
    pub const F2_RES: u32 = 67;
    pub const F2_KEY: u32 = 68;
    pub const ROUTING: u32 = 69;
    pub const SHAPER: u32 = 70;
    pub const SHAPER_DRIVE: u32 = 71;
    pub const SHAPER_MIX: u32 = 72;
    pub const GAIN: u32 = 73;
    pub const AMP_PAN: u32 = 74;
    pub const VEL_AMP: u32 = 75;
    /// envelope e (0 amp, 1, 2), stage k (0 attack, 1 decay, 2 sustain, 3 release)
    pub const fn env(e: u32, k: u32) -> u32 {
        76 + e * 4 + k
    }
    /// LFO l (0, 1): 0 shape, 1 rate, 2 sync, 3 retrigger, 4 phase
    pub const fn lfo(l: u32, k: u32) -> u32 {
        88 + l * 5 + k
    }
    /// mod matrix slot s (0..8): 0 source, 1 target, 2 amount
    pub const fn mm(s: u32, k: u32) -> u32 {
        98 + s * 3 + k
    }
    pub const MONO: u32 = 122;
    pub const VOICES: u32 = 123;
    pub const LEGATO: u32 = 124;
    pub const GLIDE: u32 = 125;
    pub const GLIDE_LEGATO: u32 = 126;
    pub const BEND_RANGE: u32 = 127;
    /// Retired: pitch bend is `Event::PitchBend` now. Kept so older states load; a saved value
    /// becomes every channel's starting bend.
    pub const BEND: u32 = 128;
    /// Retired: the mod wheel is `Event::Cc` 1 now. Kept like `BEND`.
    pub const MOD_WHEEL: u32 = 129;
    pub const VEL_FILTER: u32 = 130;
    pub const TUNE: u32 = 131;
    /// MPE lower zone: channel 0 is the master, channels 1 to 15 carry one note each.
    pub const MPE: u32 = 132;
    /// Pitch bend range of the MPE note channels.
    pub const MPE_BEND_RANGE: u32 = 133;
}

/// Mod matrix sources.
pub mod src {
    pub const NAMES: &str = "none, envelope 2, envelope 3, LFO 1, LFO 2, velocity, key, mod wheel, random, amp envelope, pitch bend, aftertouch, brightness, LFO 1 x mod wheel, LFO 2 x mod wheel";
    pub const NONE: u32 = 0;
    pub const ENV2: u32 = 1;
    pub const ENV3: u32 = 2;
    pub const LFO1: u32 = 3;
    pub const LFO2: u32 = 4;
    pub const VELOCITY: u32 = 5;
    pub const KEY: u32 = 6;
    pub const WHEEL: u32 = 7;
    pub const RANDOM: u32 = 8;
    pub const AMP_ENV: u32 = 9;
    pub const BEND: u32 = 10;
    /// The note's pressure (poly aftertouch), else its channel's pressure.
    pub const AFTERTOUCH: u32 = 11;
    /// The note's brightness expression, else its channel's CC 74.
    pub const BRIGHTNESS: u32 = 12;
    /// LFO 1 scaled by the mod wheel: nothing at wheel 0, all of the LFO at wheel 1 (vibrato on
    /// the wheel).
    pub const LFO1_WHEEL: u32 = 13;
    /// LFO 2 scaled by the mod wheel.
    pub const LFO2_WHEEL: u32 = 14;
    pub const COUNT: u32 = 15;
}

/// Mod matrix targets. Amount 1 moves pitch 24 semitones, cutoff 60 semitones, drive 36 dB,
/// detune 100 cents, LFO rate 4 octaves, and other targets their whole range.
pub mod dst {
    pub const NAMES: &str = "none, pitch, A pitch, B pitch, C pitch, A level, B level, C level, A position, B position, C position, A FM, B FM, C FM, pulse width, filter 1 cutoff, filter 1 resonance, filter 2 cutoff, filter 2 resonance, shaper drive, filter 1 drive, amp level, pan, noise level, sub level, unison detune, LFO 1 rate, LFO 2 rate";
    pub const PITCH: usize = 1;
    pub const OSC_PITCH: usize = 2;
    pub const OSC_LEVEL: usize = 5;
    pub const OSC_POS: usize = 8;
    pub const OSC_FM: usize = 11;
    pub const PW: usize = 14;
    pub const F1_CUT: usize = 15;
    pub const F1_RES: usize = 16;
    pub const F2_CUT: usize = 17;
    pub const F2_RES: usize = 18;
    pub const SHAPER_DRIVE: usize = 19;
    pub const F1_DRIVE: usize = 20;
    pub const AMP: usize = 21;
    pub const PAN: usize = 22;
    pub const NOISE: usize = 23;
    pub const SUB: usize = 24;
    pub const DETUNE: usize = 25;
    pub const LFO1_RATE: usize = 26;
    pub const LFO2_RATE: usize = 27;
    pub const COUNT: usize = 28;
}

fn build_params() -> Params {
    let mut ps = Params::new();
    for o in 0..3 {
        let n = ["A", "B", "C"][o];
        let nm = |s: &str| format!("{n} {s}");
        ps.add_switch(&nm("on"), o == 0);
        ps.add_steps(&nm("mode"), "classic, wavetable", 0.0, 1.0, 0.0, 2);
        ps.add_steps(&nm("shape"), "sine, triangle, saw, square", 0.0, 3.0, 2.0, 4);
        ps.add_steps(&nm("table"), "Analog, Vowel, Talk, FM, Sync", 0.0, (wavetable::FACTORY.len() - 1) as f64, 0.0, wavetable::FACTORY.len() as u32);
        ps.add(&nm("position"), "", 0.0, 1.0, 0.0);
        ps.add(&nm("pulse width"), "", 0.02, 0.98, 0.5);
        ps.add_steps(&nm("octave"), "", -4.0, 4.0, 0.0, 9);
        ps.add_steps(&nm("semitones"), "st", -24.0, 24.0, 0.0, 49);
        ps.add(&nm("fine"), "cents", -100.0, 100.0, 0.0);
        ps.add(&nm("level"), "", 0.0, 1.0, 0.8);
        ps.add(&nm("pan"), "", -1.0, 1.0, 0.0);
        ps.add_steps(&nm("unison"), "voices", 1.0, MAX_UNISON as f64, 1.0, MAX_UNISON as u32);
        ps.add(&nm("detune"), "cents", 0.0, 100.0, 20.0);
        ps.add(&nm("spread"), "", 0.0, 1.0, 0.5);
        ps.add(&nm("phase"), "", 0.0, 1.0, 0.0);
        ps.add_switch(&nm("random phase"), true);
        ps.add_steps(&nm("FM from"), "none, A, B, C", 0.0, 3.0, 0.0, 4);
        ps.add(&nm("FM amount"), "", 0.0, 1.0, 0.0);
    }
    ps.add("Sub level", "", 0.0, 1.0, 0.0);
    ps.add_steps("Sub octave", "", -2.0, -1.0, -1.0, 2);
    ps.add_steps("Sub shape", "sine, square", 0.0, 1.0, 0.0, 2);
    ps.add("Noise level", "", 0.0, 1.0, 0.0);
    ps.add("Noise color", "", -1.0, 1.0, 0.0);
    ps.add_steps("Filter 1 type", Mode::NAMES, 0.0, (Mode::ALL.len() - 1) as f64, 5.0, Mode::ALL.len() as u32);
    ps.add("Filter 1 cutoff", "Hz", 20.0, 20000.0, 20000.0);
    ps.add("Filter 1 resonance", "", 0.0, 1.0, 0.0);
    ps.add("Filter 1 drive", "dB", 0.0, 36.0, 0.0);
    ps.add("Filter 1 key tracking", "", 0.0, 1.0, 0.0);
    ps.add("Filter 1 envelope", "st", -96.0, 96.0, 0.0);
    ps.add_steps("Filter 2 type", Mode::NAMES, 0.0, (Mode::ALL.len() - 1) as f64, 0.0, Mode::ALL.len() as u32);
    ps.add("Filter 2 cutoff", "Hz", 20.0, 20000.0, 20000.0);
    ps.add("Filter 2 resonance", "", 0.0, 1.0, 0.0);
    ps.add("Filter 2 key tracking", "", 0.0, 1.0, 0.0);
    ps.add_steps("Filter routing", "serial, parallel", 0.0, 1.0, 0.0, 2);
    ps.add_steps("Shaper", "off, soft, hard, fold, asymmetric", 0.0, 4.0, 0.0, 5);
    ps.add("Shaper drive", "dB", 0.0, 36.0, 0.0);
    ps.add("Shaper mix", "", 0.0, 1.0, 1.0);
    ps.add("Gain", "dB", -60.0, 12.0, -6.0);
    ps.add("Pan", "", -1.0, 1.0, 0.0);
    ps.add("Velocity to level", "", 0.0, 1.0, 0.7);
    for (e, (a, d, s, r)) in [(1.0, 100.0, 1.0, 50.0), (1.0, 300.0, 0.0, 200.0), (1.0, 300.0, 0.0, 200.0)].iter().enumerate() {
        let n = ["Amp", "Envelope 2", "Envelope 3"][e];
        ps.add(&format!("{n} attack"), "ms", 0.0, 20000.0, *a);
        ps.add(&format!("{n} decay"), "ms", 0.0, 20000.0, *d);
        ps.add(&format!("{n} sustain"), "", 0.0, 1.0, *s);
        ps.add(&format!("{n} release"), "ms", 0.0, 20000.0, *r);
    }
    let sync = lfo::sync_names();
    for l in 0..2 {
        let n = format!("LFO {}", l + 1);
        ps.add_steps(&format!("{n} shape"), lfo::SHAPES, 0.0, 6.0, 0.0, 7);
        ps.add(&format!("{n} rate"), "Hz", 0.01, 50.0, 2.0);
        // the unit string must be static: leak the joined names once per process
        let names: &'static str = leak_once(&sync);
        ps.add_steps(&format!("{n} sync"), names, 0.0, (lfo::SYNC.len() - 1) as f64, 0.0, lfo::SYNC.len() as u32);
        ps.add_switch(&format!("{n} retrigger"), true);
        ps.add(&format!("{n} phase"), "", 0.0, 1.0, 0.0);
    }
    for s in 0..8 {
        ps.add_steps(&format!("Mod {} source", s + 1), src::NAMES, 0.0, (src::COUNT - 1) as f64, 0.0, src::COUNT);
        ps.add_steps(&format!("Mod {} target", s + 1), dst::NAMES, 0.0, (dst::COUNT - 1) as f64, 0.0, dst::COUNT as u32);
        ps.add(&format!("Mod {} amount", s + 1), "", -1.0, 1.0, 0.0);
    }
    ps.add_switch("Mono", false);
    ps.add_steps("Voices", "", 1.0, MAX_VOICES as f64, 16.0, MAX_VOICES as u32);
    ps.add_switch("Legato", true);
    ps.add("Glide", "ms", 0.0, 5000.0, 0.0);
    ps.add_switch("Glide only when legato", false);
    ps.add("Bend range", "st", 0.0, 48.0, 2.0);
    ps.add("Pitch bend", "", -1.0, 1.0, 0.0);
    ps.add("Mod wheel", "", 0.0, 1.0, 0.0);
    ps.add("Velocity to cutoff", "st", 0.0, 48.0, 0.0);
    ps.add("Tune", "st", -24.0, 24.0, 0.0);
    ps.add_switch("MPE", false);
    ps.add("MPE bend range", "st", 0.0, 96.0, 48.0);
    ps.retire(p::BEND);
    ps.retire(p::MOD_WHEEL);
    debug_assert_eq!(ps.len(), 134);
    ps
}

/// Whether this CPU can run the AVX2 unison code.
fn simd_ok() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::arch::is_x86_feature_detected!("avx2")
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
}

fn leak_once(s: &str) -> &'static str {
    static S: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    S.get_or_init(|| Box::leak(s.to_string().into_boxed_str()))
}

#[derive(Clone, Copy, Debug, Default)]
/// The sub oscillator's phase (0..1), phase step and its ramp per frame.
struct Uni {
    e: f64,
    inc: f64,
    inc_step: f64,
}

#[derive(Clone, Copy, Debug, Default)]
struct OscV {
    /// Unison voices, one array per field so AVX2 code reads four voices at once: phase
    /// including phase modulation (0..1), phase step, its ramp per frame, and the gains
    /// (left, right, 1, 0), whose last two lanes make one 4-lane add also sum the mono value.
    e: [f64; MAX_UNISON],
    inc: [f64; MAX_UNISON],
    inc_step: [f64; MAX_UNISON],
    g: [[f32; 4]; MAX_UNISON],
    /// Phases of the unison voices at and above `n`, kept while they are off: the AVX2 code
    /// moves all four phases of a group, so it may change `e` there.
    parked: [f64; MAX_UNISON],
    n: usize,
    active: bool,
    wavetable: bool,
    shape: u8,
    table: usize,
    fm_from: u8,
    /// Wavetable copy, and how much of the next copy is mixed in (0..1), with its ramp.
    mip: usize,
    mipw: f32,
    mipw_step: f32,
    level: f32,
    level_step: f32,
    pos: f32,
    pos_step: f32,
    /// Pulse width at this frame, its ramp, and the width at the frame before.
    pw: f32,
    pw_step: f32,
    pw_prev: f32,
    fm: f32,
    fm_step: f32,
    pm_prev: f64,
    /// How far each unison voice's phase moved in the frame before (NaN: not known), for the
    /// bend of a phase modulated phase inside a frame (`bent`).
    dp: [f64; MAX_UNISON],
    /// Unison count, detune, pan and spread the cached detune ratios and pan gains are for
    /// (count 0: nothing cached yet).
    cache_n: usize,
    cache_detune: f64,
    cache_pan: (f32, f32),
    detune_ratio: [f64; MAX_UNISON],
}

/// floor(x) for |x| < 2^63 without a library call (baseline x86-64 has no rounding
/// instruction). Equal to `x.floor()` there, up to the sign of a zero result.
#[inline(always)]
fn floor(x: f64) -> f64 {
    let t = x as i64 as f64;
    if t > x {
        t - 1.0
    } else {
        t
    }
}

/// `x - floor(x)`, bit for bit, with compares instead of conversions for the usual case of a
/// phase that moved less than one cycle past 0..1.
#[inline(always)]
fn wrap(x: f64) -> f64 {
    if (0.0..1.0).contains(&x) {
        x
    } else if (1.0..2.0).contains(&x) {
        x - 1.0
    } else {
        x - floor(x)
    }
}

/// The last result of a slow function (exp2, tan, powf, sin, log2) and the exact input bits it
/// was worked out for. Most inputs hold still between control points, so most calls return the
/// stored value, which is the very value the function would give.
#[derive(Clone, Copy, Default)]
struct Memo<T> {
    key: Option<[u64; 3]>,
    val: T,
}

impl<T: Copy> Memo<T> {
    #[inline]
    fn get(&mut self, key: [u64; 3], f: impl FnOnce() -> T) -> T {
        if self.key != Some(key) {
            self.val = f();
            self.key = Some(key);
        }
        self.val
    }
}

#[inline]
fn bits(x: f32) -> u64 {
    x.to_bits() as u64
}

/// Memos of one voice's control-point math.
#[derive(Clone, Copy, Default)]
struct Memos {
    lfo_rate: [Memo<f64>; 2],
    osc_hz: [Memo<f64>; 3],
    mip: [Memo<(usize, f32)>; 3],
    sub_hz: Memo<f64>,
    g1: Memo<f32>,
    g2: Memo<f32>,
    drive1: Memo<f32>,
    sh: Memo<f32>,
    gain: Memo<f32>,
    pan: Memo<(f32, f32)>,
}

#[derive(Clone, Copy, Default)]
struct Voice {
    on: bool,
    fade: bool,
    key: u8,
    channel: u8,
    id: u32,
    vel: f32,
    age: u64,
    rnd: f32,
    rng: Rng,
    /// frames left before the late clock starts (ring delay)
    pre: u32,
    /// frames until a note off / steal fade reaches the late clock
    off_in: u32,
    steal_in: u32,
    key_now: f64,
    key_target: f64,
    glide_step: f64,
    osc: [OscV; 3],
    last: [f32; 3],
    sub: Uni,
    sub_level: f32,
    sub_step: f32,
    sub_square: bool,
    noise: f32,
    noise_step: f32,
    noise_color: f32,
    noise_color_s: f32,
    noise_lp: f32,
    ring: Ring,
    /// Oscillators above the sample rate (phase modulation): how many times the rate (1 = at
    /// the rate), their own ring at that rate and the way down into `ring`.
    fm_m: u8,
    jumps: [Jumps; 3],
    oring: Ring,
    fm_dn: Resampler,
    /// The filters and the shaper above the sample rate: the path in use (factor 1 = all at the
    /// rate), the ways up and down, the delay that brings the path to `LAT_OS` frames, and the
    /// hard shaper's last input, its antiderivative there, and the last dry input.
    plan: Path,
    up: Resampler,
    dn: Resampler,
    pad: [[f32; 2]; LAT_OS],
    /// The path at the sample rate's last `HIST` frames (ring frame, after filter 1, after
    /// both filters) at index `hist_i` and before, and whether the path above the rate has to
    /// take on from them (`prime`).
    hist: [[[f32; 2]; 3]; HIST],
    hist_i: usize,
    prime: bool,
    ad_y: [f64; 2],
    ad_f: [f64; 2],
    ad_x: [f32; 2],
    f1: StereoFilter,
    f2: StereoFilter,
    /// Filter and shaper values with their ramps: per frame of the rate the filters run at.
    g1: f32,
    g1s: f32,
    g2: f32,
    g2s: f32,
    res1: f32,
    res1_s: f32,
    res2: f32,
    res2_s: f32,
    drive1: f32,
    drive1_s: f32,
    sh: f32,
    sh_s: f32,
    sh_mix: f32,
    sh_mix_s: f32,
    amp: f32,
    amp_s: f32,
    pl: f32,
    pl_s: f32,
    pr: f32,
    pr_s: f32,
    env: [Adsr; 3],
    lfo: [LfoState; 2],
    lfo_rate_mod: [f32; 2],
    dc: [f32; 4],
    ex: VoiceExpr,
    memo: Memos,
}

impl VoiceSlot for Voice {
    fn active(&self) -> bool {
        self.on
    }
    fn released(&self) -> bool {
        self.env[0].is_releasing() || self.off_in > 0
    }
    fn fading(&self) -> bool {
        self.fade
    }
    fn level(&self) -> f32 {
        self.env[0].level * self.amp
    }
    fn age(&self) -> u64 {
        self.age
    }
}

/// Where a moving phase crosses `x` (or `x` +- 1) between e0 and e1 = e0 + d: frames before the
/// current frame (0..=1), or None. A crossing a hair after the previous frame rounds to 1, which
/// the ring takes as a jump at the previous frame, after that frame's plain value (see blep.rs).
#[inline]
fn cross(e0: f64, e1: f64, d: f64, x: f64) -> Option<f32> {
    if d > 0.0 {
        for c in [x, x + 1.0] {
            if e0 < c && c <= e1 {
                return Some(((e1 - c) / d) as f32);
            }
        }
    } else if d < 0.0 {
        for c in [x, x - 1.0] {
            if e1 < c && c <= e0 {
                return Some(((e1 - c) / d) as f32);
            }
        }
    }
    None
}

/// `cross`'s answer `a` for a phase whose speed changes inside the frame: the phase moves by `d`
/// over the frame along e0 + (d - k) s + k s^2 (s = 0..1), the curve through its place one frame
/// earlier when k is half the change of `d` from that frame. A phase modulated phase bends this
/// way, and a jump timed along the straight line instead comes out early or late, which is heard
/// as aliasing.
#[inline]
fn bent(a: f32, d: f64, k: f64) -> f32 {
    if k == 0.0 {
        return a;
    }
    // the straight line reaches the crossing at s0: solve (d - k) s + k s^2 = d s0 from there
    let s0 = 1.0 - a as f64;
    let target = d * s0;
    let mut s = s0;
    for _ in 0..3 {
        let slope = d - k + 2.0 * k * s;
        // a phase that turns round inside the frame: keep the straight line's answer
        if slope * d <= 0.0 {
            return a;
        }
        s -= ((d - k) * s + k * s * s - target) / slope;
    }
    if (0.0..=1.0).contains(&s) {
        (1.0 - s) as f32
    } else {
        a
    }
}

/// Plain value of a classic shape at phase q (0..1); square without its DC.
#[inline]
fn classic(shape: u8, pw: f32, q: f64) -> f32 {
    // the pulse compares the phase as it is, the way `cross` finds its edges: a phase a hair
    // under the width must not round up onto it
    let high = q < pw as f64;
    let q = q as f32;
    match shape {
        0 => (q * std::f32::consts::TAU).sin(),
        1 => {
            if q < 0.5 {
                4.0 * q - 1.0
            } else {
                3.0 - 4.0 * q
            }
        }
        2 => 2.0 * q - 1.0,
        _ => (if high { 1.0 } else { -1.0 }) - (2.0 * pw - 1.0),
    }
}

/// The jumps of an oscillator's plain value in one frame: when (frames before the frame, 0..=1)
/// and by how much, per unison voice (not divided by the voice count). An oscillator that is
/// phase modulated by this one jumps in phase at the same moments. Holds 2 per unison voice;
/// more than that in one frame (only a phase modulated oscillator hit by many jumps has them)
/// are left out.
#[derive(Clone, Copy, Debug, Default)]
struct Jumps {
    n: usize,
    a: [f32; 2 * MAX_UNISON],
    h: [f32; 2 * MAX_UNISON],
}

impl Jumps {
    #[inline]
    fn push(&mut self, a: f32, h: f32) {
        if self.n < self.a.len() {
            self.a[self.n] = a;
            self.h[self.n] = h;
            self.n += 1;
        }
    }
}

/// The band-limiting corrections for a classic shape moving from e0 by d, its pulse width moving
/// from `pw0` (at e0) to `pw` (at e0 + d). `k` is the bend of the phase inside the frame (`bent`;
/// 0 for a phase that moves evenly).
#[inline]
#[allow(clippy::too_many_arguments)]
fn classic_fix(ring: &mut Ring, shape: u8, pw0: f32, pw: f32, e0: f64, d: f64, k: f64, gl: f32, gr: f32) {
    classic_part(ring, shape, pw0, pw, e0, d, k, gl, gr, (0.0, 1.0, d), None)
}

/// `classic_fix` for a part of a frame: `part` is (frames before the frame where the part ends,
/// its length in frames, the phase's speed in cycles per frame), and the phase moves by `d` over
/// the part. Jumps of the value are also noted in `rec`.
#[inline]
#[allow(clippy::too_many_arguments)]
fn classic_part(ring: &mut Ring, shape: u8, pw0: f32, pw: f32, e0: f64, d: f64, k: f64, gl: f32, gr: f32, part: (f32, f32, f64), mut rec: Option<&mut Jumps>) {
    let (end, len, speed) = part;
    if speed.abs() >= 0.5 || d == 0.0 {
        return;
    }
    let at = |a: f32| end + a * len;
    let e1 = e0 + d;
    let sgn = if d > 0.0 { 1.0 } else { -1.0 };
    match shape {
        1 => {
            let ad = speed.abs() as f32;
            if let Some(a) = cross(e0, e1, d, 0.0) {
                ring.ramp(at(bent(a, d, k)), 8.0 * ad, gl, gr);
            }
            if let Some(a) = cross(e0, e1, d, 0.5) {
                ring.ramp(at(bent(a, d, k)), -8.0 * ad, gl, gr);
            }
        }
        2 => {
            if let Some(a) = cross(e0, e1, d, 0.0) {
                let a = at(bent(a, d, k));
                ring.step(a, -2.0 * sgn, gl, gr);
                if let Some(r) = rec.as_deref_mut() {
                    r.push(a, -2.0 * sgn);
                }
            }
        }
        3 => {
            if let Some(a) = cross(e0, e1, d, 0.0) {
                let a = at(bent(a, d, k));
                ring.step(a, 2.0 * sgn, gl, gr);
                if let Some(r) = rec.as_deref_mut() {
                    r.push(a, 2.0 * sgn);
                }
            }
            // the falling edge is where the phase passes the width, which may be moving: the
            // phase against the width goes from r0 to r1
            let (r0, r1) = (e0 - pw0 as f64, e1 - pw as f64);
            let dr = r1 - r0;
            if let Some(a) = cross(r0, r1, dr, 0.0) {
                let a = at(bent(a, dr, k));
                let h = if dr > 0.0 { -2.0 } else { 2.0 };
                ring.step(a, h, gl, gr);
                if let Some(r) = rec.as_deref_mut() {
                    r.push(a, h);
                }
            }
        }
        _ => {}
    }
}

/// sin(pi / 2 * y) for any y, to about 1e-6: the fold shaper's curve, without a library call.
#[inline]
fn fold_sin(y: f32) -> f32 {
    // the curve repeats every 4: r in -0.5..0.5 of a cycle
    let c = y * 0.25;
    let mut r = c - round_i32(c) as f32;
    // mirror the outer halves onto -0.25..0.25, where the series is short
    if r > 0.25 {
        r = 0.5 - r;
    } else if r < -0.25 {
        r = -0.5 - r;
    }
    let a = r * std::f32::consts::TAU;
    let a2 = a * a;
    a * (1.0 + a2 * (-1.0 / 6.0 + a2 * (1.0 / 120.0 + a2 * (-1.0 / 5040.0 + a2 * (1.0 / 362_880.0 + a2 * (-1.0 / 39_916_800.0))))))
}

#[inline]
fn shape_fn(kind: i32, x: f32, drive: f32) -> f32 {
    let y = x * drive;
    match kind {
        1 => fast_tanh(y),
        2 => y.clamp(-1.0, 1.0),
        3 => fold_sin(y),
        4 => fast_tanh(y + 0.4) - 0.379_949_1,
        _ => x,
    }
}

pub struct Synth {
    params: Params,
    voices: Vec<Voice>,
    stack: NoteStack,
    age: u64,
    seed: u32,
    last_key: Option<f64>,
    sr: f64,
    frame: u64,
    env_t: [AdsrTimes; 3],
    tables: &'static [Wavetable],
    free_lfo: [LfoState; 2],
    beat: f64,
    bpm: f64,
    playing: bool,
    ch: Channels,
    ex_k: f32,
    /// Unison voices four at a time with AVX2 (same samples as without).
    simd: bool,
    /// Oscillator values and steps of the stretch being rendered.
    blk: Stretch,
    /// The comb filters' delay lines, by voice.
    combs: CombBank,
}

/// One voice's oscillators over a stretch of at most `CONTROL` frames (see `Synth::render_with`).
#[derive(Clone, Copy, Default)]
struct Stretch {
    /// what each oscillator adds to the ring at each frame
    add: [[[f32; 2]; CONTROL]; 3],
    steps: [unison::Steps; 3],
}

impl Default for Synth {
    fn default() -> Self {
        Synth::new()
    }
}

impl Synth {
    pub fn new() -> Synth {
        let sr = 48000.0;
        // build the shared tables here, never on the audio thread
        crate::blep::tables();
        Synth {
            params: build_params(),
            voices: vec![Voice::default(); MAX_VOICES + alloc::SPARE],
            stack: NoteStack::default(),
            age: 0,
            seed: 0x5EED,
            last_key: None,
            sr,
            frame: 0,
            env_t: [AdsrTimes::from_ms(1.0, 100.0, 1.0, 50.0, sr); 3],
            tables: wavetable::factory(),
            free_lfo: [LfoState::new(11, 0.0), LfoState::new(12, 0.0)],
            beat: 0.0,
            bpm: 120.0,
            playing: false,
            ch: Channels::default(),
            ex_k: expr::coef(CONTROL, sr),
            simd: simd_ok(),
            blk: Stretch::default(),
            combs: CombBank::new(MAX_VOICES + alloc::SPARE, Self::top_rate(sr)),
        }
    }

    /// The highest rate the filters run at when the sample rate is `sr`.
    fn top_rate(sr: f64) -> f64 {
        sr * Plan::for_rate(sr, true).factor as f64
    }

    /// Turns the AVX2 unison code on (the default where the CPU has AVX2) or off. Both give the
    /// same samples; off is for testing the plain code. Returns whether it is on.
    pub fn set_simd(&mut self, on: bool) -> bool {
        self.simd = on && simd_ok();
        self.simd
    }

    /// A synth with a factory preset (`presets::NAMES`).
    pub fn preset(name: &str) -> Option<Synth> {
        let mut s = Synth::new();
        presets::apply(&mut s, name).then_some(s)
    }

    pub fn param_id(&self, name: &str) -> Option<u32> {
        self.params.id_of(name)
    }

    /// Back to every default value (presets start from here).
    pub fn defaults(&mut self) {
        for i in 0..self.params.len() as u32 {
            let d = self.params.defs[i as usize].default;
            self.params.set(i, d);
        }
    }

    fn times(&mut self) {
        let ps = &self.params;
        for e in 0..3u32 {
            self.env_t[e as usize] = AdsrTimes::from_ms(ps.cur(p::env(e, 0)).max(MIN_EDGE_MS), ps.cur(p::env(e, 1)), ps.cur(p::env(e, 2)), ps.cur(p::env(e, 3)).max(MIN_EDGE_MS), self.sr);
        }
    }

    fn glide_frames(&self) -> f64 {
        self.params.cur(p::GLIDE) as f64 / 1000.0 * self.sr
    }

    fn ranges(&self) -> Ranges {
        Ranges { bend: self.params.cur(p::BEND_RANGE), mpe: self.params.on(p::MPE), mpe_bend: self.params.cur(p::MPE_BEND_RANGE) }
    }

    /// Controllers back to rest; an older state's stand-in bend and wheel values are the start.
    fn reset_channels(&mut self) {
        self.ch.reset(self.params.get(p::BEND) as f32, self.params.get(p::MOD_WHEEL) as f32);
    }

    fn event(&mut self, e: &Event) {
        match *e {
            Event::NoteOn { key, velocity, channel, id, .. } => self.note_on(key, velocity, channel, id),
            Event::NoteOff { id, channel, .. } => {
                let mpe = self.params.on(p::MPE);
                if !(self.ch.pedal_holds(channel, mpe) && self.ch.hold(id, channel)) {
                    self.note_off(id);
                }
            }
            Event::AllNotesOff { .. } => self.all_off(),
            Event::Param { id, value, .. } => self.params.set_smooth(id, value),
            Event::PitchBend { .. } | Event::ClipBend { .. } | Event::Cc { .. } | Event::ChannelPressure { .. } => match self.ch.apply(e) {
                ChannelAction::PedalUp(c) => {
                    let mpe = self.params.on(p::MPE);
                    while let Some(id) = self.ch.take_released(c, mpe) {
                        self.note_off(id);
                    }
                }
                ChannelAction::AllOff => self.all_off(),
                ChannelAction::None => {}
            },
            Event::PolyPressure { .. } | Event::NoteExpression { .. } => {
                if let Some((id, _, _)) = expr::note_of(e) {
                    for v in self.voices.iter_mut().filter(|v| v.on && v.id == id) {
                        v.ex.notes.apply(e);
                    }
                }
            }
        }
    }

    fn lfo_hz(&self, l: u32) -> f64 {
        let sync = self.params.int(p::lfo(l, 2)).clamp(0, lfo::SYNC.len() as i32 - 1) as usize;
        if sync == 0 {
            self.params.cur(p::lfo(l, 1)) as f64
        } else {
            self.bpm / 60.0 / lfo::SYNC[sync].1
        }
    }

    fn note_on(&mut self, key: u8, vel: f32, channel: u8, id: u32) {
        let mono = self.params.on(p::MONO);
        let held_before = !self.stack.is_empty();
        self.stack.push(key, channel, id, vel);
        let gf = self.glide_frames();
        if mono && self.params.on(p::LEGATO) && held_before {
            if let Some(v) = self.voices.iter_mut().find(|v| v.on && !v.fade && v.off_in == 0 && !v.env[0].is_releasing()) {
                v.key = key;
                v.id = id;
                v.channel = channel;
                v.ex.notes = Default::default();
                v.key_target = key as f64;
                v.glide_step = if gf >= 1.0 { (v.key_target - v.key_now) / gf * CONTROL as f64 } else { 0.0 };
                if gf < 1.0 {
                    v.key_now = v.key_target;
                }
                self.last_key = Some(key as f64);
                return;
            }
        }
        let limit = if mono { 1 } else { self.params.int(p::VOICES).max(1) as usize };
        let pick = alloc::pick(&self.voices, limit);
        if let Some(s) = pick.steal {
            let v = &mut self.voices[s];
            v.fade = true;
            v.steal_in = LATENCY as u32;
        }
        self.age += 1;
        self.seed = self.seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let mut rng = Rng::new(self.seed ^ ((key as u32) << 8) ^ id);
        self.ch.forget(id);
        let ex = VoiceExpr::start(&self.ch, channel, self.ranges());
        let ps = &self.params;
        let mut v = Voice { on: true, key, channel, id, vel, age: self.age, pre: LATENCY as u32, ex, ..Voice::default() };
        v.rnd = rng.bipolar();
        for o in 0..3u32 {
            let ph = ps.cur(p::osc(o, p::PHASE)) as f64;
            let random = ps.on(p::osc(o, p::RANDOM));
            for u in 0..MAX_UNISON {
                v.osc[o as usize].e[u] = if random { rng.unit() as f64 } else { ph };
            }
            v.osc[o as usize].dp = [f64::NAN; MAX_UNISON];
            v.osc[o as usize].parked = v.osc[o as usize].e;
        }
        v.sub.e = 0.0;
        for l in 0..2u32 {
            v.lfo[l as usize] = LfoState::new(rng.next_u32(), ps.cur(p::lfo(l, 4)) as f64);
        }
        v.rng = rng;
        let glide_ok = gf >= 1.0 && (!ps.on(p::GLIDE_LEGATO) || held_before);
        v.key_target = key as f64;
        v.key_now = match (glide_ok, self.last_key) {
            (true, Some(k)) => k,
            _ => key as f64,
        };
        v.glide_step = if gf >= 1.0 { (v.key_target - v.key_now) / gf * CONTROL as f64 } else { 0.0 };
        self.last_key = Some(key as f64);
        for e in 0..3 {
            v.env[e].gate_on(&self.env_t[e]);
        }
        self.voices[pick.slot] = v;
        self.combs.clear(pick.slot);
        self.voice_control(pick.slot, true);
    }

    fn note_off(&mut self, id: u32) {
        self.stack.remove(id);
        if self.params.on(p::MONO) && self.params.on(p::LEGATO) {
            if let Some((key, ch, nid, _)) = self.stack.top() {
                let gf = self.glide_frames();
                if let Some(v) = self.voices.iter_mut().find(|v| v.on && !v.fade && v.id == id) {
                    v.key = key;
                    v.id = nid;
                    v.channel = ch;
                    v.key_target = key as f64;
                    v.glide_step = if gf >= 1.0 { (v.key_target - v.key_now) / gf * CONTROL as f64 } else { 0.0 };
                    if gf < 1.0 {
                        v.key_now = v.key_target;
                    }
                    self.last_key = Some(key as f64);
                    return;
                }
            }
        }
        for v in self.voices.iter_mut().filter(|v| v.on && !v.fade && v.id == id && v.off_in == 0) {
            v.off_in = LATENCY as u32;
        }
    }

    fn all_off(&mut self) {
        self.stack.clear();
        self.ch.clear_held();
        for v in self.voices.iter_mut().filter(|v| v.on && v.off_in == 0) {
            v.off_in = LATENCY as u32;
        }
    }

    /// Modulation, pitch, levels and filter targets for one voice (every CONTROL frames), compiled
    /// with AVX2 when `simd` is on: then rounding, floor and fract are instructions instead of
    /// library calls, with the same results.
    fn voice_control(&mut self, i: usize, jump: bool) {
        #[cfg(target_arch = "x86_64")]
        if self.simd {
            // SAFETY: `simd` is only on when the CPU has AVX2 (`simd_ok`)
            return unsafe { self.voice_control_avx2(i, jump) };
        }
        self.voice_control_with(i, jump)
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    unsafe fn voice_control_avx2(&mut self, i: usize, jump: bool) {
        self.voice_control_with(i, jump)
    }

    /// Whether the patch can drive filter 1: its drive is up, or a mod slot moves it.
    fn drive_possible(&self) -> bool {
        let ps = &self.params;
        if ps.cur(p::F1_DRIVE) > 0.0 || ps.get(p::F1_DRIVE) > 0.0 {
            return true;
        }
        (0..8u32).any(|s| ps.int(p::mm(s, 1)) == dst::F1_DRIVE as i32 && ps.int(p::mm(s, 0)) != 0 && ps.cur(p::mm(s, 2)) != 0.0)
    }

    /// How the filters and the shaper run for the patch as it is: at the sample rate when
    /// nothing in them bends the signal, otherwise the stages that bend it run above it (see the
    /// module doc).
    fn late_path(&self) -> Path {
        let ps = &self.params;
        let shaper = ps.int(p::SHAPER);
        let (m1, m2) = (Mode::from_index(ps.int(p::F1_TYPE)), Mode::from_index(ps.int(p::F2_TYPE)));
        // filter 1 bends with drive (an off filter ignores it); filter 2 has no drive
        let b1 = m1 != Mode::Off && (StereoFilter::bends(m1) || self.drive_possible());
        let b2 = StereoFilter::bends(m2);
        if !(shaper > 0 || b1 || b2) {
            return Path::OFF;
        }
        let plan = Plan::for_rate(self.sr, shaper == 2 || shaper == 3);
        if ps.int(p::ROUTING) == 1 {
            // parallel: the shaper feeds both filters, which run above the rate together
            Path { plan, f1: F1At::Above, f2: true }
        } else {
            // serial: filter 2 runs above the rate when it bends, otherwise after the way down.
            // Filter 1 runs above it when it bends or something there comes after it; a filter
            // that bends only by its drive has just the drive there and the filter after the
            // way down, at the rate it ran at before the drive came in.
            let f1 = if m1 == Mode::Off {
                F1At::Rate
            } else if StereoFilter::bends(m1) || shaper > 0 || b2 {
                F1At::Above
            } else {
                F1At::DriveAbove
            };
            Path { plan, f1, f2: b2 }
        }
    }

    /// How the oscillators run when one is phase modulated by another.
    fn fm_plan(sr: f64) -> Plan {
        Plan::for_rate(sr, false)
    }

    #[inline(always)]
    fn voice_control_with(&mut self, i: usize, jump: bool) {
        let plan = self.late_path();
        let ps = &self.params;
        let sr = self.sr;
        let free = [self.free_lfo[0], self.free_lfo[1]];
        let hz = [self.lfo_hz(0), self.lfo_hz(1)];
        let tables = self.tables;
        let ranges = Ranges { bend: ps.cur(p::BEND_RANGE), mpe: ps.on(p::MPE), mpe_bend: ps.cur(p::MPE_BEND_RANGE) };
        let ex_k = self.ex_k;
        let v = &mut self.voices[i];
        if !v.on {
            return;
        }
        if !jump {
            v.ex.control(&self.ch, v.channel, ranges, ex_k);
        }
        if v.key_now != v.key_target {
            let next = v.key_now + v.glide_step;
            v.key_now = if v.glide_step == 0.0 || (v.glide_step > 0.0 && next >= v.key_target) || (v.glide_step < 0.0 && next <= v.key_target) { v.key_target } else { next };
        }
        // sources
        let mut lv = [0f32; 2];
        for l in 0..2u32 {
            let shape = ps.int(p::lfo(l, 0));
            if ps.on(p::lfo(l, 3)) {
                lv[l as usize] = v.lfo[l as usize].value(shape);
            } else {
                lv[l as usize] = free[l as usize].value(shape);
            }
        }
        let ex = v.ex;
        let srcs = [0.0, v.env[1].level, v.env[2].level, lv[0], lv[1], v.vel, (v.key_now as f32 - 60.0) / 60.0, ex.wheel, v.rnd, v.env[0].level, ex.bend, ex.pressure, ex.bright, lv[0] * ex.wheel, lv[1] * ex.wheel];
        let mut m = [0f32; dst::COUNT];
        for s in 0..8u32 {
            let a = ps.cur(p::mm(s, 2));
            if a == 0.0 {
                continue;
            }
            let si = ps.int(p::mm(s, 0)).clamp(0, src::COUNT as i32 - 1) as usize;
            let di = ps.int(p::mm(s, 1)).clamp(0, dst::COUNT as i32 - 1) as usize;
            if si != 0 && di != 0 {
                m[di] += srcs[si] * a;
            }
        }
        // LFOs move on (per voice when retriggered)
        for l in 0..2 {
            let x = m[dst::LFO1_RATE + l] as f64 * 4.0;
            let r = hz[l] * v.memo.lfo_rate[l].get([x.to_bits(), 0, 0], || x.exp2());
            v.lfo[l].advance(r * CONTROL as f64 / sr);
            v.lfo_rate_mod[l] = m[dst::LFO1_RATE + l];
        }
        let tune = ps.cur(p::TUNE) as f64 + ex.semis as f64 + m[dst::PITCH] as f64 * 24.0;
        let k = CONTROL as f32;
        // a value moves to its target over the next `n` frames (of whatever rate it runs at)
        let ramp_n = |cur: &mut f32, step: &mut f32, target: f32, n: f32, jump: bool| {
            if jump {
                *cur = target;
                *step = 0.0;
            } else {
                *step = (target - *cur) / n;
            }
        };
        let ramp = |cur: &mut f32, step: &mut f32, target: f32| ramp_n(cur, step, target, k, jump);
        // the oscillators run above the sample rate when one is phase modulated by another
        let fm_on = (0..3u32).any(|o| ps.on(p::osc(o, p::ON)) && ps.int(p::osc(o, p::FM_FROM)) > 0);
        let fm_m = if fm_on { Self::fm_plan(sr).factor } else { 1 };
        // a change of rate starts the oscillators' ramps afresh
        let ojump = jump || v.fm_m as usize != fm_m;
        if v.fm_m as usize != fm_m {
            v.fm_m = fm_m as u8;
            for os in v.osc.iter_mut() {
                os.dp = [f64::NAN; MAX_UNISON];
            }
            v.jumps = [Jumps::default(); 3];
            v.oring.clear();
            v.fm_dn = Resampler::default();
        }
        let ok = k * fm_m as f32;
        let oramp = |cur: &mut f32, step: &mut f32, target: f32| ramp_n(cur, step, target, ok, ojump);
        // per oscillator: the largest phase step of its unison voices over the coming frames
        // (cycles per frame of the sample rate) and the largest FM amount
        let mut top = [0f64; 3];
        let mut fm_top = [0f32; 3];
        for o in 0..3usize {
            let ou = o as u32;
            let memo = &mut v.memo;
            let os = &mut v.osc[o];
            os.active = ps.on(p::osc(ou, p::ON));
            if !os.active {
                continue;
            }
            os.wavetable = ps.int(p::osc(ou, p::MODE)) == 1;
            os.shape = ps.int(p::osc(ou, p::SHAPE)).clamp(0, 3) as u8;
            os.table = ps.int(p::osc(ou, p::TABLE)).clamp(0, tables.len() as i32 - 1) as usize;
            os.fm_from = ps.int(p::osc(ou, p::FM_FROM)).clamp(0, 3) as u8;
            let pitch = v.key_now + tune + 12.0 * ps.cur(p::osc(ou, p::OCT)) as f64 + ps.cur(p::osc(ou, p::SEMI)) as f64 + ps.cur(p::osc(ou, p::FINE)) as f64 / 100.0 + m[dst::OSC_PITCH + o] as f64 * 24.0;
            // cycles per frame of the rate the oscillators run at
            let base = memo.osc_hz[o].get([pitch.to_bits(), 0, 0], || key_hz(pitch)) / sr / fm_m as f64;
            let n = (ps.int(p::osc(ou, p::UNISON)).clamp(1, MAX_UNISON as i32)) as usize;
            let detune = (ps.cur(p::osc(ou, p::DETUNE)) + m[dst::DETUNE] * 100.0).clamp(0.0, 100.0) as f64;
            let spread = ps.cur(p::osc(ou, p::SPREAD));
            let pan = ps.cur(p::osc(ou, p::PAN));
            // detune ratios and pan gains change only with their knobs
            let same_n = os.cache_n == n;
            if !(same_n && os.cache_detune == detune) {
                for u in 0..n {
                    let off = if n > 1 { 2.0 * u as f64 / (n - 1) as f64 - 1.0 } else { 0.0 };
                    os.detune_ratio[u] = (off * detune / 1200.0).exp2();
                }
                os.cache_detune = detune;
            }
            if !(same_n && os.cache_pan == (pan, spread)) {
                let norm = 1.0 / (n as f32).sqrt();
                for u in 0..n {
                    let off = if n > 1 { 2.0 * u as f64 / (n - 1) as f64 - 1.0 } else { 0.0 };
                    let (gl, gr) = pan_gains((pan + off as f32 * spread).clamp(-1.0, 1.0));
                    os.g[u] = [gl * norm, gr * norm, 1.0, 0.0];
                }
                os.cache_pan = (pan, spread);
            }
            os.cache_n = n;
            // voices turned off keep their phases in `parked` and get them back when turned on
            for u in n..os.n {
                os.parked[u] = os.e[u];
                os.inc_step[u] = 0.0;
            }
            for u in os.n..n {
                os.e[u] = os.parked[u];
            }
            let mut t = base.abs();
            for u in 0..n {
                let inc = base * os.detune_ratio[u];
                t = t.max(inc.abs());
                if ojump || u >= os.n {
                    os.inc[u] = inc;
                    os.inc_step[u] = 0.0;
                } else {
                    // the step moves from where it is, so that counts too while it does
                    t = t.max(os.inc[u].abs());
                    os.inc_step[u] = (inc - os.inc[u]) / (CONTROL * fm_m) as f64;
                }
            }
            top[o] = t * fm_m as f64;
            os.n = n;
            oramp(&mut os.level, &mut os.level_step, (ps.cur(p::osc(ou, p::LEVEL)) + m[dst::OSC_LEVEL + o]).clamp(0.0, 1.0));
            oramp(&mut os.pos, &mut os.pos_step, (ps.cur(p::osc(ou, p::POS)) + m[dst::OSC_POS + o]).clamp(0.0, 1.0));
            let fm = (ps.cur(p::osc(ou, p::FM)) + m[dst::OSC_FM + o]).clamp(0.0, 1.0) * FM_MAX;
            fm_top[o] = if ojump { fm } else { fm.max(os.fm) };
            oramp(&mut os.fm, &mut os.fm_step, fm);
            // the pulse width moves frame by frame where a pulse plays; elsewhere it is not used
            let pw = (ps.cur(p::osc(ou, p::PW)) + m[dst::PW]).clamp(0.02, 0.98);
            let pulse = !os.wavetable && os.shape == 3;
            ramp_n(&mut os.pw, &mut os.pw_step, pw, ok, ojump || !pulse);
            if ojump || !pulse {
                os.pw_prev = pw;
            }
        }
        // wavetable copies: the one whose harmonics stay under the limit at the largest phase
        // step, counting how far phase modulation pushes it, mixed with the next copy near the
        // change (`Wavetable::fade_for`)
        for o in 0..3usize {
            let os = &mut v.osc[o];
            if !(os.active && os.wavetable) {
                continue;
            }
            // Harmonics up to Nyquist; with phase modulation the oscillators run above the
            // sample rate, where sidebands have room up to half of that rate before the way
            // down removes them, so the carrier's harmonics may reach a quarter of it.
            let limit = if fm_m > 1 { 0.25 * fm_m as f64 } else { 0.5 };
            // a modulator moving the phase by `fm` cycles at its own rate adds up to
            // 2 pi fm times that rate to the phase step
            let dev = if os.fm_from > 0 { std::f64::consts::TAU * fm_top[o] as f64 * top[os.fm_from as usize - 1] } else { 0.0 };
            let eff = top[o] + dev;
            let table = &tables[os.table];
            let (level, fade) = v.memo.mip[o].get([eff.to_bits(), limit.to_bits(), os.table as u64], || {
                let l = table.level_for(eff, limit);
                (l, table.fade_for(l, eff, limit))
            });
            if ojump {
                os.mip = level;
                os.mipw = fade;
                os.mipw_step = 0.0;
            } else {
                if level != os.mip {
                    // all of the next copy is the same sound as none of the one after it
                    os.mipw = if level == os.mip + 1 {
                        (os.mipw - 1.0).max(0.0)
                    } else if level + 1 == os.mip {
                        (os.mipw + 1.0).min(1.0)
                    } else {
                        fade
                    };
                    os.mip = level;
                }
                os.mipw_step = (fade - os.mipw) / ok;
            }
        }
        // sub and noise
        let sub_pitch = v.key_now + tune + 12.0 * ps.cur(p::SUB_OCT) as f64;
        let sinc = v.memo.sub_hz.get([sub_pitch.to_bits(), 0, 0], || key_hz(sub_pitch)) / sr;
        if jump {
            v.sub.inc = sinc;
            v.sub.inc_step = 0.0;
        } else {
            v.sub.inc_step = (sinc - v.sub.inc) / CONTROL as f64;
        }
        v.sub_square = ps.int(p::SUB_SHAPE) == 1;
        ramp(&mut v.sub_level, &mut v.sub_step, (ps.cur(p::SUB_LEVEL) + m[dst::SUB]).clamp(0.0, 1.0));
        ramp(&mut v.noise, &mut v.noise_step, (ps.cur(p::NOISE) + m[dst::NOISE]).clamp(0.0, 1.0));
        ramp(&mut v.noise_color, &mut v.noise_color_s, ps.cur(p::NOISE_COLOR));
        // filters and shaper
        // a sounding voice keeps a path above the rate that still covers what the patch needs
        // (a change back would lose the frames on their way up and down), and a change up
        // from the sample rate takes its frames on from there (`prime`)
        let plan = if !jump && v.plan.covers(plan) { v.plan } else { plan };
        let fjump = jump || v.plan != plan;
        if v.plan.plan != plan.plan {
            v.prime = !jump && v.plan.plan.factor <= 1;
            v.up = Resampler::default();
            v.dn = Resampler::default();
            v.pad = [[0.0; 2]; LAT_OS];
            (v.ad_y, v.ad_f, v.ad_x) = ([0.0; 2], [0.0; 2], [0.0; 2]);
        }
        v.plan = plan;
        // each filter's g is for the rate it runs at
        let hi_sr = sr as f32 * plan.plan.factor.max(1) as f32;
        let fsr1 = if plan.f1 == F1At::Above { hi_sr } else { sr as f32 };
        let fsr2 = if plan.f2 { hi_sr } else { sr as f32 };
        let top_hz = 0.49 * sr as f32;
        // they move once per frame of the sample rate and hold over the frames above it
        let framp = |cur: &mut f32, step: &mut f32, target: f32| ramp_n(cur, step, target, k, fjump);
        let kk = v.key_now as f32 - 60.0;
        let st1 = ps.cur(p::F1_ENV) * v.env[1].level + ps.cur(p::F1_KEY) * kk + ps.cur(p::VEL_FILTER) * (v.vel - 1.0) + m[dst::F1_CUT] * 60.0;
        let cut1 = ps.cur(p::F1_CUT);
        let g1 = v.memo.g1.get([bits(cut1), bits(st1), (fsr1 as f64).to_bits()], || g_of((cut1 * (st1 / 12.0).exp2()).min(top_hz), fsr1));
        framp(&mut v.g1, &mut v.g1s, g1);
        let st2 = ps.cur(p::F2_KEY) * kk + m[dst::F2_CUT] * 60.0;
        let cut2 = ps.cur(p::F2_CUT);
        let g2 = v.memo.g2.get([bits(cut2), bits(st2), (fsr2 as f64).to_bits()], || g_of((cut2 * (st2 / 12.0).exp2()).min(top_hz), fsr2));
        framp(&mut v.g2, &mut v.g2s, g2);
        framp(&mut v.res1, &mut v.res1_s, (ps.cur(p::F1_RES) + m[dst::F1_RES]).clamp(0.0, 1.0));
        framp(&mut v.res2, &mut v.res2_s, (ps.cur(p::F2_RES) + m[dst::F2_RES]).clamp(0.0, 1.0));
        let d1 = (ps.cur(p::F1_DRIVE) + m[dst::F1_DRIVE] * 36.0).clamp(0.0, 48.0);
        let drive1 = v.memo.drive1.get([bits(d1), 0, 0], || db2a(d1));
        framp(&mut v.drive1, &mut v.drive1_s, drive1);
        let shd = (ps.cur(p::SHAPER_DRIVE) + m[dst::SHAPER_DRIVE] * 36.0).clamp(0.0, 48.0);
        let sh = v.memo.sh.get([bits(shd), 0, 0], || db2a(shd));
        framp(&mut v.sh, &mut v.sh_s, sh);
        framp(&mut v.sh_mix, &mut v.sh_mix_s, ps.cur(p::SHAPER_MIX));
        // amp
        let va = ps.cur(p::VEL_AMP);
        let vg = 1.0 - va + va * v.vel * v.vel;
        let gain_db = ps.cur(p::GAIN);
        let gain = v.memo.gain.get([bits(gain_db), 0, 0], || db2a(gain_db));
        ramp(&mut v.amp, &mut v.amp_s, gain * vg * (1.0 + m[dst::AMP]).max(0.0) * ex.gain);
        let pan = (ps.cur(p::AMP_PAN) + m[dst::PAN] + ex.pan).clamp(-1.0, 1.0);
        let (pl, pr) = v.memo.pan.get([bits(pan), 0, 0], || pan_gains(pan));
        ramp(&mut v.pl, &mut v.pl_s, pl);
        ramp(&mut v.pr, &mut v.pr_s, pr);
        v.f1.flush();
        v.f2.flush();
        v.up.flush();
        v.dn.flush();
        v.fm_dn.flush();
        v.noise_lp = flush(v.noise_lp);
        for d in v.dc.iter_mut() {
            *d = flush(*d);
        }
    }

    /// Renders voice `i` into frames `from..to`, with AVX2 when `simd` is on.
    fn render(&mut self, i: usize, ol: &mut [f32], or: &mut [f32], from: usize, to: usize) {
        #[cfg(target_arch = "x86_64")]
        if self.simd {
            // SAFETY: `simd` is only on when the CPU has AVX2 (`simd_ok`)
            return unsafe { self.render_avx2(i, ol, or, from, to) };
        }
        self.render_with::<false>(i, ol, or, from, to)
    }

    /// `render_with` compiled with AVX2, so its unison code can use it.
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    unsafe fn render_avx2(&mut self, i: usize, ol: &mut [f32], or: &mut [f32], from: usize, to: usize) {
        self.render_with::<true>(i, ol, or, from, to)
    }

    /// The voice loop. SIMD: use the AVX2 unison code (only from `render_avx2`). Both versions
    /// give the same samples.
    #[inline(always)]
    fn render_with<const SIMD: bool>(&mut self, i: usize, ol: &mut [f32], or: &mut [f32], from: usize, to: usize) {
        let ps = &self.params;
        let m1 = Mode::from_index(ps.int(p::F1_TYPE));
        let m2 = Mode::from_index(ps.int(p::F2_TYPE));
        let parallel = ps.int(p::ROUTING) == 1;
        let shaper = ps.int(p::SHAPER);
        let et = self.env_t;
        let tables = self.tables;
        let sr = self.sr;
        let fm_plan = Self::fm_plan(self.sr);
        let v = &mut self.voices[i];
        let mut cb = self.combs.pair(i);
        // Without FM between oscillators, each wavetable or saw oscillator runs over the whole
        // stretch first (its values and steps kept in `blk`), which is quicker; the frame loop
        // then puts them into the ring in the same order as running them frame by frame.
        let stretch = v.fm_m <= 1 && v.osc.iter().all(|os| !os.active || (os.fm_from == 0 && (os.wavetable || os.shape == 2)));
        let blk = &mut self.blk;
        let frames = to - from;
        if stretch {
            let mut outs = [0f32; 3];
            for (o, os) in v.osc.iter_mut().enumerate() {
                if !os.active {
                    continue;
                }
                let steps = &mut blk.steps[o];
                steps.count = 0;
                let add = &mut blk.add[o];
                #[cfg(target_arch = "x86_64")]
                if SIMD {
                    // SAFETY: SIMD is true only inside `render_avx2`
                    let mono = unsafe {
                        // from 4 voices on, the voices are summed after the stretch (`WIDE`)
                        match (os.wavetable, os.n >= 4) {
                            (true, true) => unison::avx2::wavetable_stretch::<true>(os, &tables[os.table], frames, add),
                            (true, false) => unison::avx2::wavetable_stretch::<false>(os, &tables[os.table], frames, add),
                            (false, true) => unison::avx2::saw_stretch::<true>(os, steps, frames, add),
                            (false, false) => unison::avx2::saw_stretch::<false>(os, steps, frames, add),
                        }
                    };
                    outs[o] = mono / os.n as u32 as f32;
                    continue;
                }
                let mut mono = 0.0;
                for (k, slot) in add[..frames].iter_mut().enumerate() {
                    let pm = 0.0;
                    let dpm = pm - os.pm_prev;
                    os.pm_prev = pm;
                    let lev = os.level;
                    let (al, ar, mo) = if os.wavetable {
                        let fr = tables[os.table].frames_mix(os.mip, os.mipw, os.pos);
                        unison::wavetable(os, &fr, dpm)
                    } else {
                        steps.k = k as u32;
                        unison::saw(os, steps, dpm, lev)
                    };
                    *slot = [al * lev, ar * lev];
                    mono = mo;
                    os.level += os.level_step;
                    os.pos += os.pos_step;
                    os.fm += os.fm_step;
                    os.mipw += os.mipw_step;
                }
                outs[o] = mono / os.n as u32 as f32;
            }
            v.last = outs;
        }
        // Everything that writes into the ring, for the whole stretch; then every frame is taken
        // from the ring and goes through the filters and the amp (`late`). Each ring frame gets
        // the same additions in the same order as when each frame is taken right after its
        // writes (see `Ring::next`).
        let w0 = v.ring.now();
        let mut next = [0usize; 3];
        // where the oscillators' frames from above the sample rate go in the ring: back by
        // their own ring's delay and the delay of the way down, so they stay in time
        let fm_back = (DELAY as f64 / fm_plan.factor as f64 + fm_plan.delay_down()).round() as usize;
        for j in 0..frames {
            if stretch {
                for o in 0..3 {
                    if !v.osc[o].active {
                        continue;
                    }
                    let steps = &blk.steps[o];
                    while next[o] < steps.count && steps.list[next[o]].k == j as u32 {
                        let s = steps.list[next[o]];
                        v.ring.step(s.ago, s.height, s.gl, s.gr);
                        next[o] += 1;
                    }
                    v.ring.add(blk.add[o][j][0], blk.add[o][j][1]);
                }
            } else if v.fm_m > 1 {
                let mut buf = [[0f32; 2]; MAX_FACTOR];
                for slot in buf.iter_mut().take(fm_plan.factor) {
                    oscillators::<SIMD>(&mut v.osc, &mut v.last, &mut v.jumps, &mut v.oring, tables);
                    let (l, r) = v.oring.take();
                    *slot = [l, r];
                }
                let y = v.fm_dn.down(fm_plan, &buf);
                v.ring.add_back(fm_back, y[0], y[1]);
            } else {
                oscillators::<SIMD>(&mut v.osc, &mut v.last, &mut v.jumps, &mut v.ring, tables);
            }
            // sub
            if v.sub_level > 0.0 || v.sub_step != 0.0 {
                let d = v.sub.inc;
                let e1 = v.sub.e + d;
                let q = wrap(e1);
                let g = v.sub_level * std::f32::consts::FRAC_1_SQRT_2;
                let val = if v.sub_square {
                    classic_fix(&mut v.ring, 3, 0.5, 0.5, v.sub.e, d, 0.0, g, g);
                    classic(3, 0.5, q)
                } else {
                    classic(0, 0.5, q)
                };
                v.ring.add(val * g, val * g);
                v.sub.e = q;
            } else {
                // fract without a library call, and without conversions inside 0..1
                let e1 = v.sub.e + v.sub.inc;
                v.sub.e = if (0.0..1.0).contains(&e1) { e1 } else { e1 - e1 as i64 as f64 };
            }
            v.sub.inc += v.sub.inc_step;
            v.sub_level += v.sub_step;
            // noise
            if v.noise > 0.0 || v.noise_step != 0.0 {
                let w = v.rng.bipolar();
                v.noise_lp += 0.08 * (w - v.noise_lp);
                let c = v.noise_color;
                let x = if c < 0.0 { w + (v.noise_lp * 2.5 - w) * -c } else { w + (w - v.noise_lp - w) * c };
                let g = v.noise * std::f32::consts::FRAC_1_SQRT_2;
                v.ring.add(x * g, x * g);
            }
            v.noise += v.noise_step;
            v.noise_color += v.noise_color_s;
            v.ring.next();
        }
        let lt = Late { et: &et, sr, from, to, w0 };
        if v.plan.plan.factor > 1 {
            // the default patch and the ladder presets get their own copy of the loop, with the
            // mode choices worked out once
            match (m1, m2, parallel, shaper) {
                (Mode::Low24, Mode::Off, false, 0) => late_os(v, &mut cb, ol, or, &lt, Mode::Low24, Mode::Off, false, 0),
                (Mode::Low24, Mode::Low12, false, 2) => late_os(v, &mut cb, ol, or, &lt, Mode::Low24, Mode::Low12, false, 2),
                _ => late_os(v, &mut cb, ol, or, &lt, m1, m2, parallel, shaper),
            }
            return;
        }
        // the filter set-ups of the factory presets get their own copies of the loop, with the
        // mode choices worked out once
        match (m1, m2, parallel) {
            (Mode::Low12, Mode::Off, false) => late::<SIMD>(v, &mut cb, ol, or, &lt, Mode::Low12, Mode::Off, false),
            (Mode::Band12, Mode::Band12, true) => late::<SIMD>(v, &mut cb, ol, or, &lt, Mode::Band12, Mode::Band12, true),
            (Mode::Band12, Mode::Off, false) => late::<SIMD>(v, &mut cb, ol, or, &lt, Mode::Band12, Mode::Off, false),
            (Mode::Off, Mode::Off, false) => late::<SIMD>(v, &mut cb, ol, or, &lt, Mode::Off, Mode::Off, false),
            _ => late::<SIMD>(v, &mut cb, ol, or, &lt, m1, m2, parallel),
        }
    }
}

/// Where the stages after the oscillator ring run: `plan` is the rate above the sample rate (factor
/// 1: everything at the sample rate), and `f1` and `f2` say which filters run there (the shaper
/// always does when the factor is above 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
struct Path {
    plan: Plan,
    f1: F1At,
    f2: bool,
}

/// Where filter 1 runs on a path above the sample rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
enum F1At {
    /// At the rate: before the way up (serial) or after the way down (parallel).
    #[default]
    Rate,
    /// Its drive above the rate, the filter itself (which does not bend) after the way down.
    DriveAbove,
    /// All of it above the rate.
    Above,
}

impl Path {
    const OFF: Path = Path { plan: Plan::OFF, f1: F1At::Rate, f2: false };

    /// Whether this path, above the sample rate, can run what `other` needs: everything at the
    /// rate, or the same kind of way up and down at the same or a higher factor with the same
    /// filters (or more) above the rate.
    fn covers(self, other: Path) -> bool {
        if self.plan.factor <= 1 {
            return false;
        }
        other.plan.factor <= 1 || (self.plan.steep == other.plan.steep && self.plan.factor >= other.plan.factor && self.f1 >= other.f1 && (self.f2 || !other.f2))
    }
}

/// What `late` needs besides the voice: envelope times, the sample rate, the frames and the ring
/// index of the first frame.
struct Late<'a> {
    et: &'a [AdsrTimes; 3],
    sr: f64,
    from: usize,
    to: usize,
    w0: usize,
}

/// The late clock for one frame: note offs and steals that have reached it, and the frames
/// before the voice's first. Returns the amp envelope's value, or None for a frame before the
/// first.
#[inline(always)]
fn late_clock(v: &mut Voice, lt: &Late) -> Option<f32> {
    let et = lt.et;
    if v.off_in > 0 {
        v.off_in -= 1;
        if v.off_in == 0 {
            for e in 0..3 {
                v.env[e].gate_off(&et[e]);
            }
        }
    }
    if v.steal_in > 0 {
        v.steal_in -= 1;
        if v.steal_in == 0 {
            v.env[0].fast_release(alloc::steal_frames(lt.sr, 440.0 * ((v.key_now - 69.0) / 12.0).exp2()));
        }
    }
    if v.pre > 0 {
        v.pre -= 1;
        return None;
    }
    let a = v.env[0].next(&et[0]);
    v.env[1].next(&et[1]);
    v.env[2].next(&et[2]);
    Some(a)
}

/// Amp and pan for one frame of a voice into the output; turns the voice off when its amp
/// envelope has ended. Returns whether it did.
#[inline(always)]
fn late_out(v: &mut Voice, ol: &mut [f32], or: &mut [f32], k: usize, y: [f32; 2], a: f32) -> bool {
    let g = a * v.amp;
    v.amp += v.amp_s;
    ol[k] += y[0] * g * v.pl;
    or[k] += y[1] * g * v.pr;
    v.pl += v.pl_s;
    v.pr += v.pr_s;
    if v.env[0].is_off() {
        v.on = false;
        v.fade = false;
        v.ring.clear();
        v.oring.clear();
        v.f1.reset();
        v.f2.reset();
        return true;
    }
    false
}

/// Frames `from..to` of a voice after the ring, for a patch whose filters do not bend the signal
/// (no drive, no ladder, no shaper): the late clock, envelopes, filters and amp at the sample
/// rate, added into the output. The ring must hold the stretch's writes (`render_with`).
#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn late<const SIMD: bool>(v: &mut Voice, cb: &mut [Comb; 2], ol: &mut [f32], or: &mut [f32], lt: &Late, m1: Mode, m2: Mode, parallel: bool) {
    // a comb gets its values once when they hold still over the stretch, like the others
    let [cb1, cb2] = cb;
    comb_ready(cb1, m1, lt.sr);
    comb_ready(cb2, m2, lt.sr);
    let (comb1, comb2) = (m1 == Mode::Comb, m2 == Mode::Comb);
    let (cstill1, cstill2) = (v.g1s == 0.0 && v.res1_s == 0.0, v.g2s == 0.0 && v.res2_s == 0.0);
    let mut cc1 = if comb1 { CombCoef::new(v.g1, v.res1) } else { CombCoef::default() };
    let mut cc2 = if comb2 { CombCoef::new(v.g2, v.res2) } else { CombCoef::default() };
    // a state variable filter whose g and resonance hold still over the stretch gets its
    // coefficients once, the same values `StereoFilter::tick` works out at each frame
    let svf1 = StereoFilter::is_svf(m1) && v.g1s == 0.0 && v.res1_s == 0.0;
    let svf2 = StereoFilter::is_svf(m2) && v.g2s == 0.0 && v.res2_s == 0.0;
    let k1 = Svf::k_of(v.res1);
    let k2 = Svf::k_of(v.res2);
    let a1 = if svf1 { Svf::coefs(v.g1, k1) } else { (0.0, 0.0, 0.0) };
    let a2 = if svf2 { Svf::coefs(v.g2, k2) } else { (0.0, 0.0, 0.0) };
    // SIMD: a state variable filter runs both channels in one SSE register (`SvfPair`), with
    // the coefficients of every frame of the stretch worked out together first (`CoefRun`,
    // g and the resonance moving as the frame loop moves them)
    #[cfg(target_arch = "x86_64")]
    let (lane1, lane2) = (SIMD && StereoFilter::is_svf(m1), SIMD && StereoFilter::is_svf(m2));
    #[cfg(target_arch = "x86_64")]
    let (mut p1, mut p2) = (v.f1.svf_pair(), v.f2.svf_pair());
    #[cfg(target_arch = "x86_64")]
    let c1 = if lane1 { CoefRun::new(v.g1, v.g1s, v.res1, v.res1_s) } else { CoefRun::ZERO };
    #[cfg(target_arch = "x86_64")]
    let c2 = if lane2 { CoefRun::new(v.g2, v.g2s, v.res2, v.res2_s) } else { CoefRun::ZERO };
    // frames that reached the filters so far (the index into `c1` and `c2`)
    #[cfg(target_arch = "x86_64")]
    let mut fi = 0usize;
    for (j, k) in (lt.from..lt.to).enumerate() {
        let (xl, xr) = v.ring.take_late((lt.w0 + j) % RING, LAT_OS);
        let Some(a) = late_clock(v, lt) else { continue };
        let x = [xl, xr];
        #[cfg(target_arch = "x86_64")]
        let mut f1 = |f: &mut StereoFilter, x: [f32; 2], g: f32, res: f32| {
            if lane1 {
                lane_tick(&mut p1, m1, x, &c1, fi)
            } else if svf1 {
                f.tick_svf(m1, x, k1, a1, 1.0)
            } else if comb1 {
                if !cstill1 {
                    cc1 = CombCoef::new(g, res);
                }
                cb1.tick(x, &cc1)
            } else {
                f.tick(m1, x, g, res, 1.0)
            }
        };
        #[cfg(target_arch = "x86_64")]
        let mut f2 = |f: &mut StereoFilter, x: [f32; 2], g: f32, res: f32| {
            if lane2 {
                lane_tick(&mut p2, m2, x, &c2, fi)
            } else if svf2 {
                f.tick_svf(m2, x, k2, a2, 1.0)
            } else if comb2 {
                if !cstill2 {
                    cc2 = CombCoef::new(g, res);
                }
                cb2.tick(x, &cc2)
            } else {
                f.tick(m2, x, g, res, 1.0)
            }
        };
        #[cfg(not(target_arch = "x86_64"))]
        let mut f1 = |f: &mut StereoFilter, x: [f32; 2], g: f32, res: f32| {
            if svf1 {
                f.tick_svf(m1, x, k1, a1, 1.0)
            } else if comb1 {
                if !cstill1 {
                    cc1 = CombCoef::new(g, res);
                }
                cb1.tick(x, &cc1)
            } else {
                f.tick(m1, x, g, res, 1.0)
            }
        };
        #[cfg(not(target_arch = "x86_64"))]
        let mut f2 = |f: &mut StereoFilter, x: [f32; 2], g: f32, res: f32| {
            if svf2 {
                f.tick_svf(m2, x, k2, a2, 1.0)
            } else if comb2 {
                if !cstill2 {
                    cc2 = CombCoef::new(g, res);
                }
                cb2.tick(x, &cc2)
            } else {
                f.tick(m2, x, g, res, 1.0)
            }
        };
        let mut y = f1(&mut v.f1, x, v.g1, v.res1);
        let y1 = y;
        if m2 != Mode::Off {
            if parallel {
                let z = f2(&mut v.f2, x, v.g2, v.res2);
                y = [y[0] + z[0], y[1] + z[1]];
            } else {
                y = f2(&mut v.f2, y, v.g2, v.res2);
            }
        }
        v.hist_i = (v.hist_i + 1) % HIST;
        v.hist[v.hist_i] = [x, y1, y];
        v.g1 += v.g1s;
        v.g2 += v.g2s;
        v.res1 += v.res1_s;
        v.res2 += v.res2_s;
        v.drive1 += v.drive1_s;
        v.sh += v.sh_s;
        v.sh_mix += v.sh_mix_s;
        #[cfg(target_arch = "x86_64")]
        {
            fi += 1;
        }
        if late_out(v, ol, or, k, y, a) {
            #[cfg(target_arch = "x86_64")]
            {
                (p1, p2) = (SvfPair::zero(), SvfPair::zero());
            }
            break;
        }
    }
    #[cfg(target_arch = "x86_64")]
    {
        if lane1 {
            v.f1.set_svf_pair(p1);
        }
        if lane2 {
            v.f2.set_svf_pair(p2);
        }
    }
}

/// Before a stretch: a comb gets its line ready for the rate it runs at, and the line of a
/// filter of another mode is emptied, so a change back to the comb does not start on old sound.
#[inline(always)]
fn comb_ready(cb: &mut Comb, mode: Mode, rate: f64) {
    if mode == Mode::Comb {
        cb.at_rate(rate);
    } else {
        cb.clear();
    }
}

/// `StereoFilter::tick_coef`, or the comb for `Mode::Comb` (the drive first, as in the others).
#[inline(always)]
fn flt(f: &mut StereoFilter, cb: &mut Comb, mode: Mode, x: [f32; 2], c: &Coef, d: &Drive) -> [f32; 2] {
    flt_at(f, cb, mode, x, c, &c.comb, d)
}

/// `flt` with the comb's values given apart (`comb_above`).
#[inline(always)]
fn flt_at(f: &mut StereoFilter, cb: &mut Comb, mode: Mode, x: [f32; 2], c: &Coef, cc: &CombCoef, d: &Drive) -> [f32; 2] {
    if mode == Mode::Comb {
        cb.tick(StereoFilter::drive_only(mode, x, d), cc)
    } else {
        f.tick_coef(mode, x, c, d)
    }
}

/// A comb's values for frame `s` of the `factor` frames above the sample rate that make one
/// frame of it. The filters' values move once per frame of the sample rate and hold over the
/// frames above it, which the other filters do not show; a comb's delay held like that would
/// move in steps, so it moves on at each frame.
#[inline(always)]
fn comb_above(mode: Mode, c: &Coef, g: f32, gs: f32, res: f32, s: usize, factor: usize) -> CombCoef {
    if mode == Mode::Comb && gs != 0.0 && s > 0 {
        CombCoef::new(g + gs * (s as f32 / factor as f32), res)
    } else {
        c.comb
    }
}

/// One frame of `SvfPair` with the coefficients of frame `fi` of the stretch.
#[cfg(target_arch = "x86_64")]
#[inline(always)]
fn lane_tick(p: &mut SvfPair, mode: Mode, x: [f32; 2], c: &CoefRun, fi: usize) -> [f32; 2] {
    use std::arch::x86_64::{_mm_set1_ps, _mm_set_ps};
    // SAFETY: SSE is part of x86_64
    let y = unsafe {
        p.tick(mode, _mm_set_ps(0.0, 0.0, x[1], x[0]), _mm_set1_ps(c.k[fi]), _mm_set1_ps(c.a1[fi]), _mm_set1_ps(c.a2[fi]), _mm_set1_ps(c.a3[fi]))
    };
    lanes2(y)
}

/// `late` for a patch whose filters or shaper bend the signal: each frame from the ring goes up
/// to `v.plan.plan.factor` times the sample rate, through the stages that bend it there, and back
/// down (`Path`). A filter that does not bend runs at the sample rate before the way up or after
/// the way down. The values move once per frame of the sample rate (as in `late`) and hold over
/// the frames above it. The same code with and without AVX2.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn late_os(v: &mut Voice, cb: &mut [Comb; 2], ol: &mut [f32], or: &mut [f32], lt: &Late, m1: Mode, m2: Mode, parallel: bool, shaper: i32) {
    let plan = v.plan.plan;
    let hi = lt.sr * plan.factor as f64;
    comb_ready(&mut cb[0], m1, if v.plan.f1 == F1At::Above { hi } else { lt.sr });
    comb_ready(&mut cb[1], m2, if v.plan.f2 { hi } else { lt.sr });
    // plain delay that brings the way up and down to `LAT_OS` frames
    let pad = (LAT_OS as f64 - plan.delay_both()).round().max(0.0) as usize;
    // values that hold still over the stretch are worked out once
    let still1 = v.g1s == 0.0 && v.res1_s == 0.0;
    let still2 = v.g2s == 0.0 && v.res2_s == 0.0;
    let still_d = v.drive1_s == 0.0;
    let mut c = OsCoef { m1, m2, parallel, shaper, c1: Coef::new(m1, v.g1, v.res1), c2: Coef::new(m2, v.g2, v.res2), d1: Drive::new(v.drive1) };
    if v.prime {
        prime(v, cb, lt, &c, pad);
    }
    for (j, k) in (lt.from..lt.to).enumerate() {
        let (xl, xr) = v.ring.take_at((lt.w0 + j) % RING);
        // the last `LAT_OS` frames before the voice's first are its oscillators' first frames:
        // they go into the way up and down, which gives them back `LAT_OS` frames later
        let feed = v.pre <= LAT_OS as u32;
        let a = late_clock(v, lt);
        if a.is_none() && !feed {
            continue;
        }
        if !still1 {
            c.c1 = Coef::new(m1, v.g1, v.res1);
        }
        if !still2 {
            c.c2 = Coef::new(m2, v.g2, v.res2);
        }
        if !still_d {
            c.d1 = Drive::new(v.drive1);
        }
        let y = os_frame(v, cb, [xl, xr], &c);
        let y = os_after(v, cb, y, &c);
        let mut y = pad_push(v, pad, y);
        // a fed frame before the first: nothing out, the values hold
        let Some(a) = a else { continue };
        v.g1 += v.g1s;
        v.g2 += v.g2s;
        v.res1 += v.res1_s;
        v.res2 += v.res2_s;
        v.drive1 += v.drive1_s;
        v.sh += v.sh_s;
        v.sh_mix += v.sh_mix_s;
        if shaper == 4 {
            // DC blocker after the asymmetric shaper (one pole at about 10 Hz)
            for c in 0..2 {
                let out = y[c] - v.dc[c] + 0.9987 * v.dc[2 + c];
                v.dc[c] = y[c];
                v.dc[2 + c] = out;
                y[c] = out;
            }
        }
        if late_out(v, ol, or, k, y, a) {
            break;
        }
    }
}

/// What `os_frame` runs: the filter modes, routing and shaper, and the filters' values for the
/// frame.
struct OsCoef {
    m1: Mode,
    m2: Mode,
    parallel: bool,
    shaper: i32,
    c1: Coef,
    c2: Coef,
    d1: Drive,
}

/// One frame of the path above the sample rate (`late_os`) up to the way down: filter 1 when
/// it runs at the rate before the way up (serial), the way up, the stages above the rate, and
/// the way down. Returns the frame `delay_both` frames back; `os_after` finishes it.
#[inline(always)]
fn os_frame(v: &mut Voice, cb: &mut [Comb; 2], x: [f32; 2], c: &OsCoef) -> [f32; 2] {
    let [cb1, cb2] = cb;
    let Path { plan, f1, f2: os2 } = v.plan;
    let (m1, m2, parallel, shaper) = (c.m1, c.m2, c.parallel, c.shaper);
    let on2 = m2 != Mode::Off;
    let mut x = x;
    if !parallel && f1 == F1At::Rate {
        x = flt(&mut v.f1, cb1, m1, x, &c.c1, &c.d1);
    }
    let up = v.up.up(plan, x);
    let mut buf = [[0f32; 2]; MAX_FACTOR];
    for s in 0..plan.factor {
        let x = up[s];
        let mut y;
        if parallel {
            y = if shaper > 0 { shape2(v, shaper, x) } else { x };
            if f1 == F1At::Above {
                let z = flt_at(&mut v.f1, cb1, m1, y, &c.c1, &comb_above(m1, &c.c1, v.g1, v.g1s, v.res1, s, plan.factor), &c.d1);
                if on2 {
                    let w = flt_at(&mut v.f2, cb2, m2, y, &c.c2, &comb_above(m2, &c.c2, v.g2, v.g2s, v.res2, s, plan.factor), &Drive::ONE);
                    y = [z[0] + w[0], z[1] + w[1]];
                } else {
                    y = z;
                }
            }
        } else {
            y = match f1 {
                F1At::Above => flt_at(&mut v.f1, cb1, m1, x, &c.c1, &comb_above(m1, &c.c1, v.g1, v.g1s, v.res1, s, plan.factor), &c.d1),
                F1At::DriveAbove => StereoFilter::drive_only(m1, x, &c.d1),
                F1At::Rate => x,
            };
            if shaper > 0 {
                y = shape2(v, shaper, y);
            }
            if os2 && on2 {
                y = flt_at(&mut v.f2, cb2, m2, y, &c.c2, &comb_above(m2, &c.c2, v.g2, v.g2s, v.res2, s, plan.factor), &Drive::ONE);
            }
        }
        buf[s] = y;
    }
    v.dn.down(plan, &buf)
}

/// The filters of the path above the sample rate that run after the way down.
#[inline(always)]
fn os_after(v: &mut Voice, cb: &mut [Comb; 2], y: [f32; 2], c: &OsCoef) -> [f32; 2] {
    let [cb1, cb2] = cb;
    let Path { f1, f2: os2, .. } = v.plan;
    let (m1, m2) = (c.m1, c.m2);
    let on2 = m2 != Mode::Off;
    let mut y = y;
    if c.parallel {
        if f1 != F1At::Above {
            let z = flt(&mut v.f1, cb1, m1, y, &c.c1, &c.d1);
            if on2 {
                let w = flt(&mut v.f2, cb2, m2, y, &c.c2, &Drive::ONE);
                y = [z[0] + w[0], z[1] + w[1]];
            } else {
                y = z;
            }
        }
        return y;
    }
    if f1 == F1At::DriveAbove {
        y = flt(&mut v.f1, cb1, m1, y, &c.c1, &Drive::ONE);
    }
    if !os2 && on2 {
        y = flt(&mut v.f2, cb2, m2, y, &c.c2, &Drive::ONE);
    }
    y
}

/// `y` into the plain delay of `pad` frames; returns the frame that comes out.
#[inline(always)]
fn pad_push(v: &mut Voice, pad: usize, y: [f32; 2]) -> [f32; 2] {
    if pad == 0 {
        return y;
    }
    let out = v.pad[pad - 1];
    for q in (1..pad).rev() {
        v.pad[q] = v.pad[q - 1];
    }
    v.pad[0] = y;
    out
}

/// A sounding voice changed from the path at the sample rate to the path above it. That path
/// gave out its frames `LAT_OS` frames after the ring's, after its filters: the ways up and
/// down are filled from its last frames as if this path had run them, and the `LAT_OS` frames
/// it had not read yet go through this path up to the way down. The filters after the way down
/// (which ran on the frames that came out) take them only once they come out, which with a
/// delay `pad` frames long is during the last `pad` of them. So the next frame out is the one
/// after the other path's last, and every filter has run on every frame once.
fn prime(v: &mut Voice, cb: &mut [Comb; 2], lt: &Late, c: &OsCoef, pad: usize) {
    let Path { plan, f1, f2: os2 } = v.plan;
    let on2 = c.m2 != Mode::Off;
    // the way down is filled with what the stages above the rate would have given (the other
    // path's frames after the same filters), taken up first
    let mut lift = Resampler::default();
    for h in 1..=HIST {
        // faded in over the first half, so the start rings less in the ways up and down
        let w = if h <= HIST / 2 { 0.5 - 0.5 * (std::f32::consts::PI * h as f32 / (HIST / 2 + 1) as f32).cos() } else { 1.0 };
        let [x, y1, y] = v.hist[(v.hist_i + h) % HIST].map(|f| [f[0] * w, f[1] * w]);
        let into = if !c.parallel && f1 == F1At::Rate { y1 } else { x };
        let out = if c.parallel {
            if f1 == F1At::Above {
                y
            } else {
                x
            }
        } else if f1 == F1At::DriveAbove {
            x
        } else if os2 && on2 {
            y
        } else {
            y1
        };
        v.up.up(plan, into);
        let lifted = lift.up(plan, out);
        let d = v.dn.down(plan, &lifted);
        pad_push(v, pad, d);
    }
    for e in (1..=LAT_OS).rev() {
        let (l, r) = v.ring.take_late(lt.w0, e);
        let mut y = os_frame(v, cb, [l, r], c);
        if e <= pad {
            y = os_after(v, cb, y, c);
        }
        pad_push(v, pad, y);
    }
    v.prime = false;
}

/// The shaper for one stereo frame at the rate `late_os` runs it: `shape_fn` mixed with the
/// input by the shaper mix. The hard clip is taken as its average over the stretch since the
/// frame before (first-order antiderivative anti-aliasing: the clip's antiderivative, differenced),
/// which removes most of what its corners would fold back; its dry share is averaged the same way
/// to stay in time.
#[inline(always)]
fn shape2(v: &mut Voice, kind: i32, x: [f32; 2]) -> [f32; 2] {
    let (drive, m) = (v.sh, v.sh_mix);
    if kind != 2 {
        return [mix(kind, x[0], drive, m), mix(kind, x[1], drive, m)];
    }
    let mut out = [0f32; 2];
    for c in 0..2 {
        let y = (x[c] * drive) as f64;
        let f = if y.abs() <= 1.0 { 0.5 * y * y } else { y.abs() - 0.5 };
        let dy = y - v.ad_y[c];
        let shaped = if dy.abs() > 1e-6 { (f - v.ad_f[c]) / dy } else { (0.5 * (y + v.ad_y[c])).clamp(-1.0, 1.0) };
        let dry = 0.5 * (x[c] + v.ad_x[c]);
        v.ad_y[c] = y;
        v.ad_f[c] = f;
        v.ad_x[c] = x[c];
        out[c] = dry + (shaped as f32 - dry) * m;
    }
    out
}

/// One frame of the three oscillators, one after another (needed when one modulates another),
/// written into `ring`. `last` and `jumps` are the oscillators' values and jumps of the frame
/// before, which is what a phase modulated oscillator follows.
#[inline(always)]
fn oscillators<const SIMD: bool>(osc: &mut [OscV; 3], last: &mut [f32; 3], jumps: &mut [Jumps; 3], ring: &mut Ring, tables: &[Wavetable]) {
    let mut outs = [0f32; 3];
    let mut now = [Jumps::default(); 3];
    let counts = [osc[0].n, osc[1].n, osc[2].n];
    // the oscillators others follow: their jumps are noted
    let mut source = [false; 3];
    for os in osc.iter() {
        if os.active && os.fm_from > 0 {
            source[os.fm_from as usize - 1] = true;
        }
    }
    for o in 0..3 {
        let src = osc[o].fm_from;
        let os = &mut osc[o];
        if !os.active {
            continue;
        }
        let pm = if src > 0 { os.fm as f64 * last[src as usize - 1] as f64 } else { 0.0 };
        let dpm = pm - os.pm_prev;
        os.pm_prev = pm;
        let lev = os.level;
        let (mut al, mut ar, mut mono);
        if src > 0 && jumps[src as usize - 1].n > 0 {
            // the modulator jumped: this oscillator's phase jumps with it
            let per_voice = os.fm as f64 / counts[src as usize - 1] as u32 as f64;
            (al, ar, mono) = jump_frame(os, &jumps[src as usize - 1], per_voice, dpm, ring, tables, &mut now[o]);
        } else if os.wavetable {
            // one table position for every unison voice
            let fr = tables[os.table].frames_mix(os.mip, os.mipw, os.pos);
            // SAFETY: SIMD is true only inside `render_avx2`
            (al, ar, mono) = unsafe { unison::wavetable_with::<SIMD>(os, &fr, dpm) };
        } else if os.shape == 2 && src == 0 && !source[o] {
            // SAFETY: as above
            (al, ar, mono) = unsafe { unison::saw_with::<SIMD>(os, ring, dpm, lev) };
        } else {
            let (shape, pw0, pw) = (os.shape, os.pw_prev, os.pw);
            (al, ar, mono) = (0f32, 0f32, 0f32);
            for u in 0..os.n {
                let d = os.inc[u] + dpm;
                let e1 = os.e[u] + d;
                let q = wrap(e1);
                // a phase modulated phase bends inside the frame (not after a jump of the
                // modulator, or on a voice's first frame, where `dp` is NaN)
                let bend = d - os.dp[u];
                let k = if src > 0 && bend.abs() < 0.1 { 0.5 * bend } else { 0.0 };
                os.dp[u] = d;
                let rec = if source[o] { Some(&mut now[o]) } else { None };
                classic_part(ring, shape, pw0, pw, os.e[u], d, k, os.g[u][0] * lev, os.g[u][1] * lev, (0.0, 1.0, d), rec);
                let val = classic(shape, pw, q);
                os.e[u] = q;
                os.inc[u] += os.inc_step[u];
                al += val * os.g[u][0];
                ar += val * os.g[u][1];
                mono += val;
            }
        }
        ring.add(al * lev, ar * lev);
        outs[o] = mono / os.n as u32 as f32;
        os.level += os.level_step;
        os.pos += os.pos_step;
        os.fm += os.fm_step;
        os.mipw += os.mipw_step;
        os.pw_prev = os.pw;
        os.pw += os.pw_step;
    }
    *last = outs;
    *jumps = now;
}

/// One frame of an oscillator whose modulator jumped in the frame before (`js`): each jump moves
/// this oscillator's phase at once, by `per_voice` cycles for each unit of the jump. The value
/// jumps there too (and its slope changes), which gets the same band-limiting as an edge of a
/// saw; between the jumps the phase moves evenly by the rest of the modulation, `dpm` less the
/// jumps. Returns the (left, right, mono) sums like the other oscillator functions, and notes
/// this oscillator's own jumps in `rec`.
#[inline(never)]
fn jump_frame(os: &mut OscV, js: &Jumps, per_voice: f64, dpm: f64, ring: &mut Ring, tables: &[Wavetable], rec: &mut Jumps) -> (f32, f32, f32) {
    // the jumps in the order they happen (longest ago first)
    let n = js.n;
    let mut order = [(0f32, 0f64); 2 * MAX_UNISON];
    let mut all = 0.0;
    for i in 0..n {
        let item = (js.a[i].clamp(0.0, 1.0), per_voice * js.h[i] as f64);
        all += item.1;
        let mut j = i;
        while j > 0 && order[j - 1].0 < item.0 {
            order[j] = order[j - 1];
            j -= 1;
        }
        order[j] = item;
    }
    let even = dpm - all;
    let lev = os.level;
    let (shape, pw) = (os.shape, os.pw);
    let fr = if os.wavetable { Some(tables[os.table].frames_mix(os.mip, os.mipw, os.pos)) } else { None };
    // value and slope (per cycle) at a phase; `side` picks the side of an edge the slope is for
    let value = |q: f64| match &fr {
        Some(fr) => fr.read(q),
        None => classic(shape, pw, q),
    };
    let slope = |q: f64| -> f32 {
        match &fr {
            Some(fr) => {
                let h = 2.5e-4;
                (fr.read(wrap(q + h)) - fr.read(wrap(q - h))) / (2.0 * h as f32)
            }
            None => match shape {
                0 => std::f32::consts::TAU * (q as f32 * std::f32::consts::TAU).cos(),
                1 => {
                    if q < 0.5 {
                        4.0
                    } else {
                        -4.0
                    }
                }
                // the saw's slope is the same everywhere and the square has none
                _ => 0.0,
            },
        }
    };
    let (mut al, mut ar, mut mono) = (0f32, 0f32, 0f32);
    for u in 0..os.n {
        let speed = os.inc[u] + even;
        let (gl, gr) = (os.g[u][0] * lev, os.g[u][1] * lev);
        let mut q = os.e[u];
        let mut t = 1f32;
        for &(a, by) in &order[..n] {
            // up to the jump
            let len = t - a;
            let d = speed * len as f64;
            if !os.wavetable {
                classic_part(ring, shape, pw, pw, q, d, 0.0, gl, gr, (a, len, speed), Some(rec));
            }
            q = wrap(q + d);
            // the jump
            let to = wrap(q + by);
            let (v0, v1) = (value(q), value(to));
            ring.step(a, v1 - v0, gl, gr);
            rec.push(a, v1 - v0);
            if speed.abs() < 0.5 {
                ring.ramp(a, (slope(to) - slope(q)) * speed as f32, gl, gr);
            }
            q = to;
            t = a;
        }
        let d = speed * t as f64;
        if !os.wavetable {
            classic_part(ring, shape, pw, pw, q, d, 0.0, gl, gr, (0.0, t, speed), Some(rec));
        }
        q = wrap(q + d);
        let val = value(q);
        os.e[u] = q;
        os.inc[u] += os.inc_step[u];
        os.dp[u] = f64::NAN;
        al += val * os.g[u][0];
        ar += val * os.g[u][1];
        mono += val;
    }
    (al, ar, mono)
}

#[inline]
fn mix(kind: i32, x: f32, drive: f32, m: f32) -> f32 {
    x + (shape_fn(kind, x, drive) - x) * m
}

impl Device for Synth {
    fn info(&self) -> DeviceInfo {
        DeviceInfo { name: "Synth".into(), kind: DeviceKind::Instrument, sidechain: false }
    }
    fn params(&self) -> Vec<ParamInfo> {
        self.params.infos()
    }
    fn prepare(&mut self, sample_rate: f64, _max_block: usize) {
        self.sr = sample_rate;
        self.params.prepare(sample_rate);
        self.ex_k = expr::coef(CONTROL, sample_rate);
        self.times();
        if !self.combs.fits(Self::top_rate(sample_rate)) {
            self.combs = CombBank::new(self.voices.len(), Self::top_rate(sample_rate));
        }
    }
    fn latency(&self) -> u32 {
        LATENCY as u32
    }
    fn tail(&self) -> Tail {
        let rel = self.params.get(p::env(0, 3)) / 1000.0 * self.sr;
        Tail::Frames(rel.ceil() as u64 + 2 * LATENCY as u64 + 64)
    }
    fn process(&mut self, c: ProcessCtx<'_>) {
        let ProcessCtx { frames, output, events, automation, transport, .. } = c;
        let [ol, or] = output;
        ol[..frames].fill(0.0);
        or[..frames].fill(0.0);
        self.bpm = transport.bpm.max(1.0);
        self.playing = transport.playing;
        self.beat = transport.beat;
        let mut cur = Cursor::default();
        let mut i = 0;
        while i < frames {
            if self.frame % CONTROL as u64 == 0 {
                self.params.control(automation, i);
                self.times();
                // free-running LFOs: locked to the song position when synced and playing
                for l in 0..2u32 {
                    let sync = self.params.int(p::lfo(l, 2)).clamp(0, lfo::SYNC.len() as i32 - 1) as usize;
                    if sync > 0 && self.playing {
                        let beat = self.beat + i as f64 / self.sr * self.bpm / 60.0;
                        self.free_lfo[l as usize].set_phase(beat / lfo::SYNC[sync].1 + self.params.cur(p::lfo(l, 4)) as f64);
                    } else {
                        let hz = self.lfo_hz(l);
                        self.free_lfo[l as usize].advance(hz * CONTROL as f64 / self.sr);
                    }
                }
                for k in 0..self.voices.len() {
                    if self.voices[k].on {
                        self.voice_control(k, false);
                    }
                }
            }
            while let Some(e) = cur.due(events, i) {
                self.event(e);
            }
            let to_ctrl = CONTROL - (self.frame % CONTROL as u64) as usize;
            let end = (i + to_ctrl).min(frames).min(cur.next_offset(events, frames).max(i + 1));
            for k in 0..self.voices.len() {
                if self.voices[k].on {
                    self.render(k, ol, or, i, end);
                }
            }
            self.frame += (end - i) as u64;
            i = end;
        }
    }
    fn reset(&mut self) {
        for v in self.voices.iter_mut() {
            *v = Voice::default();
        }
        self.combs.clear_all();
        self.stack.clear();
        self.last_key = None;
        self.params.settle();
        self.reset_channels();
        self.frame = 0;
        self.free_lfo = [LfoState::new(11, 0.0), LfoState::new(12, 0.0)];
    }
    fn param(&self, id: u32) -> f64 {
        self.params.get(id)
    }
    fn set_param(&mut self, id: u32, value: f64) {
        if self.params.is_hidden(id) {
            return;
        }
        self.params.set(id, value);
        self.times();
    }
    fn save_state(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.params.save(b"ISYN", &mut out);
        out
    }
    fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        let rest = self.params.load(b"ISYN", data)?;
        if !rest.is_empty() {
            return Err("state has extra bytes".into());
        }
        self.times();
        self.reset_channels();
        Ok(())
    }
}
