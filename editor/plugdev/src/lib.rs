//! Hosted VST3 and CLAP plugins as engine devices (docs/plughost.md, "The engine adapter").
//!
//! - `PluginDevice` implements the engine's `Device` for a plugin that runs in the plugin host
//!   (`editor/plughost`): real-time safe, sample-accurate notes, set values and thinned
//!   automation, latency and tail, state, silence on a missed deadline or a crash.
//! - `PluginHandle` is its control side: notices (crash, stall, latency change), the plugin's own
//!   edits for automation recording, state while playing, the editor, restart after a crash.
//! - `PluginRegistry` turns the scanner's results into the list of plugins to offer.
//!
//! This crate depends on both `engine` and `plughost`, so neither depends on the other: the
//! engine stays free of process and pipe code, and the plugin host stays usable without the
//! engine (the scanner, tests, other hosts).

#![cfg(windows)]

pub mod convert;
pub mod device;
pub mod handle;
pub mod registry;
pub mod thin;

pub use convert::{ParamMap, Range};
pub use device::{DeviceOptions, DeviceStats, EditKind, Notice, ParamEdit, PluginDevice};
pub use handle::PluginHandle;
pub use registry::{FailedPlugin, PluginEntry, PluginRegistry};
pub use thin::{LaneState, Thinning};
