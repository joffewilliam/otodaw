//! Out-of-process plugin hosting for the music editor.
//!
//! - `music-plughost.exe` (this crate's binary) loads VST3 and CLAP plugins. A plugin that
//!   crashes takes down only its host process.
//! - `client` is what the app links: start a host, load a plugin, prepare, process audio and
//!   events through shared memory, parameters, state, the plugin's editor window, crash
//!   detection and restart.
//! - `scan` finds plugins in folders, one short-lived host process per file with a time limit,
//!   and caches what it found.
//!
//! See `docs/plughost.md` for the processes, the protocol and measured numbers.

#![cfg(windows)]

pub mod client;
pub mod protocol;
pub mod scan;
pub mod shm;
pub mod sizing;
#[doc(hidden)]
pub mod win;

pub use client::{Deadline, Error, Event, EventKind, HostOptions, NoteExpression, HostProcess, ParamChange, Plugin, PluginRef, ProcessSetup, Remote, Stats, Status, Transport};
pub use protocol::{BusInfo, EditorFit, Format, Kind, Notice, ParamInfo, PluginInfo};
