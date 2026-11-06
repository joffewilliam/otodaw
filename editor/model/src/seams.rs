//! The seams between the command layer and the audio side. The model never touches audio itself:
//! every command that needs a built sample, a render, a measurement or the sample library calls
//! one of these traits. The audio engine (`editor/engine`) and the library implement them; until
//! they do, `daw-rs` backs them with the Python tools (`pybridge`, `tools/music/daw/rs_bridge.py`).
//!
//! | Trait | Used by |
//! |---|---|
//! | `SampleBuilder` | `sample`, `synth`, `clip` (add; `set sample=` with a slice), `pattern` (slices), `audition`, `clip split` of a looped audio clip |
//! | `Renderer` | `render`, `measure`, `show ... sound`, `show sections` |
//! | `Library` | `find`, `audition <library id>`, `sample <name> <library id>` |

use crate::py::PyVal;
use crate::song::Song;
use indexmap::IndexMap;
use std::path::Path;

/// Why a seam call failed.
#[derive(Clone, Debug, PartialEq)]
pub enum SeamError {
    /// A problem with the song or the request (a bad edit, a slice past the end, a missing
    /// file). Shown to the user with the command's usage, like any command error.
    User(String),
    /// A fault in the audio side itself: `<Type>: <message> (at <file>:<line>)`. Shown as an
    /// internal error; the song is unchanged.
    Internal(String),
}

pub type SR<T> = Result<T, SeamError>;

/// What the command layer reads from a built sample (a song sample after its edit chain, or one
/// slice of it).
#[derive(Clone, Debug, PartialEq)]
pub struct BuiltSample {
    /// Sample rate of the built audio.
    pub sr: u32,
    /// Length in frames.
    pub frames: usize,
    /// Peak over both channels, in dBFS (20*log10(max |x|), floored at 1e-12).
    pub peak_db: f64,
    /// Slices as [start, end) frames of the whole sample (empty without a `chop` edit). Filled
    /// for a whole sample; empty for a slice.
    pub slices: Vec<(usize, usize)>,
    /// Seconds the build took (0 when it came from a cache).
    pub build_s: f64,
}

/// A key read from audio: root pitch class 0-11 (None when unclear), "major" or "minor",
/// correlation 0-1.
#[derive(Clone, Debug, PartialEq)]
pub struct KeyRead {
    pub pc: Option<i64>,
    pub mode: String,
    pub corr: f64,
}

/// Builds song samples: runs a sample's edit chain (tune, pitch, stretch, trim, fade, reverse,
/// chop, layer, drive, normalize, resample synth|track|group) on its source and measures the
/// result. `name` is a song sample or a slice (`bass.3`).
pub trait SampleBuilder {
    fn build(&mut self, song: &Song, name: &str) -> SR<BuiltSample>;
    /// The root note as a MIDI number with cents (edit.measure_root), or None.
    fn root_midi(&mut self, song: &Song, name: &str) -> SR<Option<f64>>;
    /// The key of a long sound (sample_analysis.chroma_key on the mono mix).
    fn chroma_key(&mut self, song: &Song, name: &str) -> SR<KeyRead>;
    /// Write the built sample as a 24-bit WAV.
    fn write_wav(&mut self, song: &Song, name: &str, path: &Path) -> SR<()>;
}

/// The figures of one render.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RenderReport {
    /// Length of the rendered audio in seconds.
    pub audio_s: f64,
    /// Seconds the render took.
    pub took_s: f64,
    pub premaster_lufs: f64,
    pub premaster_peak: f64,
    pub master_gain_db: f64,
    pub limiter_gr_db: f64,
    pub clip_over_db: f64,
    pub clipped_samples_pct: f64,
    pub target_lufs: f64,
    pub lufs: f64,
    pub true_peak: f64,
    /// (bar, rms dB) for each rendered bar.
    pub bars: Vec<(i64, f64)>,
}

/// Renders and measures bar ranges of a song.
pub trait Renderer {
    /// Render bars first..=last, write `out` (24-bit WAV, and an MP3 beside it when `mp3`) and,
    /// when `stems`, each plain track to `<out folder>/<out stem>_stems/<track>.wav`.
    fn render(&mut self, song: &Song, first: i64, last: i64, out: &Path, mp3: bool, stems: bool) -> SR<RenderReport>;
    /// Per plain track, per bar first..=last: is the track's stem above `floor_db` RMS in that bar.
    fn sounding(&mut self, song: &Song, first: i64, last: i64, floor_db: f64) -> SR<IndexMap<String, Vec<bool>>>;
    /// The measure report's lines (measure.py: layers, levels, key, clipping, gain staging).
    fn measure(&mut self, song: &Song, first: i64, last: i64) -> SR<Vec<String>>;
}

/// The sample library. Queries and records are the library's own fields (`library.py`), held
/// as Python-style values so the command layer can read and print them.
pub trait Library {
    /// `find` words -> query fields (`type`, `words`, `key`, `limit` ...), as library.parse_cli_query.
    fn parse_query(&mut self, args: &[String]) -> SR<IndexMap<String, PyVal>>;
    /// Records best first, as library.find(**query).
    fn find(&mut self, query: &IndexMap<String, PyVal>) -> SR<Vec<PyVal>>;
    /// The result table, as library.table(rows, show_tune).
    fn table(&mut self, rows: &[PyVal], show_tune: bool) -> SR<String>;
    /// One record by its full id, as library.get(id).
    fn get(&mut self, id: &str) -> SR<Option<PyVal>>;
    /// Every library id, in index order (for resolving a unique end of an id).
    fn ids(&mut self) -> SR<Vec<String>>;
}

/// All three seams for one session (and the scratch copies it makes for offer checks).
pub struct Backends {
    pub samples: Box<dyn SampleBuilder>,
    pub render: Box<dyn Renderer>,
    pub library: Box<dyn Library>,
}

/// A backend with no audio and no library: every call fails with a plain message. For tests of
/// commands that need none of it, and for tools that only edit the song.
pub struct NoAudio;

pub const NO_AUDIO: &str = "this build has no audio engine or sample library";

fn no<T>() -> SR<T> {
    Err(SeamError::User(NO_AUDIO.into()))
}

impl SampleBuilder for NoAudio {
    fn build(&mut self, _: &Song, _: &str) -> SR<BuiltSample> {
        no()
    }
    fn root_midi(&mut self, _: &Song, _: &str) -> SR<Option<f64>> {
        no()
    }
    fn chroma_key(&mut self, _: &Song, _: &str) -> SR<KeyRead> {
        no()
    }
    fn write_wav(&mut self, _: &Song, _: &str, _: &Path) -> SR<()> {
        no()
    }
}

impl Renderer for NoAudio {
    fn render(&mut self, _: &Song, _: i64, _: i64, _: &Path, _: bool, _: bool) -> SR<RenderReport> {
        no()
    }
    fn sounding(&mut self, _: &Song, _: i64, _: i64, _: f64) -> SR<IndexMap<String, Vec<bool>>> {
        no()
    }
    fn measure(&mut self, _: &Song, _: i64, _: i64) -> SR<Vec<String>> {
        no()
    }
}

impl Library for NoAudio {
    fn parse_query(&mut self, _: &[String]) -> SR<IndexMap<String, PyVal>> {
        no()
    }
    fn find(&mut self, _: &IndexMap<String, PyVal>) -> SR<Vec<PyVal>> {
        no()
    }
    fn table(&mut self, _: &[PyVal], _: bool) -> SR<String> {
        no()
    }
    fn get(&mut self, _: &str) -> SR<Option<PyVal>> {
        Ok(None)
    }
    fn ids(&mut self) -> SR<Vec<String>> {
        Ok(vec![])
    }
}

impl Backends {
    pub fn none() -> Backends {
        Backends { samples: Box::new(NoAudio), render: Box::new(NoAudio), library: Box::new(NoAudio) }
    }
}
