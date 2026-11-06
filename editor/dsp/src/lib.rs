//! The editor's built-in effects (docs/dsp.md). Each effect is a `Device` for the audio engine,
//! with the parameter names, units and ranges of the Python effects in `tools/music/daw/fx.py`
//! where one exists there.

pub mod biquad;
pub mod common;
pub mod delay;
pub mod distortion;
pub mod dynamics;
pub mod eq;
pub mod filter;
pub mod limiter;
pub mod oversample;
pub mod reverb;
pub mod testutil;

pub use common::{Bank, Core, Fx, PDef};
pub use delay::DelayFx;
pub use distortion::{Clipper, Saturation};
pub use dynamics::{Compressor, Gate};
pub use eq::ParametricEq;
pub use filter::FilterFx;
pub use limiter::LimiterFx;
pub use reverb::ReverbFx;
