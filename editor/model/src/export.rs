//! Audio export (docs/app_shell.md, File > Export audio...): what the window asks the renderer
//! for, and what comes back. The renderer (`seams::Renderer::export`) renders the range once and
//! writes the mix, the stems and the measure report, reporting progress and honouring a cancel.

use std::path::PathBuf;

/// The file format of the mix and the stems.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// WAV, 24-bit PCM.
    Wav24,
    /// WAV, 32-bit float.
    Wav32f,
    /// MP3, 320 kbps.
    Mp3,
    /// FLAC, 24-bit: the same numbers as the 24-bit WAV.
    Flac,
    /// Ogg Vorbis, variable bit rate (quality 0.6, about 192 kbps).
    Ogg,
    /// A Standard MIDI file of the note clips and patterns (`midifile`); no audio, no stems.
    Midi,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Format::Wav24 | Format::Wav32f => "wav",
            Format::Mp3 => "mp3",
            Format::Flac => "flac",
            Format::Ogg => "ogg",
            Format::Midi => "mid",
        }
    }
}

/// Which stems are written besides the mix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stems {
    None,
    /// One file per top-level output: each track that is in no group, each group and each return.
    Outputs,
    /// One file per track, group and return.
    Tracks,
}

/// One export: bars `first..=last` of the song, into `dir`.
#[derive(Clone, Debug, PartialEq)]
pub struct ExportSpec {
    /// The start of every file name: the project's name.
    pub name: String,
    pub format: Format,
    pub first: i64,
    pub last: i64,
    pub stems: Stems,
    /// The folder the files go in (made when it isn't there).
    pub dir: PathBuf,
}

/// What an export wrote.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExportReport {
    pub folder: PathBuf,
    /// Every file written: the mix first, then the stems, then the report.
    pub files: Vec<PathBuf>,
    pub first: i64,
    pub last: i64,
    /// Seconds of audio in each file.
    pub audio_s: f64,
    /// Seconds the export took.
    pub took_s: f64,
    pub lufs: f64,
    pub true_peak: f64,
    /// The render figures and the measure report (also written to the report file).
    pub lines: Vec<String>,
    /// How many problems the measure report lists (0: none found).
    pub problems: usize,
    /// Why the measure report could not be made (the audio files are written anyway).
    pub measure_error: Option<String>,
    /// What the plugins said about the render (a plugin that is missing, or lost blocks). The
    /// caller that owns the plugins fills it in.
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ExportError {
    /// The caller cancelled. No file is left under its final name.
    Cancelled,
    /// A plain sentence for the user: the folder can't be written, a sample or plugin is
    /// missing, the range is outside the song.
    Failed(String),
}

impl std::fmt::Display for ExportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExportError::Cancelled => f.write_str("Export cancelled."),
            ExportError::Failed(m) => f.write_str(m),
        }
    }
}

/// What an export reports to and asks of its caller while it runs.
pub trait ExportCtl {
    /// `stage` is a short plain label ("Rendering"); `done` is the share of the whole export
    /// done, 0 to 1.
    fn progress(&mut self, stage: &str, done: f64);
    /// True once the caller wants the export to stop.
    fn cancelled(&self) -> bool;
}

/// No progress and no cancel.
pub struct NoCtl;

impl ExportCtl for NoCtl {
    fn progress(&mut self, _: &str, _: f64) {}
    fn cancelled(&self) -> bool {
        false
    }
}
