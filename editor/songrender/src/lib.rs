//! Renders songs of the song model (`editor/model`) with the Rust engine (`editor/engine`), in
//! place of the Python renderer (`tools/music/daw/render.py`). docs/songrender.md.
//!
//! - `mapping`: the song as an engine graph, with stable node and device ids.
//! - `notes`, `duck`: the song's note-clip instrument and sidechain duck as engine devices.
//! - `render`, `master`: an offline render of a bar range and the master stage of render.py.
//! - plugins: hosted VST3 and CLAP plugins in songs.
//! - cache: the per-track render cache (a one-track change renders only what it feeds).
//! - `instfile`: instrument files (docs/instrument_files.md) as devices: decoding, zone loading, measured sound.
//! - `samples`: built samples as the mapping reads them.
//! - `resample`: scipy's resample_poly, for oversampled peaks, the bus clipper and rate changes.
//! - `compare`: figures for comparing two renders.
//! - `looped`: a bar range rendered as a seamless loop (its tail added onto its start).
//! - `measure`: the `measure` report and the genre check (ports of measure.py and genre_check.py).
//! - `seam`: the model's `Renderer` seam on this renderer, MP3 export, samples from the Python bridge.
//! - `edits`, `analysis`: the sample editor (each sample's edit chain, the shared cache, the
//!   `SampleBuilder` seam) and the measurements it needs.

pub mod analysis;
pub mod builtins;
pub mod cache;
pub mod compare;
pub mod edits;
pub mod duck;
pub mod instfile;
pub mod levels;
pub mod looped;
pub mod mapping;
pub mod measure;
pub mod master;
pub mod notes;
pub mod plugins;
pub mod spitfire;
pub mod render;
pub mod resample;
pub mod samples;
pub mod seam;
pub mod sfz;
pub mod sound_test;
pub mod taps;
pub mod words;

pub use mapping::{map_song, Ids, MapOptions, Mapped};
pub use cache::RenderCache;
pub use render::{render_song, render_song_cached, RenderConfig, RenderRequest, Rendered};
pub use edits::{EditConfig, Editor};
pub use samples::{Built, DumpSamples, SampleSource};
