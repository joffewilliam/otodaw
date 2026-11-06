//! Built-in instruments for the engine (docs/instruments.md): a sampler with key maps and slice
//! mode, a 16-pad drum sampler, and a subtractive and wavetable synth with factory presets.
//! Each is an `engine::Device`: real-time safe, parameters with names and ranges for
//! automation, state save and load.

pub mod alloc;
pub mod env;
pub mod filter;
pub mod params;
pub mod sample;
pub mod sampler;
pub mod slices;
pub mod util;

pub use sample::{Interp, SampleBuf};
pub use sampler::{Sampler, Slice, Zone};
pub use slices::DetectOptions;
