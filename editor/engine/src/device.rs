//! The `Device` trait: what every instrument and effect in the graph implements, built-in or a
//! plugin from the plugin host (wave 2 writes that adapter).
//!
//! Threads: `info`, `params`, `prepare`, `save_state` and `load_state` run off the audio thread,
//! before the device enters a graph (or after it leaves). `process`, `reset` and `param` run on
//! an audio thread and must not allocate, lock or do I/O. A device moves between threads, so it
//! must be `Send`.
//!
//! Values: parameters use plain values in their own range and unit (Hz, dB, ms), not 0..1. A
//! plugin adapter converts to and from the plugin's own scale.

use crate::time::Transport;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    /// Takes note events, makes sound; its audio input is silent.
    Instrument,
    /// Changes the audio that passes through it.
    Effect,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeviceInfo {
    pub name: String,
    pub kind: DeviceKind,
    /// Takes a second stereo input (a sidechain key).
    pub sidechain: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParamInfo {
    pub id: u32,
    pub name: String,
    pub unit: &'static str,
    pub min: f64,
    pub max: f64,
    pub default: f64,
    /// Some(n): only whole steps (n values from min to max); a switch has 2.
    pub steps: Option<u32>,
}

impl ParamInfo {
    pub fn new(id: u32, name: &str, unit: &'static str, min: f64, max: f64, default: f64) -> ParamInfo {
        ParamInfo { id, name: name.to_string(), unit, min, max, default, steps: None }
    }
    pub fn stepped(mut self, steps: u32) -> ParamInfo {
        self.steps = Some(steps);
        self
    }
    pub fn clamp(&self, v: f64) -> f64 {
        let v = v.clamp(self.min, self.max);
        match self.steps {
            Some(n) if n > 1 => {
                let step = (self.max - self.min) / (n - 1) as f64;
                self.min + ((v - self.min) / step).round() * step
            }
            _ => v,
        }
    }
}

/// How long a device keeps sounding after its input goes silent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tail {
    None,
    Frames(u64),
    Infinite,
}

/// Per-note expressions (the CLAP note expression set; MPE devices send the same through
/// per-channel pitch bend, CC 74 and pressure). Each one applies to one sounding note.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Expression {
    /// Semitones added to the note's pitch, -120..120. 0 leaves it alone.
    Tuning,
    /// Gain on the note, 0..4 (linear). 1 leaves it alone.
    Volume,
    /// Pan of the note, -1 (left)..1 (right). 0 leaves it alone.
    Pan,
    /// Timbre or brightness, 0..1 (MPE "slide", CC 74).
    Brightness,
    /// Vibrato depth, 0..1.
    Vibrato,
    /// Expression, 0..1 (like CC 11, for one note).
    Expression,
}

impl Expression {
    pub const ALL: [Expression; 6] = [Expression::Tuning, Expression::Volume, Expression::Pan, Expression::Brightness, Expression::Vibrato, Expression::Expression];
    /// Valid range of the value.
    pub fn range(self) -> (f32, f32) {
        match self {
            Expression::Tuning => (-120.0, 120.0),
            Expression::Volume => (0.0, 4.0),
            Expression::Pan => (-1.0, 1.0),
            _ => (0.0, 1.0),
        }
    }
    /// The value that leaves the note as it is.
    pub fn neutral(self) -> f32 {
        match self {
            Expression::Volume => 1.0,
            _ => 0.0,
        }
    }
    pub fn index(self) -> usize {
        self as usize
    }
}

/// MIDI controller numbers with a set meaning for the built-in instruments.
/// The largest `Event::ClipBend`, semitones either way.
pub const CLIP_BEND_MAX: f32 = 96.0;

pub mod cc {
    pub const MOD_WHEEL: u8 = 1;
    pub const VOLUME: u8 = 7;
    pub const EXPRESSION: u8 = 11;
    pub const SUSTAIN: u8 = 64;
    /// Timbre (MPE "slide").
    pub const BRIGHTNESS: u8 = 74;
    pub const ALL_SOUND_OFF: u8 = 120;
    pub const ALL_NOTES_OFF: u8 = 123;
}

/// An event at a frame offset inside the block. Events come sorted by offset; at one offset the
/// order is: all notes off, note offs, set values, channel controls (pitch bend, CC, channel
/// pressure), note ons, then per-note events (poly pressure, note expressions). So a bend sent
/// with a note-on is in place before the note starts, and a note's expression reaches it after
/// it starts.
///
/// Channels are 0..15. Note ids name a note from its on to its off.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    /// `id` names the note until its off (unique among sounding notes on this device).
    NoteOn { offset: u32, key: u8, velocity: f32, channel: u8, id: u32 },
    /// `velocity` (0..1) is the release velocity; 0 when the note has none.
    NoteOff { offset: u32, key: u8, channel: u8, id: u32, velocity: f32 },
    /// Release every sounding note (transport jump, stop, or a new graph).
    AllNotesOff { offset: u32 },
    /// A set value from the UI or the agent (not automation). The device smooths it.
    Param { offset: u32, id: u32, value: f64 },
    /// Pitch bend of a whole channel, -1..1. The device's bend range turns it into semitones.
    PitchBend { offset: u32, channel: u8, value: f32 },
    /// A note clip's pitch bend of a whole channel in semitones (-96..96), whatever the device's
    /// own bend range is. The built-in synth and sampler add it to the pitch; a hosted plugin
    /// ignores it (the clip reaches a plugin as `PitchBend` at the clip's bend range).
    ClipBend { offset: u32, channel: u8, semis: f32 },
    /// A MIDI controller (0..127) on a channel, 0..1. See `cc` for the ones with a set meaning.
    Cc { offset: u32, channel: u8, cc: u8, value: f32 },
    /// Channel pressure (aftertouch), 0..1.
    ChannelPressure { offset: u32, channel: u8, value: f32 },
    /// Pressure on one sounding note (polyphonic aftertouch), 0..1.
    PolyPressure { offset: u32, key: u8, channel: u8, id: u32, value: f32 },
    /// An expression of one sounding note; `value` is in `kind.range()`.
    NoteExpression { offset: u32, key: u8, channel: u8, id: u32, kind: Expression, value: f32 },
}

impl Event {
    pub fn offset(&self) -> u32 {
        match *self {
            Event::NoteOn { offset, .. }
            | Event::NoteOff { offset, .. }
            | Event::AllNotesOff { offset }
            | Event::Param { offset, .. }
            | Event::PitchBend { offset, .. }
            | Event::ClipBend { offset, .. }
            | Event::Cc { offset, .. }
            | Event::ChannelPressure { offset, .. }
            | Event::PolyPressure { offset, .. }
            | Event::NoteExpression { offset, .. } => offset,
        }
    }
    /// The same event at another offset.
    pub fn at(mut self, at: u32) -> Event {
        match &mut self {
            Event::NoteOn { offset, .. }
            | Event::NoteOff { offset, .. }
            | Event::AllNotesOff { offset }
            | Event::Param { offset, .. }
            | Event::PitchBend { offset, .. }
            | Event::ClipBend { offset, .. }
            | Event::Cc { offset, .. }
            | Event::ChannelPressure { offset, .. }
            | Event::PolyPressure { offset, .. }
            | Event::NoteExpression { offset, .. } => *offset = at,
        }
        self
    }
    /// Sort rank at one offset (see the order above).
    pub fn rank(&self) -> u8 {
        match self {
            Event::AllNotesOff { .. } => 0,
            Event::NoteOff { .. } => 1,
            Event::Param { .. } => 2,
            Event::PitchBend { .. } | Event::ClipBend { .. } | Event::Cc { .. } | Event::ChannelPressure { .. } => 3,
            Event::NoteOn { .. } => 4,
            Event::PolyPressure { .. } | Event::NoteExpression { .. } => 5,
        }
    }
    /// Values clamped to their ranges and channels to 0..15; NaN becomes the neutral value.
    pub fn sanitized(self) -> Event {
        let unit = |v: f32| if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
        match self {
            Event::PitchBend { offset, channel, value } => Event::PitchBend { offset, channel: channel & 15, value: if value.is_nan() { 0.0 } else { value.clamp(-1.0, 1.0) } },
            Event::ClipBend { offset, channel, semis } => Event::ClipBend { offset, channel: channel & 15, semis: if semis.is_nan() { 0.0 } else { semis.clamp(-CLIP_BEND_MAX, CLIP_BEND_MAX) } },
            Event::Cc { offset, channel, cc, value } => Event::Cc { offset, channel: channel & 15, cc: cc & 127, value: unit(value) },
            Event::ChannelPressure { offset, channel, value } => Event::ChannelPressure { offset, channel: channel & 15, value: unit(value) },
            Event::PolyPressure { offset, key, channel, id, value } => Event::PolyPressure { offset, key: key & 127, channel: channel & 15, id, value: unit(value) },
            Event::NoteExpression { offset, key, channel, id, kind, value } => {
                let (lo, hi) = kind.range();
                let value = if value.is_nan() { kind.neutral() } else { value.clamp(lo, hi) };
                Event::NoteExpression { offset, key: key & 127, channel: channel & 15, id, kind, value }
            }
            e => e,
        }
    }
}

/// Sample-accurate automation of one parameter in this block: one value a frame. While a lane is
/// present it overrides `Event::Param` for that parameter.
#[derive(Clone, Copy, Debug)]
pub struct ParamLane<'a> {
    pub id: u32,
    pub values: &'a [f32],
}

/// Everything `process` gets for one block.
pub struct ProcessCtx<'a> {
    pub frames: usize,
    /// Stereo input (`frames` long). Silence for an instrument.
    pub input: [&'a [f32]; 2],
    /// Stereo output (`frames` long), to be written in full.
    pub output: [&'a mut [f32]; 2],
    /// The sidechain key, aligned by delay compensation, when the device takes one and the graph
    /// connects one.
    pub sidechain: Option<[&'a [f32]; 2]>,
    pub events: &'a [Event],
    pub automation: &'a [ParamLane<'a>],
    pub transport: &'a Transport,
}

impl<'a> ProcessCtx<'a> {
    pub fn lane(&self, id: u32) -> Option<&'a [f32]> {
        self.automation.iter().find(|l| l.id == id).map(|l| l.values)
    }
}

pub trait Device: Send {
    /// Name, kind and inputs. Off the audio thread.
    fn info(&self) -> DeviceInfo;
    /// The parameters, in a fixed order with stable ids. Off the audio thread.
    fn params(&self) -> Vec<ParamInfo>;
    /// Allocate for this rate and largest block. Off the audio thread, before the first process.
    fn prepare(&mut self, sample_rate: f64, max_block: usize);
    /// Frames from input to output (plugin delay compensation). Read when a graph is built; a
    /// device whose latency changes needs a new graph.
    fn latency(&self) -> u32 {
        0
    }
    fn tail(&self) -> Tail {
        Tail::None
    }
    /// Process one block. Audio thread: no allocation, locks or I/O.
    fn process(&mut self, ctx: ProcessCtx<'_>);
    /// Clear sound state (voices, delay lines), keep parameters. Audio thread.
    fn reset(&mut self);
    /// Current plain value of a parameter. Audio thread safe.
    fn param(&self, id: u32) -> f64;
    /// Set a parameter at once, without smoothing. Off the audio thread (before the device
    /// enters a graph).
    fn set_param(&mut self, id: u32, value: f64);
    /// The whole state (parameters and any data), for the song file. Off the audio thread.
    fn save_state(&self) -> Vec<u8>;
    fn load_state(&mut self, data: &[u8]) -> Result<(), String>;
    /// Numbers the device publishes for the editor to draw (the spectrum analyser's bands): a row
    /// of atomics, as the meters are, written on the audio thread and read by the page. None for
    /// a device that has nothing to show. Off the audio thread; the row lives as long as the device.
    fn tap(&self) -> Option<std::sync::Arc<[std::sync::atomic::AtomicU32]>> {
        None
    }
    /// How many extra stereo outputs the device has after `prepare` (a multi-output plugin's
    /// other buses). Off the audio thread.
    fn extra_outputs(&self) -> usize {
        0
    }
    /// Copy extra output `bus` of the last `process` into `out`. Called on the audio thread right
    /// after `process`; must not allocate. The default is silence.
    fn extra_output(&mut self, _bus: usize, out: [&mut [f32]; 2]) {
        let [l, r] = out;
        l.fill(0.0);
        r.fill(0.0);
    }
}

/// Save and load helpers for devices whose whole state is their parameter values: a short header
/// and (id, value) pairs, little-endian.
pub fn save_params(tag: &[u8; 4], d: &dyn Device) -> Vec<u8> {
    let ps = d.params();
    let mut out = Vec::with_capacity(8 + ps.len() * 12);
    out.extend_from_slice(tag);
    out.extend_from_slice(&(ps.len() as u32).to_le_bytes());
    for p in ps {
        out.extend_from_slice(&p.id.to_le_bytes());
        out.extend_from_slice(&d.param(p.id).to_le_bytes());
    }
    out
}

pub fn load_params(tag: &[u8; 4], d: &mut dyn Device, data: &[u8]) -> Result<(), String> {
    if data.len() < 8 || &data[..4] != tag {
        return Err(format!("not a {} state", String::from_utf8_lossy(tag)));
    }
    let n = u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
    if data.len() != 8 + n * 12 {
        return Err("state has the wrong length".into());
    }
    let ps = d.params();
    for k in 0..n {
        let o = 8 + k * 12;
        let id = u32::from_le_bytes(data[o..o + 4].try_into().unwrap());
        let v = f64::from_le_bytes(data[o + 4..o + 12].try_into().unwrap());
        let p = ps.iter().find(|p| p.id == id).ok_or_else(|| format!("state names parameter {id}, which this device lacks"))?;
        d.set_param(id, p.clamp(v));
    }
    Ok(())
}
