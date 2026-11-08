//! Live MIDI thru: play an instrument from a keyboard.
//!
//! The engine gives an instrument notes from the clips on the timeline. `Thru` wraps an
//! instrument device and adds the notes a player is pressing: it reads the live queue of a
//! `midi::MidiInput` (`take_live`) at the start of every block and merges the messages into the
//! block's events, so the keyboard plays the same instrument the clips do. Put the wrapped
//! instrument in the slot of the track you play.
//!
//! - A note on and off become `Event::NoteOn` and `Event::NoteOff` at the start of the block.
//!   The block size is the thru latency on top of the device's.
//! - The sustain pedal holds released notes until it comes up. Controllers 120 and 123 (all
//!   sound off, all notes off) and a transport jump release everything.
//! - Pitch bend becomes an `Event::PitchBend` on channel 0, or a parameter event for the
//!   instrument parameter chosen with `bend`. Other controllers, channel pressure and polyphonic
//!   pressure (for a note that is sounding) become `Event::Cc`, `Event::ChannelPressure` and
//!   `Event::PolyPressure`.
//! - Parameters on top of the instrument's own: `PARAM_ON`, `PARAM_CHANNEL` (0: all channels)
//!   and `PARAM_TRANSPOSE` (semitones).
//!
//! No allocation or locking on the audio thread: the queues, the voice table and the merge
//! buffer are sized when the graph is built.

use crate::midi::{MidiEvent, MidiMessage, CC_ALL_NOTES_OFF, CC_ALL_SOUND_OFF, CC_SUSTAIN};
use engine::device::{DeviceInfo, ParamInfo, ProcessCtx, Tail};
use engine::{Device, Event};

pub const PARAM_ON: u32 = 0x7000_0000;
pub const PARAM_CHANNEL: u32 = 0x7000_0001;
pub const PARAM_TRANSPOSE: u32 = 0x7000_0002;

const MAX_VOICES: usize = 128;
const MAX_EVENTS: usize = 8192;
/// Messages taken from the queue in one block.
const PER_BLOCK: usize = 256;
const FIRST_ID: u32 = 0x4000_0000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BendTarget {
    pub param: u32,
    /// The parameter value at full bend down and at full bend up.
    pub min: f64,
    pub max: f64,
}

#[derive(Clone, Copy)]
struct Voice {
    channel: u8,
    key: u8,
    /// The key the instrument was given (transposed).
    sounding: u8,
    id: u32,
    /// Released while the pedal was down.
    pedaled: bool,
}

pub struct Thru {
    inner: Box<dyn Device>,
    live: rtrb::Consumer<MidiEvent>,
    on: bool,
    channel: u8,
    transpose: i32,
    bend: Option<BendTarget>,
    voices: Vec<Voice>,
    pedal: bool,
    merged: Vec<Event>,
    mine: Vec<Event>,
    next_id: u32,
    /// Live messages that did not fit (voice table or merge buffer full).
    pub dropped: u64,
}

impl Thru {
    pub fn new(inner: Box<dyn Device>, live: rtrb::Consumer<MidiEvent>) -> Thru {
        Thru {
            inner,
            live,
            on: true,
            channel: 0,
            transpose: 0,
            bend: None,
            voices: Vec::with_capacity(MAX_VOICES),
            pedal: false,
            merged: Vec::with_capacity(MAX_EVENTS),
            mine: Vec::with_capacity(PER_BLOCK * 2 + MAX_VOICES),
            next_id: FIRST_ID,
            dropped: 0,
        }
    }

    /// Send pitch bend to an instrument parameter.
    pub fn bend(mut self, target: BendTarget) -> Thru {
        self.bend = Some(target);
        self
    }

    fn release(&mut self, v: Voice) {
        if self.mine.len() < self.mine.capacity() {
            self.mine.push(Event::NoteOff { offset: 0, key: v.sounding, channel: 0, id: v.id, velocity: 0.0 });
        } else {
            self.dropped += 1;
        }
    }

    fn push_or_drop(&mut self, e: Event) {
        if self.mine.len() < self.mine.capacity() {
            self.mine.push(e);
        } else {
            self.dropped += 1;
        }
    }

    fn release_all(&mut self) {
        while let Some(v) = self.voices.pop() {
            self.release(v);
        }
        self.pedal = false;
    }

    fn starts_in_this_block(&self, v: &Voice) -> bool {
        self.mine.iter().any(|e| matches!(e, Event::NoteOn { id, .. } if *id == v.id))
    }

    fn waits_for_next_block(&self, m: &MidiMessage) -> bool {
        match *m {
            MidiMessage::NoteOff { channel, key, .. } => self.voices.iter().any(|v| v.channel == channel && v.key == key && self.starts_in_this_block(v)),
            MidiMessage::ControlChange { controller, value, .. } if controller == CC_SUSTAIN && value < 64 => self.voices.iter().any(|v| v.pedaled && self.starts_in_this_block(v)),
            MidiMessage::ControlChange { controller, .. } if controller == CC_ALL_SOUND_OFF || controller == CC_ALL_NOTES_OFF => self.voices.iter().any(|v| self.starts_in_this_block(v)),
            _ => false,
        }
    }

    fn message(&mut self, m: MidiMessage) {
        if !self.on {
            return;
        }
        let ch_ok = |c: u8, want: u8| want == 0 || c + 1 == want;
        match m {
            MidiMessage::NoteOn { channel, key, velocity } if ch_ok(channel, self.channel) => {
                // the same key again restarts it
                if let Some(k) = self.voices.iter().position(|v| v.channel == channel && v.key == key) {
                    let v = self.voices.swap_remove(k);
                    self.release(v);
                }
                if self.voices.len() >= MAX_VOICES || self.mine.len() >= self.mine.capacity() {
                    self.dropped += 1;
                    return;
                }
                let sounding = (key as i32 + self.transpose).clamp(0, 127) as u8;
                let id = self.next_id;
                self.next_id = if self.next_id == u32::MAX { FIRST_ID } else { self.next_id + 1 };
                self.voices.push(Voice { channel, key, sounding, id, pedaled: false });
                self.mine.push(Event::NoteOn { offset: 0, key: sounding, velocity: velocity as f32 / 127.0, channel: 0, id });
            }
            MidiMessage::NoteOff { channel, key, .. } if ch_ok(channel, self.channel) => {
                if let Some(k) = self.voices.iter().position(|v| v.channel == channel && v.key == key && !v.pedaled) {
                    if self.pedal {
                        self.voices[k].pedaled = true;
                    } else {
                        let v = self.voices.swap_remove(k);
                        self.release(v);
                    }
                }
            }
            MidiMessage::ControlChange { channel, controller, value } if ch_ok(channel, self.channel) => match controller {
                CC_SUSTAIN => {
                    self.pedal = value >= 64;
                    if !self.pedal {
                        let mut i = 0;
                        while i < self.voices.len() {
                            if self.voices[i].pedaled {
                                let v = self.voices.swap_remove(i);
                                self.release(v);
                            } else {
                                i += 1;
                            }
                        }
                    }
                }
                CC_ALL_SOUND_OFF | CC_ALL_NOTES_OFF => self.release_all(),
                _ => self.push_or_drop(Event::Cc { offset: 0, channel: 0, cc: controller, value: value as f32 / 127.0 }),
            },
            MidiMessage::PitchBend { channel, value } if ch_ok(channel, self.channel) => match self.bend {
                // a parameter chosen with `bend` takes the bend; otherwise the instrument gets
                // the engine's pitch bend event and its own bend range
                Some(t) => {
                    let x = (value as f64 + 8192.0) / 16383.0;
                    self.push_or_drop(Event::Param { offset: 0, id: t.param, value: t.min + x * (t.max - t.min) });
                }
                None => self.push_or_drop(Event::PitchBend { offset: 0, channel: 0, value: (value as f32 / 8192.0).clamp(-1.0, 1.0) }),
            },
            MidiMessage::ChannelPressure { channel, pressure } if ch_ok(channel, self.channel) => {
                self.push_or_drop(Event::ChannelPressure { offset: 0, channel: 0, value: pressure as f32 / 127.0 });
            }
            MidiMessage::PolyPressure { channel, key, pressure } if ch_ok(channel, self.channel) => {
                if let Some(v) = self.voices.iter().find(|v| v.channel == channel && v.key == key).copied() {
                    self.push_or_drop(Event::PolyPressure { offset: 0, key: v.sounding, channel: 0, id: v.id, value: pressure as f32 / 127.0 });
                }
            }
            _ => {}
        }
    }
}

/// The order the engine keeps within one offset (`Event::rank`).
fn key_of(e: &Event) -> (u32, u8) {
    (e.offset(), e.rank())
}

impl Device for Thru {
    fn info(&self) -> DeviceInfo {
        self.inner.info()
    }

    fn params(&self) -> Vec<ParamInfo> {
        let mut p = self.inner.params();
        p.push(ParamInfo::new(PARAM_ON, "Live input", "", 0.0, 1.0, 1.0).stepped(2));
        p.push(ParamInfo::new(PARAM_CHANNEL, "MIDI channel", "", 0.0, 16.0, 0.0).stepped(17));
        p.push(ParamInfo::new(PARAM_TRANSPOSE, "Transpose", "semitones", -24.0, 24.0, 0.0).stepped(49));
        p
    }

    fn prepare(&mut self, sample_rate: f64, max_block: usize) {
        self.inner.prepare(sample_rate, max_block);
        self.merged.reserve(MAX_EVENTS.saturating_sub(self.merged.capacity()));
    }

    fn latency(&self) -> u32 {
        self.inner.latency()
    }

    fn tail(&self) -> Tail {
        self.inner.tail()
    }

    fn process(&mut self, ctx: ProcessCtx<'_>) {
        self.mine.clear();
        // a transport jump releases the clips' notes and the live ones with them
        if ctx.events.iter().any(|e| matches!(e, Event::AllNotesOff { .. })) {
            self.voices.clear();
            self.pedal = false;
        }
        for _ in 0..PER_BLOCK {
            match self.live.peek() {
                // a release of a note that starts in this very block waits for the next block:
                // at one offset the engine would put the off before the on
                Ok(e) if self.waits_for_next_block(&e.message) => break,
                Ok(_) => {
                    if let Ok(e) = self.live.pop() {
                        self.message(e.message);
                    }
                }
                Err(_) => break,
            }
        }
        // a stable insertion sort (a few events; no allocation)
        for i in 1..self.mine.len() {
            let mut j = i;
            while j > 0 && self.mine[j - 1].rank() > self.mine[j].rank() {
                self.mine.swap(j - 1, j);
                j -= 1;
            }
        }
        // merge, in the order the engine uses: by offset, then offs before ons
        self.merged.clear();
        let (mut a, mut b) = (0usize, 0usize);
        while (a < ctx.events.len() || b < self.mine.len()) && self.merged.len() < self.merged.capacity() {
            let take_clip = match (ctx.events.get(a), self.mine.get(b)) {
                (Some(x), Some(y)) => key_of(x) <= key_of(y),
                (Some(_), None) => true,
                _ => false,
            };
            if take_clip {
                self.merged.push(ctx.events[a]);
                a += 1;
            } else {
                self.merged.push(self.mine[b]);
                b += 1;
            }
        }
        if a < ctx.events.len() || b < self.mine.len() {
            self.dropped += (ctx.events.len() - a + self.mine.len() - b) as u64;
        }
        let inner_ctx = ProcessCtx {
            frames: ctx.frames,
            input: ctx.input,
            output: ctx.output,
            sidechain: ctx.sidechain,
            events: &self.merged,
            automation: ctx.automation,
            transport: ctx.transport,
        };
        self.inner.process(inner_ctx);
    }

    fn reset(&mut self) {
        self.inner.reset();
        self.voices.clear();
        self.pedal = false;
    }

    fn param(&self, id: u32) -> f64 {
        match id {
            PARAM_ON => self.on as u8 as f64,
            PARAM_CHANNEL => self.channel as f64,
            PARAM_TRANSPOSE => self.transpose as f64,
            _ => self.inner.param(id),
        }
    }

    fn set_param(&mut self, id: u32, value: f64) {
        match id {
            PARAM_ON => self.on = value >= 0.5,
            PARAM_CHANNEL => self.channel = value.round().clamp(0.0, 16.0) as u8,
            PARAM_TRANSPOSE => self.transpose = value.round().clamp(-24.0, 24.0) as i32,
            _ => self.inner.set_param(id, value),
        }
    }

    fn save_state(&self) -> Vec<u8> {
        let inner = self.inner.save_state();
        let mut out = Vec::with_capacity(12 + inner.len());
        out.extend_from_slice(b"THRU");
        out.push(self.on as u8);
        out.push(self.channel);
        out.push(self.transpose as i8 as u8);
        out.extend_from_slice(&(inner.len() as u32).to_le_bytes());
        out.extend_from_slice(&inner);
        out
    }

    fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        if data.len() < 11 || &data[..4] != b"THRU" {
            return self.inner.load_state(data);
        }
        self.on = data[4] != 0;
        self.channel = data[5].min(16);
        self.transpose = (data[6] as i8 as i32).clamp(-24, 24);
        let n = u32::from_le_bytes(data[7..11].try_into().unwrap()) as usize;
        if data.len() != 11 + n {
            return Err("the thru state has the wrong length".into());
        }
        self.inner.load_state(&data[11..])
    }
}
