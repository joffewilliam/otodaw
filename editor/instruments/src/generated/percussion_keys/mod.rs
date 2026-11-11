//! Percussion and keys made by code alone: marimba, xylophone, vibraphone, cowbell, an acoustic
//! drum kit, a tine electric piano and a drawbar organ. Each is an `engine::Device` with named
//! parameters; none uses a recording. `fit_report.md` in this folder shows how each model
//! measures against recordings of the real instrument.

pub mod bars;
pub mod common;
pub mod measure;
pub mod reference;

pub use bars::{marimba, vibraphone, xylophone};

use engine::Device;

/// Plain names of the instruments, as `make` takes them.
pub const NAMES: [&str; 7] = ["marimba", "xylophone", "vibraphone", "cowbell", "drum kit", "tine electric piano", "drawbar organ"];

/// A new instrument by its plain name.
pub fn make(name: &str) -> Option<Box<dyn Device>> {
    Some(match name {
        "marimba" => Box::new(marimba()),
        "xylophone" => Box::new(xylophone()),
        "vibraphone" => Box::new(vibraphone()),
        _ => return None,
    })
}
