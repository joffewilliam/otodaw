//! Audio export (docs/app_shell.md, File > Export audio...): what the window asks the renderer
//! for, and what comes back. The renderer (`seams::Renderer::export`) renders the range once and
//! writes the mix, the stems and the measure report, reporting progress and honouring a cancel.

use std::path::PathBuf;

/// The file format of the mix and the stems.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// WAV, 16-bit PCM.
    Wav16,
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
            Format::Wav16 | Format::Wav24 | Format::Wav32f => "wav",
            Format::Mp3 => "mp3",
            Format::Flac => "flac",
            Format::Ogg => "ogg",
            Format::Midi => "mid",
        }
    }
}

/// The sample rates an export can be written at.
pub const RATES: [u32; 4] = [44100, 48000, 88200, 96000];
/// The sample rate the renderer works at, and the rate an export has without a choice.
pub const RENDER_RATE: u32 = 48000;
/// The MP3 bit rates (kbps). 320 is the one an export has without a choice.
pub const KBPS: [u32; 4] = [128, 192, 256, 320];
/// The sample rates MPEG-1 Layer III can hold (of `RATES`).
pub const MP3_RATES: [u32; 2] = [44100, 48000];

/// Noise added before the cut to fewer bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dither {
    Off,
    /// Triangular noise, two least significant bits wide.
    Tpdf,
}

/// The choices of an export beyond its format. `None` is the default for the format.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExportOptions {
    /// The sample rate of the files in Hz: one of `RATES` (default 48000). The renderer works at
    /// 48 kHz; any other rate is the final mix (and each stem) resampled.
    pub rate: Option<u32>,
    /// Dither of a 16-bit WAV (default `Tpdf`). Formats that keep the render's bits take none.
    pub dither: Option<Dither>,
    /// The MP3 bit rate: one of `KBPS` (default 320).
    pub kbps: Option<u32>,
}

/// An `ExportOptions` with the defaults filled in, for a format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Resolved {
    pub rate: u32,
    pub dither: bool,
    pub kbps: u32,
}

impl ExportOptions {
    /// The options as the export uses them, or a plain sentence for the one that does not fit
    /// `format`.
    pub fn resolve(&self, format: Format) -> Result<Resolved, String> {
        let list = |v: &[u32], f: &dyn Fn(u32) -> String| v.iter().map(|x| f(*x)).collect::<Vec<_>>().join(", ");
        if format == Format::Midi {
            return match (self.rate, self.dither, self.kbps) {
                (None, None, None) => Ok(Resolved { rate: RENDER_RATE, dither: false, kbps: KBPS[3] }),
                _ => Err("A MIDI file has no sample rate, dither or bit rate.".into()),
            };
        }
        let rate = self.rate.unwrap_or(RENDER_RATE);
        if !RATES.contains(&rate) {
            return Err(format!("Sample rate {rate} Hz is not offered. Use {} Hz.", list(&RATES, &|x| x.to_string())));
        }
        if format == Format::Mp3 && !MP3_RATES.contains(&rate) {
            return Err(format!("MP3 can't be {rate} Hz. Use {} Hz.", list(&MP3_RATES, &|x| x.to_string())));
        }
        if let Some(k) = self.kbps {
            if format != Format::Mp3 {
                return Err("Only an MP3 has a bit rate.".into());
            }
            if !KBPS.contains(&k) {
                return Err(format!("{k} kbps is not offered. Use {} kbps.", list(&KBPS, &|x| x.to_string())));
            }
        }
        if self.dither.is_some() && format != Format::Wav16 {
            return Err("Only a 16-bit WAV has dither.".into());
        }
        Ok(Resolved { rate, dither: format == Format::Wav16 && self.dither != Some(Dither::Off), kbps: self.kbps.unwrap_or(KBPS[3]) })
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
    pub options: ExportOptions,
    /// A loop: the seconds of sound after the last bar (reverb, releases) that are added onto the
    /// start, so the file plays on repeat with no gap and no jump (None: no loop). The song given
    /// to the renderer holds only what the looped bars play (`export ... loop` cuts it).
    pub loop_tail_s: Option<f64>,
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
