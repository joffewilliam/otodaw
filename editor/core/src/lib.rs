//! The music editor's core (docs/editor.md, parts 2, 9 and 13): the player's mixer and live
//! master, the song file reader, and the render worker client. No UI and no sound card here, so
//! all of it runs in tests; the Tauri app (`editor/src-tauri`) adds the window and the device.

pub mod agent_files;
pub mod autorec;
pub mod backups;
pub mod browser;
pub mod builtin;
pub mod changelog;
pub mod credentials;
pub mod daw;
pub mod dictation;
pub mod engine;
pub mod export;
pub mod free_instruments;
pub mod live;
pub mod master;
pub mod mcp;
pub mod midi;
pub mod mixer;
pub mod onboarding;
pub mod options;
pub mod output;
pub mod peaks;
pub mod playback;
pub mod presets;
pub mod project;
pub mod recording;
pub mod repo;
pub mod samples_scan;
pub mod session;
pub mod settings;
pub mod song;
pub mod sound_prep;
pub mod spend;
pub mod undo;
pub mod versions;
pub mod wav;
pub mod word_bank;
pub mod worker;

// The limiter, the loudness meter and the resampler live in `editor/engine` (the lowest crate
// that needs them); they are re-exported here so `editor_core::limiter` and the others keep
// working.
// `::engine` is the engine crate (this crate has its own `engine` module)
pub use ::engine::{limiter, loudness, resample};
