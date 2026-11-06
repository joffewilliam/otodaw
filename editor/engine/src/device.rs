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

/// An event at a frame offset inside the block. Events come sorted by offset; at one offset, note
/// offs come before note ons.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    /// `id` names the note until its off (unique among sounding notes on this device).
    NoteOn { offset: u32, key: u8, velocity: f32, channel: u8, id: u32 },
    NoteOff { offset: u32, key: u8, channel: u8, id: u32 },
    /// Release every sounding note (transport jump, stop, or a new graph).
    AllNotesOff { offset: u32 },
    /// A set value from the UI or the agent (not automation). The device smooths it.
    Param { offset: u32, id: u32, value: f64 },
}

impl Event {
    pub fn offset(&self) -> u32 {
        match *self {
            Event::NoteOn { offset, .. } | Event::NoteOff { offset, .. } | Event::AllNotesOff { offset } | Event::Param { offset, .. } => offset,
        }
    }
    /// Sort rank at one offset: offs first.
    pub(crate) fn rank(&self) -> u8 {
        match self {
            Event::AllNotesOff { .. } => 0,
            Event::NoteOff { .. } => 1,
            Event::Param { .. } => 2,
            Event::NoteOn { .. } => 3,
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
