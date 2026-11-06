//! Renders songs of the song model (`editor/model`) with the Rust engine (`editor/engine`), in
//! place of the Python renderer (`tools/music/daw/render.py`). docs/songrender.md.
//!
//! - `mapping`: the song as an engine graph, with stable node and device ids.
//! - `notes`, `duck`: the song's note-clip instrument and sidechain duck as engine devices.
//! - `render`, `master`: an offline render of a bar range and the master stage of render.py.
//! - `samples`: built samples as the mapping reads them.
//! - `resample`: scipy's resample_poly, for oversampled peaks, the bus clipper and rate changes.
//! - `compare`: figures for comparing two renders.
//! - `edits`, `analysis`: the sample editor (each sample's edit chain, the shared cache, the
//!   `SampleBuilder` seam) and the measurements it needs.

pub mod analysis;
pub mod compare;
pub mod edits;
pub mod duck;
pub mod mapping;
pub mod master;
pub mod notes;
pub mod render;
pub mod resample;
pub mod samples;

pub use mapping::{map_song, Ids, MapOptions, Mapped};
pub use render::{render_song, RenderConfig, RenderRequest, Rendered};
pub use edits::{EditConfig, Editor};
pub use samples::{Built, DumpSamples, SampleSource};
