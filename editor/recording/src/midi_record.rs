//! Recording MIDI into note clips.
//!
//! `MidiRecorder` takes the messages of a port (`midi::MidiInput::events`), puts each on the
//! timeline with `timeline::MidiClock`, and builds one `MidiTake` per pass of the plan: the
//! engine's `NoteClip` (frames, key, velocity 0 to 1, as `songrender` builds note clips from
//! the song) plus the pitch bend, controller and sustain pedal messages inside it.
//!
//! **What is recorded.** A note counts when its note on falls inside the recording range: from
//! `play_from` (or the punch in) to the punch out, or to where the transport stops. A note
//! played before the range (during the count-in) is ignored, and so is the note off of a note
//! that began before it. A note still held at the end is cut there (`cut_notes` counts them).
//! The sustain pedal (controller 64) holds a released note until the pedal comes up, as a piano
//! does. A loop makes one take per pass; a pass without any message makes no take.
//!
//! **Where it lands.** The player hears the output `latency.output_frames` after the engine
//! renders it, so a note played to the music is that much earlier than the engine's position
//! when the message arrives; the recorder subtracts it, and `MidiOptions::offset_frames` on top
//! (positive: earlier). The input latency of a MIDI port is small and not subtracted.
//!
//! **Quantize.** Off by default: notes keep the time they were played at. With
//! `MidiOptions::quantize` each note snaps to a grid of steps in a 4-beat bar at the end of the
//! pass. Getting the notes into the song's note text (`notetext`) snaps them to a grid too,
//! because the text only has steps; the raw clip stays as played.

use crate::latency::LatencyState;
use crate::midi::{MidiEvent, MidiMessage, CC_SUSTAIN};
use crate::session::RecordPlan;
use crate::timeline::{MidiClock, Resolved};
use engine::{Note, NoteClip, TempoMap};
use std::collections::VecDeque;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub struct Quantize {
    /// Steps in a 4-beat bar: 4, 8, 16, 32 ... (any of `theory::TOKENS_PER_BAR`).
    pub steps_per_bar: usize,
    /// Snap the note ends as well; otherwise a note keeps its length.
    pub ends: bool,
}

#[derive(Clone, Debug)]
pub struct MidiOptions {
    /// Off by default.
    pub quantize: Option<Quantize>,
    /// Frames a note is placed earlier by, on top of the output latency (negative: later).
    pub offset_frames: i64,
    /// Keep pitch bend, controllers and the pedal in the take.
    pub record_controllers: bool,
    /// Record only this channel (0 to 15); `None` records them all.
    pub channel: Option<u8>,
}

impl Default for MidiOptions {
    fn default() -> MidiOptions {
        MidiOptions { quantize: None, offset_frames: 0, record_controllers: true, channel: None }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BendPoint {
    /// Frames from the clip start.
    pub frame: u64,
    pub value: i16,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControllerPoint {
    pub frame: u64,
    pub channel: u8,
    pub controller: u8,
    pub value: u8,
}

/// Channel pressure, or the pressure of one key.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PressurePoint {
    pub frame: u64,
    /// None: channel pressure.
    pub key: Option<u8>,
    pub value: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PedalPoint {
    pub frame: u64,
    pub down: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MidiTake {
    pub id: u32,
    /// 0 for the first pass of a loop.
    pub pass: u32,
    /// `clip.start` is the timeline frame the take starts at, `clip.length` its length; the
    /// notes are in frames from `clip.start`.
    pub clip: NoteClip,
    pub bends: Vec<BendPoint>,
    pub controllers: Vec<ControllerPoint>,
    /// Channel and key pressure, in the order played.
    pub pressure: Vec<PressurePoint>,
    pub pedal: Vec<PedalPoint>,
    /// Notes that were still sounding at the end and were cut there.
    pub cut_notes: usize,
    /// The notes were snapped by `MidiOptions::quantize`.
    pub quantized: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MidiRecorderEvent {
    TakeFinished(MidiTake),
    /// The punch-out frame passed.
    PunchedOut,
}

#[derive(Clone, Copy)]
struct Held {
    channel: u8,
    key: u8,
    start: i64,
    velocity: u8,
}

struct Building {
    pass: u32,
    lower: i64,
    upper: i64,
    held: Vec<Held>,
    /// Released while the pedal was down; they sound until it comes up.
    pedaled: Vec<Held>,
    notes: Vec<(Held, i64)>,
    bends: Vec<(i64, i16)>,
    controllers: Vec<(i64, u8, u8, u8)>,
    pressure: Vec<(i64, Option<u8>, u8)>,
    pedal: Vec<(i64, bool)>,
    pedal_down: bool,
    cut: usize,
}

pub struct MidiRecorder {
    clock: MidiClock,
    latency: Arc<LatencyState>,
    tempo: TempoMap,
    options: MidiOptions,
    plan: Option<RecordPlan>,
    cur: Option<Building>,
    over: bool,
    pending: VecDeque<MidiEvent>,
    takes: Vec<MidiTake>,
    next_id: u32,
    events: Vec<MidiRecorderEvent>,
    /// Events that fell outside the range or while the transport was stopped.
    pub skipped: u64,
}

impl MidiRecorder {
    pub fn new(clock: MidiClock, latency: Arc<LatencyState>, tempo: TempoMap) -> MidiRecorder {
        MidiRecorder { clock, latency, tempo, options: MidiOptions::default(), plan: None, cur: None, over: false, pending: VecDeque::new(), takes: vec![], next_id: 1, events: vec![], skipped: 0 }
    }

    pub fn set_options(&mut self, o: MidiOptions) {
        self.options = o;
    }
    pub fn options(&self) -> &MidiOptions {
        &self.options
    }
    /// A new tempo map (the song's tempo changed).
    pub fn set_tempo(&mut self, tempo: TempoMap) {
        self.tempo = tempo;
    }

    /// Record the plan's range. Call before the transport plays (`Recorder::start` does the
    /// seek and play).
    pub fn arm(&mut self, plan: &RecordPlan) {
        self.clock.set_loop(plan.loop_range);
        self.plan = Some(plan.clone());
        self.cur = None;
        self.over = false;
        self.pending.clear();
    }

    pub fn recording(&self) -> bool {
        self.plan.is_some() && !self.over
    }

    pub fn takes(&self) -> &[MidiTake] {
        &self.takes
    }

    /// Take a finished take out of the list.
    pub fn remove_take(&mut self, id: u32) -> Option<MidiTake> {
        let k = self.takes.iter().position(|t| t.id == id)?;
        Some(self.takes.remove(k))
    }

    /// Read the messages and the ticks. Call it on the UI timer. Returns what happened.
    pub fn poll(&mut self, rx: &mut rtrb::Consumer<MidiEvent>) -> Vec<MidiRecorderEvent> {
        while let Ok(e) = rx.pop() {
            if self.plan.is_some() && !self.over && self.options.channel.map(|c| c == e.message.channel()).unwrap_or(true) {
                self.pending.push_back(e);
            }
        }
        self.clock.update();
        self.resolve(false);
        std::mem::take(&mut self.events)
    }

    /// End the recording where the transport stopped (`end_frame`: the audible position at the
    /// stop, or the punch out). Messages still waiting are placed by the last tick.
    pub fn finish(&mut self, rx: &mut rtrb::Consumer<MidiEvent>, end_frame: i64) -> Vec<MidiRecorderEvent> {
        while let Ok(e) = rx.pop() {
            if self.plan.is_some() && !self.over && self.options.channel.map(|c| c == e.message.channel()).unwrap_or(true) {
                self.pending.push_back(e);
            }
        }
        self.clock.update();
        self.resolve(true);
        if !self.over {
            self.over = true;
            if let Some(b) = self.cur.take() {
                // stopped in a later pass of the loop: this take ran to the loop end
                let end = if self.pass_now().map(|p| p > b.pass).unwrap_or(false) { b.upper } else { end_frame.min(b.upper) };
                self.end_building(b, end);
            }
        }
        std::mem::take(&mut self.events)
    }

    fn shift(&self) -> i64 {
        self.latency.get().output_frames as i64 + self.options.offset_frames
    }

    fn resolve(&mut self, last: bool) {
        while let Some(e) = self.pending.front().copied() {
            let r = if last { self.clock.resolve_or_extrapolate(e.ns) } else { self.clock.resolve(e.ns) };
            match r {
                Resolved::Pending => break,
                Resolved::Stopped => {
                    self.pending.pop_front();
                    self.skipped += 1;
                }
                Resolved::At { frame, pass } => {
                    self.pending.pop_front();
                    if self.over {
                        self.skipped += 1;
                        continue;
                    }
                    self.place(frame, pass, e.message);
                }
            }
        }
    }

    /// The audible loop range, if the plan loops.
    fn audible_loop(&self) -> Option<(i64, i64)> {
        self.clock.audible_loop()
    }

    /// Apply the latency shift to a position of the clock and put it back in the loop.
    fn shifted(&self, frame: i64, pass: u32) -> (i64, u32) {
        let mut frame = frame - self.shift();
        let mut pass = pass as i64;
        if let Some((la, lb)) = self.audible_loop() {
            if frame < la && pass > 0 {
                frame += lb - la;
                pass -= 1;
            } else if frame >= lb {
                frame -= lb - la;
                pass += 1;
            }
        }
        (frame, pass.max(0) as u32)
    }

    fn place(&mut self, frame: i64, pass: u32, msg: MidiMessage) {
        let (frame, pass) = self.shifted(frame, pass);
        self.apply(frame, pass, msg);
    }

    /// The pass the transport is in now, where the player hears it.
    fn pass_now(&self) -> Option<u32> {
        match self.clock.resolve_or_extrapolate(self.clock.latest_ns()?) {
            Resolved::At { frame, pass } => Some(self.shifted(frame, pass).1),
            _ => None,
        }
    }

    fn window(&self, pass: u32) -> (i64, i64) {
        let plan = self.plan.as_ref().unwrap();
        match plan.punch {
            Some(p) => p,
            None => match self.audible_loop() {
                Some((la, lb)) => (if pass == 0 { plan.play_from } else { la }, lb),
                None => (plan.play_from, i64::MAX),
            },
        }
    }

    fn apply(&mut self, f: i64, pass: u32, msg: MidiMessage) {
        // a new pass ends the one before
        if let Some(b) = &self.cur {
            if pass > b.pass {
                let b = self.cur.take().unwrap();
                let upper = b.upper;
                self.end_building(b, upper);
            }
        }
        if self.over {
            self.skipped += 1;
            return;
        }
        let (lower, upper) = self.window(pass);
        let looping = self.plan.as_ref().map(|p| p.loop_range.is_some()).unwrap_or(false);
        if f >= upper && upper != i64::MAX {
            // past the punch out (or the loop end): the take is over
            if let Some(b) = self.cur.take() {
                self.end_building(b, upper);
            }
            if !looping {
                self.over = true;
                self.events.push(MidiRecorderEvent::PunchedOut);
            }
            self.skipped += 1;
            return;
        }
        if f < lower {
            self.skipped += 1;
            return;
        }
        if self.cur.is_none() {
            self.cur = Some(Building { pass, lower, upper, held: vec![], pedaled: vec![], notes: vec![], bends: vec![], controllers: vec![], pressure: vec![], pedal: vec![], pedal_down: false, cut: 0 });
        }
        let record_controllers = self.options.record_controllers;
        let b = self.cur.as_mut().unwrap();
        match msg {
            MidiMessage::NoteOn { channel, key, velocity } => {
                // the same key again ends the one before at this frame
                if let Some(k) = b.held.iter().position(|h| h.channel == channel && h.key == key) {
                    let h = b.held.remove(k);
                    b.notes.push((h, f));
                }
                if let Some(k) = b.pedaled.iter().position(|h| h.channel == channel && h.key == key) {
                    let h = b.pedaled.remove(k);
                    b.notes.push((h, f));
                }
                b.held.push(Held { channel, key, start: f, velocity });
            }
            MidiMessage::NoteOff { channel, key, .. } => {
                if let Some(k) = b.held.iter().position(|h| h.channel == channel && h.key == key) {
                    let h = b.held.remove(k);
                    if b.pedal_down {
                        b.pedaled.push(h);
                    } else {
                        b.notes.push((h, f));
                    }
                }
            }
            MidiMessage::ControlChange { controller, value, channel } if controller == CC_SUSTAIN => {
                let down = value >= 64;
                if record_controllers {
                    b.pedal.push((f, down));
                }
                b.pedal_down = down;
                if !down {
                    for h in std::mem::take(&mut b.pedaled) {
                        b.notes.push((h, f));
                    }
                }
                let _ = channel;
            }
            MidiMessage::ControlChange { channel, controller, value } => {
                if record_controllers {
                    b.controllers.push((f, channel, controller, value));
                }
            }
            MidiMessage::PitchBend { value, .. } => {
                if record_controllers {
                    b.bends.push((f, value));
                }
            }
            MidiMessage::ChannelPressure { pressure, .. } => {
                if record_controllers {
                    b.pressure.push((f, None, pressure));
                }
            }
            MidiMessage::PolyPressure { key, pressure, .. } => {
                if record_controllers {
                    b.pressure.push((f, Some(key), pressure));
                }
            }
            _ => {}
        }
    }

    fn snap(&self, frame: i64, steps: usize) -> i64 {
        let step = 4.0 / steps as f64;
        let beat = self.tempo.beat_of_frame(frame as f64);
        self.tempo.frame_of_beat((beat / step).round() * step).round() as i64
    }

    fn end_building(&mut self, mut b: Building, end_at: i64) {
        // what is still sounding is cut at the end
        let mut open: Vec<Held> = std::mem::take(&mut b.held);
        open.extend(std::mem::take(&mut b.pedaled));
        b.cut += open.len();
        for h in open {
            b.notes.push((h, end_at));
        }
        let start = b.lower.min(end_at);
        let length = (end_at.max(start) - start) as u64;
        let q = self.options.quantize.clone();
        let mut notes = vec![];
        for (h, end) in &b.notes {
            let (mut s, mut e) = (h.start, (*end).max(h.start + 1));
            if let Some(q) = &q {
                let s2 = self.snap(s, q.steps_per_bar);
                e = if q.ends { self.snap(e, q.steps_per_bar) } else { s2 + (e - s) };
                if e <= s2 {
                    let beat = self.tempo.beat_of_frame(s2 as f64);
                    e = self.tempo.frame_of_beat(beat + 4.0 / q.steps_per_bar as f64).round() as i64;
                }
                s = s2;
            }
            // inside the take
            let s = s.max(start);
            let e = e.min(start + length as i64).max(s + 1);
            notes.push(Note { start: (s - start) as u64, length: (e - s) as u64, key: h.key, velocity: h.velocity as f32 / 127.0, release: 0.0, channel: 0 });
        }
        let rel = |f: i64| (f - start).max(0) as u64;
        let take = MidiTake {
            id: self.next_id,
            pass: b.pass,
            clip: NoteClip::new(start, length, notes),
            bends: b.bends.iter().map(|(f, v)| BendPoint { frame: rel(*f), value: *v }).collect(),
            controllers: b.controllers.iter().map(|(f, c, n, v)| ControllerPoint { frame: rel(*f), channel: *c, controller: *n, value: *v }).collect(),
            pressure: b.pressure.iter().map(|(f, k, v)| PressurePoint { frame: rel(*f), key: *k, value: *v }).collect(),
            pedal: b.pedal.iter().map(|(f, d)| PedalPoint { frame: rel(*f), down: *d }).collect(),
            cut_notes: b.cut,
            quantized: q.is_some(),
        };
        self.next_id += 1;
        self.takes.push(take.clone());
        self.events.push(MidiRecorderEvent::TakeFinished(take));
    }
}
