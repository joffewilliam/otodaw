//! The synth: three oscillators (classic shapes with band-limited jumps, or wavetables with
//! band-limited copies), unison, a sub oscillator and noise; two filters (state variable or
//! ladder) with a shaper between them; three envelopes, two LFOs with tempo sync, an 8-slot mod
//! matrix, phase-modulation FM between oscillators, glide, mono or poly with click-free stealing.
//!
//! Signal path per voice: oscillators, sub and noise -> ring (BLEP delay) -> filter 1 -> shaper
//! -> filter 2 -> amp (serial), or shaper -> filter 1 + filter 2 -> amp (parallel).
//!
//! Timing: oscillators write into a ring that is read `blep::DELAY` frames late (see blep.rs).
//! Envelopes, LFOs and note offs run on the same late clock, so a note's sound and its envelope
//! stay together, and `latency()` reports the delay for the engine's compensation.

pub mod presets;
mod unison;

use crate::alloc::{self, NoteStack, VoiceSlot};
use crate::blep::{Ring, DELAY, RING};
use crate::env::{Adsr, AdsrTimes};
use crate::expr::{self, ChannelAction, Channels, Ranges, VoiceExpr};
use crate::filter::{g_of, CoefRun, Mode, StereoFilter, Svf};
#[cfg(target_arch = "x86_64")]
use crate::filter::{lanes2, SvfPair};
use crate::lfo::{self, LfoState};
use crate::params::{Params, CONTROL};
use crate::util::{db2a, fast_tanh, flush, key_hz, pan_gains, Cursor, Rng};
use crate::wavetable::{self, Wavetable};
use engine::{Device, DeviceInfo, DeviceKind, Event, ParamInfo, ProcessCtx, Tail};

pub const MAX_VOICES: usize = 32;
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
    pub const NAMES: &str = "none, envelope 2, envelope 3, LFO 1, LFO 2, velocity, key, mod wheel, random, amp envelope, pitch bend, aftertouch, brightness";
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
    pub const COUNT: u32 = 13;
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
    ps.add_steps("Filter 1 type", Mode::NAMES, 0.0, 6.0, 5.0, 7);
    ps.add("Filter 1 cutoff", "Hz", 20.0, 20000.0, 20000.0);
    ps.add("Filter 1 resonance", "", 0.0, 1.0, 0.0);
    ps.add("Filter 1 drive", "dB", 0.0, 36.0, 0.0);
    ps.add("Filter 1 key tracking", "", 0.0, 1.0, 0.0);
    ps.add("Filter 1 envelope", "st", -96.0, 96.0, 0.0);
    ps.add_steps("Filter 2 type", Mode::NAMES, 0.0, 6.0, 0.0, 7);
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
    mip: usize,
    level: f32,
    level_step: f32,
    pos: f32,
    pos_step: f32,
    pw: f32,
    fm: f32,
    fm_step: f32,
    pm_prev: f64,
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
    mip: [Memo<usize>; 3],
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
    noise_lp: f32,
    ring: Ring,
    f1: StereoFilter,
    f2: StereoFilter,
    g1: f32,
    g1s: f32,
    g2: f32,
    g2s: f32,
    res1: f32,
    res2: f32,
    drive1: f32,
    sh: f32,
    sh_s: f32,
    sh_mix: f32,
    amp: f32,
    amp_s: f32,
    pl: f32,
    pr: f32,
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

/// The band-limiting corrections for a classic shape moving from e0 by d.
#[inline]
fn classic_fix(ring: &mut Ring, shape: u8, pw: f32, e0: f64, d: f64, gl: f32, gr: f32) {
    if d.abs() >= 0.5 || d == 0.0 {
        return;
    }
    let e1 = e0 + d;
    let sgn = if d > 0.0 { 1.0 } else { -1.0 };
    match shape {
        1 => {
            let ad = d.abs() as f32;
            if let Some(a) = cross(e0, e1, d, 0.0) {
                ring.ramp(a, 8.0 * ad, gl, gr);
            }
            if let Some(a) = cross(e0, e1, d, 0.5) {
                ring.ramp(a, -8.0 * ad, gl, gr);
            }
        }
        2 => {
            if let Some(a) = cross(e0, e1, d, 0.0) {
                ring.step(a, -2.0 * sgn, gl, gr);
            }
        }
        3 => {
            if let Some(a) = cross(e0, e1, d, 0.0) {
                ring.step(a, 2.0 * sgn, gl, gr);
            }
            if let Some(a) = cross(e0, e1, d, pw as f64) {
                ring.step(a, -2.0 * sgn, gl, gr);
            }
        }
        _ => {}
    }
}

#[inline]
fn shape_fn(kind: i32, x: f32, drive: f32) -> f32 {
    let y = x * drive;
    match kind {
        1 => fast_tanh(y),
        2 => y.clamp(-1.0, 1.0),
        3 => (y * std::f32::consts::FRAC_PI_2).sin(),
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
    alias_limit: f64,
    beat: f64,
    bpm: f64,
    playing: bool,
    ch: Channels,
    ex_k: f32,
    /// Unison voices four at a time with AVX2 (same samples as without).
    simd: bool,
    /// Oscillator values and steps of the stretch being rendered.
    blk: Stretch,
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
            alias_limit: 0.5,
            beat: 0.0,
            bpm: 120.0,
            playing: false,
            ch: Channels::default(),
            ex_k: expr::coef(CONTROL, sr),
            simd: simd_ok(),
            blk: Stretch::default(),
        }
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
            self.env_t[e as usize] = AdsrTimes::from_ms(ps.cur(p::env(e, 0)), ps.cur(p::env(e, 1)), ps.cur(p::env(e, 2)), ps.cur(p::env(e, 3)), self.sr);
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
            v.steal_in = DELAY as u32;
        }
        self.age += 1;
        self.seed = self.seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let mut rng = Rng::new(self.seed ^ ((key as u32) << 8) ^ id);
        self.ch.forget(id);
        let ex = VoiceExpr::start(&self.ch, channel, self.ranges());
        let ps = &self.params;
        let mut v = Voice { on: true, key, channel, id, vel, age: self.age, pre: DELAY as u32, ex, ..Voice::default() };
        v.rnd = rng.bipolar();
        for o in 0..3u32 {
            let ph = ps.cur(p::osc(o, p::PHASE)) as f64;
            let random = ps.on(p::osc(o, p::RANDOM));
            for u in 0..MAX_UNISON {
                v.osc[o as usize].e[u] = if random { rng.unit() as f64 } else { ph };
            }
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
            v.off_in = DELAY as u32;
        }
    }

    fn all_off(&mut self) {
        self.stack.clear();
        self.ch.clear_held();
        for v in self.voices.iter_mut().filter(|v| v.on && v.off_in == 0) {
            v.off_in = DELAY as u32;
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

    #[inline(always)]
    fn voice_control_with(&mut self, i: usize, jump: bool) {
        let ps = &self.params;
        let sr = self.sr;
        let free = [self.free_lfo[0], self.free_lfo[1]];
        let hz = [self.lfo_hz(0), self.lfo_hz(1)];
        let tables = self.tables;
        let limit = self.alias_limit;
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
        let srcs = [0.0, v.env[1].level, v.env[2].level, lv[0], lv[1], v.vel, (v.key_now as f32 - 60.0) / 60.0, ex.wheel, v.rnd, v.env[0].level, ex.bend, ex.pressure, ex.bright];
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
        let ramp = |cur: &mut f32, step: &mut f32, target: f32| {
            if jump {
                *cur = target;
                *step = 0.0;
            } else {
                *step = (target - *cur) / k;
            }
        };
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
            let base = memo.osc_hz[o].get([pitch.to_bits(), 0, 0], || key_hz(pitch)) / sr;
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
            let mut top = base;
            for u in 0..n {
                let inc = base * os.detune_ratio[u];
                top = top.max(inc.abs());
                if jump || u >= os.n {
                    os.inc[u] = inc;
                    os.inc_step[u] = 0.0;
                } else {
                    os.inc_step[u] = (inc - os.inc[u]) / CONTROL as f64;
                }
            }
            os.n = n;
            let table = &tables[os.table];
            // a new rate usually keeps the copy it had (`level_holds` gives `level_for`'s answer)
            let key = [top.to_bits(), limit.to_bits(), os.table as u64];
            let mm = &mut memo.mip[o];
            if mm.key != Some(key) {
                let same = matches!(mm.key, Some(k) if k[1] == key[1] && k[2] == key[2]);
                if !(same && table.level_holds(mm.val, top, limit)) {
                    mm.val = table.level_for(top, limit);
                }
                mm.key = Some(key);
            }
            os.mip = mm.val;
            ramp(&mut os.level, &mut os.level_step, (ps.cur(p::osc(ou, p::LEVEL)) + m[dst::OSC_LEVEL + o]).clamp(0.0, 1.0));
            ramp(&mut os.pos, &mut os.pos_step, (ps.cur(p::osc(ou, p::POS)) + m[dst::OSC_POS + o]).clamp(0.0, 1.0));
            ramp(&mut os.fm, &mut os.fm_step, (ps.cur(p::osc(ou, p::FM)) + m[dst::OSC_FM + o]).clamp(0.0, 1.0) * FM_MAX);
            os.pw = (ps.cur(p::osc(ou, p::PW)) + m[dst::PW]).clamp(0.02, 0.98);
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
        v.noise_color = ps.cur(p::NOISE_COLOR);
        // filters
        let kk = v.key_now as f32 - 60.0;
        let st1 = ps.cur(p::F1_ENV) * v.env[1].level + ps.cur(p::F1_KEY) * kk + ps.cur(p::VEL_FILTER) * (v.vel - 1.0) + m[dst::F1_CUT] * 60.0;
        let cut1 = ps.cur(p::F1_CUT);
        let g1 = v.memo.g1.get([bits(cut1), bits(st1), sr.to_bits()], || g_of(cut1 * (st1 / 12.0).exp2(), sr as f32));
        ramp(&mut v.g1, &mut v.g1s, g1);
        let st2 = ps.cur(p::F2_KEY) * kk + m[dst::F2_CUT] * 60.0;
        let cut2 = ps.cur(p::F2_CUT);
        let g2 = v.memo.g2.get([bits(cut2), bits(st2), sr.to_bits()], || g_of(cut2 * (st2 / 12.0).exp2(), sr as f32));
        ramp(&mut v.g2, &mut v.g2s, g2);
        v.res1 = (ps.cur(p::F1_RES) + m[dst::F1_RES]).clamp(0.0, 1.0);
        v.res2 = (ps.cur(p::F2_RES) + m[dst::F2_RES]).clamp(0.0, 1.0);
        let d1 = (ps.cur(p::F1_DRIVE) + m[dst::F1_DRIVE] * 36.0).clamp(0.0, 48.0);
        v.drive1 = v.memo.drive1.get([bits(d1), 0, 0], || db2a(d1));
        let shd = (ps.cur(p::SHAPER_DRIVE) + m[dst::SHAPER_DRIVE] * 36.0).clamp(0.0, 48.0);
        let sh = v.memo.sh.get([bits(shd), 0, 0], || db2a(shd));
        ramp(&mut v.sh, &mut v.sh_s, sh);
        v.sh_mix = ps.cur(p::SHAPER_MIX);
        // amp
        let va = ps.cur(p::VEL_AMP);
        let vg = 1.0 - va + va * v.vel * v.vel;
        let gain_db = ps.cur(p::GAIN);
        let gain = v.memo.gain.get([bits(gain_db), 0, 0], || db2a(gain_db));
        ramp(&mut v.amp, &mut v.amp_s, gain * vg * (1.0 + m[dst::AMP]).max(0.0) * ex.gain);
        let pan = (ps.cur(p::AMP_PAN) + m[dst::PAN] + ex.pan).clamp(-1.0, 1.0);
        let (pl, pr) = v.memo.pan.get([bits(pan), 0, 0], || pan_gains(pan));
        v.pl = pl;
        v.pr = pr;
        v.f1.flush();
        v.f2.flush();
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
        let steal = (alloc::STEAL_MS as f64 / 1000.0 * self.sr) as f32;
        let v = &mut self.voices[i];
        // Without FM between oscillators, each wavetable or saw oscillator runs over the whole
        // stretch first (its values and steps kept in `blk`), which is quicker; the frame loop
        // then puts them into the ring in the same order as running them frame by frame.
        let stretch = v.osc.iter().all(|os| !os.active || (os.fm_from == 0 && (os.wavetable || os.shape == 2)));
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
                        let fr = tables[os.table].frames_at(os.mip, os.pos);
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
            } else {
                oscillators::<SIMD>(v, tables);
            }
            // sub
            if v.sub_level > 0.0 || v.sub_step != 0.0 {
                let d = v.sub.inc;
                let e1 = v.sub.e + d;
                let q = wrap(e1);
                let g = v.sub_level * std::f32::consts::FRAC_1_SQRT_2;
                let val = if v.sub_square {
                    classic_fix(&mut v.ring, 3, 0.5, v.sub.e, d, g, g);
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
            v.ring.next();
        }
        // the filter set-ups of the factory presets get their own copies of the loop, with the
        // mode choices worked out once
        let lt = Late { et: &et, steal, from, to, w0 };
        match (m1, m2, parallel, shaper) {
            (Mode::Low12, Mode::Off, false, 0) => late::<SIMD>(v, ol, or, &lt, Mode::Low12, Mode::Off, false, 0),
            (Mode::Band12, Mode::Band12, true, 0) => late::<SIMD>(v, ol, or, &lt, Mode::Band12, Mode::Band12, true, 0),
            (Mode::Low24, Mode::Off, false, 0) => late::<SIMD>(v, ol, or, &lt, Mode::Low24, Mode::Off, false, 0),
            (Mode::Band12, Mode::Off, false, 0) => late::<SIMD>(v, ol, or, &lt, Mode::Band12, Mode::Off, false, 0),
            _ => late::<SIMD>(v, ol, or, &lt, m1, m2, parallel, shaper),
        }
    }
}

/// What `late` needs besides the voice: envelope times, the steal fade, the frames and the ring
/// index of the first frame.
struct Late<'a> {
    et: &'a [AdsrTimes; 3],
    steal: f32,
    from: usize,
    to: usize,
    w0: usize,
}

/// Frames `from..to` of a voice after the ring: the late clock, envelopes, filters, shaper and
/// amp, added into the output. The ring must hold the stretch's writes (`render_with`).
#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn late<const SIMD: bool>(v: &mut Voice, ol: &mut [f32], or: &mut [f32], lt: &Late, m1: Mode, m2: Mode, parallel: bool, shaper: i32) {
    let et = lt.et;
    // a state variable filter whose g holds still over the stretch gets its coefficients once,
    // the same values `StereoFilter::tick` works out at each frame
    let svf1 = StereoFilter::is_svf(m1) && v.g1s == 0.0;
    let svf2 = StereoFilter::is_svf(m2) && v.g2s == 0.0;
    let k1 = Svf::k_of(v.res1);
    let k2 = Svf::k_of(v.res2);
    let a1 = if svf1 { Svf::coefs(v.g1, k1) } else { (0.0, 0.0, 0.0) };
    let a2 = if svf2 { Svf::coefs(v.g2, k2) } else { (0.0, 0.0, 0.0) };
    // SIMD: a state variable filter runs both channels in one SSE register (`SvfPair`), with
    // the coefficients of every frame of the stretch worked out together first (`CoefRun`,
    // g moving as the frame loop moves it)
    #[cfg(target_arch = "x86_64")]
    let (lane1, lane2) = (SIMD && StereoFilter::is_svf(m1), SIMD && StereoFilter::is_svf(m2));
    #[cfg(target_arch = "x86_64")]
    let (mut p1, mut p2) = (v.f1.svf_pair(), v.f2.svf_pair());
    #[cfg(target_arch = "x86_64")]
    let c1 = if lane1 { CoefRun::new(v.g1, v.g1s, k1) } else { CoefRun::ZERO };
    #[cfg(target_arch = "x86_64")]
    let c2 = if lane2 { CoefRun::new(v.g2, v.g2s, k2) } else { CoefRun::ZERO };
    // frames that reached the filters so far (the index into `c1` and `c2`)
    #[cfg(target_arch = "x86_64")]
    let mut fi = 0usize;
    for (j, k) in (lt.from..lt.to).enumerate() {
        let (xl, xr) = v.ring.take_at((lt.w0 + j) % RING);
        // the late clock: note offs and steals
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
                v.env[0].fast_release(lt.steal);
            }
        }
        if v.pre > 0 {
            v.pre -= 1;
            continue;
        }
        let a = v.env[0].next(&et[0]);
        v.env[1].next(&et[1]);
        v.env[2].next(&et[2]);
        let x = [xl, xr];
        #[cfg(target_arch = "x86_64")]
        let mut f1 = |f: &mut StereoFilter, x: [f32; 2], g: f32, res: f32, drive: f32| {
            if lane1 {
                let xi = if drive > 1.0 { [fast_tanh(x[0] * drive), fast_tanh(x[1] * drive)] } else { x };
                lane_tick(&mut p1, m1, xi, k1, &c1, fi)
            } else if svf1 {
                f.tick_svf(m1, x, k1, a1, drive)
            } else {
                f.tick(m1, x, g, res, drive)
            }
        };
        #[cfg(target_arch = "x86_64")]
        let mut f2 = |f: &mut StereoFilter, x: [f32; 2], g: f32, res: f32| {
            if lane2 {
                lane_tick(&mut p2, m2, x, k2, &c2, fi)
            } else if svf2 {
                f.tick_svf(m2, x, k2, a2, 1.0)
            } else {
                f.tick(m2, x, g, res, 1.0)
            }
        };
        #[cfg(not(target_arch = "x86_64"))]
        let f1 = |f: &mut StereoFilter, x: [f32; 2], g: f32, res: f32, drive: f32| if svf1 { f.tick_svf(m1, x, k1, a1, drive) } else { f.tick(m1, x, g, res, drive) };
        #[cfg(not(target_arch = "x86_64"))]
        let f2 = |f: &mut StereoFilter, x: [f32; 2], g: f32, res: f32| if svf2 { f.tick_svf(m2, x, k2, a2, 1.0) } else { f.tick(m2, x, g, res, 1.0) };
        let mut y;
        if parallel {
            let s = if shaper > 0 { [mix(shaper, x[0], v.sh, v.sh_mix), mix(shaper, x[1], v.sh, v.sh_mix)] } else { x };
            y = f1(&mut v.f1, s, v.g1, v.res1, v.drive1);
            if m2 != Mode::Off {
                let z = f2(&mut v.f2, s, v.g2, v.res2);
                y = [y[0] + z[0], y[1] + z[1]];
            }
        } else {
            y = f1(&mut v.f1, x, v.g1, v.res1, v.drive1);
            if shaper > 0 {
                y = [mix(shaper, y[0], v.sh, v.sh_mix), mix(shaper, y[1], v.sh, v.sh_mix)];
            }
            if m2 != Mode::Off {
                y = f2(&mut v.f2, y, v.g2, v.res2);
            }
        }
        if shaper == 4 {
            // DC blocker after the asymmetric shaper (one pole at about 10 Hz)
            for c in 0..2 {
                let out = y[c] - v.dc[c] + 0.9987 * v.dc[2 + c];
                v.dc[c] = y[c];
                v.dc[2 + c] = out;
                y[c] = out;
            }
        }
        v.g1 += v.g1s;
        v.g2 += v.g2s;
        #[cfg(target_arch = "x86_64")]
        {
            fi += 1;
        }
        v.sh += v.sh_s;
        let g = a * v.amp;
        v.amp += v.amp_s;
        ol[k] += y[0] * g * v.pl;
        or[k] += y[1] * g * v.pr;
        if v.env[0].is_off() {
            v.on = false;
            v.fade = false;
            v.ring.clear();
            v.f1.reset();
            v.f2.reset();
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

/// One frame of `SvfPair` with the coefficients of frame `fi` of the stretch.
#[cfg(target_arch = "x86_64")]
#[inline(always)]
fn lane_tick(p: &mut SvfPair, mode: Mode, x: [f32; 2], k: f32, c: &CoefRun, fi: usize) -> [f32; 2] {
    use std::arch::x86_64::{_mm_set1_ps, _mm_set_ps};
    // SAFETY: SSE is part of x86_64
    let y = unsafe {
        p.tick(mode, _mm_set_ps(0.0, 0.0, x[1], x[0]), _mm_set1_ps(k), _mm_set1_ps(c.a1[fi]), _mm_set1_ps(c.a2[fi]), _mm_set1_ps(c.a3[fi]))
    };
    lanes2(y)
}

/// One frame of the three oscillators, one after another (needed when one modulates another).
#[inline(always)]
fn oscillators<const SIMD: bool>(v: &mut Voice, tables: &[Wavetable]) {
    let mut outs = [0f32; 3];
    for o in 0..3 {
        let src = v.osc[o].fm_from;
        let os = &mut v.osc[o];
        if !os.active {
            continue;
        }
        let pm = if src > 0 { os.fm as f64 * v.last[src as usize - 1] as f64 } else { 0.0 };
        let dpm = pm - os.pm_prev;
        os.pm_prev = pm;
        let lev = os.level;
        let (mut al, mut ar, mut mono);
        if os.wavetable {
            // one table position for every unison voice
            let fr = tables[os.table].frames_at(os.mip, os.pos);
            // SAFETY: SIMD is true only inside `render_avx2`
            (al, ar, mono) = unsafe { unison::wavetable_with::<SIMD>(os, &fr, dpm) };
        } else if os.shape == 2 {
            // SAFETY: as above
            (al, ar, mono) = unsafe { unison::saw_with::<SIMD>(os, &mut v.ring, dpm, lev) };
        } else {
            let (shape, pw) = (os.shape, os.pw);
            (al, ar, mono) = (0f32, 0f32, 0f32);
            for u in 0..os.n {
                let d = os.inc[u] + dpm;
                let e1 = os.e[u] + d;
                let q = wrap(e1);
                classic_fix(&mut v.ring, shape, pw, os.e[u], d, os.g[u][0] * lev, os.g[u][1] * lev);
                let val = classic(shape, pw, q);
                os.e[u] = q;
                os.inc[u] += os.inc_step[u];
                al += val * os.g[u][0];
                ar += val * os.g[u][1];
                mono += val;
            }
        }
        v.ring.add(al * lev, ar * lev);
        outs[o] = mono / os.n as u32 as f32;
        os.level += os.level_step;
        os.pos += os.pos_step;
        os.fm += os.fm_step;
    }
    v.last = outs;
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
        // harmonics may pass Nyquist only as far as their fold-back stays above 20 kHz, and at
        // most 4 kHz past it
        let lim = if sample_rate > 40000.0 { (sample_rate - 20000.0).min(0.5 * sample_rate + 4000.0) } else { 0.5 * sample_rate };
        self.alias_limit = lim / sample_rate;
        self.times();
    }
    fn latency(&self) -> u32 {
        DELAY as u32
    }
    fn tail(&self) -> Tail {
        let rel = self.params.get(p::env(0, 3)) / 1000.0 * self.sr;
        Tail::Frames(rel.ceil() as u64 + 2 * DELAY as u64 + 64)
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
