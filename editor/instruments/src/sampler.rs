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

use crate::alloc::{self, NoteStack, VoiceSlot};
use crate::env::{Adsr, AdsrTimes};
use crate::expr::{self, ChannelAction, Channels, Ranges, VoiceExpr};
use crate::filter::{g_of, Mode, StereoFilter};
use crate::params::{put_f32, put_u32, put_u64, Params, Reader, CONTROL};
use crate::sample::{Interp, SampleBuf};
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
}

impl Zone {
    pub fn new(sample: Arc<SampleBuf>, root: f32) -> Zone {
        Zone { sample, keys: (0, 127), vels: (0.0, 1.0), root, tune_cents: 0.0, gain_db: 0.0, rr: 0, loop_frames: None, one_shot: false, choke: 0, later: None }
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
    ps.add_steps("Filter", Mode::NAMES, 0.0, 6.0, 0.0, 7);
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
    // play region in logical frames: [s, e); physical = reverse ? s + e - 1 - p : p
    s: f64,
    e: f64,
    ls: f64,
    le: f64,
    xfade: f64,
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
    /// Expression gain (note volume, pressure) and its ramp, and the pan gains.
    xg: f32,
    xg_step: f32,
    pl: f32,
    pr: f32,
    choke: u8,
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
}

impl Sampler {
    /// An empty sampler; add samples with `set_zones` or `with_sample` before it plays.
    pub fn new() -> Sampler {
        Sampler {
            params: build_params(),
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
        self.amp_t = AdsrTimes::from_ms(ps.cur(p::ATTACK), ps.cur(p::DECAY), ps.cur(p::SUSTAIN), ps.cur(p::RELEASE), self.sr);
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
        let mut v = Voice { on: true, key, channel, id, vel, age: self.age, zone: zi, slice, gated: !z.one_shot, dir: 1.0, ex, choke, ..Voice::default() };
        let edge = (ps.cur(p::SLICE_FADE) as f64 / 1000.0 * smp.rate).max(0.0);
        // an instrument file's zone loops only on its own loop points
        let loop_mode = if self.view.is_some() && z.loop_frames.is_none() { 0 } else { ps.int(p::LOOP) as u8 };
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
            let a = (ps.cur(p::START) as f64 * n).floor();
            let b = (ps.cur(p::END) as f64 * n).ceil().max(a);
            v.s = a;
            v.e = b;
            v.reverse = ps.on(p::REVERSE);
            let (ls, le) = match z.loop_frames {
                Some((x, y)) => (x as f64, y as f64),
                None => (ps.cur(p::LOOP_START) as f64 * n, ps.cur(p::LOOP_END) as f64 * n),
            };
            v.ls = ls.clamp(a, b);
            v.le = le.clamp(v.ls, b);
            v.looping = if v.le - v.ls >= 2.0 { loop_mode } else { 0 };
            v.edge_fade = edge;
            v.fade_in = a > 0.0;
            v.fade_out = b < n;
        }
        if v.looping == 1 {
            let x = ps.cur(p::XFADE) as f64 / 1000.0 * smp.rate;
            v.xfade = x.min(v.ls - v.s).min(v.le - v.ls).max(0.0);
        }
        v.pos = v.s;
        let vel_amp = ps.cur(p::VEL_AMP);
        v.gain = db2a(gain_db) * (1.0 - vel_amp + vel_amp * vel * vel);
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
        v.amp.gate_on(&self.amp_t);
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
        for v in self.voices.iter_mut().filter(|v| v.on && !v.fade && v.id == id) {
            if v.gated {
                v.amp.gate_off(&at);
                v.fenv.gate_off(&ft);
            }
        }
    }

    fn all_off(&mut self) {
        self.stack.clear();
        self.ch.clear_held();
        let (at, ft) = (self.amp_t, self.fenv_t);
        for v in self.voices.iter_mut().filter(|v| v.on) {
            v.amp.gate_off(&at);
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
            None => v.key_now - z.root as f64 + tune,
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
        (v.pl, v.pr) = pan_gains((ps.cur(p::PAN) + ex.pan).clamp(-1.0, 1.0));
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
                }
                true
            }
            2 => {
                if v.pos >= v.le {
                    v.pos = 2.0 * v.le - v.pos;
                    v.dir = -1.0;
                } else if v.pos < v.ls {
                    v.pos = 2.0 * v.ls - v.pos;
                    v.dir = 1.0;
                }
                true
            }
            _ => v.pos < v.e,
        }
    }

    fn render(&mut self, i: usize, ol: &mut [f32], or: &mut [f32], from: usize, to: usize) {
        let interp = if self.params.int(p::INTERP) == 0 { Interp::Linear } else { Interp::Sinc };
        let mut mode = Mode::from_index(self.params.int(p::FILTER));
        if self.view.is_some() && self.params.cur(p::CUTOFF) >= CUTOFF_OPEN {
            mode = Mode::Off;
        }
        let res = self.params.cur(p::RES);
        let drive = db2a(self.params.cur(p::DRIVE));
        let (at, ft) = (self.amp_t, self.fenv_t);
        let v = &mut self.voices[i];
        let z = &self.zones[v.zone.min(self.zones.len() - 1)];
        let Some(smp) = z.buf() else {
            v.on = false;
            v.fade = false;
            return;
        };
        for k in from..to {
            let phys = if v.reverse { v.s + v.e - 1.0 - v.pos } else { v.pos };
            let (mut a, mut b) = smp.read(phys, v.ratio, interp);
            if v.xfade > 0.0 && v.pos >= v.le - v.xfade {
                // blend toward the frames before the loop start
                let w = ((v.pos - (v.le - v.xfade)) / v.xfade) as f32;
                let q = v.pos - (v.le - v.ls);
                let qp = if v.reverse { v.s + v.e - 1.0 - q } else { q };
                let (c, d) = smp.read(qp, v.ratio, interp);
                a = a * (1.0 - w) + c * w;
                b = b * (1.0 - w) + d * w;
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
            }
            let gn = env * v.gain * edge * v.xg;
            v.xg += v.xg_step;
            ol[k] += y[0] * gn * v.pl;
            or[k] += y[1] * gn * v.pr;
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
        let rel = self.params.get(p::RELEASE) / 1000.0 * self.sr;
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
        self.params.settle();
        self.reset_channels();
        self.gain_cur = db2a(self.params.cur(p::GAIN));
        self.gain_step = 0.0;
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
