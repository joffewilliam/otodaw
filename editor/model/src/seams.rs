//! The seams between the command layer and the audio side. The model never touches audio itself:
//! every command that needs a built sample, a render, a measurement or the sample library calls
//! one of these traits. The audio engine (`editor/engine`) and the library (`editor/library`)
//! implement them; until they do, `daw-rs` backs them with the Python tools (`pybridge`).
//!
//! | Trait | Used by |
//! |---|---|
//! | `SampleBuilder` | `sample`, `synth`, `clip` (add and `set sample=` with a slice), `pattern` (slices), `audition`, `clip split` of a looped clip |
//! | `Renderer` | `render`, `measure`, `show sound`, `show sections` |
//! | `Library` | `find`, `audition <library id>`, `sample <name> <library id>` |

use crate::py::PyVal;
use crate::song::Song;
use indexmap::IndexMap;
use std::path::Path;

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
    /// Slices as [start, end) frames of the whole sample (empty without a `chop` edit).
    pub slices: Vec<(usize, usize)>,
    /// Seconds the build took (0 when it came from a cache).
    pub build_s: f64,
}

/// A key read from audio: root pitch class 0-11, "major" or "minor", correlation 0-1.
#[derive(Clone, Debug, PartialEq)]
pub struct KeyRead {
    pub pc: Option<i64>,
    pub mode: String,
    pub corr: f64,
}

/// Builds song samples: runs a sample's edit chain (tune, pitch, stretch, trim, fade, reverse,
/// chop, layer, drive, normalize, resample synth|track|group) on its source and measures the
/// result. `name` is a song sample or a slice (`bass.3`). Errors are the edit's message
/// (`slice 9: the sample has 8 slices (0..7)`), shown to the user as they are.
pub trait SampleBuilder {
    fn build(&mut self, song: &Song, name: &str) -> Result<BuiltSample, String>;
    /// The root note as a MIDI number with cents (edit.measure_root), or None.
    fn root_midi(&mut self, song: &Song, name: &str) -> Result<Option<f64>, String>;
    /// The key of a long sound (sample_analysis.chroma_key on the mono mix).
    fn chroma_key(&mut self, song: &Song, name: &str) -> Result<KeyRead, String>;
    /// Write the built sample as a 24-bit WAV.
    fn write_wav(&mut self, song: &Song, name: &str, path: &Path) -> Result<(), String>;
}

/// The figures of one render.
#[derive(Clone, Debug, Default)]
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
    /// Render bars first..=last, write `out` (WAV, and MP3 beside it when `mp3`) and the stems
    /// (`<out stem>_stems/<track>.wav`) when `stems`.
    fn render(&mut self, song: &Song, first: i64, last: i64, out: &Path, mp3: bool, stems: bool) -> Result<RenderReport, String>;
    /// Per plain track, per bar: is the track's stem above `floor_db` RMS in that bar.
    fn sounding(&mut self, song: &Song, first: i64, last: i64, floor_db: f64) -> Result<IndexMap<String, Vec<bool>>, String>;
    /// measure.measure(song, bars).lines(): the plain problems list.
    fn measure(&mut self, song: &Song, first: i64, last: i64) -> Result<Vec<String>, String>;
}

/// The sample library. Queries and records are the library's own fields (`library.py`), held
/// as Python-style values so the command layer can read and print them.
pub trait Library {
    /// library.parse_cli_query: `find` words -> query fields (`type`, `words`, `key`, `limit` ...).
    fn parse_query(&mut self, args: &[String]) -> Result<IndexMap<String, PyVal>, String>;
    /// library.find(**query): records best first.
    fn find(&mut self, query: &IndexMap<String, PyVal>) -> Result<Vec<PyVal>, String>;
    /// library.table(rows, show_tune).
    fn table(&mut self, rows: &[PyVal], show_tune: bool) -> Result<String, String>;
    /// library.get(id).
    fn get(&mut self, id: &str) -> Result<Option<PyVal>, String>;
    /// Every library id, in index order (for resolving a unique end of an id).
    fn ids(&mut self) -> Result<Vec<String>, String>;
}

/// All three seams for one session.
pub struct Backends {
    pub samples: Box<dyn SampleBuilder>,
    pub render: Box<dyn Renderer>,
    pub library: Box<dyn Library>,
}

/// A backend with no audio and no library: every call fails with a plain message. For tests of
/// commands that need none of it, and for tools that only edit the song.
pub struct NoAudio;

const NO: &str = "this build has no audio engine or sample library";

impl SampleBuilder for NoAudio {
    fn build(&mut self, _: &Song, _: &str) -> Result<BuiltSample, String> {
        Err(NO.into())
    }
    fn root_midi(&mut self, _: &Song, _: &str) -> Result<Option<f64>, String> {
        Err(NO.into())
    }
    fn chroma_key(&mut self, _: &Song, _: &str) -> Result<KeyRead, String> {
        Err(NO.into())
    }
    fn write_wav(&mut self, _: &Song, _: &str, _: &Path) -> Result<(), String> {
        Err(NO.into())
    }
}

impl Renderer for NoAudio {
    fn render(&mut self, _: &Song, _: i64, _: i64, _: &Path, _: bool, _: bool) -> Result<RenderReport, String> {
        Err(NO.into())
    }
    fn sounding(&mut self, _: &Song, _: i64, _: i64, _: f64) -> Result<IndexMap<String, Vec<bool>>, String> {
        Err(NO.into())
    }
    fn measure(&mut self, _: &Song, _: i64, _: i64) -> Result<Vec<String>, String> {
        Err(NO.into())
    }
}

impl Library for NoAudio {
    fn parse_query(&mut self, _: &[String]) -> Result<IndexMap<String, PyVal>, String> {
        Err(NO.into())
    }
    fn find(&mut self, _: &IndexMap<String, PyVal>) -> Result<Vec<PyVal>, String> {
        Err(NO.into())
    }
    fn table(&mut self, _: &[PyVal], _: bool) -> Result<String, String> {
        Err(NO.into())
    }
    fn get(&mut self, _: &str) -> Result<Option<PyVal>, String> {
        Ok(None)
    }
    fn ids(&mut self) -> Result<Vec<String>, String> {
        Ok(vec![])
    }
}

impl Backends {
    pub fn none() -> Backends {
        Backends { samples: Box::new(NoAudio), render: Box::new(NoAudio), library: Box::new(NoAudio) }
    }
}
