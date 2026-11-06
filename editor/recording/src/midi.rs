//! MIDI input: list the ports, open one, and get its messages with a time stamp on the audio
//! clock.
//!
//! The port's callback (`MidiSink::handle`) parses the bytes into a `MidiMessage` on the stack,
//! stamps it with `clock::now_ns()` and pushes it into two lock-free queues: one for the control
//! thread (recording, MIDI learn), one for the audio thread (`thru::Thru`, live playing). It
//! does not allocate or lock. If a queue is full the message is dropped and counted.
//!
//! Time clock, active sensing and system exclusive messages are ignored. Running status is
//! handled by the driver: the callback gets whole messages. A note on with velocity 0 is a note
//! off.

use crate::clock::now_ns;
use midir::{Ignore, MidiInputConnection};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// A channel message. Channels are 0 to 15 (channel 1 is 0).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MidiMessage {
    NoteOn { channel: u8, key: u8, velocity: u8 },
    NoteOff { channel: u8, key: u8, velocity: u8 },
    /// -8192 to 8191, 0 at rest.
    PitchBend { channel: u8, value: i16 },
    ControlChange { channel: u8, controller: u8, value: u8 },
    ProgramChange { channel: u8, program: u8 },
    ChannelPressure { channel: u8, pressure: u8 },
    PolyPressure { channel: u8, key: u8, pressure: u8 },
}

pub const CC_SUSTAIN: u8 = 64;
pub const CC_ALL_SOUND_OFF: u8 = 120;
pub const CC_ALL_NOTES_OFF: u8 = 123;

impl MidiMessage {
    /// Parse one complete message. `None` for system messages and anything malformed.
    pub fn parse(bytes: &[u8]) -> Option<MidiMessage> {
        let status = *bytes.first()?;
        if status < 0x80 || status >= 0xF0 {
            return None;
        }
        let channel = status & 0x0F;
        let d1 = bytes.get(1).copied().unwrap_or(0);
        let d2 = bytes.get(2).copied().unwrap_or(0);
        let need = match status >> 4 {
            0xC | 0xD => 2,
            _ => 3,
        };
        if bytes.len() < need || d1 > 127 || (need == 3 && d2 > 127) {
            return None;
        }
        Some(match status >> 4 {
            0x8 => MidiMessage::NoteOff { channel, key: d1, velocity: d2 },
            0x9 if d2 == 0 => MidiMessage::NoteOff { channel, key: d1, velocity: 0 },
            0x9 => MidiMessage::NoteOn { channel, key: d1, velocity: d2 },
            0xA => MidiMessage::PolyPressure { channel, key: d1, pressure: d2 },
            0xB => MidiMessage::ControlChange { channel, controller: d1, value: d2 },
            0xC => MidiMessage::ProgramChange { channel, program: d1 },
            0xD => MidiMessage::ChannelPressure { channel, pressure: d1 },
            0xE => MidiMessage::PitchBend { channel, value: (((d2 as i16) << 7) | d1 as i16) - 8192 },
            _ => return None,
        })
    }

    pub fn channel(&self) -> u8 {
        match *self {
            MidiMessage::NoteOn { channel, .. }
            | MidiMessage::NoteOff { channel, .. }
            | MidiMessage::PitchBend { channel, .. }
            | MidiMessage::ControlChange { channel, .. }
            | MidiMessage::ProgramChange { channel, .. }
            | MidiMessage::ChannelPressure { channel, .. }
            | MidiMessage::PolyPressure { channel, .. } => channel,
        }
    }

    /// The bytes of the message (for tests, and for sending on).
    pub fn bytes(&self) -> Vec<u8> {
        match *self {
            MidiMessage::NoteOn { channel, key, velocity } => vec![0x90 | channel, key, velocity],
            MidiMessage::NoteOff { channel, key, velocity } => vec![0x80 | channel, key, velocity],
            MidiMessage::PolyPressure { channel, key, pressure } => vec![0xA0 | channel, key, pressure],
            MidiMessage::ControlChange { channel, controller, value } => vec![0xB0 | channel, controller, value],
            MidiMessage::ProgramChange { channel, program } => vec![0xC0 | channel, program],
            MidiMessage::ChannelPressure { channel, pressure } => vec![0xD0 | channel, pressure],
            MidiMessage::PitchBend { channel, value } => {
                let v = (value as i32 + 8192) as u16;
                vec![0xE0 | channel, (v & 0x7F) as u8, (v >> 7) as u8]
            }
        }
    }
}

/// A message with the time the input callback saw it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MidiEvent {
    /// `clock::now_ns()` when the callback ran.
    pub ns: u64,
    /// The driver's own time stamp, microseconds since the port opened (0 when a test makes
    /// the event).
    pub device_us: u64,
    /// Index of the port the message came from (0 for the first one opened).
    pub port: u16,
    pub message: MidiMessage,
}

/// Counters the sink publishes.
#[derive(Default, Debug)]
pub struct MidiStats {
    pub received: AtomicU64,
    /// Messages dropped because a queue was full.
    pub dropped: AtomicU64,
    /// Bytes that were not a channel message.
    pub ignored: AtomicU64,
    /// Messages the audio thread's queue had no room for (the queue is never read until
    /// `take_live` is used).
    pub live_dropped: AtomicU64,
}

/// What a port's callback does with a message. Separate from the port so a test can call it.
pub struct MidiSink {
    port: u16,
    control: rtrb::Producer<MidiEvent>,
    live: Option<rtrb::Producer<MidiEvent>>,
    stats: Arc<MidiStats>,
}

impl MidiSink {
    /// Parse, stamp and queue one message. No allocation, no locks.
    pub fn handle(&mut self, device_us: u64, bytes: &[u8]) {
        self.handle_at(now_ns(), device_us, bytes);
    }

    /// The same with the time given.
    pub fn handle_at(&mut self, ns: u64, device_us: u64, bytes: &[u8]) {
        engine::rt::enter();
        match MidiMessage::parse(bytes) {
            None => {
                self.stats.ignored.fetch_add(1, Ordering::Relaxed);
            }
            Some(message) => {
                self.stats.received.fetch_add(1, Ordering::Relaxed);
                let e = MidiEvent { ns, device_us, port: self.port, message };
                if self.control.push(e).is_err() {
                    self.stats.dropped.fetch_add(1, Ordering::Relaxed);
                }
                if let Some(l) = self.live.as_mut() {
                    if l.push(e).is_err() {
                        self.stats.live_dropped.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        }
        engine::rt::leave();
    }
}

/// The two queues and the counters of one port, apart from the port itself.
pub struct MidiQueues {
    pub sink: MidiSink,
    pub control: rtrb::Consumer<MidiEvent>,
    pub live: rtrb::Consumer<MidiEvent>,
    pub stats: Arc<MidiStats>,
}

/// Make the sink and its queues (`capacity` messages each).
pub fn midi_queues(port: u16, capacity: usize) -> MidiQueues {
    let (cp, cc) = rtrb::RingBuffer::new(capacity);
    let (lp, lc) = rtrb::RingBuffer::new(capacity);
    let stats = Arc::new(MidiStats::default());
    MidiQueues { sink: MidiSink { port, control: cp, live: Some(lp), stats: stats.clone() }, control: cc, live: lc, stats }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MidiPortInfo {
    /// Position in the list (changes when devices come and go).
    pub index: usize,
    pub name: String,
}

pub fn list_input_ports() -> Result<Vec<MidiPortInfo>, String> {
    let input = midir::MidiInput::new("music-recording list").map_err(|e| e.to_string())?;
    let mut out = vec![];
    for (index, p) in input.ports().iter().enumerate() {
        out.push(MidiPortInfo { index, name: input.port_name(p).unwrap_or_else(|_| format!("port {index}")) });
    }
    Ok(out)
}

/// An open MIDI input port.
pub struct MidiInput {
    pub name: String,
    /// For the control thread: recording and MIDI learn.
    pub events: rtrb::Consumer<MidiEvent>,
    live: Option<rtrb::Consumer<MidiEvent>>,
    pub stats: Arc<MidiStats>,
    _connection: MidiInputConnection<()>,
}

impl MidiInput {
    /// Open the port at `index` of `list_input_ports`. `port` numbers the port in the events.
    pub fn open(index: usize, port: u16, capacity: usize) -> Result<MidiInput, String> {
        let mut input = midir::MidiInput::new("music-recording").map_err(|e| e.to_string())?;
        input.ignore(Ignore::All);
        let ports = input.ports();
        let p = ports.get(index).ok_or_else(|| format!("MIDI input {index} does not exist ({} ports)", ports.len()))?;
        let name = input.port_name(p).unwrap_or_else(|_| format!("port {index}"));
        let MidiQueues { mut sink, control, live, stats } = midi_queues(port, capacity);
        let connection = input
            .connect(p, "music-recording in", move |us, bytes, _| sink.handle(us, bytes), ())
            .map_err(|e| format!("{name}: {e}"))?;
        Ok(MidiInput { name, events: control, live: Some(live), stats, _connection: connection })
    }

    /// Open the first port whose name contains `name` (case-insensitive).
    pub fn open_by_name(name: &str, port: u16, capacity: usize) -> Result<MidiInput, String> {
        let want = name.to_lowercase();
        let ports = list_input_ports()?;
        let hit = ports.iter().find(|p| p.name.to_lowercase().contains(&want)).ok_or_else(|| format!("no MIDI input named \"{name}\" (found: {})", ports.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")))?;
        MidiInput::open(hit.index, port, capacity)
    }

    /// The queue for the audio thread, once: give it to `thru::Thru`.
    pub fn take_live(&mut self) -> Option<rtrb::Consumer<MidiEvent>> {
        self.live.take()
    }
}
