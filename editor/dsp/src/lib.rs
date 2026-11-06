//! The editor's built-in effects (docs/dsp.md). Each effect is a `Device` for the audio engine,
//! with the parameter names, units and ranges of the Python effects in `tools/music/daw/fx.py`
//! where one exists there.

pub mod biquad;
pub mod common;
pub mod eq;
pub mod testutil;

pub use common::{Bank, Core, Fx, PDef};
pub use eq::ParametricEq;
