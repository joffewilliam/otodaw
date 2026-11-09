//! Plugins built into the host, for tests that must not depend on installed plugins.
//!
//! - `internal:sine`: a polyphonic sine instrument. Parameter 0 is gain (amplitude = value), 1 is
//!   pitch (normalized 0.5 = no shift, range -12..+12 semitones), 2 is a read-only meter the
//!   plugin sets itself every block (tests plugin-side parameter changes).
//! - `internal:delay`: a stereo effect that delays its input and reports the delay as its
//!   latency (64 samples by default). Parameter 0 sets the delay, 0..1024 samples; set from the
//!   control side, it reports the new latency the way a real plugin does (tests latency changes).
//! - `internal:crash`: a stereo effect that passes its input through and ends its host process
//!   on its 20th processed block (`CRASH_AFTER`), the way a crashing plugin does (tests that a
//!   crash mid-render leaves the rest of the render alone).
//! - `internal:multi`: an instrument with three stereo output buses. A note plays on bus
//!   `key % 3` as a sine, delayed by `MULTI_LATENCY` frames, which it reports as its latency
//!   (tests multi-output plugins and their delay compensation).
//! - `internal:events`: an instrument that shows what reaches it: every event writes one output
//!   sample at its frame, left = kind x 0.01 + id x 0.00005 (id: the key of a note or poly
//!   pressure event, else the event's own id), right = value x 0.1. Silent everywhere else.
//! - `internal:keyed`: an effect with a main input and a stereo aux input. Its output is the aux
//!   input (tests that the side-chain bus receives the key).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use plughost::protocol::*;
use plughost::shm::{ev, Shm, ShmEvent, Transport};

use super::{notify, Backend, HResult, Processor, Setup, Shared};

pub fn load(path: &str, shared: Arc<Shared>) -> HResult<Box<dyn Backend>> {
    match path.strip_prefix("internal:") {
        Some("multi") => {
            let mut p = Internal::new(false, shared);
            p.multi = true;
            Ok(Box::new(p))
        }
        Some("keyed") => {
            let mut p = Internal::new(false, shared);
            p.keyed = true;
            Ok(Box::new(p))
        }
        Some("events") => {
            let mut p = Internal::new(false, shared);
            p.events = true;
            Ok(Box::new(p))
        }
        Some("sine") => Ok(Box::new(Internal::new(false, shared))),
        Some("delay") => Ok(Box::new(Internal::new(true, shared))),
        Some("crash") => {
            let mut p = Internal::new(false, shared);
            p.crash = true;
            Ok(Box::new(p))
        }
        _ => Err(format!("no internal plugin {path}")),
    }
}

pub const DELAY: usize = 64;
/// The latency `internal:multi` reports and plays with.
pub const MULTI_LATENCY: usize = 48;
/// `internal:crash` ends its host on this processed block.
pub const CRASH_AFTER: u32 = 20;
/// Longest delay the test delay can be set to.
pub const MAX_DELAY: usize = 1024;

struct Values {
    gain: AtomicU64,
    pitch: AtomicU64,
    meter: AtomicU64,
    /// The test delay's delay in samples, as a normalized value of 0..MAX_DELAY.
    delay: AtomicU64,
}

impl Values {
    fn get(a: &AtomicU64) -> f64 {
        f64::from_bits(a.load(Ordering::Relaxed))
    }
    fn set(a: &AtomicU64, v: f64) {
        a.store(v.to_bits(), Ordering::Relaxed)
    }
}

struct Internal {
    delay: bool,
    crash: bool,
    multi: bool,
    keyed: bool,
    events: bool,
    values: Arc<Values>,
    shared: Arc<Shared>,
}

impl Internal {
    fn new(delay: bool, shared: Arc<Shared>) -> Internal {
        let d = DELAY as f64 / MAX_DELAY as f64;
        let values = Arc::new(Values { gain: AtomicU64::new(0.5f64.to_bits()), pitch: AtomicU64::new(0.5f64.to_bits()), meter: AtomicU64::new(0), delay: AtomicU64::new(d.to_bits()) });
        Internal { delay, crash: false, multi: false, keyed: false, events: false, values, shared }
    }

    fn slot(&self, id: u32) -> HResult<&AtomicU64> {
        if self.crash || self.multi || self.keyed {
            return Err(format!("no parameter {id}"));
        }
        if self.delay {
            return match id {
                0 => Ok(&self.values.delay),
                _ => Err(format!("no parameter {id}")),
            };
        }
        match id {
            0 => Ok(&self.values.gain),
            1 => Ok(&self.values.pitch),
            2 => Ok(&self.values.meter),
            _ => Err(format!("no parameter {id}")),
        }
    }
}

fn delay_frames(v: f64) -> usize {
    (v.clamp(0.0, 1.0) * MAX_DELAY as f64).round() as usize
}

fn text(delay: bool, id: u32, v: f64) -> String {
    if delay {
        return format!("{} smp", delay_frames(v));
    }
    match id {
        1 => format!("{:+.1} st", v * 24.0 - 12.0),
        _ => format!("{:.0}%", v * 100.0),
    }
}

impl Backend for Internal {
    fn info(&self) -> PluginInfo {
        let stereo = |name: &str| BusInfo { name: name.into(), channels: 2, main: true };
        let aux = |name: &str| BusInfo { name: name.into(), channels: 2, main: false };
        if self.multi {
            return PluginInfo {
                name: "Test Multi".into(),
                vendor: "music-plughost".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                kind: Kind::Instrument,
                class_id: "internal.multi".into(),
                inputs: vec![],
                outputs: vec![stereo("Main"), aux("Aux 1"), aux("Aux 2")],
                has_editor: false,
            };
        }
        if self.keyed {
            return PluginInfo {
                name: "Test Keyed".into(),
                vendor: "music-plughost".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                kind: Kind::Effect,
                class_id: "internal.keyed".into(),
                inputs: vec![stereo("Input"), aux("Key")],
                outputs: vec![stereo("Output")],
                has_editor: false,
            };
        }
        if self.crash {
            return PluginInfo {
                name: "Test Crash".into(),
                vendor: "music-plughost".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                kind: Kind::Effect,
                class_id: "internal.crash".into(),
                inputs: vec![stereo("Input")],
                outputs: vec![stereo("Output")],
                has_editor: false,
            };
        }
        PluginInfo {
            name: if self.delay { "Test Delay".into() } else { "Test Sine".into() },
            vendor: "music-plughost".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            kind: if self.delay { Kind::Effect } else { Kind::Instrument },
            class_id: if self.delay { "internal.delay".into() } else { "internal.sine".into() },
            inputs: if self.delay { vec![stereo("Input")] } else { vec![] },
            outputs: vec![stereo("Output")],
            has_editor: false,
        }
    }

    fn params(&mut self) -> Vec<ParamInfo> {
        if self.crash || self.multi || self.keyed {
            return vec![];
        }
        if self.delay {
            let d = DELAY as f64 / MAX_DELAY as f64;
            return vec![ParamInfo {
                id: 0,
                name: "Delay".into(),
                short_name: "Delay".into(),
                unit: "smp".into(),
                group: String::new(),
                min: 0.0,
                max: MAX_DELAY as f64,
                default: d,
                steps: MAX_DELAY as u32,
                automatable: false,
                read_only: false,
                hidden: false,
                bypass: false,
            }];
        }
        let p = |id: u32, name: &str, default: f64, read_only: bool| ParamInfo {
            id,
            name: name.into(),
            short_name: name.into(),
            unit: if id == 1 { "st".into() } else { "%".into() },
            group: String::new(),
            min: if id == 1 { -12.0 } else { 0.0 },
            max: if id == 1 { 12.0 } else { 1.0 },
            default,
            steps: 0,
            automatable: !read_only,
            read_only,
            hidden: false,
            bypass: false,
        };
        vec![p(0, "Gain", 0.5, false), p(1, "Pitch", 0.5, false), p(2, "Meter", 0.0, true)]
    }

    fn get_param(&mut self, id: u32) -> HResult<(f64, String)> {
        let v = Values::get(self.slot(id)?);
        Ok((v, text(self.delay, id, v)))
    }

    fn set_param(&mut self, id: u32, value: f64) -> HResult<()> {
        if self.delay {
            self.slot(id)?;
            let v = delay_frames(value) as f64 / MAX_DELAY as f64;
            let old = delay_frames(Values::get(&self.values.delay));
            Values::set(&self.values.delay, v);
            let new = delay_frames(v);
            if new != old {
                self.shared.set_latency(new as u32, new as u32);
                notify(Notice::LatencyChanged { inst: self.shared.inst, latency: new as u32 });
            }
            return Ok(());
        }
        if id == 2 {
            return Err("parameter 2 is read-only".into());
        }
        Values::set(self.slot(id)?, value);
        Ok(())
    }

    fn param_text(&mut self, id: u32, value: f64) -> HResult<String> {
        self.slot(id)?;
        Ok(text(self.delay, id, value))
    }

    fn get_state(&mut self) -> HResult<Vec<u8>> {
        let mut s = b"SINE".to_vec();
        s.extend_from_slice(&Values::get(&self.values.gain).to_le_bytes());
        s.extend_from_slice(&Values::get(&self.values.pitch).to_le_bytes());
        Ok(s)
    }

    fn set_state(&mut self, state: &[u8]) -> HResult<()> {
        if state.len() != 20 || &state[..4] != b"SINE" {
            return Err("not a Test Sine state".into());
        }
        Values::set(&self.values.gain, f64::from_le_bytes(state[4..12].try_into().unwrap()));
        Values::set(&self.values.pitch, f64::from_le_bytes(state[12..20].try_into().unwrap()));
        Ok(())
    }

    fn activate(&mut self, setup: &Setup) -> HResult<Box<dyn Processor>> {
        Ok(Box::new(InternalProc {
            delay: self.delay,
            crash: self.crash,
            multi: self.multi,
            keyed: self.keyed,
            events: self.events,
            multi_line: [[0.0; 3]; MULTI_LATENCY],
            multi_flat: {
                let mut flat = [None; 3];
                let mut at = 0;
                for &(bus, channels) in &setup.buses.outputs {
                    if bus < 3 {
                        flat[bus] = Some(at);
                    }
                    at += channels;
                }
                flat
            },
            has_key: setup.buses.inputs.iter().map(|b| b.1).sum::<u32>() >= 4,
            blocks: 0,
            values: self.values.clone(),
            shared: self.shared.clone(),
            sr: setup.sample_rate,
            voices: [Voice::default(); 16],
            bend: [0.0; 16],
            line: vec![[0.0; 2]; MAX_DELAY + 1],
            pos: 0,
        }))
    }

    fn deactivate(&mut self) {}

    fn latency(&mut self) -> (u32, u32) {
        if self.multi {
            return (MULTI_LATENCY as u32, 0);
        }
        if self.delay {
            let d = delay_frames(Values::get(&self.values.delay)) as u32;
            (d, d)
        } else {
            (0, 0)
        }
    }

    fn open_editor(&mut self, _parent: isize, _fit: plughost::protocol::EditorFit) -> HResult<(u32, u32)> {
        Err("this plugin has no editor".into())
    }

    fn fit_editor(&mut self, _fit: plughost::protocol::EditorFit) -> HResult<(u32, u32)> {
        Err("this plugin has no editor".into())
    }

    fn close_editor(&mut self) {}
}

#[derive(Clone, Copy, Default)]
struct Voice {
    key: i16,
    channel: u16,
    id: i32,
    on: bool,
    phase: f64,
    vel: f64,
    /// Note expression tuning, semitones.
    tuning: f64,
}

/// The test sine's pitch bend range in semitones (the usual synth default).
const BEND_RANGE: f64 = 2.0;

struct InternalProc {
    delay: bool,
    crash: bool,
    multi: bool,
    keyed: bool,
    events: bool,
    multi_line: [[f32; 3]; MULTI_LATENCY],
    /// The first flat output channel of each of the `multi` plugin's buses, when the bus is active.
    multi_flat: [Option<u32>; 3],
    /// The aux input of the `keyed` plugin is active.
    has_key: bool,
    blocks: u32,
    values: Arc<Values>,
    shared: Arc<Shared>,
    sr: f64,
    voices: [Voice; 16],
    /// Pitch bend per channel, -1..1.
    bend: [f64; 16],
    line: Vec<[f32; 2]>,
    pos: usize,
}

impl Processor for InternalProc {
    fn process(&mut self, shm: &Shm, frames: usize, events: &[ShmEvent], _t: &Transport) -> bool {
        if plughost::shm::has_reset(events) {
            self.voices = [Voice::default(); 16];
            self.bend = [0.0; 16];
            for x in self.line.iter_mut() {
                *x = [0.0; 2];
            }
            self.multi_line = [[0.0; 3]; MULTI_LATENCY];
            self.pos = 0;
        }
        if self.events {
            let out_l = unsafe { std::slice::from_raw_parts_mut(shm.output_ptr(0), frames) };
            let out_r = unsafe { std::slice::from_raw_parts_mut(shm.output_ptr(1), frames) };
            out_l.fill(0.0);
            out_r.fill(0.0);
            for e in events.iter().filter(|e| e.kind != ev::RESET) {
                let i = (e.offset as usize).min(frames.saturating_sub(1));
                let id = match e.kind {
                    ev::NOTE_ON | ev::NOTE_OFF | ev::POLY_PRESSURE => e.key.max(0) as u32,
                    _ => e.id,
                };
                out_l[i] = e.kind as f32 * 0.01 + id as f32 * 0.00005;
                out_r[i] = (e.value * 0.1) as f32;
            }
            return true;
        }
        if self.keyed {
            for c in 0..2u32 {
                let out = unsafe { std::slice::from_raw_parts_mut(shm.output_ptr(c), frames) };
                if self.has_key {
                    out.copy_from_slice(unsafe { std::slice::from_raw_parts(shm.input_ptr(2 + c), frames) });
                } else {
                    out.fill(0.0);
                }
            }
            return true;
        }
        if self.multi {
            let mut next = 0usize;
            for i in 0..frames {
                while next < events.len() && events[next].offset as usize <= i {
                    let e = events[next];
                    next += 1;
                    match e.kind {
                        ev::NOTE_ON => {
                            if let Some(v) = self.voices.iter_mut().find(|v| !v.on) {
                                *v = Voice { key: e.key, channel: e.channel & 15, id: e.note_id, on: true, phase: 0.0, vel: e.value, tuning: 0.0 };
                            }
                        }
                        ev::NOTE_OFF => {
                            for v in self.voices.iter_mut().filter(|v| v.on && v.key == e.key) {
                                v.on = false;
                            }
                        }
                        _ => {}
                    }
                }
                let mut s = [0f32; 3];
                for v in self.voices.iter_mut().filter(|v| v.on) {
                    let f = 440.0 * 2f64.powf((v.key as f64 - 69.0) / 12.0);
                    s[v.key.rem_euclid(3) as usize] += ((v.phase * std::f64::consts::TAU).sin() * v.vel * 0.1) as f32;
                    v.phase = (v.phase + f / self.sr).fract();
                }
                let out = self.multi_line[self.pos];
                self.multi_line[self.pos] = s;
                self.pos = (self.pos + 1) % MULTI_LATENCY;
                for (b, flat) in self.multi_flat.iter().enumerate() {
                    if let Some(c) = *flat {
                        unsafe {
                            *shm.output_ptr(c).add(i) = out[b];
                            *shm.output_ptr(c + 1).add(i) = out[b];
                        }
                    }
                }
            }
            return true;
        }
        let out_l = unsafe { std::slice::from_raw_parts_mut(shm.output_ptr(0), frames) };
        let out_r = unsafe { std::slice::from_raw_parts_mut(shm.output_ptr(1), frames) };
        if self.crash {
            self.blocks += 1;
            if self.blocks >= CRASH_AFTER {
                std::process::exit(3);
            }
            let in_l = unsafe { std::slice::from_raw_parts(shm.input_ptr(0), frames) };
            let in_r = unsafe { std::slice::from_raw_parts(shm.input_ptr(1), frames) };
            out_l.copy_from_slice(in_l);
            out_r.copy_from_slice(in_r);
            return true;
        }
        if self.delay {
            let in_l = unsafe { std::slice::from_raw_parts(shm.input_ptr(0), frames) };
            let in_r = unsafe { std::slice::from_raw_parts(shm.input_ptr(1), frames) };
            let d = delay_frames(Values::get(&self.values.delay));
            let n = self.line.len();
            for i in 0..frames {
                self.line[self.pos] = [in_l[i], in_r[i]];
                let [dl, dr] = self.line[(self.pos + n - d) % n];
                self.pos = (self.pos + 1) % n;
                out_l[i] = dl;
                out_r[i] = dr;
            }
            return true;
        }
        let mut next = 0usize;
        let mut peak = 0f32;
        for i in 0..frames {
            while next < events.len() && events[next].offset as usize <= i {
                let e = events[next];
                next += 1;
                match e.kind {
                    ev::NOTE_ON => {
                        if let Some(v) = self.voices.iter_mut().find(|v| !v.on) {
                            *v = Voice { key: e.key, channel: e.channel & 15, id: e.note_id, on: true, phase: 0.0, vel: e.value, tuning: 0.0 };
                        }
                    }
                    ev::NOTE_OFF => {
                        for v in self.voices.iter_mut().filter(|v| v.on && v.key == e.key) {
                            v.on = false;
                        }
                    }
                    ev::PARAM => match e.id {
                        0 => Values::set(&self.values.gain, e.value),
                        1 => Values::set(&self.values.pitch, e.value),
                        _ => {}
                    },
                    ev::PITCH_BEND => self.bend[e.channel as usize & 15] = e.value,
                    ev::NOTE_EXPRESSION if e.id == plughost::shm::expr::TUNING => {
                        let hit = |v: &Voice| v.on && if e.note_id >= 0 { v.id == e.note_id } else { v.key == e.key && v.channel == e.channel & 15 };
                        for v in self.voices.iter_mut().filter(|v| hit(v)) {
                            v.tuning = e.value;
                        }
                    }
                    _ => {}
                }
            }
            let gain = Values::get(&self.values.gain);
            let shift = Values::get(&self.values.pitch) * 24.0 - 12.0;
            let mut s = 0f64;
            for v in self.voices.iter_mut().filter(|v| v.on) {
                let st = v.key as f64 - 69.0 + shift + self.bend[v.channel as usize & 15] * BEND_RANGE + v.tuning;
                let f = 440.0 * 2f64.powf(st / 12.0);
                s += (v.phase * std::f64::consts::TAU).sin() * v.vel * gain;
                v.phase = (v.phase + f / self.sr).fract();
            }
            out_l[i] = s as f32;
            out_r[i] = s as f32;
            peak = peak.max((s as f32).abs());
        }
        let m = peak.min(1.0) as f64;
        if (m - Values::get(&self.values.meter)).abs() > 1e-6 {
            Values::set(&self.values.meter, m);
            self.shared.report_rt(shm, 2, 0, m);
        }
        true
    }
}
