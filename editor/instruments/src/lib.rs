//! Built-in instruments for the engine (docs/instruments.md): a sampler with key maps and slice
//! mode, a 16-pad drum sampler, and a subtractive and wavetable synth with factory presets.
//! Each is an `engine::Device`: real-time safe, parameters with names and ranges for
//! automation, state save and load.

pub mod alloc;
pub mod blep;
pub mod env;
pub mod expr;
pub mod fft;
pub mod drums;
pub mod filter;
pub mod generated;
pub mod halfband;
pub mod lfo;
pub mod params;
pub mod sample;
pub mod sampler;
pub mod slices;
pub mod synth;
pub mod util;
pub mod wavetable;

pub use sample::SampleBuf;
pub use sampler::{Later, Sampler, Slice, Zone};
pub use drums::Drums;
pub use synth::Synth;
pub use slices::DetectOptions;
