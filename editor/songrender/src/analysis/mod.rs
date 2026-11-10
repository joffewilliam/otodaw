//! The audio measurements the sample edits need, ported from the Python tools:
//!
//! - `pitch`: root note (`edit.measure_root` on `analysis.yin_pitch`).
//! - `key`: chroma key (`sample_analysis.chroma_key`).
//! - `onsets`: transient slices for `chop onsets` (`edit.onsets`).
//! - `tones`: the steady tones of a sound, for the key check.
//! - `level`: peak, RMS and short-term loudness (`sample_analysis.short_term_lufs`).

pub mod key;
pub mod level;
pub mod onsets;
pub mod pitch;
pub mod slices;
pub mod tones;

pub use key::{chroma_key, Key};
pub use level::{peak, peak_db, rms, rms_db, short_term_lufs};
pub use onsets::onsets;
pub use pitch::{measure_root, yin_pitch};
