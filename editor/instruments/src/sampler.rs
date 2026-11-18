//! The sampler: one sample or a key map of samples (key and velocity ranges, round robin), or a
//! sliced sample with one slice per key (slice mode, like Slicex).
//!
//! Per voice: band-limited reading at any pitch (`sample.rs`), start and end points, forward or
//! ping-pong loop with a crossfade, reverse, an amp and a filter envelope, a filter, glide and
//! pitch bend. Mono or poly with a voice limit and click-free stealing.
//!
//! Points (start, end, loop) are shares of the sample (0..1) so they can be automated; they are
//! read when a note starts. In slice mode each slice plays from its start to the next slice's
//! start, with short fades at both ends, and loops over itself when the loop is on.
//!
//! An instrument file's player (`Sampler::instrument`, docs/instrument_files.md) is the same
//! sampler with a short parameter list (`INSTRUMENT_PARAMS`) and zones from the file: a zone can
//! be a one-shot, belong to a choke group, and get its audio later (`Later`), so a large
//! instrument plays while its samples are still being read. A note on a zone whose audio isn't
//! there yet is silent and asks for it (`Later::want`); the audio code never reads a file.
//!
//! An SFZ file's player (`Sampler::sfz`, docs/sfz.md) is an instrument file's player whose zones
//! carry SFZ settings (`SfzZone`): every zone that fits a note plays (layers), each with its own
//! envelope, start point, pan and velocity response; zones may play on a note's end (release
//! triggers), in turn (`seq`), by chance (`rand`), only under a keyswitch, and stop each other
//! (`group`, `off_by`).

use crate::alloc::{self, NoteStack, VoiceSlot};
use crate::env::{Adsr, AdsrTimes, MIN_EDGE_MS};
use crate::expr::{self, ChannelAction, Channels, Ranges, VoiceExpr};
use crate::filter::{g_of, Mode, StereoFilter};
use crate::params::{put_f32, put_u32, put_u64, Params, Reader, CONTROL};
use crate::sample::SampleBuf;
use crate::slices::{self, DetectOptions};
use crate::util::{db2a, pan_gains, Cursor};
use engine::{Device, DeviceInfo, DeviceKind, Event, ParamInfo, ProcessCtx, Tail};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

pub const MAX_VOICES: usize = 64;

/// A zone's audio that is read after the zone is made. `set` is called off the audio thread,
/// once; the audio code only looks (`get` is one atomic read).
#[derive(Debug, Default)]
pub struct Later {
    buf: OnceLock<Arc<SampleBuf>>,
    /// The loop the audio file itself holds (a WAV file's sampler chunk), in frames.
    file_loop: OnceLock<(usize, usize)>,
    wanted: AtomicBool,
}

impl Later {
    pub fn new() -> Later {
        Later::default()
    }
    /// Give the audio. Off the audio thread. A second call is ignored.
    pub fn set(&self, b: Arc<SampleBuf>) {
        let _ = self.buf.set(b);
    }
    /// Give the loop the file holds (start, first frame after it). Before `set`, off the audio
    /// thread.
    pub fn set_file_loop(&self, l: (usize, usize)) {
        let _ = self.file_loop.set(l);
    }
    #[inline]
    pub fn file_loop(&self) -> Option<(usize, usize)> {
        self.file_loop.get().copied()
    }
    #[inline]
    pub fn get(&self) -> Option<&SampleBuf> {
        self.buf.get().map(|b| &**b)
    }
    pub fn ready(&self) -> bool {
        self.buf.get().is_some()
    }
    /// A note needed this zone before its audio was there.
    pub fn wanted(&self) -> bool {
        self.wanted.load(Ordering::Relaxed)
    }
    /// Ask for the audio (the audio code does on a note; a loader may for the zones it expects).
    pub fn want(&self) {
        self.wanted.store(true, Ordering::Relaxed);
    }
}

fn no_audio() -> Arc<SampleBuf> {
    static EMPTY: OnceLock<Arc<SampleBuf>> = OnceLock::new();
    EMPTY.get_or_init(|| Arc::new(SampleBuf::mono(vec![0.0; 4], 48000.0))).clone()
}

/// The values an instrument file's player has, in id order: (name, the sampler's own parameter).
pub const INSTRUMENT_PARAMS: [(&str, u32); 6] = [("Volume", p::GAIN), ("Attack", p::ATTACK), ("Release", p::RELEASE), ("Cutoff", p::CUTOFF), ("Tune", p::TUNE), ("Velocity sensitivity", p::VEL_AMP)];
/// At this cutoff or above, an instrument file's player leaves its filter out.
pub const CUTOFF_OPEN: f32 = 19990.0;

/// One sample in the key map.
#[derive(Clone, Debug)]
pub struct Zone {
    pub sample: Arc<SampleBuf>,
    /// Lowest and highest key (inclusive).
    pub keys: (u8, u8),
    /// Velocity range 0..1 (inclusive).
    pub vels: (f32, f32),
    /// The key the sample sounds at (fractional: a measured pitch).
    pub root: f32,
    pub tune_cents: f32,
    pub gain_db: f32,
    /// Round robin: zones with the same ranges play in turn, by this order.
    pub rr: u32,
    /// Loop points in frames, overriding the loop parameters for this zone.
    pub loop_frames: Option<(usize, usize)>,
    /// The sample plays to its end whatever the note's length (a drum hit).
    pub one_shot: bool,
    /// Choke group, 0 = none: a note on a zone of group g stops every sounding voice of group g.
    pub choke: u8,
    /// The audio comes later; until then `sample` is a stand-in and the zone is silent.
    pub later: Option<Arc<Later>>,
    /// An SFZ region's settings (only in an SFZ file's player).
    pub sfz: Option<Box<SfzZone>>,
}

/// When an SFZ zone plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SfzTrigger {
    Attack,
    /// On the note's end, at the note's velocity.
    Release,
    /// On a note's start when no other note is held.
    First,
    /// On a note's start when another note is held.
    Legato,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SfzLoop {
    NoLoop,
    OneShot,
    /// Round the loop until the release has faded.
    Continuous,
    /// Round the loop while the note is held, then on to the end.
    Sustain,
}

/// An SFZ zone's envelope: times in ms, sustain 0..1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ZoneEnv {
    pub delay_ms: f32,
    pub attack_ms: f32,
    pub hold_ms: f32,
    pub decay_ms: f32,
    pub sustain: f32,
    pub release_ms: f32,
}

impl Default for ZoneEnv {
    fn default() -> ZoneEnv {
        ZoneEnv { delay_ms: 0.0, attack_ms: 0.0, hold_ms: 0.0, decay_ms: 0.0, sustain: 1.0, release_ms: 0.0 }
    }
}

/// An SFZ region's settings on a zone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SfzZone {
    pub trigger: SfzTrigger,
    /// Round robin: (length, position from 1). The zone plays on every length-th note that fits
    /// it, starting at that position.
    pub seq: (u32, u32),
    /// The zone plays when the note's random number (0..1) is in [lo, hi).
    pub rand: (f32, f32),
    /// Frames into the file where a note starts.
    pub offset: usize,
    /// The first frame after the part that plays.
    pub end: Option<usize>,
    pub env: ZoneEnv,
    /// How much the level follows velocity, -1..1.
    pub vel_track: f32,
    /// -1 (left) to 1 (right).
    pub pan: f32,
    /// Semitones of pitch per key away from the root (1 = follows the keyboard).
    pub keytrack: f32,
    /// None: the zone's or the file's loop when there is one, else no loop.
    pub loop_mode: Option<SfzLoop>,
    /// dB a release zone loses per second the note was held.
    pub rt_decay: f32,
    pub group: i64,
    /// A zone of this group starting stops this zone.
    pub off_by: Option<i64>,
    /// The keyswitch the zone needs.
    pub sw_last: Option<u8>,
    pub reverse: bool,
}

impl Default for SfzZone {
    fn default() -> SfzZone {
        SfzZone { trigger: SfzTrigger::Attack, seq: (1, 1), rand: (0.0, 1.0), offset: 0, end: None, env: ZoneEnv::default(), vel_track: 1.0, pan: 0.0, keytrack: 1.0, loop_mode: None, rt_decay: 0.0, group: 0, off_by: None, sw_last: None, reverse: false }
    }
}

/// Most zones one note of an SFZ file starts.
pub const MAX_LAYERS: usize = 32;

/// What an SFZ file's player keeps between notes.
#[derive(Clone, Debug)]
struct SfzState {
    /// Notes that fitted each zone so far (round robin).
    seq: Vec<u32>,
    rng: u64,
    /// The keyswitch range, the switch in force and the one before any is pressed.
    sw_range: Option<(u8, u8)>,
    sw: Option<u8>,
    sw_default: Option<u8>,
    /// Per key: the held note's id, its velocity, the frame it started on and its channel.
    held: [Option<(u32, f32, u64, u8)>; 128],
}

const RNG_SEED: u64 = 0x9E37_79B9_7F4A_7C15;

impl SfzState {
    fn new() -> SfzState {
        SfzState { seq: vec![], rng: RNG_SEED, sw_range: None, sw: None, sw_default: None, held: [None; 128] }
    }
    fn reset(&mut self) {
        self.seq.iter_mut().for_each(|c| *c = 0);
        self.rng = RNG_SEED;
        self.sw = self.sw_default;
        self.held = [None; 128];
    }
    /// The next random number, 0..1 (xorshift: the same notes after a reset get the same numbers).
    fn random(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        (x >> 40) as f32 / (1u64 << 24) as f32
    }
}

impl Zone {
    pub fn new(sample: Arc<SampleBuf>, root: f32) -> Zone {
        Zone { sample, keys: (0, 127), vels: (0.0, 1.0), root, tune_cents: 0.0, gain_db: 0.0, rr: 0, loop_frames: None, one_shot: false, choke: 0, later: None, sfz: None }
    }
    /// A zone whose audio is given later through `later`.
    pub fn later(later: Arc<Later>, root: f32) -> Zone {
        Zone { later: Some(later), ..Zone::new(no_audio(), root) }
    }
    /// The zone's audio, or None while it isn't there yet. Audio thread safe.
    #[inline]
    pub fn buf(&self) -> Option<&SampleBuf> {
        match &self.later {
            None => Some(&self.sample),
            Some(l) => l.get(),
        }
    }
    /// The loop the zone's audio file holds, once its audio is there.
    #[inline]
    fn file_loop(&self) -> Option<(usize, usize)> {
        self.later.as_ref().and_then(|l| l.file_loop())
    }
    pub fn keys(mut self, lo: u8, hi: u8) -> Zone {
        self.keys = (lo.min(hi), hi.max(lo));
        self
    }
    pub fn vels(mut self, lo: f32, hi: f32) -> Zone {
        self.vels = (lo, hi);
        self
    }
    pub fn rr(mut self, n: u32) -> Zone {
        self.rr = n;
        self
    }
}

/// One slice in slice mode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slice {
    pub start: usize,
    /// Semitones.
    pub pitch: f32,
    pub gain_db: f32,
    pub reverse: bool,
}

impl Slice {
    pub fn at(start: usize) -> Slice {
        Slice { start, pitch: 0.0, gain_db: 0.0, reverse: false }
    }
}

/// Parameter ids.
pub mod p {
    pub const GAIN: u32 = 0;
    pub const PAN: u32 = 1;
    pub const TUNE: u32 = 2;
    pub const FINE: u32 = 3;
    pub const START: u32 = 4;
    pub const END: u32 = 5;
    pub const LOOP: u32 = 6;
    pub const LOOP_START: u32 = 7;
    pub const LOOP_END: u32 = 8;
    pub const XFADE: u32 = 9;
    pub const REVERSE: u32 = 10;
    pub const ATTACK: u32 = 11;
    pub const DECAY: u32 = 12;
    pub const SUSTAIN: u32 = 13;
    pub const RELEASE: u32 = 14;
    pub const VEL_AMP: u32 = 15;
    pub const FILTER: u32 = 16;
    pub const CUTOFF: u32 = 17;
    pub const RES: u32 = 18;
    pub const DRIVE: u32 = 19;
    pub const FENV_AMT: u32 = 20;
    pub const KEY_TRACK: u32 = 21;
    pub const VEL_FILTER: u32 = 22;
    pub const F_ATTACK: u32 = 23;
    pub const F_DECAY: u32 = 24;
    pub const F_SUSTAIN: u32 = 25;
    pub const F_RELEASE: u32 = 26;
    pub const GLIDE: u32 = 27;
    pub const GLIDE_LEGATO: u32 = 28;
    pub const MONO: u32 = 29;
    pub const LEGATO: u32 = 30;
    pub const VOICES: u32 = 31;
    pub const BEND_RANGE: u32 = 32;
    /// Retired: pitch bend is `Event::PitchBend` now. Kept so older states load; a saved value
    /// becomes every channel's starting bend.
    pub const BEND: u32 = 33;
    /// Retired: reading is always band-limited (linear reading aliased when pitching up and
    /// dulled the top). Kept so older states load.
    pub const INTERP: u32 = 34;
    pub const SLICE_MODE: u32 = 35;
    pub const SLICE_KEY: u32 = 36;
    pub const SLICE_GATE: u32 = 37;
    pub const SLICE_FADE: u32 = 38;
    /// MPE lower zone: channel 0 is the master, channels 1 to 15 carry one note each.
    pub const MPE: u32 = 39;
    pub const MPE_BEND_RANGE: u32 = 40;
    /// Semitones of cutoff at full mod wheel, pressure and brightness.
    pub const WHEEL_CUTOFF: u32 = 41;
    pub const PRESSURE_CUTOFF: u32 = 42;
    /// 0: pressure leaves the level alone; 1: the level follows pressure.
    pub const PRESSURE_LEVEL: u32 = 43;
    pub const BRIGHT_CUTOFF: u32 = 44;
}

fn build_params() -> Params {
    let mut ps = Params::new();
    ps.add("Gain", "dB", -60.0, 12.0, 0.0);
    ps.add("Pan", "", -1.0, 1.0, 0.0);
    ps.add("Tune", "st", -48.0, 48.0, 0.0);
    ps.add("Fine", "cents", -100.0, 100.0, 0.0);
    ps.add("Start", "", 0.0, 1.0, 0.0);
    ps.add("End", "", 0.0, 1.0, 1.0);
    ps.add_steps("Loop", "off, forward, ping-pong", 0.0, 2.0, 0.0, 3);
    ps.add("Loop start", "", 0.0, 1.0, 0.0);
    ps.add("Loop end", "", 0.0, 1.0, 1.0);
    ps.add("Loop crossfade", "ms", 0.0, 1000.0, 10.0);
    ps.add_switch("Reverse", false);
    ps.add("Attack", "ms", 0.0, 10000.0, 0.5);
    ps.add("Decay", "ms", 0.0, 20000.0, 0.0);
    ps.add("Sustain", "", 0.0, 1.0, 1.0);
    ps.add("Release", "ms", 0.0, 20000.0, 30.0);
    ps.add("Velocity to level", "", 0.0, 1.0, 1.0);
    ps.add_steps("Filter", Mode::NAMES_WITHOUT_COMB, 0.0, 6.0, 0.0, 7);
    ps.add("Cutoff", "Hz", 20.0, 20000.0, 20000.0);
    ps.add("Resonance", "", 0.0, 1.0, 0.0);
    ps.add("Filter drive", "dB", 0.0, 24.0, 0.0);
    ps.add("Filter envelope", "st", -96.0, 96.0, 0.0);
    ps.add("Key tracking", "", 0.0, 1.0, 0.0);
    ps.add("Velocity to cutoff", "st", 0.0, 48.0, 0.0);
    ps.add("Filter attack", "ms", 0.0, 10000.0, 0.5);
    ps.add("Filter decay", "ms", 0.0, 20000.0, 300.0);
    ps.add("Filter sustain", "", 0.0, 1.0, 0.0);
    ps.add("Filter release", "ms", 0.0, 20000.0, 100.0);
    ps.add("Glide", "ms", 0.0, 5000.0, 0.0);
    ps.add_switch("Glide only when legato", false);
    ps.add_switch("Mono", false);
    ps.add_switch("Legato", true);
    ps.add_steps("Voices", "", 1.0, MAX_VOICES as f64, 32.0, MAX_VOICES as u32);
    ps.add("Bend range", "st", 0.0, 48.0, 2.0);
    ps.add("Pitch bend", "", -1.0, 1.0, 0.0);
    ps.add_steps("Interpolation", "linear, sinc", 0.0, 1.0, 1.0, 2);
    ps.add_switch("Slice mode", false);
    ps.add_steps("First slice key", "", 0.0, 127.0, 60.0, 128);
    ps.add_switch("Slices stop at note end", true);
    ps.add("Slice fade", "ms", 0.0, 50.0, 2.0);
    ps.add_switch("MPE", false);
    ps.add("MPE bend range", "st", 0.0, 96.0, 48.0);
    ps.add("Mod wheel to cutoff", "st", -96.0, 96.0, 0.0);
    ps.add("Aftertouch to cutoff", "st", -96.0, 96.0, 0.0);
    ps.add("Aftertouch to level", "", 0.0, 1.0, 0.0);
    ps.add("Brightness to cutoff", "st", -96.0, 96.0, 0.0);
    ps.retire(p::BEND);
    ps.retire(p::INTERP);
    ps
}

#[derive(Clone, Copy, Debug, Default)]
struct Voice {
    on: bool,
    fade: bool,
    key: u8,
    channel: u8,
    id: u32,
    vel: f32,
    age: u64,
    zone: usize,
    /// slice index in slice mode
    slice: Option<usize>,
    /// slice pitch, semitones
    slice_pitch: f32,
    gain: f32,
    gated: bool,
    // play region in logical frames: [s, e); physical = reverse ? s + e - 1 - p : p. All whole
    // frames. A forward loop plays ls..le and goes on from ls; a ping-pong loop turns at frames
    // le and ls.
    s: f64,
    e: f64,
    ls: f64,
    le: f64,
    /// Forward loop crossfade over the loop's last frames, toward the frames before its start.
    xfade: f64,
    /// Forward loop crossfade over the loop's first frames (after going round), from the frames
    /// after its end: for a loop with too few frames before its start.
    xstart: f64,
    /// The loop has been gone round at least once.
    wrapped: bool,
    edge_fade: f64,
    fade_in: bool,
    fade_out: bool,
    looping: u8,
    reverse: bool,
    pos: f64,
    dir: f64,
    // pitch in keys: current, target and glide step per control step
    key_now: f64,
    key_target: f64,
    glide_step: f64,
    ratio: f64,
    ratio_step: f64,
    g: f32,
    g_step: f32,
    amp: Adsr,
    fenv: Adsr,
    filter: StereoFilter,
    ex: VoiceExpr,
    /// Expression gain (note volume, pressure) and its ramp, and the pan gains and their ramps.
    xg: f32,
    xg_step: f32,
    pl: f32,
    pr: f32,
    pl_step: f32,
    pr_step: f32,
    choke: u8,
    /// An SFZ zone's own envelope times (else the sampler's).
    own_t: Option<AdsrTimes>,
    /// Frames before the voice starts (an SFZ zone's delay).
    delay_left: u32,
    /// The loop ends with the note (SFZ `loop_sustain`).
    loop_sustain: bool,
    /// A voice of this SFZ group starting stops this one.
    off_by: Option<i64>,
    /// The zone's pan, -1..1.
    zone_pan: f32,
    /// An SFZ zone's own release time.
    zone_release_ms: f32,
}

impl VoiceSlot for Voice {
    fn active(&self) -> bool {
        self.on
    }
    fn released(&self) -> bool {
        self.amp.is_releasing()
    }
    fn fading(&self) -> bool {
        self.fade
    }
    fn level(&self) -> f32 {
        self.amp.level * self.gain
    }
    fn age(&self) -> u64 {
        self.age
    }
}

pub struct Sampler {
    params: Params,
    zones: Vec<Zone>,
    slices: Vec<Slice>,
    voices: Vec<Voice>,
    stack: NoteStack,
    /// round robin turn per zone group, indexed by the group's first zone
    rr_count: Vec<u32>,
    age: u64,
    last_key: Option<f64>,
    sr: f64,
    frame: u64,
    gain_cur: f32,
    gain_step: f32,
    /// Filter resonance and drive (as a gain), moved every frame toward the control step's value.
    res_cur: f32,
    res_step: f32,
    drive_cur: f32,
    drive_step: f32,
    amp_t: AdsrTimes,
    fenv_t: AdsrTimes,
    ch: Channels,
    ex_k: f32,
    /// An instrument file's player: the short parameter list, zones loop only on their own loop
    /// points, a key no zone covers is silent and a velocity between the layers takes the
    /// nearest layer.
    view: Option<&'static [(&'static str, u32)]>,
    /// Called for a zone whose audio isn't there when a note needs it; it may give the audio
    /// before it returns. Only for offline renders: it runs inside `process`.
    on_miss: Option<Box<dyn FnMut(usize) + Send>>,
    /// An SFZ file's player.
    sfz: Option<Box<SfzState>>,
}

impl Sampler {
    /// An empty sampler; add samples with `set_zones` or `with_sample` before it plays.
    pub fn new() -> Sampler {
        let params = build_params();
        Sampler {
            res_cur: params.cur(p::RES),
            res_step: 0.0,
            drive_cur: db2a(params.cur(p::DRIVE)),
            drive_step: 0.0,
            params,
            zones: Vec::new(),
            slices: Vec::new(),
            voices: vec![Voice::default(); MAX_VOICES + alloc::SPARE],
            stack: NoteStack::default(),
            rr_count: Vec::new(),
            age: 0,
            last_key: None,
            sr: 48000.0,
            frame: 0,
            gain_cur: 1.0,
            gain_step: 0.0,
            amp_t: AdsrTimes::from_ms(0.5, 0.0, 1.0, 30.0, 48000.0),
            fenv_t: AdsrTimes::from_ms(0.5, 300.0, 0.0, 100.0, 48000.0),
            ch: Channels::default(),
            ex_k: expr::coef(CONTROL, 48000.0),
            view: None,
            on_miss: None,
            sfz: None,
        }
    }

    /// The player of an instrument file: parameters `INSTRUMENT_PARAMS`, a 12 dB low pass that is
    /// left out while Cutoff is fully open. Give it the file's zones with `set_zones`.
    pub fn instrument() -> Sampler {
        let mut s = Sampler::new();
        s.params.set(p::FILTER, 1.0);
        s.params.set(p::LOOP, 1.0);
        s.params.set(p::VOICES, MAX_VOICES as f64);
        s.view = Some(&INSTRUMENT_PARAMS);
        s
    }

    /// The player of an SFZ file: an instrument file's player whose zones carry `SfzZone`
    /// settings. Every zone that fits a note plays. Attack and Release add to each zone's own.
    pub fn sfz() -> Sampler {
        let mut s = Sampler::instrument();
        s.sfz = Some(Box::new(SfzState::new()));
        s.params.set(p::ATTACK, 0.0);
        s.params.set(p::RELEASE, 0.0);
        s.times();
        s
    }

    /// An SFZ file's keyswitches: keys `lo` to `hi` choose the zones with that `sw_last` instead of
    /// playing; `default` is in force before one is pressed. Off the audio thread.
    pub fn set_keyswitch(&mut self, lo: u8, hi: u8, default: Option<u8>) {
        if let Some(st) = self.sfz.as_mut() {
            st.sw_range = Some((lo.min(hi), hi.max(lo)));
            st.sw_default = default;
            st.sw = default;
        }
    }

    /// One of the sampler's own parameters (`p::*`), whatever list `params` shows. Off the audio
    /// thread.
    pub fn set_own(&mut self, id: u32, value: f64) {
        self.params.set(id, value);
        if id == p::GAIN {
            self.gain_cur = db2a(self.params.cur(p::GAIN));
        }
        self.times();
    }
    pub fn own(&self, id: u32) -> f64 {
        self.params.get(id)
    }

    /// See the `on_miss` field. Off the audio thread.
    pub fn set_on_miss(&mut self, f: Option<Box<dyn FnMut(usize) + Send>>) {
        self.on_miss = f;
    }

    /// The sampler's own parameter behind a listed id.
    #[inline]
    fn own_id(&self, id: u32) -> Option<u32> {
        match self.view {
            Some(v) => v.get(id as usize).map(|x| x.1),
            None => Some(id),
        }
    }

    /// One sample over the whole keyboard.
    pub fn with_sample(sample: Arc<SampleBuf>, root: f32) -> Sampler {
        let mut s = Sampler::new();
        s.set_zones(vec![Zone::new(sample, root)]);
        s
    }

    /// Off the audio thread.
    pub fn set_zones(&mut self, zones: Vec<Zone>) {
        self.rr_count = vec![0; zones.len()];
        if let Some(st) = self.sfz.as_mut() {
            st.seq = vec![0; zones.len()];
        }
        self.zones = zones;
    }
    pub fn zones(&self) -> &[Zone] {
        &self.zones
    }

    /// Slice starts in frames of the first zone's sample; sorted, the first moved to 0.
    pub fn set_slice_points(&mut self, mut starts: Vec<usize>) {
        starts.sort_unstable();
        starts.dedup();
        if starts.first() != Some(&0) {
            starts.insert(0, 0);
        }
        self.slices = starts.into_iter().map(Slice::at).collect();
    }
    pub fn set_slices(&mut self, slices: Vec<Slice>) {
        self.slices = slices;
    }
    pub fn slices(&self) -> &[Slice] {
        &self.slices
    }
    pub fn slice_mut(&mut self, i: usize) -> Option<&mut Slice> {
        self.slices.get_mut(i)
    }
    /// Slice the first zone's sample at its transients. Returns the slice count.
    pub fn detect_slices(&mut self, o: &DetectOptions) -> usize {
        if let Some(z) = self.zones.first() {
            let pts = slices::detect(&z.sample, o);
            self.set_slice_points(pts);
        }
        self.slices.len()
    }
    /// Slice the first zone's sample every `beats` beats at `bpm`.
    pub fn slice_by_beats(&mut self, bpm: f64, beats: f64) -> usize {
        if let Some(z) = self.zones.first() {
            let pts = slices::by_beats(z.sample.frames(), z.sample.rate, bpm, beats);
            self.set_slice_points(pts);
        }
        self.slices.len()
    }

    pub fn param_id(&self, name: &str) -> Option<u32> {
        self.params.id_of(name)
    }

    fn times(&mut self) {
        let ps = &self.params;
        // a note starts where its sample (or slice, with its edge fade) starts, so an attack of
        // 0 stays exact; a note off lands anywhere in the wave, so the release has a floor
        self.amp_t = AdsrTimes::from_ms(ps.cur(p::ATTACK), ps.cur(p::DECAY), ps.cur(p::SUSTAIN), ps.cur(p::RELEASE).max(MIN_EDGE_MS), self.sr);
        self.fenv_t = AdsrTimes::from_ms(ps.cur(p::F_ATTACK), ps.cur(p::F_DECAY), ps.cur(p::F_SUSTAIN), ps.cur(p::F_RELEASE), self.sr);
    }

    fn pick_zone(&mut self, key: u8, vel: f32) -> Option<usize> {
        if self.zones.is_empty() {
            return None;
        }
        let fits = |z: &Zone| key >= z.keys.0 && key <= z.keys.1 && vel >= z.vels.0 - 1e-6 && vel <= z.vels.1 + 1e-6;
        let mut cands = [0usize; 32];
        let mut n = 0;
        for (i, z) in self.zones.iter().enumerate() {
            if fits(z) && n < cands.len() {
                cands[n] = i;
                n += 1;
            }
        }
        if n == 0 && self.view.is_some() {
            // an instrument file: a key outside every zone is silent; a velocity between the
            // layers takes the nearest layer, and its round robin
            let gap = |z: &Zone| if vel < z.vels.0 { z.vels.0 - vel } else { (vel - z.vels.1).max(0.0) };
            let near = self.zones.iter().enumerate().filter(|(_, z)| key >= z.keys.0 && key <= z.keys.1).min_by(|a, b| gap(a.1).total_cmp(&gap(b.1))).map(|(i, _)| i)?;
            let vels = self.zones[near].vels;
            for (i, z) in self.zones.iter().enumerate() {
                if key >= z.keys.0 && key <= z.keys.1 && z.vels == vels && n < cands.len() {
                    cands[n] = i;
                    n += 1;
                }
            }
        }
        if n == 0 {
            // nearest zone by key
            let d = |z: &Zone| if key < z.keys.0 { (z.keys.0 - key) as u32 } else { key.saturating_sub(z.keys.1) as u32 };
            return (0..self.zones.len()).min_by_key(|&i| d(&self.zones[i]));
        }
        let zs = &self.zones;
        cands[..n].sort_unstable_by_key(|&i| zs[i].rr);
        let group = cands[0];
        let k = self.rr_count[group] as usize % n;
        self.rr_count[group] = self.rr_count[group].wrapping_add(1);
        Some(cands[k])
    }

    fn glide_frames(&self) -> f64 {
        self.params.cur(p::GLIDE) as f64 / 1000.0 * self.sr
    }

    fn ranges(&self) -> Ranges {
        Ranges { bend: self.params.cur(p::BEND_RANGE), mpe: self.params.on(p::MPE), mpe_bend: self.params.cur(p::MPE_BEND_RANGE) }
    }

    /// Controllers back to rest; an older state's stand-in bend value is the start.
    fn reset_channels(&mut self) {
        self.ch.reset(self.params.get(p::BEND) as f32, 0.0);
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
            Event::Param { id, value, .. } => {
                if let Some(id) = self.own_id(id) {
                    self.params.set_smooth(id, value);
                }
            }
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

    fn note_on(&mut self, key: u8, vel: f32, channel: u8, id: u32) {
        if self.sfz.is_some() {
            return self.sfz_note_on(key, vel, channel, id);
        }
        let ps = &self.params;
        let mono = ps.on(p::MONO);
        let slice_mode = ps.on(p::SLICE_MODE);
        let held_before = !self.stack.is_empty();
        self.stack.push(key, channel, id, vel);
        // mono legato: the sounding voice moves to the new key
        if mono && ps.on(p::LEGATO) && held_before {
            if let Some(v) = self.voices.iter_mut().find(|v| v.on && !v.fade && v.gated) {
                if !slice_mode {
                    let gf = (ps.cur(p::GLIDE) as f64 / 1000.0 * self.sr).max(0.0);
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
        }
        let zone = if slice_mode { if self.zones.is_empty() { None } else { Some(0) } } else { self.pick_zone(key, vel) };
        let Some(zi) = zone else { return };
        self.start_voice(zi, key, vel, channel, id, held_before, 0.0);
    }

    /// An SFZ file's note: a keyswitch, or every zone that fits it.
    fn sfz_note_on(&mut self, key: u8, vel: f32, channel: u8, id: u32) {
        let Some(st) = self.sfz.as_deref_mut() else { return };
        if let Some((lo, hi)) = st.sw_range {
            if key >= lo && key <= hi {
                st.sw = Some(key);
                return;
            }
        }
        if key >= 128 {
            return;
        }
        let others = !self.stack.is_empty();
        self.stack.push(key, channel, id, vel);
        st.held[key as usize] = Some((id, vel, self.frame, channel));
        let (picks, n) = self.sfz_pick(key, vel, false, others);
        for &zi in &picks[..n] {
            self.start_voice(zi, key, vel, channel, id, others, 0.0);
        }
    }

    /// The end of an SFZ file's note `id`: its release zones.
    fn sfz_release(&mut self, id: u32) {
        let Some(st) = self.sfz.as_deref_mut() else { return };
        let Some(key) = (0..128).find(|&k| st.held[k].is_some_and(|h| h.0 == id)) else { return };
        let Some((_, vel, from, channel)) = st.held[key].take() else { return };
        let held_s = self.frame.saturating_sub(from) as f32 / self.sr as f32;
        let others = !self.stack.is_empty();
        let (picks, n) = self.sfz_pick(key as u8, vel, true, others);
        for &zi in &picks[..n] {
            let decay = self.zones[zi].sfz.as_ref().map(|s| s.rt_decay).unwrap_or(0.0);
            self.start_voice(zi, key as u8, vel, channel, id, others, -decay * held_s);
        }
    }

    /// The SFZ zones that play key `key` at velocity `vel`: on its start, or its end (`release`).
    /// `others`: another note is held. Moves the round-robin counts on.
    fn sfz_pick(&mut self, key: u8, vel: f32, release: bool, others: bool) -> ([usize; MAX_LAYERS], usize) {
        let mut out = [0usize; MAX_LAYERS];
        let mut n = 0;
        let Some(st) = self.sfz.as_deref_mut() else { return (out, 0) };
        let r = st.random();
        for (zi, z) in self.zones.iter().enumerate() {
            let Some(s) = z.sfz.as_deref() else { continue };
            let when = match s.trigger {
                SfzTrigger::Attack => !release,
                SfzTrigger::Release => release,
                SfzTrigger::First => !release && !others,
                SfzTrigger::Legato => !release && others,
            };
            if !when || key < z.keys.0 || key > z.keys.1 || vel < z.vels.0 - 1e-6 || vel > z.vels.1 + 1e-6 {
                continue;
            }
            if s.sw_last.is_some_and(|sw| st.sw != Some(sw)) {
                continue;
            }
            let Some(c) = st.seq.get_mut(zi) else { continue };
            let turn = *c;
            *c = c.wrapping_add(1);
            if s.seq.0 > 1 && turn % s.seq.0 != s.seq.1 - 1 {
                continue;
            }
            if r < s.rand.0 || (r >= s.rand.1 && s.rand.1 < 1.0) {
                continue;
            }
            if n < MAX_LAYERS {
                out[n] = zi;
                n += 1;
            }
        }
        (out, n)
    }

    /// An SFZ zone's envelope times, with the Attack and Release values added.
    fn zone_times(&self, s: &SfzZone) -> AdsrTimes {
        let ps = &self.params;
        AdsrTimes::from_ms(s.env.attack_ms + ps.cur(p::ATTACK), s.env.decay_ms, s.env.sustain, (s.env.release_ms + ps.cur(p::RELEASE)).max(MIN_EDGE_MS), self.sr).with_hold_ms(s.env.hold_ms, self.sr)
    }

    /// Start a voice on zone `zi` for a note. `held_before`: another note was held. `extra_db`:
    /// level added (a release zone's decay).
    #[allow(clippy::too_many_arguments)]
    fn start_voice(&mut self, zi: usize, key: u8, vel: f32, channel: u8, id: u32, held_before: bool, extra_db: f32) {
        let mono = self.params.on(p::MONO);
        let slice_mode = self.params.on(p::SLICE_MODE);
        // a zone whose audio isn't there yet: ask for it; without it the note is silent
        if let Some(l) = &self.zones[zi].later {
            if !l.ready() {
                l.want();
                if let Some(f) = self.on_miss.as_mut() {
                    f(zi);
                }
                if !self.zones[zi].later.as_ref().is_some_and(|l| l.ready()) {
                    return;
                }
            }
        }
        let slice = if slice_mode {
            let first = self.params.int(p::SLICE_KEY);
            let i = key as i32 - first;
            if i < 0 || (i as usize) >= self.slices.len().max(1) {
                return;
            }
            Some(i as usize)
        } else {
            None
        };
        let limit = if mono { 1 } else { self.params.int(p::VOICES).max(1) as usize };
        let steal_frames = (alloc::STEAL_MS as f64 / 1000.0 * self.sr) as f32;
        let choke = self.zones[zi].choke;
        if choke > 0 {
            for v in self.voices.iter_mut().filter(|v| v.on && !v.fade && v.choke == choke) {
                v.fade = true;
                v.amp.fast_release(steal_frames);
            }
        }
        let sz = self.zones[zi].sfz.as_deref().copied();
        if let Some(g) = sz.map(|s| s.group) {
            for v in self.voices.iter_mut().filter(|v| v.on && !v.fade && v.off_by == Some(g)) {
                v.fade = true;
                v.amp.fast_release(steal_frames);
            }
        }
        let pick = alloc::pick(&self.voices, limit);
        if let Some(s) = pick.steal {
            self.voices[s].fade = true;
            self.voices[s].amp.fast_release(steal_frames);
        }
        self.age += 1;
        self.ch.forget(id);
        let ex = VoiceExpr::start(&self.ch, channel, self.ranges());
        let z = &self.zones[zi];
        let Some(smp) = z.buf() else { return };
        let n = smp.frames() as f64;
        let ps = &self.params;
        let release_zone = sz.is_some_and(|s| s.trigger == SfzTrigger::Release);
        // a one-shot, and a release zone, play to their end whatever the note's length
        let one_shot = z.one_shot || release_zone || sz.is_some_and(|s| s.loop_mode == Some(SfzLoop::OneShot));
        let mut v = Voice { on: true, key, channel, id, vel, age: self.age, zone: zi, slice, gated: !one_shot, dir: 1.0, ex, choke, ..Voice::default() };
        let edge = (ps.cur(p::SLICE_FADE) as f64 / 1000.0 * smp.rate).max(0.0);
        // an SFZ zone: its own loop points, else the file's
        let zone_loop = z.loop_frames.or_else(|| sz.and_then(|_| z.file_loop()));
        let loop_mode = match sz {
            // a release zone plays once
            Some(_) if release_zone => 0,
            Some(s) => match s.loop_mode {
                Some(SfzLoop::NoLoop | SfzLoop::OneShot) => 0,
                // without loop points the whole sample loops
                Some(SfzLoop::Continuous | SfzLoop::Sustain) => 1,
                None => zone_loop.is_some() as u8,
            },
            // an instrument file's zone loops only on its own loop points
            None if self.view.is_some() && z.loop_frames.is_none() => 0,
            None => ps.int(p::LOOP) as u8,
        };
        let mut gain_db = z.gain_db;
        if let Some(si) = slice {
            let (s0, s1) = match self.slices.get(si) {
                Some(sl) => (sl.start as f64, self.slices.get(si + 1).map(|n| n.start as f64).unwrap_or(n)),
                None => (0.0, n),
            };
            let sl = self.slices.get(si).copied().unwrap_or(Slice::at(0));
            v.s = s0.min(n);
            v.e = s1.min(n).max(v.s);
            v.reverse = sl.reverse ^ ps.on(p::REVERSE);
            v.slice_pitch = sl.pitch;
            gain_db += sl.gain_db;
            v.ls = v.s;
            v.le = v.e;
            v.looping = loop_mode;
            v.edge_fade = edge;
            v.fade_in = true;
            v.fade_out = true;
            v.gated = ps.on(p::SLICE_GATE);
        } else {
            let mut a = (ps.cur(p::START) as f64 * n).floor();
            let mut b = (ps.cur(p::END) as f64 * n).ceil().max(a);
            if let Some(s) = sz {
                a = a.max(s.offset as f64).min(n);
                b = s.end.map(|e| (e as f64).min(b)).unwrap_or(b).max(a);
            }
            v.s = a;
            v.e = b;
            v.reverse = ps.on(p::REVERSE) ^ sz.is_some_and(|s| s.reverse);
            let (ls, le) = match zone_loop {
                Some((x, y)) => (x as f64, y as f64),
                None => (ps.cur(p::LOOP_START) as f64 * n, ps.cur(p::LOOP_END) as f64 * n),
            };
            v.ls = ls.clamp(a, b).round();
            v.le = le.clamp(v.ls, b).round();
            if loop_mode == 2 {
                // a ping-pong loop turns on its last frame, which must be one of the sample's
                v.le = v.le.min(b - 1.0);
            }
            v.looping = if v.le - v.ls >= 2.0 { loop_mode } else { 0 };
            v.edge_fade = edge;
            v.fade_in = a > 0.0;
            v.fade_out = b < n;
        }
        if v.looping == 1 {
            // the crossfade blends the loop's last frames with the frames before its start, or,
            // where there are more frames after its end (a loop from the sample's start has none
            // before it), its first frames with the frames after its end; either keeps the
            // loop's length. A loop with no frames on either side has no crossfade.
            let x = (ps.cur(p::XFADE) as f64 / 1000.0 * smp.rate).round().max(0.0).min(v.le - v.ls);
            let (before, after) = (v.ls - v.s, v.e - v.le);
            if before >= x || before >= after {
                v.xfade = x.min(before);
            } else {
                v.xstart = x.min(after);
            }
        }
        v.pos = v.s;
        let vel_amp = ps.cur(p::VEL_AMP);
        let follow = match sz {
            // an SFZ zone's amp_veltrack, scaled by Velocity sensitivity; below 0 soft notes are louder
            Some(s) => {
                let t = (s.vel_track * vel_amp).clamp(-1.0, 1.0);
                let curve = if t >= 0.0 { vel * vel } else { (1.0 - vel) * (1.0 - vel) };
                1.0 - t.abs() + t.abs() * curve
            }
            None => 1.0 - vel_amp + vel_amp * vel * vel,
        };
        v.gain = db2a(gain_db + extra_db) * follow;
        if let Some(s) = sz {
            v.loop_sustain = v.looping != 0 && s.loop_mode == Some(SfzLoop::Sustain);
            v.off_by = s.off_by;
            v.zone_pan = s.pan;
            v.zone_release_ms = s.env.release_ms;
            v.delay_left = (s.env.delay_ms as f64 / 1000.0 * self.sr).round() as u32;
        }
        // pitch and glide
        let gf = self.glide_frames();
        let glide_ok = gf >= 1.0 && (!ps.on(p::GLIDE_LEGATO) || held_before);
        v.key_target = key as f64;
        v.key_now = match (glide_ok, self.last_key) {
            (true, Some(k)) if slice.is_none() => k,
            _ => key as f64,
        };
        v.glide_step = if gf >= 1.0 { (v.key_target - v.key_now) / gf * CONTROL as f64 } else { 0.0 };
        self.last_key = Some(key as f64);
        v.own_t = sz.map(|s| self.zone_times(&s));
        v.amp.gate_on(&v.own_t.unwrap_or(self.amp_t));
        v.fenv.gate_on(&self.fenv_t);
        self.voices[pick.slot] = v;
        let slot = pick.slot;
        self.voice_control(slot, true);
    }

    fn note_off(&mut self, id: u32) {
        self.stack.remove(id);
        let mono = self.params.on(p::MONO);
        // mono: back to the newest key still held
        if mono && self.params.on(p::LEGATO) && !self.params.on(p::SLICE_MODE) {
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
        let (at, ft) = (self.amp_t, self.fenv_t);
        let (rel, sr) = (self.params.cur(p::RELEASE), self.sr);
        for v in self.voices.iter_mut().filter(|v| v.on && !v.fade && v.id == id) {
            if v.gated {
                v.amp.gate_off(&Self::release_times(v, at, rel, sr));
                v.fenv.gate_off(&ft);
                if v.loop_sustain {
                    // out of the loop and on to the sample's end
                    v.looping = 0;
                    v.xfade = 0.0;
                    v.xstart = 0.0;
                }
            }
        }
        self.sfz_release(id);
    }

    /// The times a voice's release takes: an SFZ zone's own release with Release added now.
    fn release_times(v: &Voice, at: AdsrTimes, rel: f32, sr: f64) -> AdsrTimes {
        match v.own_t {
            Some(mut t) => {
                t.release = (v.zone_release_ms + rel).max(MIN_EDGE_MS) * (sr / 1000.0) as f32;
                t
            }
            None => at,
        }
    }

    fn all_off(&mut self) {
        self.stack.clear();
        self.ch.clear_held();
        if let Some(st) = self.sfz.as_deref_mut() {
            st.held = [None; 128];
        }
        let (at, ft) = (self.amp_t, self.fenv_t);
        let (rel, sr) = (self.params.cur(p::RELEASE), self.sr);
        for v in self.voices.iter_mut().filter(|v| v.on) {
            v.amp.gate_off(&Self::release_times(v, at, rel, sr));
            v.fenv.gate_off(&ft);
        }
    }

    /// Pitch ratio and filter coefficient targets for one voice; `jump` sets them at once.
    fn voice_control(&mut self, i: usize, jump: bool) {
        let ps = &self.params;
        let sr = self.sr;
        let ranges = Ranges { bend: ps.cur(p::BEND_RANGE), mpe: ps.on(p::MPE), mpe_bend: ps.cur(p::MPE_BEND_RANGE) };
        let v = &mut self.voices[i];
        if !v.on {
            return;
        }
        if !jump {
            v.ex.control(&self.ch, v.channel, ranges, self.ex_k);
        }
        let ex = v.ex;
        let z = &self.zones[v.zone.min(self.zones.len() - 1)];
        let rate = z.buf().map(|b| b.rate).unwrap_or(sr);
        // glide toward the target key
        if v.key_now != v.key_target {
            let next = v.key_now + v.glide_step;
            v.key_now = if v.glide_step == 0.0 || (v.glide_step > 0.0 && next >= v.key_target) || (v.glide_step < 0.0 && next <= v.key_target) { v.key_target } else { next };
        }
        let tune = ps.cur(p::TUNE) as f64 + ps.cur(p::FINE) as f64 / 100.0 + z.tune_cents as f64 / 100.0 + ex.semis as f64;
        let semis = match v.slice {
            Some(si) => (v.key_now - (ps.int(p::SLICE_KEY) as f64 + si as f64)) + v.slice_pitch as f64 + tune,
            None => (v.key_now - z.root as f64) * z.sfz.as_ref().map(|s| s.keytrack as f64).unwrap_or(1.0) + tune,
        };
        let ratio = (semis / 12.0).exp2() * rate / sr;
        if jump {
            v.ratio = ratio;
            v.ratio_step = 0.0;
        } else {
            v.ratio_step = (ratio - v.ratio) / CONTROL as f64;
        }
        // level and pan from expression
        let pl = ps.cur(p::PRESSURE_LEVEL);
        let xg = ex.gain * (1.0 - pl + pl * ex.pressure);
        if jump {
            v.xg = xg;
            v.xg_step = 0.0;
        } else {
            v.xg_step = (xg - v.xg) / CONTROL as f32;
        }
        let (gl, gr) = pan_gains((ps.cur(p::PAN) + ex.pan + v.zone_pan).clamp(-1.0, 1.0));
        if jump {
            (v.pl, v.pr) = (gl, gr);
            (v.pl_step, v.pr_step) = (0.0, 0.0);
        } else {
            v.pl_step = (gl - v.pl) / CONTROL as f32;
            v.pr_step = (gr - v.pr) / CONTROL as f32;
        }
        let mode = Mode::from_index(ps.int(p::FILTER));
        if mode != Mode::Off {
            let st = ps.cur(p::FENV_AMT) * v.fenv.level + ps.cur(p::KEY_TRACK) * (v.key_now as f32 - 60.0) + ps.cur(p::VEL_FILTER) * (v.vel - 1.0)
                + ps.cur(p::WHEEL_CUTOFF) * ex.wheel
                + ps.cur(p::PRESSURE_CUTOFF) * ex.pressure
                + ps.cur(p::BRIGHT_CUTOFF) * ex.bright;
            let fc = ps.cur(p::CUTOFF) * (st / 12.0).exp2();
            let g = g_of(fc, sr as f32);
            if jump {
                v.g = g;
                v.g_step = 0.0;
            } else {
                v.g_step = (g - v.g) / CONTROL as f32;
            }
        }
        v.filter.flush();
    }

    /// Advance a voice's read position one frame; false when it ran off its end.
    #[inline]
    fn advance(v: &mut Voice) -> bool {
        v.pos += v.ratio * v.dir;
        match v.looping {
            1 => {
                if v.pos >= v.le {
                    v.pos -= v.le - v.ls;
                    v.wrapped = true;
                }
                true
            }
            2 => {
                if v.pos >= v.le {
                    v.pos = 2.0 * v.le - v.pos;
                    v.dir = -1.0;
                    v.wrapped = true;
                } else if v.pos < v.ls && v.wrapped {
                    v.pos = 2.0 * v.ls - v.pos;
                    v.dir = 1.0;
                }
                true
            }
            _ => v.pos < v.e,
        }
    }

    /// Whether a read at logical position `pos` reaches across the loop's ends, where the frames
    /// the kernel would read from the sample are not the ones that play.
    #[inline]
    fn at_seam(v: &Voice, pos: f64, reach: f64) -> bool {
        match v.looping {
            1 => pos + reach >= v.le || (v.wrapped && v.xfade == 0.0 && pos - reach < v.ls),
            2 => pos + reach > v.le || (v.wrapped && pos - reach < v.ls),
            _ => false,
        }
    }

    /// The logical frame that plays at logical frame `t` of the loop as it goes round: past the
    /// end a forward loop goes on from its start, a ping-pong loop turns back; before the start
    /// (once it has gone round) come the frames of the end, unless a crossfade there played the
    /// frames before the start.
    #[inline]
    fn loop_frame(v: &Voice, t: i64) -> i64 {
        let (ls, le) = (v.ls as i64, v.le as i64);
        match v.looping {
            1 => {
                if t >= le || (v.wrapped && v.xfade == 0.0 && t < ls) {
                    ls + (t - ls).rem_euclid(le - ls)
                } else {
                    t
                }
            }
            2 => {
                if t > le || (v.wrapped && t < ls) {
                    let span = le - ls;
                    let u = (t - ls).rem_euclid(2 * span);
                    ls + if u <= span { u } else { 2 * span - u }
                } else {
                    t
                }
            }
            _ => t,
        }
    }

    /// The read at logical position `pos`: through the loop's frames where the kernel reaches
    /// across its ends, otherwise straight from the sample.
    #[inline]
    fn read_at(v: &Voice, smp: &SampleBuf, pos: f64, reach: f64) -> (f32, f32) {
        let flip = v.s + v.e - 1.0;
        let phys = if v.reverse { flip - pos } else { pos };
        if !Self::at_seam(v, pos, reach) {
            return smp.read(phys, v.ratio);
        }
        let flip = flip as i64;
        smp.read_mapped(phys, v.ratio, |tau| {
            let t = if v.reverse { flip - tau } else { tau };
            let t = Self::loop_frame(v, t);
            let ph = if v.reverse { flip - t } else { t };
            usize::try_from(ph).ok()
        })
    }

    fn render(&mut self, i: usize, ol: &mut [f32], or: &mut [f32], from: usize, to: usize) {
        let mut mode = Mode::from_index(self.params.int(p::FILTER));
        if self.view.is_some() && self.params.cur(p::CUTOFF) >= CUTOFF_OPEN {
            mode = Mode::Off;
        }
        // resonance and drive where this stretch starts within the control step
        let into = (self.frame % CONTROL as u64) as f32;
        let (res_step, drive_step) = (self.res_step, self.drive_step);
        let mut res = self.res_cur + res_step * into;
        let mut drive = self.drive_cur + drive_step * into;
        let (at, ft) = (self.amp_t, self.fenv_t);
        let v = &mut self.voices[i];
        let z = &self.zones[v.zone.min(self.zones.len() - 1)];
        let Some(smp) = z.buf() else {
            v.on = false;
            v.fade = false;
            return;
        };
        let at = v.own_t.unwrap_or(at);
        for k in from..to {
            if v.delay_left > 0 {
                v.delay_left -= 1;
                continue;
            }
            let reach = if v.looping != 0 { smp.reach(v.ratio) } else { 0.0 };
            let (mut a, mut b) = Self::read_at(v, smp, v.pos, reach);
            // the other side of a crossfade is read straight from the sample: it is the sample
            // going on past the loop's ends
            let flip = v.s + v.e - 1.0;
            if v.xfade > 0.0 && v.pos >= v.le - v.xfade {
                // blend toward the frames before the loop start
                let w = ((v.pos - (v.le - v.xfade)) / v.xfade) as f32;
                let q = v.pos - (v.le - v.ls);
                let (c, d) = smp.read(if v.reverse { flip - q } else { q }, v.ratio);
                a = a * (1.0 - w) + c * w;
                b = b * (1.0 - w) + d * w;
            } else if v.xstart > 0.0 && v.wrapped && v.pos < v.ls + v.xstart {
                // blend from the frames after the loop end
                let w = ((v.pos - v.ls) / v.xstart) as f32;
                let q = v.pos + (v.le - v.ls);
                let (c, d) = smp.read(if v.reverse { flip - q } else { q }, v.ratio);
                a = a * w + c * (1.0 - w);
                b = b * w + d * (1.0 - w);
            }
            let mut edge = 1.0f32;
            if v.edge_fade >= 1.0 {
                if v.fade_in && v.looping == 0 {
                    edge = edge.min(((v.pos - v.s) / v.edge_fade) as f32);
                }
                if v.fade_out && v.looping == 0 {
                    edge = edge.min(((v.e - v.pos) / v.edge_fade) as f32);
                }
                edge = edge.clamp(0.0, 1.0);
            }
            let env = v.amp.next(&at);
            v.fenv.next(&ft);
            let mut y = [a, b];
            if mode != Mode::Off {
                y = v.filter.tick(mode, y, v.g, res, drive);
                v.g += v.g_step;
                res += res_step;
                drive += drive_step;
            }
            let gn = env * v.gain * edge * v.xg;
            v.xg += v.xg_step;
            ol[k] += y[0] * gn * v.pl;
            or[k] += y[1] * gn * v.pr;
            v.pl += v.pl_step;
            v.pr += v.pr_step;
            v.ratio += v.ratio_step;
            if !Self::advance(v) || v.amp.is_off() {
                v.on = false;
                v.fade = false;
                v.filter.reset();
                break;
            }
        }
    }
}

impl Default for Sampler {
    fn default() -> Self {
        Sampler::new()
    }
}

impl Device for Sampler {
    fn info(&self) -> DeviceInfo {
        DeviceInfo { name: "Sampler".into(), kind: DeviceKind::Instrument, sidechain: false }
    }
    fn params(&self) -> Vec<ParamInfo> {
        let own = self.params.infos();
        match self.view {
            None => own,
            Some(v) => v
                .iter()
                .enumerate()
                .filter_map(|(i, (name, id))| {
                    let q = own.iter().find(|q| q.id == *id)?;
                    Some(ParamInfo::new(i as u32, name, q.unit, q.min, q.max, q.default))
                })
                .collect(),
        }
    }
    fn prepare(&mut self, sample_rate: f64, _max_block: usize) {
        self.sr = sample_rate;
        self.params.prepare(sample_rate);
        self.ex_k = expr::coef(CONTROL, sample_rate);
        self.times();
    }
    fn tail(&self) -> Tail {
        // an SFZ zone's own release and delay come on top
        let own = self.zones.iter().filter_map(|z| z.sfz.as_ref()).map(|s| (s.env.release_ms + s.env.delay_ms) as f64).fold(0.0, f64::max);
        let rel = (self.params.get(p::RELEASE) + own) / 1000.0 * self.sr;
        let hits = self.zones.iter().filter(|z| z.one_shot).filter_map(|z| z.buf()).map(|b| b.frames() as f64 * self.sr / b.rate).fold(0.0, f64::max) * 4.0;
        let one_shot = hits + if self.params.get(p::SLICE_MODE) >= 0.5 && self.params.get(p::SLICE_GATE) < 0.5 {
            self.zones.iter().map(|z| z.sample.frames() as f64 * self.sr / z.sample.rate).fold(0.0, f64::max) * 4.0
        } else {
            0.0
        };
        Tail::Frames((rel + one_shot).ceil() as u64 + 64)
    }
    fn process(&mut self, c: ProcessCtx<'_>) {
        let ProcessCtx { frames, output, events, automation, .. } = c;
        let [ol, or] = output;
        ol[..frames].fill(0.0);
        or[..frames].fill(0.0);
        let mut cur = Cursor::default();
        let mut i = 0;
        while i < frames {
            if self.frame % CONTROL as u64 == 0 {
                self.params.step();
                for lane in automation {
                    if let (Some(id), Some(&v)) = (self.own_id(lane.id), lane.values.get(i)) {
                        self.params.lane(id, v);
                    }
                }
                self.times();
                for k in 0..self.voices.len() {
                    if self.voices[k].on {
                        self.voice_control(k, false);
                    }
                }
                let g = db2a(self.params.cur(p::GAIN));
                self.gain_step = (g - self.gain_cur) / CONTROL as f32;
                self.res_step = (self.params.cur(p::RES) - self.res_cur) / CONTROL as f32;
                self.drive_step = (db2a(self.params.cur(p::DRIVE)) - self.drive_cur) / CONTROL as f32;
            }
            while let Some(e) = cur.due(events, i) {
                self.event(e);
            }
            let to_ctrl = CONTROL - (self.frame % CONTROL as u64) as usize;
            let end = (i + to_ctrl).min(frames).min(cur.next_offset(events, frames).max(i + 1));
            if !self.zones.is_empty() {
                for k in 0..self.voices.len() {
                    if self.voices[k].on {
                        self.render(k, ol, or, i, end);
                    }
                }
            }
            for k in i..end {
                self.gain_cur += self.gain_step;
                ol[k] *= self.gain_cur;
                or[k] *= self.gain_cur;
            }
            self.res_cur += self.res_step * (end - i) as f32;
            self.drive_cur += self.drive_step * (end - i) as f32;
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
        // the round robin starts over, so the same notes after a reset pick the same samples
        self.rr_count.iter_mut().for_each(|c| *c = 0);
        if let Some(st) = self.sfz.as_deref_mut() {
            st.reset();
        }
        self.params.settle();
        self.reset_channels();
        self.gain_cur = db2a(self.params.cur(p::GAIN));
        self.gain_step = 0.0;
        self.res_cur = self.params.cur(p::RES);
        self.res_step = 0.0;
        self.drive_cur = db2a(self.params.cur(p::DRIVE));
        self.drive_step = 0.0;
        self.frame = 0;
    }
    fn param(&self, id: u32) -> f64 {
        self.own_id(id).map(|id| self.params.get(id)).unwrap_or(0.0)
    }
    fn set_param(&mut self, id: u32, value: f64) {
        let Some(id) = self.own_id(id) else { return };
        if self.params.is_hidden(id) {
            return;
        }
        self.params.set(id, value);
        if id == p::GAIN {
            self.gain_cur = db2a(self.params.cur(p::GAIN));
        }
        self.times();
    }
    /// Parameters, the key map settings and the slices. The samples come from the song: give the
    /// same zones (`set_zones`) before `load_state`.
    fn save_state(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.params.save(b"ISMP", &mut out);
        put_u32(&mut out, self.zones.len() as u32);
        for z in &self.zones {
            put_u32(&mut out, z.keys.0 as u32 | (z.keys.1 as u32) << 8);
            put_f32(&mut out, z.vels.0);
            put_f32(&mut out, z.vels.1);
            put_f32(&mut out, z.root);
            put_f32(&mut out, z.tune_cents);
            put_f32(&mut out, z.gain_db);
            put_u32(&mut out, z.rr);
            let (a, b) = z.loop_frames.unwrap_or((u64::MAX as usize, 0));
            put_u64(&mut out, a as u64);
            put_u64(&mut out, b as u64);
        }
        put_u32(&mut out, self.slices.len() as u32);
        for s in &self.slices {
            put_u64(&mut out, s.start as u64);
            put_f32(&mut out, s.pitch);
            put_f32(&mut out, s.gain_db);
            put_u32(&mut out, s.reverse as u32);
        }
        out
    }
    fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        let rest = self.params.load(b"ISMP", data)?;
        let mut r = Reader(rest);
        let nz = r.u32()? as usize;
        if nz != self.zones.len() {
            return Err(format!("state has {nz} zones, the sampler has {}", self.zones.len()));
        }
        for k in 0..nz {
            let keys = r.u32()?;
            let z = &mut self.zones[k];
            z.keys = ((keys & 0xFF) as u8, ((keys >> 8) & 0xFF) as u8);
            z.vels = (r.f32()?, r.f32()?);
            z.root = r.f32()?;
            z.tune_cents = r.f32()?;
            z.gain_db = r.f32()?;
            z.rr = r.u32()?;
            let a = r.u64()?;
            let b = r.u64()?;
            z.loop_frames = if a == u64::MAX { None } else { Some((a as usize, b as usize)) };
        }
        let ns = r.u32()? as usize;
        let mut sl = Vec::with_capacity(ns);
        for _ in 0..ns {
            let start = r.u64()? as usize;
            let pitch = r.f32()?;
            let gain_db = r.f32()?;
            let reverse = r.u32()? != 0;
            sl.push(Slice { start, pitch, gain_db, reverse });
        }
        self.slices = sl;
        self.times();
        self.reset_channels();
        self.gain_cur = db2a(self.params.cur(p::GAIN));
        Ok(())
    }
}
