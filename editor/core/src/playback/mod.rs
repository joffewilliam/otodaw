//! The song played live by the Rust engine (docs/editor.md part 2, docs/engine.md): the song is
//! mapped to an engine graph (`songrender::map_song`) on open and after every change, samples are
//! built on a thread of their own (`samples`), and the graph plays in the sound device's callback
//! with the song's master stage on the master node (`master`). A change plays from the next bar;
//! unchanged devices keep their state.
//!
//! - `player`: the control side (mapping, transport, solo, fader previews, meters) and the port
//!   the device callback runs.
//! - `samples`: the sample builds and the master level from an offline render.
//! - `master`: the master stage as a stream.

pub mod master;
pub mod player;
pub mod samples;

pub use player::{Player, Port};
