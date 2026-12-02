//! MIDI in the app (docs/recording.md, "In the app"): the input port, live thru to the armed
//! track's instrument, recording takes into note clips, MIDI learn and MIDI file import. The
//! `recording` crate parses and time-stamps the messages and builds the takes; this module ties
//! them to the live player and to the song commands.
//!
//! - `open_port` opens a port by name. The port's callback (`recording::midi::MidiSink`) queues
//!   each message without allocating; `MidiController::poll` (every 2 ms on a thread of its own in
//!   the app) takes them from the queue.
//! - Thru: each message for the armed track becomes an engine event for the track's instrument
//!   (`Live::send`). It plays at the start of the next engine block.
//! - Recording: the MIDI clock ticks in the output callback (`HookControl::set_midi`), so the
//!   messages land on the timeline as the player heard it. A session ends in `Event::Finished`;
//!   `take_lines` writes one `clip ... notes` command per take, so a take is one undo step.
//!   Quantize is off: notes keep their time to 1/48 beat, the finest place the note text holds.
//! - Learn: a controller drives a track's volume or a built-in instrument value. The move plays
//!   at once (`Event::Moved`) and goes into the song when the knob rests (`Event::Commit`).
//!   Bindings name the track and the control, so they survive a restart; soft takeover is on.
//! - `import_mid` reads a Standard MIDI File (format 0 or 1) into notes on the song's beats.

use crate::recording::{HookItem, Tempo};
use ::engine::{DeviceId, Engine, Event as EngineEvent};
use music_model::layer::Link;
use music_model::roll::{self, Key, Note as RollNote, TICKS_PER_BEAT};
use recording::learn::{Binding, MidiLearn};
use recording::midi::{list_input_ports, MidiEvent, MidiInput, MidiMessage, MidiStats, CC_ALL_NOTES_OFF, CC_ALL_SOUND_OFF};
use recording::{sync_channel, LatencyState, MidiClock, MidiRecorder, MidiRecorderEvent, MidiTake, RecordPlan};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Messages each queue holds.
const QUEUE: usize = 4096;
/// A learned control goes into the song once the knob has rested this long.
pub const REST: Duration = Duration::from_millis(400);
const FIRST_NOTE_ID: u32 = 0x5000_0000;

// ------------------------------------------------------------------ the port

/// The MIDI input ports, by name.
pub fn ports() -> Result<Vec<String>, String> {
    Ok(list_input_ports().map_err(|e| format!("The MIDI inputs can't be listed: {e}"))?.into_iter().map(|p| p.name).collect())
}

enum Source {
    Port(MidiInput),
    /// A test's queue (`recording::midi::midi_queues`).
    Queue(rtrb::Consumer<MidiEvent>),
}

/// An open port, or a test's queue.
pub struct MidiParts {
    pub name: String,
    pub stats: Arc<MidiStats>,
    source: Source,
}

impl MidiParts {
    /// A simulated port: messages pushed into `events` by `recording::midi::MidiSink`.
    pub fn simulated(name: &str, events: rtrb::Consumer<MidiEvent>, stats: Arc<MidiStats>) -> MidiParts {
        MidiParts { name: name.to_string(), stats, source: Source::Queue(events) }
    }

    fn events(&mut self) -> &mut rtrb::Consumer<MidiEvent> {
        match &mut self.source {
            Source::Port(p) => &mut p.events,
            Source::Queue(q) => q,
        }
    }
}

/// Open the port with this name (exactly, else the first whose name contains it).
pub fn open_port(name: &str) -> Result<MidiParts, String> {
    let list = list_input_ports().map_err(|e| format!("The MIDI inputs can't be listed: {e}"))?;
    let want = name.to_lowercase();
    let hit = list
        .iter()
        .find(|p| p.name == name)
        .or_else(|| list.iter().find(|p| p.name.to_lowercase().contains(&want)))
        .ok_or_else(|| format!("{name} is not connected."))?;
    let input = MidiInput::open(hit.index, 0, QUEUE).map_err(|e| format!("{name} didn't open: {e}"))?;
    Ok(MidiParts { name: input.name.clone(), stats: input.stats.clone(), source: Source::Port(input) })
}

// ------------------------------------------------------------------ the player side

/// What the controller needs from the live player.
pub trait Live {
    /// The instrument device a track plays now (None: it has none, or isn't in the graph).
    fn instrument(&self, track: &str) -> Option<DeviceId>;
    /// The instruments a layer track plays, with the range each takes (empty: not a layer).
    fn layer_targets(&self, _track: &str) -> Vec<(DeviceId, Link)> {
        vec![]
    }
    fn send(&self, device: DeviceId, event: EngineEvent);
    fn position(&self) -> i64;
    fn playing(&self) -> bool;
}

impl Live for crate::playback::Player {
    fn instrument(&self, track: &str) -> Option<DeviceId> {
        self.instrument_device(track)
    }
    fn layer_targets(&self, track: &str) -> Vec<(DeviceId, Link)> {
        self.layer_devices(track)
    }
    fn send(&self, device: DeviceId, event: EngineEvent) {
        self.send_event(device, event)
    }
    fn position(&self) -> i64 {
        self.eng.position.load(std::sync::atomic::Ordering::Relaxed)
    }
    fn playing(&self) -> bool {
        self.eng.playing.load(std::sync::atomic::Ordering::Relaxed)
    }
}

// ------------------------------------------------------------------ learn

/// What a learned controller moves.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub track: String,
    /// "volume", or the name of a built-in instrument value.
    pub control: String,
    /// The instrument value's id (0 for volume).
    #[serde(default)]
    pub param: u32,
    pub min: f64,
    pub max: f64,
    /// An effect in the chain (`"2"`, its place) or `"instrument"` (a hosted plugin): `control`
    /// is then the parameter's name or id, as `automate` takes it. None: the track's own volume
    /// and pan, or a built-in instrument's value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fx: Option<String>,
}

impl Target {
    pub fn is_volume(&self) -> bool {
        self.fx.is_none() && self.control == "volume"
    }

    pub fn is_pan(&self) -> bool {
        self.fx.is_none() && self.control == "pan"
    }

    /// The song command that sets it.
    pub fn line(&self, value: f64) -> String {
        let track = crate::daw::quote(&self.track);
        if self.is_volume() {
            format!("track set {track} vol={}", num(value))
        } else if self.is_pan() {
            format!("track set {track} pan={}", num(value))
        } else {
            let place = self.fx.as_deref().unwrap_or("instrument");
            format!("fx {track} set {place} {}={}", word(&self.control), num(value))
        }
    }
}

/// The pan range a pan binding sweeps.
pub const PAN_RANGE: (f64, f64) = (-1.0, 1.0);

/// The volume range a fader binding sweeps, in dB.
pub const VOLUME_RANGE: (f64, f64) = (-60.0, 6.0);

/// One saved binding: the controller and what it moves.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mapping {
    #[serde(default)]
    pub port: String,
    /// 1 to 16; 0 for any channel.
    #[serde(default)]
    pub channel: u8,
    pub controller: u8,
    #[serde(flatten)]
    pub target: Target,
    #[serde(default = "yes")]
    pub pickup: bool,
}

fn yes() -> bool {
    true
}

/// `midi.toml` beside the settings file: the input port and the learned controls.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MidiFile {
    #[serde(default = "version")]
    pub version: u32,
    /// The input port's name (None: no MIDI input).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    #[serde(default, rename = "mapping")]
    pub mappings: Vec<Mapping>,
}

fn version() -> u32 {
    1
}

impl MidiFile {
    pub fn path() -> PathBuf {
        crate::settings::settings_file().with_file_name("midi.toml")
    }

    /// The file, or the defaults when there is none. A file that doesn't read says why.
    pub fn load(path: &Path) -> Result<MidiFile, String> {
        match std::fs::read_to_string(path) {
            Ok(t) => toml::from_str(&t).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(MidiFile { version: 1, ..MidiFile::default() }),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// Write it whole (a temp file, then a rename).
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = toml::to_string_pretty(&MidiFile { version: 1, ..self.clone() }).map_err(|e| e.to_string())?;
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// The learned controls: `recording::MidiLearn` with soft takeover, on targets by name. The
/// learn's device id is the target's place in `targets`, plus 1.
struct Learn {
    learn: MidiLearn,
    targets: Vec<Target>,
    waiting: Option<Target>,
    /// Moved values not yet in the song: target index, value, when.
    unsaved: Vec<(usize, f64, Instant)>,
}

impl Learn {
    fn new() -> Learn {
        Learn { learn: MidiLearn::new(), targets: vec![], waiting: None, unsaved: vec![] }
    }

    fn target_id(&mut self, t: &Target) -> u64 {
        match self.targets.iter().position(|x| x == t) {
            Some(i) => i as u64 + 1,
            None => {
                self.targets.push(t.clone());
                self.targets.len() as u64
            }
        }
    }

    fn set(&mut self, maps: &[Mapping]) {
        self.learn.clear();
        self.targets.clear();
        for m in maps {
            let device = self.target_id(&m.target);
            let _ = self.learn.add(Binding { port: m.port.clone(), channel: m.channel, controller: m.controller, device, param: m.target.param, min: m.target.min, max: m.target.max, invert: false, pickup: m.pickup });
        }
    }

    fn mappings(&self) -> Vec<Mapping> {
        self.learn
            .bindings()
            .iter()
            .filter_map(|b| {
                let t = self.targets.get((b.device as usize).checked_sub(1)?)?;
                Some(Mapping { port: b.port.clone(), channel: b.channel, controller: b.controller, target: t.clone(), pickup: b.pickup })
            })
            .collect()
    }
}

// ------------------------------------------------------------------ the controller

/// What to record. Frames are on the audible timeline (bar 1 starts at 0).
#[derive(Clone, Debug)]
pub struct Request {
    pub track: String,
    pub tempo: Tempo,
    pub play_from: i64,
    pub punch: Option<(i64, i64)>,
    pub loop_range: Option<(i64, i64)>,
    pub count_in_bars: u32,
    pub metronome: Option<DeviceId>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A take of a loop pass is complete.
    TakeDone { pass: u32, notes: usize },
    /// The session ended; add these takes to the song (`take_lines`).
    Finished { track: String, takes: Vec<MidiTake> },
    /// The port went away. A take in progress ended there.
    PortLost(String),
    /// A controller is bound now (save the mappings).
    Learned(Mapping),
    /// A learned control moved: play it now.
    Moved { target: Target, value: f64 },
    /// A learned control rested: put the value in the song.
    Commit { target: Target, value: f64 },
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Status {
    pub input: Option<String>,
    pub thru: Option<String>,
    pub recording: bool,
    pub track: String,
    pub takes: usize,
    /// Notes in the take so far are not known until it ends; this counts messages received.
    pub received: u64,
    pub learning: Option<Target>,
    pub mappings: Vec<Mapping>,
}

struct Session {
    track: String,
    takes: Vec<MidiTake>,
    seen_playing: bool,
    stop_at: Option<i64>,
}

pub struct MidiController {
    port: Option<MidiParts>,
    latency: Arc<LatencyState>,
    rec: MidiRecorder,
    rec_tx: rtrb::Producer<MidiEvent>,
    rec_rx: rtrb::Consumer<MidiEvent>,
    /// The armed track, and the device thru last played on it.
    thru: Option<String>,
    /// The instruments thru plays: the armed track's own, or a layer track's children with
    /// their ranges.
    thru_dev: Vec<(DeviceId, Option<Link>)>,
    /// Notes sounding through thru: channel, key, note id.
    held: Vec<(u8, u8, u32)>,
    next_id: u32,
    session: Option<Session>,
    learn: Learn,
}

impl MidiController {
    /// A controller and the MIDI clock for the output callback (`HookControl::set_midi`).
    pub fn new(rate: u32, engine_block: usize) -> (MidiController, HookItem) {
        let latency = LatencyState::new(rate as f64);
        // the MIDI clock needs no input stream: its received count stays 0
        let (sync, reader) = sync_channel(Arc::new(AtomicU64::new(0)), 1 << 14, engine_block);
        let rec = MidiRecorder::new(MidiClock::new(reader, rate), latency.clone(), Tempo::constant(rate as f64, 120.0));
        let (rec_tx, rec_rx) = rtrb::RingBuffer::new(QUEUE * 4);
        let c = MidiController { port: None, latency: latency.clone(), rec, rec_tx, rec_rx, thru: None, thru_dev: vec![], held: vec![], next_id: FIRST_NOTE_ID, session: None, learn: Learn::new() };
        (c, HookItem { sync, latency })
    }

    /// The latency state of the MIDI clock (the manual offset moves notes earlier).
    pub fn latency(&self) -> Arc<LatencyState> {
        self.latency.clone()
    }

    /// Use this port from now on (None closes it). A take in progress ends first.
    pub fn attach(&mut self, live: &dyn Live, parts: Option<MidiParts>) {
        self.release(live);
        self.port = parts;
    }

    pub fn port_name(&self) -> Option<String> {
        self.port.as_ref().map(|p| p.name.clone())
    }

    /// Play the controller through this track's instrument (None: thru off).
    pub fn arm(&mut self, live: &dyn Live, track: Option<String>) {
        if self.thru != track {
            self.release(live);
            self.thru = track;
        }
    }

    pub fn armed(&self) -> Option<&str> {
        self.thru.as_deref()
    }

    pub fn recording(&self) -> bool {
        self.session.is_some()
    }

    /// Release every note thru is playing.
    fn release(&mut self, live: &dyn Live) {
        for (d, _) in std::mem::take(&mut self.thru_dev) {
            for &(channel, key, id) in &self.held {
                live.send(d, EngineEvent::NoteOff { offset: 0, key, channel, id, velocity: 0.0 });
            }
            for ch in 0..16 {
                live.send(d, EngineEvent::Cc { offset: 0, channel: ch, cc: ::engine::device::cc::SUSTAIN, value: 0.0 });
                live.send(d, EngineEvent::PitchBend { offset: 0, channel: ch, value: 0.0 });
            }
        }
        self.held.clear();
    }

    /// Seek to the count-in, arm and play. The track must play an instrument.
    pub fn start(&mut self, eng: &mut Engine, req: Request) -> Result<(), String> {
        if self.session.is_some() {
            return Err("Already recording.".into());
        }
        if self.port.is_none() {
            return Err("Pick a MIDI input first.".into());
        }
        let plan = RecordPlan::from_frames(&req.tempo, req.play_from, req.punch, req.loop_range, req.count_in_bars, Path::new(""), "midi");
        self.rec.set_tempo(req.tempo.clone());
        while self.rec_rx.pop().is_ok() {}
        if let Some(m) = req.metronome {
            eng.set_param(m, recording::metronome::PARAM_COUNT_IN_END, plan.play_from as f64);
        }
        eng.set_loop(plan.loop_range);
        eng.seek(plan.transport_start);
        self.rec.arm(&plan);
        eng.play();
        self.session = Some(Session { track: req.track, takes: vec![], seen_playing: false, stop_at: None });
        Ok(())
    }

    /// Stop the transport; the takes go to the song at the next `poll`.
    pub fn stop(&mut self, eng: &mut Engine) {
        if let Some(s) = self.session.as_mut() {
            s.stop_at = Some(eng.position());
            eng.stop();
        }
    }

    /// Stop and keep nothing.
    pub fn cancel(&mut self, eng: &mut Engine) {
        if self.session.take().is_some() {
            let end = eng.position();
            eng.stop();
            let _ = self.rec.finish(&mut self.rec_rx, end);
        }
    }

    /// Wait for the next controller and bind it to `target`.
    pub fn learn(&mut self, target: Target) {
        let device = self.learn.target_id(&target);
        self.learn.learn.learn(DeviceId(device), target.param, target.min, target.max);
        self.learn.waiting = Some(target);
    }

    pub fn cancel_learn(&mut self) {
        self.learn.learn.cancel_learn();
        self.learn.waiting = None;
    }

    pub fn set_mappings(&mut self, maps: &[Mapping]) {
        self.learn.set(maps);
    }

    pub fn mappings(&self) -> Vec<Mapping> {
        self.learn.mappings()
    }

    /// Forget the mapping at `index` of `mappings`.
    pub fn forget(&mut self, index: usize) {
        let mut m = self.mappings();
        if index < m.len() {
            m.remove(index);
            self.learn.set(&m);
        }
    }

    /// The song or the screen set a learned value: its knob picks it up again (soft takeover).
    pub fn value_set(&mut self, target: &Target, value: f64) {
        if let Some(i) = self.learn.targets.iter().position(|t| t == target) {
            self.learn.learn.note_param_set(DeviceId(i as u64 + 1), target.param, value);
        }
    }

    /// Take the port's messages: thru, learn and recording. Call every few milliseconds.
    /// `ports`: the connected port names when the caller listed them (about once a second); a
    /// port missing from it is gone. `value` gives a learned target's value now, for the
    /// takeover.
    pub fn poll(&mut self, now: Instant, live: &dyn Live, ports: Option<&[String]>, value: &dyn Fn(&Target) -> Option<f64>) -> Vec<Event> {
        let mut out = vec![];
        if let (Some(list), Some(p)) = (ports, self.port.as_ref()) {
            if !list.iter().any(|n| *n == p.name) {
                let name = p.name.clone();
                self.drain(now, live, value, &mut out);
                self.release(live);
                self.port = None;
                if let Some(s) = self.session.as_mut() {
                    s.stop_at.get_or_insert(live.position());
                }
                out.push(Event::PortLost(format!("{name} was disconnected.")));
            }
        }
        self.drain(now, live, value, &mut out);
        // learned values that rested go into the song
        let rested: Vec<(usize, f64)> = self.learn.unsaved.iter().filter(|(_, _, at)| now.duration_since(*at) >= REST).map(|(i, v, _)| (*i, *v)).collect();
        self.learn.unsaved.retain(|(_, _, at)| now.duration_since(*at) < REST);
        for (i, v) in rested {
            if let Some(t) = self.learn.targets.get(i) {
                out.push(Event::Commit { target: t.clone(), value: v });
            }
        }
        let Some(s) = self.session.as_mut() else { return out };
        let playing = live.playing();
        s.seen_playing |= playing;
        // stopped from elsewhere (the transport bar, the port going away)
        if s.stop_at.is_none() && s.seen_playing && !playing {
            s.stop_at = Some(live.position());
        }
        let mut events = self.rec.poll(&mut self.rec_rx);
        if let Some(end) = s.stop_at {
            events.extend(self.rec.finish(&mut self.rec_rx, end));
        }
        for e in events {
            if let MidiRecorderEvent::TakeFinished(t) = e {
                out.push(Event::TakeDone { pass: t.pass, notes: t.clip.notes.len() });
                s.takes.push(t);
            }
        }
        if s.stop_at.is_some() {
            let s = self.session.take().unwrap();
            let mut takes = s.takes;
            takes.sort_by_key(|t| (t.pass, t.id));
            for t in &takes {
                self.rec.remove_take(t.id);
            }
            out.push(Event::Finished { track: s.track, takes });
        }
        out
    }

    fn drain(&mut self, now: Instant, live: &dyn Live, value: &dyn Fn(&Target) -> Option<f64>, out: &mut Vec<Event>) {
        if self.port.is_none() {
            return;
        }
        let dev: Vec<(DeviceId, Option<Link>)> = match self.thru.as_deref() {
            None => vec![],
            Some(t) => match live.instrument(t) {
                Some(d) => vec![(d, None)],
                None => live.layer_targets(t).into_iter().map(|(d, l)| (d, Some(l))).collect(),
            },
        };
        if dev != self.thru_dev {
            // the track's instrument changed (or thru moved): its notes stop on the old one
            for (old, _) in &self.thru_dev {
                for &(channel, key, id) in &self.held {
                    live.send(*old, EngineEvent::NoteOff { offset: 0, key, channel, id, velocity: 0.0 });
                }
            }
            self.held.clear();
            self.thru_dev = dev;
        }
        let p = self.port.as_mut().unwrap();
        let port_name = p.name.clone();
        let mut batch = vec![];
        let q = p.events();
        while let Ok(e) = q.pop() {
            batch.push(e);
        }
        for e in batch {
            if self.session.is_some() {
                let _ = self.rec_tx.push(e);
            }
            if let MidiMessage::ControlChange { .. } = e.message {
                let Learn { learn, targets, waiting, unsaved } = &mut self.learn;
                let h = learn.handle(&port_name, &e.message, &mut |d, _| targets.get((d.0 as usize).checked_sub(1)?).and_then(value));
                if let Some(b) = h.learned {
                    *waiting = None;
                    if let Some(t) = targets.get((b.device as usize).wrapping_sub(1)) {
                        out.push(Event::Learned(Mapping { port: b.port, channel: b.channel, controller: b.controller, target: t.clone(), pickup: b.pickup }));
                    }
                    continue;
                }
                if !h.changes.is_empty() {
                    for c in h.changes {
                        let i = c.device.0 as usize - 1;
                        if let Some(t) = targets.get(i) {
                            out.push(Event::Moved { target: t.clone(), value: c.value });
                            unsaved.retain(|(j, _, _)| *j != i);
                            unsaved.push((i, c.value, now));
                        }
                    }
                    // a learned controller does not reach the instrument
                    continue;
                }
            }
            for (d, link) in self.thru_dev.clone() {
                self.thru_event(live, d, link.as_ref(), &e.message);
            }
            // the notes are held once, whoever took them
            if let MidiMessage::NoteOff { .. } = e.message {
                self.held_done(&e.message);
            }
        }
    }

    /// Forget the oldest held note a note off ends (after every target has had it).
    fn held_done(&mut self, m: &MidiMessage) {
        if let MidiMessage::NoteOff { channel, key, .. } = *m {
            if let Some(i) = self.held.iter().position(|(c, k, _)| *c == channel && *k == key) {
                self.held.remove(i);
            }
        }
    }

    fn thru_event(&mut self, live: &dyn Live, d: DeviceId, link: Option<&Link>, m: &MidiMessage) {
        match *m {
            MidiMessage::NoteOn { channel, key, velocity } => {
                // one id for the note on every target; the first target holds it
                let id = match self.held.iter().rev().find(|(c, k, _)| *c == channel && *k == key) {
                    Some(&(_, _, id)) if self.thru_dev.first().map(|f| f.0) != Some(d) => id,
                    _ => {
                        let id = self.next_id;
                        self.next_id = self.next_id.wrapping_add(1).max(FIRST_NOTE_ID);
                        self.held.push((channel, key, id));
                        id
                    }
                };
                let v = velocity as f32 / 127.0;
                match link {
                    // a layer child takes the notes in its ranges, at its level
                    Some(l) if !l.accepts(key, v) => {}
                    Some(l) => live.send(d, EngineEvent::NoteOn { offset: 0, key, velocity: l.velocity(v), channel, id }),
                    None => live.send(d, EngineEvent::NoteOn { offset: 0, key, velocity: v, channel, id }),
                }
            }
            MidiMessage::NoteOff { channel, key, .. } => {
                // the oldest sounding note with that key
                if let Some(&(_, _, id)) = self.held.iter().find(|(c, k, _)| *c == channel && *k == key) {
                    live.send(d, EngineEvent::NoteOff { offset: 0, key, channel, id, velocity: 0.0 });
                }
            }
            MidiMessage::PitchBend { channel, value } => {
                live.send(d, EngineEvent::PitchBend { offset: 0, channel, value: (value as f32 / 8192.0).clamp(-1.0, 1.0) });
            }
            MidiMessage::ControlChange { channel, controller, value } => {
                if controller == CC_ALL_NOTES_OFF || controller == CC_ALL_SOUND_OFF {
                    // every target ends the notes; the last one clears the list
                    for &(c, key, id) in &self.held {
                        live.send(d, EngineEvent::NoteOff { offset: 0, key, channel: c, id, velocity: 0.0 });
                    }
                    if self.thru_dev.last().map(|l| l.0) == Some(d) {
                        self.held.clear();
                    }
                }
                live.send(d, EngineEvent::Cc { offset: 0, channel, cc: controller, value: value as f32 / 127.0 });
            }
            MidiMessage::ChannelPressure { channel, pressure } => {
                live.send(d, EngineEvent::ChannelPressure { offset: 0, channel, value: pressure as f32 / 127.0 });
            }
            MidiMessage::PolyPressure { channel, key, pressure } => {
                if let Some(&(_, _, id)) = self.held.iter().find(|(c, k, _)| *c == channel && *k == key) {
                    live.send(d, EngineEvent::PolyPressure { offset: 0, key, channel, id, value: pressure as f32 / 127.0 });
                }
            }
            MidiMessage::ProgramChange { .. } => {}
        }
    }

    pub fn status(&self) -> Status {
        let mut st = Status {
            input: self.port_name(),
            thru: self.thru.clone(),
            learning: self.learn.waiting.clone(),
            mappings: self.mappings(),
            received: self.port.as_ref().map(|p| p.stats.received.load(std::sync::atomic::Ordering::Relaxed)).unwrap_or(0),
            ..Status::default()
        };
        if let Some(s) = self.session.as_ref() {
            st.recording = true;
            st.track = s.track.clone();
            st.takes = s.takes.len();
        }
        st
    }
}

// ------------------------------------------------------------------ into the song

/// A note on the song's beats (beat 0 is bar 1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BeatNote {
    pub start: f64,
    pub len: f64,
    pub key: u8,
    /// 1 to 127.
    pub vel: u8,
}

fn num(x: f64) -> String {
    let s = format!("{:.6}", (x * 1e6).round() / 1e6);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_string() }
}

fn word(s: &str) -> String {
    if s.chars().any(|c| c.is_whitespace() || c == '"' || c == '=') {
        crate::daw::quote(s)
    } else {
        s.to_string()
    }
}

/// A take's notes on the song's beats.
pub fn take_notes(take: &MidiTake, tempo: &Tempo) -> Vec<BeatNote> {
    let c = &take.clip;
    c.notes
        .iter()
        .map(|n| {
            let a = tempo.beat_of_frame((c.start + n.start as i64) as f64);
            let b = tempo.beat_of_frame((c.start + (n.start + n.length) as i64) as f64);
            BeatNote { start: a, len: b - a, key: n.key, vel: ((n.velocity * 127.0).round() as i64).clamp(1, 127) as u8 }
        })
        .collect()
}

/// The key a clip starting at a bar (1-based) reads its scale degrees against: one key for the
/// whole song, or a song with keys on its sections. Also the song's bars, which a key alone
/// gives as 4/4 throughout.
pub trait KeyAt {
    fn key_at(&self, bar: i64) -> String;
    /// The bar (1-based) that holds a beat (beats from the song start).
    fn bar_of(&self, beat: f64) -> i64 {
        (beat / 4.0 + 1e-9).floor() as i64 + 1
    }
    /// The beat a bar (1-based) starts at.
    fn bar_beat(&self, bar: i64) -> f64 {
        (bar - 1) as f64 * 4.0
    }
    /// The bars a note clip that starts at `bar` lands on.
    fn meter_at(&self, _bar: i64) -> roll::Meter {
        roll::Meter::common()
    }
}

impl KeyAt for str {
    fn key_at(&self, _bar: i64) -> String {
        self.to_string()
    }
}

impl KeyAt for music_model::song::Song {
    fn key_at(&self, bar: i64) -> String {
        self.key_at_bar(bar).to_string()
    }
    fn bar_of(&self, beat: f64) -> i64 {
        if self.sigs.is_empty() {
            return (beat / 4.0 + 1e-9).floor() as i64 + 1;
        }
        (self.timing().bar_at_beat(beat) + 1e-9).floor() as i64
    }
    fn bar_beat(&self, bar: i64) -> f64 {
        if self.sigs.is_empty() {
            return (bar - 1) as f64 * 4.0;
        }
        self.timing().beat_at(bar as f64)
    }
    fn meter_at(&self, bar: i64) -> roll::Meter {
        roll::Meter::new(bar, self.sigs.iter().map(|s| (s.bar, s.num, s.den)).collect())
    }
}

/// The `clip` command for notes: a note clip from the bar that holds the first note, as long as
/// the bars the notes reach, with the notes at 1/48 beat. None when there are no notes.
pub fn clip_line<K: KeyAt + ?Sized>(track: &str, song_key: &K, notes: &[BeatNote], mute: bool) -> Result<Option<String>, String> {
    Ok(clip_line_at(track, song_key, notes, mute)?.map(|(l, _, _)| l))
}

/// `clip_line`, the beat the clip starts at and its bar.
fn clip_line_at<K: KeyAt + ?Sized>(track: &str, song_key: &K, notes: &[BeatNote], mute: bool) -> Result<Option<(String, f64, i64)>, String> {
    let first = notes.iter().filter(|n| n.len > 0.0 && n.start >= 0.0).map(|n| n.start).fold(f64::INFINITY, f64::min);
    if !first.is_finite() {
        return Ok(None);
    }
    let bar = song_key.bar_of(first);
    clip_line_from(track, song_key, notes, bar, mute).map(|l| Some((l, song_key.bar_beat(bar), bar)))
}

/// Pitch wheel moves closer than this (semitones, at the default bend range of 2) to the thinned
/// line are left out: 2 cents, a tenth of a percent of the wheel's travel.
pub const BEND_TOL: f64 = 0.02;

/// A take's pitch wheel moves as the clip's bend points (beats from the clip start at beat
/// `from`, semitones at the default bend range, so a wheel value plays back as it was played),
/// thinned as knob recording is (`autorec::thin`). The wheel is at rest until its first move.
pub fn take_bend(take: &MidiTake, tempo: &Tempo, from: f64) -> Vec<(f64, f64)> {
    let range = music_model::song::BEND_RANGE as f64;
    let semis = |v: i16| (v as f64 / 8192.0).clamp(-1.0, 1.0) * range;
    let mut pts: Vec<(f64, f64)> = vec![];
    let mut before = 0.0;
    for b in &take.bends {
        let beat = tempo.beat_of_frame((take.clip.start + b.frame as i64) as f64) - from;
        if beat <= 0.0 {
            // moved before the clip starts: its value is where the clip starts
            before = semis(b.value);
            continue;
        }
        pts.push((beat, semis(b.value)));
    }
    if pts.is_empty() && before == 0.0 {
        return vec![];
    }
    // the value at the clip start, then the moves as lines: a wheel moves in small steps, so the
    // first message after a still spell is next to the held value and the line between them is flat
    let mut out = vec![(0.0, before)];
    let thinned = crate::autorec::thin(&pts, BEND_TOL);
    out.extend(thinned);
    out
}

/// The `roll ... bend points` line for the clip at `index` that starts at bar `bar`, or None
/// when the wheel never moved from rest.
fn bend_line(track: &str, bar: i64, index: usize, pts: &[(f64, f64)]) -> Option<String> {
    if pts.iter().all(|p| p.1 == 0.0) {
        return None;
    }
    let mut line = format!("roll {} {bar} clip={index} bend points", word(track));
    let mut last = -1.0;
    for &(b, v) in pts {
        let b = (b * 1e6).round() / 1e6;
        let b = if b < last { last } else { b };
        last = b;
        let v = ((v * 1e4).round() / 1e4).clamp(-2.0, 2.0);
        line.push_str(&format!(" {},{}", num(b), num(v)));
    }
    Some(line)
}

/// A take's controllers and pressure as the clip's controller lanes: (lane name, points of beats
/// from the clip start and values 0 to 127), thinned like the pitch wheel. A lane holds the
/// value it had when the clip starts, if it moved before; the sustain pedal is left out (it
/// lengthens the notes when the take is made). Lanes in the order they were first played.
pub fn take_lanes(take: &MidiTake, tempo: &Tempo, from: f64) -> Vec<(String, Vec<(f64, f64)>)> {
    let mut lanes: Vec<(String, Vec<(f64, f64)>, f64)> = vec![];
    let mut add = |name: String, frame: u64, value: u8| {
        let beat = tempo.beat_of_frame((take.clip.start + frame as i64) as f64) - from;
        let k = match lanes.iter().position(|l| l.0 == name) {
            Some(k) => k,
            None => {
                lanes.push((name, vec![], 0.0));
                lanes.len() - 1
            }
        };
        if beat <= 0.0 {
            lanes[k].2 = value as f64;
        } else {
            lanes[k].1.push((beat, value as f64));
        }
    };
    for c in &take.controllers {
        add(format!("cc{}", c.controller), c.frame, c.value);
    }
    for p in &take.pressure {
        let name = match p.key {
            None => "pressure".to_string(),
            Some(k) => format!("pressure:{k}"),
        };
        add(name, p.frame, p.value);
    }
    let mut out = vec![];
    for (name, pts, before) in lanes {
        let mut line = vec![(0.0, before)];
        line.extend(crate::autorec::thin(&pts, LANE_TOL));
        out.push((name, line));
    }
    out
}

/// Controller moves closer than this to the thinned line are left out (a MIDI step).
pub const LANE_TOL: f64 = 1.0;

/// The `roll ... lane <name> points` line for one recorded lane, or None when it never left 0.
fn lane_line(track: &str, bar: i64, index: usize, name: &str, pts: &[(f64, f64)]) -> Option<String> {
    if pts.iter().all(|p| p.1 == 0.0) {
        return None;
    }
    let mut line = format!("roll {} {bar} clip={index} lane {name} points", word(track));
    let mut last = -1.0;
    for &(b, v) in pts {
        let b = (b * 1e6).round() / 1e6;
        let b = if b < last { last } else { b };
        last = b;
        line.push_str(&format!(" {},{}", num(b), num(v.clamp(0.0, 127.0))));
    }
    Some(line)
}

/// The same with the clip starting at bar `bar` (at or before the first note). Its note text
/// follows the song's bars from there (`roll::Meter`).
fn clip_line_from<K: KeyAt + ?Sized>(track: &str, song_key: &K, notes: &[BeatNote], bar: i64, mute: bool) -> Result<String, String> {
    let from = song_key.bar_beat(bar);
    let meter = song_key.meter_at(bar);
    let notes: Vec<&BeatNote> = notes.iter().filter(|n| n.len > 0.0 && n.start >= from).collect();
    if notes.is_empty() {
        return Err("There are no notes.".into());
    }
    let song_key = song_key.key_at(bar);
    if song_key.trim().is_empty() {
        return Err("the song has no key yet; set it first: song key=\"C minor\"".into());
    }
    let key = Key::parse(&song_key)?;
    let end = notes.iter().map(|n| n.start + n.len).fold(0.0, f64::max);
    let low = notes.iter().map(|n| n.key as i64).min().unwrap();
    let octave = low.div_euclid(12) - 1;
    let tick = |beat: f64| ((beat - from) * TICKS_PER_BEAT as f64).round() as i64;
    let rn: Vec<RollNote> = notes
        .iter()
        .map(|n| {
            let s = tick(n.start);
            let e = tick(n.start + n.len).max(s + 1);
            let mut r = RollNote::plain(s, e - s, key.spell(n.key as i64, octave));
            r.vel = n.vel.clamp(1, 127);
            r
        })
        .collect();
    // the fewest whole bars that hold the notes (a billionth of a bar over a bar line adds none)
    let bars = meter.bars_for(((end - from) * TICKS_PER_BEAT as f64 - 1.92e-7).ceil() as i64);
    let text = roll::write_on(&meter, bars, &roll::sorted(&rn, &key, octave), &[]);
    let beats = meter.start(bars) as f64 / TICKS_PER_BEAT as f64;
    let mut line = format!("clip {} {bar} notes {} beats={}", crate::daw::quote(track), crate::daw::quote(&text), num(beats));
    if octave != 1 {
        line.push_str(&format!(" octave={octave}"));
    }
    if mute {
        line.push_str(" mute");
    }
    Ok(line)
}

/// The commands that add a session's takes to the song as note clips, one command each. With
/// several loop passes the last one plays and the earlier ones are muted under it, and the clips
/// are takes `take=<group>:<number>` of `group` (a name the song has not used on the track).
///
/// A take's pitch wheel moves go on its clip as the bend curve (`take_bend`), with a `roll ...
/// bend points` line after its clip line. The song has `clips` clips before the lines run (a new
/// clip goes at the end), so the line names its clip by index: loop passes start at one bar.
pub fn take_lines<K: KeyAt + ?Sized>(track: &str, song_key: &K, tempo: &Tempo, takes: &[MidiTake], clips: usize, group: &str) -> Result<Vec<String>, String> {
    let mut made: Vec<(String, Vec<(f64, f64)>, i64, Vec<(String, Vec<(f64, f64)>)>)> = vec![];
    let last = takes.len().saturating_sub(1);
    for (k, t) in takes.iter().enumerate() {
        if let Some((l, from, bar)) = clip_line_at(track, song_key, &take_notes(t, tempo), k != last)? {
            let bend = take_bend(t, tempo, from);
            let lanes = take_lanes(t, tempo, from);
            made.push((l, bend, bar, lanes));
        }
    }
    // several passes are takes of one group, numbered in the order they were played
    let several = made.len() > 1;
    let mut out = vec![];
    for (n, (mut l, bend, bar, lanes)) in made.into_iter().enumerate() {
        if several {
            l.push_str(&format!(" take={group}:{}", n + 1));
        }
        out.push(l);
        if let Some(b) = bend_line(track, bar, clips + n, &bend) {
            out.push(b);
        }
        for (name, pts) in &lanes {
            if let Some(b) = lane_line(track, bar, clips + n, name, pts) {
                out.push(b);
            }
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------ MIDI files

/// The notes of a Standard MIDI File, on its beats (quarter notes), every track and channel.
/// A note still held at the end of its track ends there.
pub fn read_mid(bytes: &[u8]) -> Result<Vec<BeatNote>, String> {
    let bad = |w: &str| format!("Not a MIDI file it can read: {w}.");
    if bytes.len() < 14 || &bytes[0..4] != b"MThd" {
        return Err(bad("no MThd header"));
    }
    let be32 = |b: &[u8]| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize;
    let hlen = be32(&bytes[4..8]);
    if hlen < 6 || bytes.len() < 8 + hlen {
        return Err(bad("short header"));
    }
    let format = u16::from_be_bytes([bytes[8], bytes[9]]);
    let division = u16::from_be_bytes([bytes[12], bytes[13]]);
    if format > 1 {
        return Err(bad("format 2 (separate songs)"));
    }
    if division & 0x8000 != 0 || division == 0 {
        return Err(bad("time in SMPTE frames"));
    }
    let ppq = division as f64;
    let mut notes = vec![];
    let mut at = 8 + hlen;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let len = be32(&bytes[at + 4..at + 8]);
        let body = bytes.get(at + 8..at + 8 + len).ok_or_else(|| bad("a track runs past the end"))?;
        at += 8 + len;
        if id != b"MTrk" {
            continue;
        }
        read_track(body, ppq, &mut notes).map_err(|e| bad(&e))?;
    }
    notes.sort_by(|a: &BeatNote, b| a.start.total_cmp(&b.start).then(a.key.cmp(&b.key)));
    Ok(notes)
}

fn read_track(b: &[u8], ppq: f64, out: &mut Vec<BeatNote>) -> Result<(), String> {
    let mut i = 0;
    let mut tick: u64 = 0;
    let mut status: u8 = 0;
    // (channel, key) -> (start tick, velocity), oldest first
    let mut held: Vec<(u8, u8, u64, u8)> = vec![];
    let varlen = |i: &mut usize| -> Result<u64, String> {
        let mut v: u64 = 0;
        for _ in 0..4 {
            let x = *b.get(*i).ok_or("a time runs past the track")?;
            *i += 1;
            v = (v << 7) | (x & 0x7F) as u64;
            if x & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err("a time longer than 4 bytes".into())
    };
    let end = |held: &mut Vec<(u8, u8, u64, u8)>, ch: u8, key: u8, t: u64, out: &mut Vec<BeatNote>| {
        if let Some(k) = held.iter().position(|h| h.0 == ch && h.1 == key) {
            let (_, _, s, v) = held.remove(k);
            out.push(BeatNote { start: s as f64 / ppq, len: (t.saturating_sub(s)) as f64 / ppq, key, vel: v.max(1) });
        }
    };
    while i < b.len() {
        tick += varlen(&mut i)?;
        let first = *b.get(i).ok_or("an event runs past the track")?;
        if first == 0xFF {
            let kind = *b.get(i + 1).ok_or("a meta event runs past the track")?;
            i += 2;
            let n = varlen(&mut i)? as usize;
            i += n;
            if kind == 0x2F {
                break;
            }
            continue;
        }
        if first == 0xF0 || first == 0xF7 {
            i += 1;
            let n = varlen(&mut i)? as usize;
            i += n;
            continue;
        }
        if first & 0x80 != 0 {
            status = first;
            i += 1;
        } else if status == 0 {
            return Err("data before any status".into());
        }
        let kind = status >> 4;
        let ch = status & 0x0F;
        let need = if kind == 0xC || kind == 0xD { 1 } else { 2 };
        let d = b.get(i..i + need).ok_or("an event runs past the track")?;
        i += need;
        match kind {
            0x9 if d[1] > 0 => held.push((ch, d[0], tick, d[1])),
            0x8 | 0x9 => end(&mut held, ch, d[0], tick, out),
            _ => {}
        }
    }
    for (ch, key, _, _) in held.clone() {
        end(&mut held, ch, key, tick, out);
    }
    Ok(())
}

/// The command that adds a MIDI file's notes to `track` from bar `at_bar` (1-based). The file's
/// beat 0 lands on that bar, so a file that starts with a rest keeps it.
pub fn import_line<K: KeyAt + ?Sized>(track: &str, song_key: &K, notes: &[BeatNote], at_bar: i64) -> Result<String, String> {
    let at_bar = at_bar.max(1);
    let shift = song_key.bar_beat(at_bar);
    let moved: Vec<BeatNote> = notes.iter().map(|n| BeatNote { start: n.start + shift, ..*n }).collect();
    if !moved.iter().any(|n| n.len > 0.0) {
        return Err("The MIDI file has no notes.".into());
    }
    clip_line_from(track, song_key, &moved, at_bar, false)
}

/// The track plays an instrument (built-in or plugin): its note clips need no sample.
pub fn note_track(song: &music_model::song::Song, track: &str) -> Result<(), String> {
    let t = song.tracks.iter().find(|t| t.name == track).ok_or_else(|| format!("There is no track {track}."))?;
    if t.instrument.is_empty() {
        return Err(format!("{track} has no instrument. Pick one in its rack first."));
    }
    Ok(())
}

/// The command that adds the MIDI file at `path` to `track` from bar `at_bar`. The page's
/// `midi_import_file` and the agent's `import_midi` both run this line as one song change.
pub fn file_line(song: &music_model::song::Song, track: &str, path: &std::path::Path, at_bar: i64) -> Result<String, String> {
    note_track(song, track)?;
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let notes = read_mid(&bytes)?;
    import_line(track, song, &notes, at_bar)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A take at 120 BPM (24000 frames a beat) starting at bar 2, its pitch wheel messages
    /// (frame from the take start, value -8192..8191).
    fn bend_take(bends: &[(u64, i16)]) -> MidiTake {
        let clip = ::engine::clip::NoteClip::new(4 * 24000, 8 * 24000, vec![::engine::clip::Note { start: 0, length: 24000, key: 60, velocity: 1.0, release: 0.0, channel: 0 }]);
        MidiTake {
            id: 1,
            pass: 0,
            clip,
            bends: bends.iter().map(|&(frame, value)| recording::midi_record::BendPoint { frame, value }).collect(),
            controllers: vec![],
            pressure: vec![],
            pedal: vec![],
            cut_notes: 0,
            quantized: false,
        }
    }

    #[test]
    fn a_pitch_wheel_move_is_thinned_into_the_clip_bend() {
        let tempo = Tempo::constant(48000.0, 120.0);
        // a smooth move up to full bend over beat 2 (a message every 5 ms), held, and back down
        // over beat 4; and a few messages while it rests
        let mut msgs: Vec<(u64, i16)> = vec![];
        for k in 0..=100 {
            msgs.push((24000 + k * 240, (8191.0 * (k as f64 / 100.0).powi(2)) as i16));
        }
        for k in 0..=100 {
            msgs.push((72000 + k * 240, (8191.0 * (1.0 - k as f64 / 100.0)) as i16));
        }
        let t = bend_take(&msgs);
        let pts = take_bend(&t, &tempo, 4.0);
        assert!(pts.len() < 30, "thinned: {} points from {}", pts.len(), msgs.len());
        assert_eq!(pts[0], (0.0, 0.0), "at rest until the first move");
        // every message is within the tolerance of the thinned line
        let at = |b: f64| {
            let k = pts.partition_point(|p| p.0 <= b);
            let (a, c) = (pts[k - 1], pts.get(k).copied().unwrap_or(pts[k - 1]));
            if c.0 > a.0 { a.1 + (c.1 - a.1) * (b - a.0) / (c.0 - a.0) } else { a.1 }
        };
        for &(f, v) in &msgs {
            let want = v as f64 / 8192.0 * 2.0;
            assert!((at(f as f64 / 24000.0) - want).abs() <= BEND_TOL + 1e-9, "beat {}: {} vs {want}", f as f64 / 24000.0, at(f as f64 / 24000.0));
        }
        assert!((pts.last().unwrap().1).abs() < 1e-9, "ends at rest");
        // the line names the clip by index, beats from the clip start, semitones
        let line = bend_line("keys", 2, 3, &pts).unwrap();
        assert!(line.starts_with("roll keys 2 clip=3 bend points 0,0 1,0 "), "{line}");
        // a wheel that never left rest makes no line; one moved before the clip starts holds there
        assert!(bend_line("keys", 2, 0, &take_bend(&bend_take(&[(0, 0), (500, 0)]), &tempo, 4.0)).is_none());
        let early = take_bend(&bend_take(&[(0, 4096)]), &tempo, 4.0);
        assert_eq!(early, vec![(0.0, 1.0)]);
    }

    #[test]
    fn controllers_and_pressure_become_the_clips_lanes() {
        let tempo = Tempo::constant(48000.0, 120.0);
        let mut t = bend_take(&[]);
        let cc = |frame, controller, value| recording::midi_record::ControllerPoint { frame, channel: 0, controller, value };
        // the mod wheel: moved before the clip's first beat is not possible here, so a rise from
        // beat 1 to beat 2 (a message every 240 frames), then held
        for k in 0..=100u64 {
            t.controllers.push(cc(24000 + k * 240, 1, (k * 127 / 100) as u8));
        }
        t.controllers.push(cc(72000, 11, 40));
        t.pressure.push(recording::midi_record::PressurePoint { frame: 48000, key: None, value: 90 });
        t.pressure.push(recording::midi_record::PressurePoint { frame: 60000, key: Some(60), value: 12 });
        let lanes = take_lanes(&t, &tempo, 4.0);
        assert_eq!(lanes.iter().map(|l| l.0.as_str()).collect::<Vec<_>>(), ["cc1", "cc11", "pressure", "pressure:60"]);
        let wheel = &lanes[0].1;
        assert_eq!(wheel[0], (0.0, 0.0), "the lane starts on the value before the take");
        assert!(wheel.len() < 12, "the rise is thinned: {} points", wheel.len());
        assert_eq!(*wheel.last().unwrap(), (2.0, 127.0));
        assert_eq!(lanes[1].1.last().copied(), Some((3.0, 40.0)));
        assert_eq!(lanes[2].1.last().copied(), Some((2.0, 90.0)));
        assert_eq!(lanes[3].1.last().copied(), Some((2.5, 12.0)));
        // the line names the clip by index, beats from the clip start, values 0 to 127
        let line = lane_line("keys", 2, 3, "pressure:60", &lanes[3].1).unwrap();
        assert_eq!(line, "roll keys 2 clip=3 lane pressure:60 points 0,0 2.5,12");
        // a controller that never left 0 makes no line
        assert!(lane_line("keys", 2, 3, "cc1", &[(0.0, 0.0), (1.0, 0.0)]).is_none());
    }

    #[test]
    fn a_take_with_controllers_adds_its_lane_lines_after_its_clip() {
        let tempo = Tempo::constant(48000.0, 120.0);
        let mut t = bend_take(&[]);
        t.controllers.push(recording::midi_record::ControllerPoint { frame: 24000, channel: 0, controller: 1, value: 64 });
        let lines = take_lines("keys", "C minor", &tempo, &[t], 5, "").unwrap();
        assert!(lines[0].contains("clip"), "{lines:?}");
        assert!(lines.iter().any(|l| l == "roll keys 2 clip=5 lane cc1 points 0,0 1,64"), "{lines:?}");
    }

    /// A format 1 file: a tempo track and one note track at 96 ticks a beat.
    pub(crate) fn tiny_mid() -> Vec<u8> {
        let mut f = b"MThd".to_vec();
        f.extend(6u32.to_be_bytes());
        f.extend(1u16.to_be_bytes());
        f.extend(2u16.to_be_bytes());
        f.extend(96u16.to_be_bytes());
        let track = |ev: &[u8]| {
            let mut t = b"MTrk".to_vec();
            t.extend((ev.len() as u32).to_be_bytes());
            t.extend(ev);
            t
        };
        // tempo 120 BPM, end
        f.extend(track(&[0, 0xFF, 0x51, 3, 0x07, 0xA1, 0x20, 0, 0xFF, 0x2F, 0]));
        // C4 at beat 0 for a beat (v100); E4 at beat 0.5 for 1.5 beats with running status
        // (v80); a second C4 overlapping the first at beat 0.75
        f.extend(track(&[
            0, 0x90, 60, 100, // C4 on
            48, 64, 80, // E4 on (running status), beat 0.5
            24, 60, 90, // C4 again, beat 0.75
            24, 0x80, 60, 0, // C4 off (the first), beat 1
            0x60, 0x90, 60, 0, // C4 off (the second, as a zero-velocity on), beat 2
            0, 64, 0, // E4 off, beat 2
            0, 0xFF, 0x2F, 0,
        ]));
        f
    }

    #[test]
    fn a_midi_file_reads_into_notes_with_velocity_and_overlaps() {
        let n = read_mid(&tiny_mid()).unwrap();
        assert_eq!(
            n,
            vec![
                BeatNote { start: 0.0, len: 1.0, key: 60, vel: 100 },
                BeatNote { start: 0.5, len: 1.5, key: 64, vel: 80 },
                BeatNote { start: 0.75, len: 1.25, key: 60, vel: 90 },
            ]
        );
        assert!(read_mid(b"RIFF....").is_err());
        assert!(read_mid(&tiny_mid()[..30]).is_err());
    }

    #[test]
    fn notes_write_one_clip_command_with_voices_velocity_and_fine_places() {
        let n = read_mid(&tiny_mid()).unwrap();
        let l = clip_line("keys", "C major", &n, false).unwrap().unwrap();
        // C4 is octave 4 in the text's octave numbering (12 * (octave + 1))
        assert!(l.starts_with("clip \"keys\" 1 notes \""), "{l}");
        assert!(l.ends_with("beats=4 octave=4"), "{l}");
        let text = l.split('"').nth(3).unwrap();
        let r = roll::parse(text).unwrap();
        let key = Key::parse("C major").unwrap();
        let got: Vec<(i64, i64, i64, u8)> = roll::sorted(&r.notes, &key, 4).iter().map(|x| (x.start, x.len, key.midi(&x.pitch, 4), x.vel)).collect();
        assert_eq!(got, vec![(0, 48, 60, 100), (24, 72, 64, 80), (36, 60, 60, 90)]);
        assert!(text.contains(';'), "overlapping notes need voices: {text}");
        // a muted loop pass
        assert!(clip_line("keys", "C major", &n, true).unwrap().unwrap().ends_with(" mute"));
        assert_eq!(clip_line("keys", "C major", &[], false).unwrap(), None);
    }

    #[test]
    fn the_mappings_file_round_trips() {
        let d = std::env::temp_dir().join(format!("midi_file_{}", std::process::id()));
        let p = d.join("midi.toml");
        assert_eq!(MidiFile::load(&p).unwrap().input, None);
        let f = MidiFile {
            version: 1,
            input: Some("Keystation 49".into()),
            mappings: vec![Mapping { port: "Keystation 49".into(), channel: 1, controller: 7, target: Target { track: "lead".into(), control: "volume".into(), param: 0, min: -60.0, max: 6.0, fx: None }, pickup: true }],
        };
        f.save(&p).unwrap();
        assert_eq!(MidiFile::load(&p).unwrap(), f);
        std::fs::write(&p, "version = \"x\"").unwrap();
        assert!(MidiFile::load(&p).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_song_with_no_key_says_to_set_one() {
        let notes = read_mid(&tiny_mid()).unwrap();
        let e = import_line("lead", "", &notes, 1).unwrap_err();
        assert_eq!(e, "the song has no key yet; set it first: song key=\"C minor\"");
        assert!(import_line("lead", "C minor", &notes, 1).is_ok());
    }

    #[test]
    fn targets_write_the_song_commands() {
        let v = Target { track: "lead".into(), control: "volume".into(), param: 0, min: -60.0, max: 6.0, fx: None };
        assert_eq!(v.line(-3.5), "track set \"lead\" vol=-3.5");
        let c = Target { track: "lead".into(), control: "Cutoff".into(), param: 3, min: 0.0, max: 1.0, fx: None };
        assert_eq!(c.line(0.25), "fx \"lead\" set instrument Cutoff=0.25");
        let c = Target { control: "Filter env".into(), ..c };
        assert_eq!(c.line(1.0), "fx \"lead\" set instrument \"Filter env\"=1");
    }

    #[test]
    fn pan_and_effect_targets_write_their_commands() {
        let pan = Target { track: "lead".into(), control: "pan".into(), param: 0, min: PAN_RANGE.0, max: PAN_RANGE.1, fx: None };
        assert!(pan.is_pan() && !pan.is_volume());
        assert_eq!(pan.line(-0.25), "track set \"lead\" pan=-0.25");
        let fx = Target { track: "lead".into(), control: "cutoff".into(), param: 0, min: 20.0, max: 20000.0, fx: Some("2".into()) };
        assert!(!fx.is_volume() && !fx.is_pan());
        assert_eq!(fx.line(1200.0), "fx \"lead\" set 2 cutoff=1200");
        // a hosted plugin's parameter by id; an effect parameter called volume is not the fader
        let pl = Target { track: "lead".into(), control: "4097".into(), param: 4097, min: 0.0, max: 1.0, fx: Some("instrument".into()) };
        assert_eq!(pl.line(0.5), "fx \"lead\" set instrument 4097=0.5");
        let v = Target { control: "volume".into(), ..fx };
        assert!(!v.is_volume());
    }

    #[test]
    fn mappings_keep_the_effect_in_the_file() {
        let t = Target { track: "lead".into(), control: "cutoff".into(), param: 0, min: 0.0, max: 1.0, fx: Some("2".into()) };
        let f = MidiFile { version: 1, input: None, mappings: vec![Mapping { port: "p".into(), channel: 0, controller: 74, target: t, pickup: true }] };
        let text = toml::to_string_pretty(&f).unwrap();
        assert_eq!(toml::from_str::<MidiFile>(&text).unwrap(), f);
        // a file from before effects were learnable still reads: no fx
        let old = "version = 1\n[[mapping]]\ncontroller = 7\ntrack = \"a\"\ncontrol = \"volume\"\nmin = -60.0\nmax = 6.0\n";
        assert_eq!(toml::from_str::<MidiFile>(old).unwrap().mappings[0].target.fx, None);
    }
}
