//! The editor's real-time audio engine (docs/engine.md): a processing graph of tracks, groups
//! and returns with audio and note clips, device chains, sends, sidechains, automation and delay
//! compensation; a transport; the master stage; and an offline render that runs the same code.
//!
//! The song model (`editor/model`) maps a song onto a `GraphSpec`; `Engine` plays it and
//! `render` renders it.

pub mod arp;
pub mod automation;
pub mod clip;
pub mod demo;
pub mod device;
pub mod devices;
pub mod engine;
pub mod fft;
pub mod graph;
pub mod mix_check;
pub mod stem_balance;
pub mod stem_figures;
pub mod song_sound;
pub mod pool;
pub mod render;
pub mod rt;
pub mod smooth;
pub mod stretch;
pub mod time;

mod process;

/// The true-peak limiter. `editor/core` re-exports it for the player.
pub mod limiter;

/// BS.1770 loudness. `editor/core` re-exports it for the player.
pub mod loudness;

/// Sample-rate conversion for the sound device callbacks. `editor/core` re-exports it for the
/// player; `editor/recording` uses it for the input.
pub mod resample;

pub use automation::{Curve, Point, Shape};
pub use clip::{AudioClip, AudioData, ClipSet, Control, ControlKind, Note, NoteClip};
pub use device::{cc, Device, DeviceInfo, DeviceKind, Event, Expression, ParamInfo, ParamLane, ProcessCtx, Tail};
pub use engine::{AudioSide, Engine, EngineConfig};
pub use graph::{BusInput, DeviceId, DeviceSlot, DeviceSource, Graph, GraphError, GraphSpec, Lane, MasterStage, NodeId, NodeSpec, Output, SendSpec, SidechainSpec, Tap, Target};
pub use process::{Garbage, Shared};
pub use render::{render, render_graph, RenderOptions, RenderResult, Stem};
pub use time::{SigChange, TempoChange, TempoMap, Transport};
