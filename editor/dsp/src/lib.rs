//! The editor's built-in effects (docs/dsp.md). Each effect is a `Device` for the audio engine,
//! with the parameter names, units and ranges of the Python effects in `tools/music/daw/fx.py`
//! where one exists there.

pub mod bandcomp;
pub mod biquad;
pub mod bitcrush;
pub mod common;
pub mod convolution;
pub mod crossover;
pub mod delay;
pub mod distortion;
pub mod dynamics;
pub mod eq;
pub mod filter;
mod ladder_table;
pub mod lfofx;
pub mod limiter;
pub mod midside;
pub mod modfx;
pub mod multiband;
pub mod oversample;
pub mod pitch;
pub mod pitchfix;
pub mod plate;
pub mod reverb;
mod reverb_gain;
pub mod spec;
pub mod stepgate;
pub mod splitter;
pub mod stereo;
pub mod tape;
pub mod testutil;
pub mod spectrum;
pub mod transient;
pub mod vocoder;

pub use bitcrush::BitcrushFx;
pub use common::{Bank, Core, Fx, PDef};
pub use convolution::ConvolutionFx;
pub use delay::DelayFx;
pub use distortion::{Clipper, Saturation};
pub use dynamics::{Compressor, Gate};
pub use eq::ParametricEq;
pub use filter::FilterFx;
pub use lfofx::{AutoPanFx, TremoloFx};
pub use limiter::LimiterFx;
pub use midside::MidSideFx;
pub use modfx::{ChorusFx, FlangerFx, PhaserFx};
pub use multiband::MultibandFx;
pub use bandcomp::BandCompFx;
pub use pitch::PitchShiftFx;
pub use pitchfix::PitchFixFx;
pub use splitter::SplitterFx;
pub use plate::PlateFx;
pub use reverb::ReverbFx;
pub use stepgate::StepGateFx;
pub use stereo::{UtilityFx, WidthFx};
pub use tape::TapeFx;
pub use spectrum::SpectrumFx;
pub use transient::TransientFx;
pub use vocoder::VocoderFx;

use engine::device::Device;

/// A constructor for one effect.
pub type Ctor = fn() -> Box<dyn Device>;

/// Every effect with its name as the song model calls it: `(name, constructor)`. The names are
/// the Python effect names where the effect exists there.
pub fn catalog() -> Vec<(&'static str, Ctor)> {
    vec![
        ("eq", || Box::new(ParametricEq::new())),
        ("comp", || Box::new(Compressor::new())),
        ("ott", || Box::new(MultibandFx::new())),
        ("limiter", || Box::new(LimiterFx::new())),
        ("clip", || Box::new(Clipper::new())),
        ("sat", || Box::new(Saturation::new())),
        ("filter", || Box::new(FilterFx::new())),
        ("gate", || Box::new(Gate::new())),
        ("chorus", || Box::new(ChorusFx::new())),
        ("flanger", || Box::new(FlangerFx::new())),
        ("phaser", || Box::new(PhaserFx::new())),
        ("delay", || Box::new(DelayFx::new())),
        ("reverb", || Box::new(ReverbFx::new())),
        ("plate", || Box::new(PlateFx::new())),
        ("convolution", || Box::new(ConvolutionFx::new())),
        ("vocoder", || Box::new(VocoderFx::new())),
        ("spectrum", || Box::new(SpectrumFx::new())),
        ("width", || Box::new(WidthFx::new())),
        ("crush", || Box::new(BitcrushFx::new())),
        ("pitch", || Box::new(PitchShiftFx::new())),
        ("gain", || Box::new(UtilityFx::new())),
        ("transient", || Box::new(TransientFx::new())),
        ("tremolo", || Box::new(TremoloFx::new())),
        ("autopan", || Box::new(AutoPanFx::new())),
        ("midside", || Box::new(MidSideFx::new())),
        ("stepgate", || Box::new(StepGateFx::new())),
        ("tape", || Box::new(TapeFx::new())),
        ("multiband", || Box::new(BandCompFx::new())),
        ("splitter", || Box::new(SplitterFx::new())),
        ("pitchfix", || Box::new(PitchFixFx::new())),
    ]
}

/// Build an effect by name and set parameters by name (values are clamped to the range).
pub fn make(name: &str, settings: &[(&str, f64)]) -> Result<Box<dyn Device>, String> {
    let (_, ctor) = catalog().into_iter().find(|(n, _)| *n == name).ok_or_else(|| format!("no effect '{name}'"))?;
    let mut d = ctor();
    let ps = d.params();
    for (k, v) in settings {
        let p = ps.iter().find(|p| p.name == *k).ok_or_else(|| format!("{name} has no parameter '{k}'"))?;
        d.set_param(p.id, p.clamp(*v));
    }
    Ok(d)
}
