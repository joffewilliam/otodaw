//! Recording for the editor (docs/recording.md): audio input with monitoring and latency
//! compensation, punch, loop and count-in recording, the metronome, MIDI input and MIDI learn.
//!
//! The crate stands alone. The app wires it to the engine and the sound devices:
//!
//! - `stream::InputStream` opens an input device and feeds `input::InputProcessor`.
//! - `monitor::InputMonitor` and `metronome::Metronome` are engine `Device`s.
//! - `clock::OutputSync` goes in the output callback, after the engine fills a block.
//! - `session::Recorder` plans takes, drives the transport and collects the finished files.
//! - `midi::MidiInput`, `timeline::MidiClock`, `midi_record::MidiRecorder`, `thru::Thru`,
//!   `notetext::to_note_text` and `learn::MidiLearn` handle MIDI.

pub mod clock;
pub mod input;
pub mod latency;
pub mod learn;
pub mod loopback;
pub mod metronome;
pub mod midi;
pub mod midi_record;
pub mod monitor;
pub mod notetext;
pub mod ring;
pub mod session;
pub mod sim;
pub mod stream;
pub mod timeline;
pub mod thru;
pub mod writer;

/// The player's true-peak limiter source, included by path as the engine does: the resampler
/// below needs its Bessel function.
#[path = "../../core/src/limiter.rs"]
#[allow(dead_code)]
mod limiter;

/// The player's sample-rate converter (`editor/core/src/resample.rs`).
#[path = "../../core/src/resample.rs"]
pub mod resample;

pub use clock::{now_ns, sync_channel, OutputSync, SyncEntry, SyncReader};
pub use input::{ChannelMap, InputProcessor};
pub use latency::{Latency, LatencyState};
pub use learn::{Binding, MidiLearn};
pub use midi::{list_input_ports, midi_queues, MidiEvent, MidiInput, MidiMessage, MidiPortInfo};
pub use midi_record::{MidiOptions, MidiRecorder, MidiRecorderEvent, MidiTake, Quantize};
pub use notetext::{to_note_text, NoteTextExport, TextContext};
pub use thru::Thru;
pub use timeline::MidiClock;
pub use metronome::Metronome;
pub use monitor::InputMonitor;
pub use session::{RecordPlan, Recorder, RecorderEvent, Take};
pub use writer::WavFormat;
