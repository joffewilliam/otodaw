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

/// What one slice of a built sample measures. `slice` and `chop` turn these into words.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliceFacts {
    /// Seconds from the start of the sample.
    pub start_s: f64,
    /// Peak over both channels, in dBFS.
    pub peak_db: f64,
    /// The loudest 25 ms of the slice, RMS in dBFS.
    pub loudest_db: f64,
    /// Half of the slice's energy is below this frequency, in Hz (0 for digital silence).
    pub median_hz: f64,
    /// How far the level jumps, in dB, at the slice's first attack that reaches near its loudest
    /// (0 when the slice starts in a sound and only falls).
    pub rise_db: f64,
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
    /// Write the built sample as a 32-bit float WAV (nothing is rounded or clipped).
    fn write_wav32(&mut self, song: &Song, name: &str, path: &Path) -> SR<()>;
    /// Measurements of each slice of the whole sample `name`, in slice order. Empty when the
    /// sample has no slices or this backend doesn't measure them.
    fn slice_facts(&mut self, _song: &Song, _name: &str) -> SR<Vec<SliceFacts>> {
        Ok(vec![])
    }
    /// The pitch classes of the sound's steady tones, for checking a long sound against a
    /// scale. None when this backend doesn't measure them.
    fn pitch_classes(&mut self, _song: &Song, _name: &str) -> SR<Option<crate::theory::PitchRead>> {
        Ok(None)
    }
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
    /// `render` with stems, for the checks that read them (`levels`, `done`, the check after a
    /// batch). The renderer may keep the stems' figures (`engine::stem_figures`) in the stems
    /// folder in place of the stem WAVs, which the checks read the same answers from. As written
    /// here it writes the WAVs.
    fn render_for_checks(&mut self, song: &Song, first: i64, last: i64, out: &Path, mp3: bool) -> SR<RenderReport> {
        self.render(song, first, last, out, mp3, true)
    }
    /// Per plain track, per bar first..=last: is the track's stem above `floor_db` RMS in that bar.
    fn sounding(&mut self, song: &Song, first: i64, last: i64, floor_db: f64) -> SR<IndexMap<String, Vec<bool>>>;
    /// The measure report's lines (measure.py: layers, levels, key, clipping, gain staging).
    fn measure(&mut self, song: &Song, first: i64, last: i64) -> SR<Vec<String>>;
    /// The key check of the last `measure` or the last `render` with stems: the key lines and
    /// the problems among them, with their tracks. Its `time` and `mix` are left for the command
    /// to fill. None when this renderer has no key check.
    fn key_check(&mut self) -> Option<crate::render_check::KeyCheck> {
        None
    }
    /// Export audio (`export.rs`): render the range once and write the mix, the stems and the
    /// measure report to `spec.dir`. Files appear under their final names only when the whole
    /// export worked; a cancel or an error leaves none.
    fn export(&mut self, _song: &Song, _spec: &crate::export::ExportSpec, _ctl: &mut dyn crate::export::ExportCtl) -> Result<crate::export::ExportReport, crate::export::ExportError> {
        Err(crate::export::ExportError::Failed(NO_AUDIO.into()))
    }
}

/// What a library search found, as library.search returns it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    /// One page of the records that fit, ordered by how well they fit. Records that fit equally
    /// come in a fixed order that spreads them over the packs and over dark and bright, short
    /// and long.
    pub rows: Vec<PyVal>,
    /// How many records fit, on all pages.
    pub total: usize,
    /// The search words that fit no record and were left out.
    pub unused: Vec<String>,
}

/// The sample library. Queries and records are the library's own fields (`library.py`), held
/// as Python-style values so the command layer can read and print them.
pub trait Library {
    /// `find` words -> query fields (`type`, `words`, `key`, `limit` ...), as library.parse_cli_query.
    fn parse_query(&mut self, args: &[String]) -> SR<IndexMap<String, PyVal>>;
    /// The records that fit, as library.search(**query).
    fn search(&mut self, query: &IndexMap<String, PyVal>) -> SR<Found>;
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
    fn write_wav32(&mut self, _: &Song, _: &str, _: &Path) -> SR<()> {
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
    fn search(&mut self, _: &IndexMap<String, PyVal>) -> SR<Found> {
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

/// One installed plugin, as the plugin list knows it.
#[derive(Clone, Debug, PartialEq)]
pub struct PluginDesc {
    /// `vst3:<class id>` or `clap:<plugin id>`.
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub version: String,
    /// `vst3` or `clap`.
    pub format: String,
    /// `instrument` or `effect`.
    pub kind: String,
    pub category: String,
}

/// One parameter of a plugin. Values are plain, `min..max`; `steps` > 0: whole steps.
#[derive(Clone, Debug, PartialEq)]
pub struct PluginParamDesc {
    pub id: u32,
    pub name: String,
    pub unit: String,
    pub min: f64,
    pub max: f64,
    pub default: f64,
    /// 0 = continuous; n = n + 1 values from min to max.
    pub steps: u32,
    pub read_only: bool,
    /// The plugin's group for it ("" = none).
    pub group: String,
}

/// What a test note showed about a sound.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SoundFacts {
    pub sounds: bool,
    /// The lowest and highest test notes that played.
    pub low: i64,
    pub high: i64,
    pub attack_ms: i64,
    /// A held note keeps playing, rather than fading out.
    pub sustains: bool,
    /// Milliseconds a held note plays before its recording ends: the shortest of an instrument
    /// file's notes that don't loop. 0 = it plays for as long as it is held, or not measured.
    pub hold_ms: i64,
    /// dark, warm or bright.
    pub tone: String,
    /// How long the plugin took to load this sound before it played.
    pub load_ms: u64,
    /// The same for two sounds of a plugin that play the same audio.
    pub fingerprint: String,
    /// The mean frequency of the test note in Hz: higher is brighter. 0 = not measured.
    pub mean_hz: f64,
    /// Milliseconds a held note takes to fall to a tenth of its peak. 0 = it holds, or not measured.
    pub decay_ms: i64,
    /// How much like noise the sound is: 0 is a pure tone, 1 is noise. 0 also when not measured.
    pub noise: f64,
    /// How the pitch heard relates to the key played. "" = not measured. "follows" = one clear
    /// pitch that moves with the key. "fixed" = the same pitch on every key. "many" = more than one
    /// pitch on one key, or a pitch that changes (a chord, an arpeggio, a sequence). "none" = no
    /// clear pitch.
    pub pitch: String,
    /// For "follows": whole semitones the sound is above the key played (12 = an octave up).
    pub off_semis: i64,
    /// For "follows": the cents left after `off_semis`, -50 to 50.
    pub off_cents: f64,
    /// The test heard nothing before its wait ran out: the sound may still have been loading.
    /// `sounds` is false, nothing else is measured and no result is kept, so the sound is tested
    /// again later.
    pub not_loaded: bool,
}

/// A sampled instrument on this computer that a plugin plays: `track set <t>
/// instrument=plugin:"<plugin>" preset="<name>"`.
#[derive(Clone, Debug, PartialEq)]
pub struct SampledDesc {
    pub plugin: String,
    pub plugin_id: String,
    pub name: String,
    /// What it is, or empty when nothing is known but its name.
    pub about: String,
    /// The notes it plays, as MIDI numbers, or empty when unknown.
    pub keys: String,
}

/// The installed VST3 and CLAP plugins: what `fx ... add plugin`, `track set instrument=plugin:`,
/// `fx set` on a plugin, `automate` on a plugin, `plugins` and `find plugin` need. The audio side
/// implements it (`editor/songrender/src/plugins.rs`); the model only names plugins, values and
/// state files.
pub trait Plugins {
    /// Every installed plugin with audio out.
    fn list(&mut self) -> SR<Vec<PluginDesc>>;
    /// The installed plugins the user blocked (Settings > Plugins). `list` leaves them out, so a
    /// command can say a plugin is blocked instead of missing.
    fn blocked(&mut self) -> SR<Vec<PluginDesc>> {
        Ok(vec![])
    }
    /// A plugin's parameters (loads it once; cached after).
    fn params(&mut self, id: &str) -> SR<Vec<PluginParamDesc>>;
    /// The names of the plugin's extra output buses (loads it).
    fn output_buses(&mut self, id: &str) -> SR<Vec<String>> {
        let _ = id;
        Err(SeamError::User(NO_PLUGINS.into()))
    }
    /// The factory presets the plugin's format exposes, by name.
    fn presets(&mut self, id: &str) -> SR<Vec<String>>;
    /// The plugin's whole state after loading a factory preset.
    fn preset_state(&mut self, id: &str, preset: &str) -> SR<Vec<u8>>;
    /// Play test notes on a plugin instrument with this preset (None: its default sound). None
    /// when this program can't test sounds.
    fn check_sound(&mut self, id: &str, preset: Option<&str>) -> SR<Option<SoundFacts>> {
        let _ = (id, preset);
        Ok(None)
    }
    /// Whether the result of `check_sound` for this sound is already kept, so a check costs
    /// nothing. False when this program keeps none.
    fn sound_checked(&mut self, id: &str, preset: Option<&str>) -> bool {
        let _ = (id, preset);
        false
    }
    /// The kept results of `check_sound` for these sounds (plugin id, preset), in the same order,
    /// without playing anything. None for a sound with no kept result, and for every sound when
    /// this program keeps none.
    fn kept_sounds(&mut self, sounds: &[(String, Option<String>)]) -> Vec<Option<SoundFacts>> {
        sounds.iter().map(|_| None).collect()
    }
    /// `check_sound` for the background tests: a sound that didn't load in time the last time
    /// (`SoundFacts::not_loaded`) is tested again with a longer wait, where `check_sound` leaves
    /// it. After a few tests without a sound it is kept as silent.
    fn check_sound_again(&mut self, id: &str, preset: Option<&str>) -> SR<Option<SoundFacts>> {
        self.check_sound(id, preset)
    }
    /// Test the sound now, whatever is kept, and keep the new result. None when this program
    /// can't test sounds.
    fn test_sound(&mut self, id: &str, preset: Option<&str>) -> SR<Option<SoundFacts>> {
        let _ = (id, preset);
        Ok(None)
    }
    /// The kept result of `check_sound` for this sound. Tests nothing.
    fn kept_sound(&mut self, id: &str, preset: Option<&str>) -> Option<SoundFacts> {
        let _ = (id, preset);
        None
    }
    /// Drop the kept results of every sound of the plugin, so they are tested again. The number
    /// of sounds that had one.
    fn forget_sounds(&mut self, id: &str) -> SR<usize> {
        let _ = id;
        Ok(0)
    }
    /// The sampled instruments that can play on this computer.
    fn sampled(&mut self) -> SR<Vec<SampledDesc>> {
        Ok(vec![])
    }
    /// Lines to add to a render's output (missing plugins, plugins that crashed or lost blocks
    /// in the render just made). Drains them.
    fn render_notes(&mut self) -> Vec<String> {
        vec![]
    }
}

pub const NO_PLUGINS: &str = "plugins need the Rust engine: run daw-rs-rust (or daw-rs --engine rust), or the editor";

/// No plugin host in this program.
pub struct NoPlugins;

impl Plugins for NoPlugins {
    fn list(&mut self) -> SR<Vec<PluginDesc>> {
        Err(SeamError::User(NO_PLUGINS.into()))
    }
    fn params(&mut self, _: &str) -> SR<Vec<PluginParamDesc>> {
        Err(SeamError::User(NO_PLUGINS.into()))
    }
    fn presets(&mut self, _: &str) -> SR<Vec<String>> {
        Err(SeamError::User(NO_PLUGINS.into()))
    }
    fn preset_state(&mut self, _: &str, _: &str) -> SR<Vec<u8>> {
        Err(SeamError::User(NO_PLUGINS.into()))
    }
}

type MakePlugins = fn() -> Box<dyn Plugins>;
static PLUGINS: std::sync::OnceLock<MakePlugins> = std::sync::OnceLock::new();

/// Set once at start by a program that hosts plugins (`daw-rs-rust`, the editor). Every
/// `Session` made after it gets a plugin list from `make`; before it, or without it, `NoPlugins`.
pub fn set_plugins(make: MakePlugins) {
    let _ = PLUGINS.set(make);
}

/// The plugin list for a new session.
pub fn make_plugins() -> Box<dyn Plugins> {
    match PLUGINS.get() {
        Some(f) => f(),
        None => Box::new(NoPlugins),
    }
}

/// One word cut from a vocal.
#[derive(Clone, Debug, PartialEq)]
pub struct WordTake {
    pub id: String,
    pub source: String,
    /// As transcribed.
    pub text: String,
    /// Where the cut starts in the source, in seconds.
    pub time: f64,
    pub length: f64,
    pub confidence: f64,
    /// The measured pitch as a MIDI number with cents, or None when it has no clear pitch.
    pub pitch: Option<f64>,
    /// Both edges fall in quiet audio.
    pub clean: bool,
}

/// What `words place` reads from a take's audio.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WordMeasure {
    /// K-weighted loudness of the part that sounds, in dB on the LUFS scale.
    pub loudness_db: f64,
    /// The highest sample, in dBFS.
    pub peak_db: f64,
    /// Seconds from the start of the cut to the rise of its first strong syllable.
    pub stress: f64,
}

/// One source in the word bank.
#[derive(Clone, Debug, PartialEq)]
pub struct WordSource {
    pub name: String,
    /// queued, downloading, separating, transcribing, cutting, ready or failed.
    pub status: String,
    pub words: usize,
    /// Why it failed, in a few words.
    pub error: String,
    /// How far the stage it is in has got, 0 to 1. 0 when the stage can't tell.
    pub progress: f64,
}

/// The word bank's audio and Python side (`editor/songrender/src/words`), for the `words` command.
pub trait WordBank {
    /// Queue a file, a folder or a YouTube link for background work; never waits for it. `raw`
    /// skips separating the vocals. One line per source.
    fn add(&mut self, target: &str, raw: bool) -> SR<Vec<String>>;
    fn remove(&mut self, source: &str) -> SR<()>;
    fn sources(&mut self) -> SR<Vec<WordSource>>;
    /// Every word of the ready sources (one source's, when named).
    fn takes(&mut self, source: Option<&str>) -> SR<Vec<WordTake>>;
    /// The take's audio file.
    fn wav(&mut self, take: &WordTake) -> SR<std::path::PathBuf>;
    /// Reads the take's audio. None when it is silent or can't be read: it then plays as cut.
    fn measure(&mut self, take: &WordTake) -> SR<Option<WordMeasure>>;
}

type MakeWordBank = fn(&Path) -> Box<dyn WordBank>;
static WORD_BANK: std::sync::OnceLock<MakeWordBank> = std::sync::OnceLock::new();

/// Set once at start by a program with the audio side. `make` gets the tools folder.
pub fn set_word_bank(make: MakeWordBank) {
    let _ = WORD_BANK.set(make);
}

/// The word bank exists only where its Python folder does, in a program that can run it.
pub fn word_bank_on(tools: &Path) -> bool {
    WORD_BANK.get().is_some() && tools.join("word_bank_venv").is_dir()
}

pub fn make_word_bank(tools: &Path) -> Option<Box<dyn WordBank>> {
    WORD_BANK.get().map(|f| f(tools))
}

impl Backends {
    pub fn none() -> Backends {
        Backends { samples: Box::new(NoAudio), render: Box::new(NoAudio), library: Box::new(NoAudio) }
    }
}
