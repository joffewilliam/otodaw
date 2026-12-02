//! The song file: load, check and save `songs/<name>.song.toml` (port of tools/music/daw/song.py).
//!
//! Every key is listed below. Unknown keys are errors. Saving writes the keys in a fixed order and
//! leaves out keys at their default, byte for byte as song.py writes them, so a small edit makes a
//! small diff and the Python and Rust tools can take turns on one file.

use crate::autoclip::AutoClip;
use crate::py::{self, PyVal};
use crate::timing::{SigMark, TempoMark, Timing, SIG_DENS};
use crate::{edit, fx, roll, theory};
use indexmap::{IndexMap, IndexSet};
use regex::Regex;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const KINDS: [&str; 3] = ["track", "group", "return"];
pub const TRACK_PARAMS: [&str; 4] = ["volume_db", "pan", "polarity", "stereo_sep"];
/// A lane on a send's level, in dB: `send:<return>` is the param, with no fx.
pub const SEND_PARAM: &str = "send:";

/// The lane param of the send to `to`.
pub fn send_param(to: &str) -> String {
    format!("{SEND_PARAM}{to}")
}
/// Timing of a song whose bpm is not set yet.
pub const DEFAULT_BPM: f64 = 120.0;
pub const SIDECHAIN_DEFAULTS: [(&str, f64); 3] = [("depth_db", 6.0), ("attack_ms", 1.0), ("release_ms", 120.0)];
pub const AUDIO_CLIP_KEYS: [&str; 26] = [
    "track", "bars", "sample", "beat", "beats", "start", "loop", "gain_db", "fade_in_ms", "fade_out_ms", "reverse", "mute", "stretch",
    "fade_curve", "pan", "pitch", "transpose", "warp", "warp_bpm", "warp_markers", "take_group", "take", "name", "color", "filter_hz", "filter_q",
];
/// The keys of a pattern clip (`pattern` is set): one block that plays a pattern (docs/model.md).
pub const PATTERN_CLIP_KEYS: [&str; 8] = ["track", "bars", "pattern", "beat", "beats", "pattern_start", "loop", "mute"];
/// The longest clip name, in characters.
pub const CLIP_NAME_MAX: usize = 64;
/// An audio clip's `pitch` and `transpose` range, in semitones.
pub const CLIP_PITCH_RANGE: (f64, f64) = (-24.0, 24.0);
/// An audio clip's low-pass: `filter_hz` is the cutoff (0: no filter), `filter_q` the resonance.
pub const CLIP_FILTER_HZ: (f64, f64) = (20.0, 20000.0);
pub const CLIP_FILTER_Q: (f64, f64) = (0.5, 12.0);
/// The resonance of a clip's filter when none is given.
pub const CLIP_FILTER_Q_DEFAULT: f64 = 0.7;
/// The curves of a clip's fades: a straight line (the default) or equal power (a crossfade).
pub const FADE_CURVES: [&str; 2] = ["linear", "equal_power"];
/// The tempos an audio clip's `warp_bpm` can name.
pub const WARP_BPM_RANGE: (f64, f64) = (20.0, 999.0);
/// The shortest and longest an audio clip's `stretch` makes its sample (times its own length).
pub const STRETCH_RANGE: (f64, f64) = (0.25, 4.0);
pub const NOTE_CLIP_KEYS: [&str; 21] = [
    "track", "bars", "sample", "beat", "beats", "notes", "octave", "glide_ms", "velocity", "release_ms", "gain_db", "mute", "bend",
    "bend_range", "bend_loop", "controllers", "take_group", "take", "swing", "accent", "key",
];
/// A note clip's pitch bend range when the clip doesn't give one: semitones at full bend.
pub const BEND_RANGE: i64 = 2;
/// The largest bend range (the built-in synth's and sampler's `Bend range` go to 48).
pub const BEND_RANGE_MAX: i64 = 48;
pub const TRACK_KEYS: [&str; 21] = ["name", "kind", "group", "volume_db", "pan", "mute", "color", "instrument", "layer", "arp", "frozen", "sends", "sidechain", "fx", "polarity", "stereo_sep", "output_of", "swing", "accent", "job", "raw"];
/// The largest velocity scale in an `accent` list, and the most scales a list can have (a bar has
/// at most 192 steps).
pub const ACCENT_MAX: f64 = 2.0;
pub const ACCENT_LEN_MAX: usize = 192;
const PLUGIN_KEYS: [&str; 11] = ["name", "id", "format", "vendor", "version", "state", "preset", "samples", "params", "key_from", "multi_out"];
/// The formats of a `[plugins]` table: hosted VST3 and CLAP plugins, and the built-in instruments
/// (`builtin:synth`, `builtin:drums`, `builtin:sampler`; docs/instruments.md, "In songs").
pub const PLUGIN_FORMATS: [&str; 3] = ["vst3", "clap", "builtin"];
/// The formats of hosted plugins.
pub const HOSTED_FORMATS: [&str; 2] = ["vst3", "clap"];
/// What `fx = "instrument"` on an automation lane means: the track's plugin instrument.
pub const INSTRUMENT_FX: &str = "instrument";

/// A track color: `#rrggbb`, or empty for the editor's default.
pub fn color_ok(s: &str) -> bool {
    s.is_empty() || (s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit()))
}

pub type SongError = String;
pub(crate) type R<T> = Result<T, SongError>;

pub fn name_ok(s: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z0-9_\-]+$").unwrap()).is_match(s)
}

// ---------------------------------------------------------------- numbers that remember int or float
/// A number from the song file. Python keeps `3` and `3.0` apart when it writes them back, so this
/// does too; arithmetic uses `v`.
#[derive(Clone, Copy, Debug)]
pub struct Num {
    pub v: f64,
    pub int: bool,
}

impl PartialEq for Num {
    fn eq(&self, o: &Num) -> bool {
        self.v == o.v
    }
}

impl Num {
    pub fn f(v: f64) -> Num {
        Num { v, int: false }
    }
    pub fn i(v: i64) -> Num {
        Num { v: v as f64, int: true }
    }
    /// `str(v)` / `repr(v)`.
    pub fn repr(&self) -> String {
        if self.int {
            format!("{}", self.v as i64)
        } else {
            py::repr_f(self.v)
        }
    }
    /// `json.dumps(v)`.
    pub fn json(&self) -> String {
        self.pyval().json(false)
    }
    pub fn pyval(&self) -> PyVal {
        if self.int {
            PyVal::Int(self.v as i64)
        } else {
            PyVal::Float(self.v)
        }
    }
    /// changes._g: `{v:g}` for a float, str for an int.
    pub fn g_or_str(&self) -> String {
        if self.int {
            self.repr()
        } else {
            py::g(self.v)
        }
    }
}

/// song._val: one TOML value as song.py writes it.
pub fn val(v: &PyVal) -> String {
    match v {
        PyVal::Bool(b) => if *b { "true".into() } else { "false".into() },
        PyVal::Int(i) => i.to_string(),
        PyVal::Float(x) => {
            if x.is_finite() && *x == x.trunc() && x.abs() < 1e15 {
                py::f(*x, 1)
            } else {
                py::repr_f(py::round(*x, 6))
            }
        }
        PyVal::Str(s) => py::json_str(s, false),
        PyVal::List(l) => format!("[{}]", l.iter().map(val).collect::<Vec<_>>().join(", ")),
        PyVal::Dict(d) => {
            if d.is_empty() {
                "{}".into()
            } else {
                format!("{{ {} }}", d.iter().map(|(k, x)| format!("{} = {}", key(k), val(x))).collect::<Vec<_>>().join(", "))
            }
        }
        PyVal::None => "None".into(),
    }
}

fn key(k: &str) -> String {
    if name_ok(k) {
        k.to_string()
    } else {
        py::json_str(k, false)
    }
}

fn list_lines(k: &str, items: &[String]) -> String {
    if items.is_empty() {
        return format!("{k} = []");
    }
    let mut s = format!("{k} = [\n");
    for x in items {
        s.push_str(&format!("  {},\n", py::json_str(x, false)));
    }
    s.push(']');
    s
}

// ---------------------------------------------------------------- parts
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub name: String,
    pub bars: [i64; 2],
    /// The key the scale degrees of the note clips that start in this section read against;
    /// empty: the song key. A clip's own `key` comes first.
    pub key: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SongInfo {
    pub name: String,
    /// "" = not set.
    pub genre: String,
    /// None = not set.
    pub bpm: Option<Num>,
    /// "" = not set.
    pub key: String,
    pub bars: i64,
    pub sections: Vec<Section>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SampleDef {
    pub name: String,
    pub from: String,
    pub edits: Vec<String>,
    /// Per-slice settings (`slices = [{ slice = 3, pitch = 3.0 }]` in the file), sorted by slice,
    /// none of them all-default.
    pub slices: Vec<SliceSet>,
}

/// Most slices a sample can have (the `slice` command's limit); a settings entry names one of them.
pub const MAX_SLICES: i64 = 128;
/// A slice's pitch, in semitones.
pub const SLICE_PITCH: (f64, f64) = (-24.0, 24.0);
/// A slice's gain, in dB.
pub const SLICE_GAIN: (f64, f64) = (-60.0, 12.0);

/// What a slice plays with: pitch (semitones), gain (dB) and reverse. The defaults (0, 0, false)
/// are never written.
#[derive(Clone, Debug, PartialEq)]
pub struct SliceSet {
    pub slice: i64,
    pub pitch: Num,
    pub gain_db: Num,
    pub reverse: bool,
}

impl SliceSet {
    pub fn is_default(&self) -> bool {
        self.pitch.v == 0.0 && self.gain_db.v == 0.0 && !self.reverse
    }
    /// The file's table for it: the slice, then each value that isn't the default.
    pub fn pyval(&self) -> PyVal {
        let mut m = IndexMap::new();
        m.insert("slice".to_string(), PyVal::Int(self.slice));
        if self.pitch.v != 0.0 {
            m.insert("pitch".to_string(), self.pitch.pyval());
        }
        if self.gain_db.v != 0.0 {
            m.insert("gain_db".to_string(), self.gain_db.pyval());
        }
        if self.reverse {
            m.insert("reverse".to_string(), PyVal::Bool(true));
        }
        PyVal::Dict(m)
    }
}

impl SampleDef {
    /// The settings of slice `i` (the defaults when it has none).
    pub fn slice_set(&self, i: i64) -> SliceSet {
        self.slices.iter().find(|s| s.slice == i).cloned().unwrap_or(SliceSet { slice: i, pitch: Num::i(0), gain_db: Num::i(0), reverse: false })
    }
}

fn check_slices(slices: &[SliceSet], where_: &str) -> R<()> {
    let mut last = -1;
    for s in slices {
        let w = format!("{where_} slices[{}]", s.slice);
        if !(0..MAX_SLICES).contains(&s.slice) {
            return fail(&w, &format!("slice {} is outside 0 .. {}", s.slice, MAX_SLICES - 1));
        }
        if s.slice <= last {
            return fail(where_, &format!("slice {} appears twice or out of order", s.slice));
        }
        last = s.slice;
        num_chk(s.pitch, &format!("{w} pitch"), bf(SLICE_PITCH.0), bf(SLICE_PITCH.1))?;
        num_chk(s.gain_db, &format!("{w} gain_db"), bf(SLICE_GAIN.0), bf(SLICE_GAIN.1))?;
        if s.is_default() {
            return fail(&w, "all default: leave the entry out");
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub name: String,
    pub kind: String,
    pub group: String,
    pub volume_db: Num,
    pub pan: Num,
    pub mute: bool,
    /// `#rrggbb` the editor draws the track in; empty = its default color.
    pub color: String,
    pub sends: IndexMap<String, Num>,
    /// The sends (keys of `sends`) taken before the fader: `{ db = -12, pre = true }` in the file.
    /// A send not listed here is post-fader, which the file leaves unmarked.
    pub pre_sends: IndexSet<String>,
    /// `{ from = <track>, depth_db, attack_ms, release_ms }`; empty = no sidechain.
    pub sidechain: IndexMap<String, PyVal>,
    pub fx: Vec<String>,
    /// The key of the plugin in `[plugins]` that plays this track's note clips; empty = the
    /// note clips play their samples.
    pub instrument: String,
    /// The instrument tracks this track plays its note clips on (`layer.rs`); each entry is the
    /// table the file holds (`track`, `db`, `low`, `high`, `vel_low`, `vel_high`). Empty = not a
    /// layer track.
    pub layer: Vec<IndexMap<String, PyVal>>,
    /// The arpeggiator on this instrument track (`mode`, `rate`, `gate`, `octaves`, `seed`);
    /// empty = off.
    pub arp: IndexMap<String, PyVal>,
    /// The song sample this track plays instead of its clips, instrument and effects (`track
    /// freeze`); empty = the track plays live.
    pub frozen: String,
    /// Flip the polarity.
    pub polarity: bool,
    /// Stereo separation in percent: -100 mono, 0 off, 100 twice the side signal.
    pub stereo_sep: Num,
    /// `{ plugin = <key>, bus = <n> }`: the strip plays extra output n of that plugin; empty = no.
    pub output_of: IndexMap<String, PyVal>,
    /// The swing of this track's note clips, 50 to 80; a clip's own swing comes first. None: straight.
    pub swing: Option<Num>,
    /// The velocity scales of this track's note clips, one a step, repeating in each bar; a
    /// clip's own list comes first. Empty: none.
    pub accent: Vec<Num>,
    /// What the track does in the song, as the agent stated it (`track set <t> job=`): kick,
    /// drum, bass, vocal, lead or pad. Empty: `stem_balance` works it out from the sound.
    pub job: String,
    /// Why the track has no effects on purpose (`track set <t> raw=`), as a note for whoever
    /// reads the song. No check reads it.
    pub raw: String,
}

/// One parameter value a command set on a plugin (`fx set`, or an edit in the plugin's window),
/// by the plugin's parameter id. `name` is the plugin's name for it, written for people reading
/// the file; the id is what counts. The value is plain, in the parameter's own range.
#[derive(Clone, Debug, PartialEq)]
pub struct PluginParam {
    pub id: u32,
    pub name: String,
    pub value: Num,
}

/// A hosted plugin in the song (`[plugins.<key>]`): an effect in one chain (`plugin <key>`) or
/// one track's instrument (`instrument = "<key>"`).
#[derive(Clone, Debug, PartialEq)]
pub struct PluginInst {
    pub key: String,
    pub name: String,
    /// The plugin list's id: `vst3:<class id>` or `clap:<plugin id>`.
    pub id: String,
    /// `vst3` or `clap`.
    pub format: String,
    pub vendor: String,
    /// The version that saved the state ("" = unknown).
    pub version: String,
    /// The state file in `<song>.plugins/` beside the song ("" = the plugin's defaults). The
    /// plugin's whole state, as it saves it; the file name holds a hash of the bytes, so every
    /// saved state is its own file and undo returns to the old one.
    pub state: String,
    /// A built-in synth's factory preset ("" = the synth's defaults); the values in `params` are
    /// applied after it. On a hosted plugin, the factory preset its `state` was loaded from, as
    /// the plugin lists it ("" = a state of its own, or the defaults); the state holds the sound.
    pub preset: String,
    /// A built-in sampler's sample (one name), or a drum sampler's pads in order (up to 16, ""
    /// = an empty pad). Song sample names; a name may carry a slice (`bass.3`).
    pub samples: Vec<String>,
    /// Values set by commands, applied after the state.
    pub params: Vec<PluginParam>,
    /// The track whose chain output feeds the plugin's first aux input bus ("" = none).
    pub key_from: String,
    /// The plugin's extra output buses are on (each has a strip, `output_of`).
    pub multi_out: bool,
}

impl PluginInst {
    /// A built-in instrument (format `builtin`), not a hosted plugin.
    pub fn is_builtin(&self) -> bool {
        self.format == "builtin"
    }
    pub fn param(&self, id: u32) -> Option<&PluginParam> {
        self.params.iter().find(|p| p.id == id)
    }
    /// Set (or add) a parameter value.
    pub fn set_param(&mut self, id: u32, name: &str, value: f64) {
        match self.params.iter_mut().find(|p| p.id == id) {
            Some(p) => {
                p.value = Num::f(value);
                p.name = name.to_string();
            }
            None => self.params.push(PluginParam { id, name: name.to_string(), value: Num::f(value) }),
        }
    }
}

/// A state file name: `<key>.<hash>.state`, nothing else (no folders).
pub fn state_name_ok(s: &str) -> bool {
    s.ends_with(".state") && s.len() > 6 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.') && !s.starts_with('.')
}

/// The state file name for these bytes: `<key>.<16 hex digits of FNV-1a 64>.state`.
pub fn state_file_name(key: &str, bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{key}.{h:016x}.state")
}

/// Write a plugin's state beside the song (`<song>.plugins/<key>.<hash>.state`, kept if it is
/// there already) -> the file name for the plugin's `state`.
pub fn write_state(song_path: &Path, key: &str, bytes: &[u8]) -> R<String> {
    let dir = plugins_dir(song_path);
    let name = state_file_name(key, bytes);
    let f = dir.join(&name);
    if f.is_file() && std::fs::read(&f).map(|b| b == bytes).unwrap_or(false) {
        return Ok(name);
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    crate::durable::write(&f, &dir.join(format!("{name}.tmp")), bytes)?;
    Ok(name)
}

/// The folder beside a song that holds its plugin state files: `<song name>.plugins`
/// (`x.song.toml` -> `x.plugins`).
pub fn plugins_dir(song_path: &Path) -> PathBuf {
    let name = file_name(song_path);
    let stem = name.strip_suffix(".song.toml").or_else(|| name.strip_suffix(".toml")).unwrap_or(&name).to_string();
    song_path.with_file_name(format!("{stem}.plugins"))
}

impl Track {
    pub fn new(name: &str) -> Track {
        Track {
            name: name.into(),
            kind: "track".into(),
            group: String::new(),
            volume_db: Num::f(0.0),
            pan: Num::f(0.0),
            mute: false,
            color: String::new(),
            sends: IndexMap::new(),
            pre_sends: IndexSet::new(),
            sidechain: IndexMap::new(),
            fx: Vec::new(),
            instrument: String::new(),
            layer: Vec::new(),
            arp: IndexMap::new(),
            frozen: String::new(),
            polarity: false,
            stereo_sep: Num::i(0),
            swing: None,
            accent: Vec::new(),
            output_of: IndexMap::new(),
            job: String::new(),
            raw: String::new(),
        }
    }
    /// The plugin and extra output this strip plays.
    pub fn output_source(&self) -> Option<(String, i64)> {
        let p = self.output_of.get("plugin")?.as_str()?.to_string();
        let b = self.output_of.get("bus")?.as_num()? as i64;
        Some((p, b))
    }
    /// The sidechain value with its default (depth_db, attack_ms, release_ms).
    pub fn sc_num(&self, k: &str) -> f64 {
        match self.sidechain.get(k).and_then(|v| v.as_num()) {
            Some(x) => x,
            None => SIDECHAIN_DEFAULTS.iter().find(|(n, _)| *n == k).map(|(_, d)| *d).unwrap_or(0.0),
        }
    }
    pub fn sc_from(&self) -> Option<String> {
        self.sidechain.get("from").map(|v| v.str())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub track: String,
    pub bars: [i64; 2],
    pub sample: String,
    pub beat: Num,
    pub beats: Option<Num>,
    pub gain_db: Num,
    pub start: Num,
    pub r#loop: bool,
    pub fade_in_ms: Num,
    pub fade_out_ms: Num,
    pub reverse: bool,
    pub notes: Option<String>,
    pub octave: i64,
    pub glide_ms: Num,
    pub velocity: i64,
    pub release_ms: Num,
    /// A muted clip stays in the song and doesn't play.
    pub mute: bool,
    /// An audio clip plays its sample this many times as long, pitch kept (1: as built).
    /// `start` counts seconds of the stretched sample.
    pub stretch: Num,
    /// An audio clip's fades: "linear" or "equal_power" (a quarter sine, so a fade out and a fade
    /// in over the same frames keep the power: a crossfade).
    pub fade_curve: String,
    /// An audio clip's pan, -1 (left) to 1 (right); 0 is centred. A balance like a track's.
    pub pan: Num,
    /// An audio clip's pitch in semitones, speed and pitch together (the sample plays faster or
    /// slower); 0 plays it as built.
    pub pitch: Num,
    /// An audio clip's pitch shift in semitones, length kept (0.25 is 25 cents); 0 plays it as
    /// built. `pitch` changes speed and pitch together; this one leaves the speed alone.
    pub transpose: Num,
    /// An audio clip's low-pass cutoff in Hz, applied to this clip's sound only (0: no filter).
    pub filter_hz: Num,
    /// The resonance (Q) of that low-pass; only with a `filter_hz`.
    pub filter_q: Num,
    /// An audio clip follows the song's tempo: it keeps its length in beats through tempo
    /// changes and ramps (docs/model.md "Clip warp"; `crate::warp`).
    pub warp: bool,
    /// The tempo the sample was played at: a warped clip plays it at this tempo's beats where
    /// no marker says otherwise. 0 until the clip has been warped.
    pub warp_bpm: Num,
    /// Points of the sample pinned to beats, both rising. Kept while `warp` is off.
    pub warp_markers: Vec<WarpMarker>,
    /// The recording pass this clip is a take of: clips on a track with the same `take_group` are
    /// takes of the same range ("" when the clip is not a take). It changes no sound.
    pub take_group: String,
    /// Which take of its group this clip is (1, 2, ...; 0 when `take_group` is empty). A clip
    /// split for a comp keeps both, so the pieces of one take share the number.
    pub take: i64,
    /// An audio clip's name and colour (`#rrggbb`) on the timeline; empty: the sample's name and the
    /// track's colour. They change no sound.
    pub name: String,
    pub color: String,
    /// A note clip's pitch bend curve (empty: no bend), in beat order.
    pub bend: Vec<BendPoint>,
    /// Semitones the instrument bends at full bend: a bend point of `bend_range` semitones is
    /// full pitch bend (MIDI 8191) for a hosted plugin: set the plugin's own bend range to match.
    /// The built-in synth and sampler play the points' semitones whatever their `Bend range` is.
    pub bend_range: i64,
    /// The bend curve repeats with the note text when the clip is longer than the text (see
    /// `docs/model.md` "Controller lanes"). Clips bent before this key existed keep it off, so
    /// they play as they did; a bend curve made since turns it on.
    pub bend_loop: bool,
    /// A note clip's controller lanes (mod wheel, any CC, pressure, per-note pressure and
    /// expression), in beats from the clip start. Empty: none, so old files write back byte for
    /// byte.
    pub controllers: Vec<CtlLane>,
    /// The pattern this clip plays as one block (empty: not a pattern clip). The clip's `track`
    /// is only where it is drawn; the hits and notes play on the tracks of the pattern's parts.
    pub pattern: String,
    /// The beat of the pattern this clip starts at (its left edge).
    pub pattern_start: Num,
    /// A note clip's swing, 50 to 80 (`Feel`), used instead of its track's. None: the track's.
    pub swing: Option<Num>,
    /// A note clip's velocity scales, used instead of its track's. Empty: the track's.
    pub accent: Vec<Num>,
    /// The key this note clip's scale degrees read against. Empty: the key of the section it
    /// starts in, else the song key (`Song::clip_key`).
    pub key: String,
}

/// A warp marker: `sample` seconds into the sample play on `beat` beats after the sample's first
/// frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WarpMarker {
    pub sample: Num,
    pub beat: Num,
}

impl WarpMarker {
    /// `[sample seconds, beat]`, as the file has it.
    pub fn pyval(&self) -> PyVal {
        PyVal::List(vec![self.sample.pyval(), self.beat.pyval()])
    }
}

/// One point of a note clip's pitch bend curve: beats from the clip start, semitones, and the
/// shape of the segment to the next point (as an automation point's).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BendPoint {
    pub beat: Num,
    pub semis: Num,
    pub shape: Bend,
}

impl BendPoint {
    /// `[beat, semitones]` or `[beat, semitones, shape]`, as the file has it.
    pub fn pyval(&self) -> PyVal {
        let mut v = vec![self.beat.pyval(), self.semis.pyval()];
        v.extend(self.shape.pyval());
        PyVal::List(v)
    }
}

/// The largest value of a controller lane (the MIDI scale).
pub const CTL_MAX: f64 = 127.0;

/// One controller lane of a note clip: which controller, and its points: beats from the clip
/// start, a value 0 to 127, and the shape of the segment to the next point (`BendPoint`, whose
/// `semis` holds the value here; the curve maths is the same).
#[derive(Clone, Debug, PartialEq)]
pub struct CtlLane {
    pub lane: String,
    pub points: Vec<BendPoint>,
}

impl CtlLane {
    pub fn pyval(&self) -> PyVal {
        let mut m = IndexMap::new();
        m.insert("lane".to_string(), PyVal::Str(self.lane.clone()));
        m.insert("points".to_string(), PyVal::List(self.points.iter().map(|p| p.pyval()).collect()));
        PyVal::Dict(m)
    }
}

/// What a lane name means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CtlTarget {
    /// `cc<n>`: controller n on the clip's channel.
    Cc(u8),
    /// `pressure`: channel pressure.
    Pressure,
    /// `pressure:<key>`: pressure of the notes on one key.
    NotePressure(u8),
    /// `expression:<key>`, `brightness:<key>`, `vibrato:<key>`: a note expression of one key's notes.
    NoteExpression(u8, CtlExpr),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CtlExpr {
    Expression,
    Brightness,
    Vibrato,
}

impl CtlTarget {
    /// The lane's meaning, or None for a name that isn't one.
    pub fn parse(name: &str) -> Option<CtlTarget> {
        if name == "pressure" {
            return Some(CtlTarget::Pressure);
        }
        if let Some(n) = name.strip_prefix("cc") {
            if n.is_empty() || n.len() > 3 || !n.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            return n.parse::<u8>().ok().filter(|c| *c < 128).map(CtlTarget::Cc);
        }
        let (kind, key) = name.split_once(':')?;
        if key.is_empty() || !key.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let k: u8 = key.parse().ok().filter(|k: &u8| *k < 128)?;
        Some(match kind {
            "pressure" => CtlTarget::NotePressure(k),
            "expression" => CtlTarget::NoteExpression(k, CtlExpr::Expression),
            "brightness" => CtlTarget::NoteExpression(k, CtlExpr::Brightness),
            "vibrato" => CtlTarget::NoteExpression(k, CtlExpr::Vibrato),
            _ => return None,
        })
    }
    /// The key a per-note lane plays on, None for a channel-wide lane.
    pub fn key(self) -> Option<u8> {
        match self {
            CtlTarget::NotePressure(k) | CtlTarget::NoteExpression(k, _) => Some(k),
            _ => None,
        }
    }
}

/// The beats after which a lane repeats: the note text's length, or the smallest multiple of it
/// that holds the lane's last point (so points drawn on a later pass stay where they are).
pub fn lane_period(points: &[BendPoint], text_beats: f64) -> f64 {
    let last = points.iter().map(|p| p.beat.v).fold(0.0, f64::max);
    if text_beats <= 0.0 {
        return f64::INFINITY;
    }
    ((last / text_beats - 1e-9).ceil()).max(1.0) * text_beats
}

/// A lane's points for a clip `total` beats long: repeated every `period` beats (with its value
/// at beat 0 at the start of each pass). The curve between points is the same as `bend_at` of
/// the lane played from the start of each pass.
pub fn written_out(points: &[BendPoint], period: f64, total: f64) -> Vec<BendPoint> {
    let mut out: Vec<BendPoint> = vec![];
    if points.is_empty() {
        return out;
    }
    let mut rep = 0.0f64;
    while rep * period < total - 1e-9 && rep.is_finite() {
        let base = rep * period;
        if rep > 0.0 && points[0].beat.v > 1e-9 {
            // the pass starts on the value the lane holds before its first point
            out.push(BendPoint { beat: Num::f(py::round(base, 6)), semis: points[0].semis, shape: Bend::Hold });
        }
        for p in points {
            let b = base + p.beat.v;
            if b >= total - 1e-9 && rep > 0.0 {
                break;
            }
            out.push(BendPoint { beat: Num::f(py::round(b, 6)), semis: p.semis, shape: p.shape });
        }
        if period.is_infinite() {
            break;
        }
        rep += 1.0;
    }
    out
}

/// A lane's points inside one piece of its clip: [from, from + len) of the lane written out,
/// moved to start at beat 0, with the value it holds at each edge.
pub fn cut_points(points: &[BendPoint], from: f64, len: f64) -> Vec<BendPoint> {
    if points.is_empty() {
        return vec![];
    }
    let k = points.partition_point(|p| p.beat.v <= from + 1e-9);
    let shape = if k > 0 && points[k - 1].shape == Bend::Hold { Bend::Hold } else { Bend::Line };
    let mut out = vec![BendPoint { beat: Num::f(0.0), semis: Num::f(py::round(bend_at(points, from), 4)), shape }];
    for p in points[k..].iter().take_while(|p| p.beat.v < from + len - 1e-9) {
        out.push(BendPoint { beat: Num::f(py::round(p.beat.v - from, 6)), semis: p.semis, shape: p.shape });
    }
    let end = py::round(bend_at(points, from + len), 4);
    let last = *out.last().unwrap();
    if last.shape != Bend::Hold && last.semis.v != end {
        out.push(BendPoint { beat: Num::f(py::round(len, 6)), semis: Num::f(end), shape: Bend::Line });
    }
    out
}

/// A bend curve's value at `beat` beats from the clip start, in semitones. As an automation
/// lane: held outside the points, the segment shapes between (the engine's `Shape`). No points
/// is no bend.
pub fn bend_at(points: &[BendPoint], beat: f64) -> f64 {
    let Some(first) = points.first() else { return 0.0 };
    if beat < first.beat.v {
        return first.semis.v;
    }
    let k = points.partition_point(|p| p.beat.v <= beat);
    let a = &points[k - 1];
    let Some(b) = points.get(k) else { return a.semis.v };
    let span = b.beat.v - a.beat.v;
    if span <= 0.0 {
        return b.semis.v;
    }
    let x = ((beat - a.beat.v) / span).clamp(0.0, 1.0);
    let f = match a.shape {
        Bend::Line => x,
        Bend::Hold => 0.0,
        Bend::Curve(t) => curve(x, t.v),
        Bend::Smooth => smooth(x),
    };
    a.semis.v + (b.semis.v - a.semis.v) * f
}

/// The automation curve (the engine's `Shape::Curve`): tension `t` -1..1, above 0 starts slow,
/// below 0 fast; `x` 0..1 -> x^(8^t).
pub fn curve(x: f64, t: f64) -> f64 {
    x.powf(8f64.powf(t))
}

/// The smooth segment (the engine's `Shape::Smooth`): `x` 0..1 -> half a cosine, 0..1.
pub fn smooth(x: f64) -> f64 {
    0.5 - 0.5 * (std::f64::consts::PI * x).cos()
}

impl Clip {
    pub fn new(track: &str, bars: [i64; 2], sample: &str) -> Clip {
        Clip {
            track: track.into(),
            bars,
            sample: sample.into(),
            beat: Num::f(1.0),
            beats: None,
            gain_db: Num::f(0.0),
            start: Num::f(0.0),
            r#loop: false,
            fade_in_ms: Num::f(2.0),
            fade_out_ms: Num::f(2.0),
            reverse: false,
            notes: None,
            octave: 1,
            glide_ms: Num::f(0.0),
            velocity: 127,
            release_ms: Num::f(30.0),
            mute: false,
            stretch: Num::f(1.0),
            fade_curve: "linear".into(),
            pan: Num::f(0.0),
            pitch: Num::f(0.0),
            transpose: Num::f(0.0),
            filter_hz: Num::f(0.0),
            filter_q: Num::f(CLIP_FILTER_Q_DEFAULT),
            warp: false,
            warp_bpm: Num::f(0.0),
            warp_markers: Vec::new(),
            take_group: String::new(),
            take: 0,
            name: String::new(),
            color: String::new(),
            bend: Vec::new(),
            bend_range: BEND_RANGE,
            bend_loop: false,
            controllers: Vec::new(),
            pattern: String::new(),
            pattern_start: Num::f(0.0),
            swing: None,
            accent: Vec::new(),
            key: String::new(),
        }
    }
    pub fn is_note(&self) -> bool {
        self.notes.is_some()
    }
    /// This clip is the piece [from, from + len) of a clip `total` beats long whose note text is
    /// `text` beats: the bend curve and the controller lanes become that piece's, starting at
    /// beat 0, so a cut clip keeps playing what the whole clip played.
    pub fn cut_lanes(&mut self, from: f64, len: f64, total: f64, text: Option<f64>) {
        let text = text.unwrap_or(0.0);
        if !self.bend.is_empty() {
            let period = if self.bend_loop { lane_period(&self.bend, text) } else { f64::INFINITY };
            let w = written_out(&self.bend, period, total);
            self.bend = cut_points(&w, from, len);
        }
        for l in self.controllers.iter_mut() {
            let w = written_out(&l.points, lane_period(&l.points, text), total);
            l.points = cut_points(&w, from, len);
        }
    }
    /// A pattern clip: one block that plays a pattern (`crate::pattern::flat`).
    pub fn is_pattern(&self) -> bool {
        !self.pattern.is_empty()
    }
    /// A field as Python holds it (for the changes log and the clip keys).
    pub fn field(&self, k: &str) -> PyVal {
        match k {
            "track" => PyVal::Str(self.track.clone()),
            "bars" => PyVal::List(vec![PyVal::Int(self.bars[0]), PyVal::Int(self.bars[1])]),
            "sample" => PyVal::Str(self.sample.clone()),
            "beat" => self.beat.pyval(),
            "beats" => self.beats.map(|b| b.pyval()).unwrap_or(PyVal::None),
            "gain_db" => self.gain_db.pyval(),
            "start" => self.start.pyval(),
            "loop" => PyVal::Bool(self.r#loop),
            "fade_in_ms" => self.fade_in_ms.pyval(),
            "fade_out_ms" => self.fade_out_ms.pyval(),
            "reverse" => PyVal::Bool(self.reverse),
            "notes" => self.notes.clone().map(PyVal::Str).unwrap_or(PyVal::None),
            "octave" => PyVal::Int(self.octave),
            "glide_ms" => self.glide_ms.pyval(),
            "velocity" => PyVal::Int(self.velocity),
            "release_ms" => self.release_ms.pyval(),
            "mute" => PyVal::Bool(self.mute),
            "stretch" => self.stretch.pyval(),
            "fade_curve" => PyVal::Str(self.fade_curve.clone()),
            "pan" => self.pan.pyval(),
            "pitch" => self.pitch.pyval(),
            "transpose" => self.transpose.pyval(),
            "filter_hz" => self.filter_hz.pyval(),
            "filter_q" => self.filter_q.pyval(),
            "warp" => PyVal::Bool(self.warp),
            "warp_bpm" => self.warp_bpm.pyval(),
            "warp_markers" => PyVal::List(self.warp_markers.iter().map(|m| m.pyval()).collect()),
            "take_group" => PyVal::Str(self.take_group.clone()),
            "take" => PyVal::Int(self.take),
            "name" => PyVal::Str(self.name.clone()),
            "color" => PyVal::Str(self.color.clone()),
            "bend" => PyVal::List(self.bend.iter().map(|p| p.pyval()).collect()),
            "bend_range" => PyVal::Int(self.bend_range),
            "bend_loop" => PyVal::Bool(self.bend_loop),
            "controllers" => PyVal::List(self.controllers.iter().map(|l| l.pyval()).collect()),
            "pattern" => PyVal::Str(self.pattern.clone()),
            "pattern_start" => self.pattern_start.pyval(),
            "swing" => self.swing.map(|s| s.pyval()).unwrap_or(PyVal::None),
            "accent" => PyVal::List(self.accent.iter().map(|a| a.pyval()).collect()),
            "key" => PyVal::Str(self.key.clone()),
            _ => PyVal::None,
        }
    }
    pub fn default_of(k: &str) -> PyVal {
        Clip::new("", [1, 1], "").field(k)
    }
    /// Whether the clip plays its sample stretched.
    pub fn stretched(&self) -> bool {
        !self.is_note() && self.stretch.v != 1.0
    }
    /// The name the clip's sample builds under: the sample (or slice), and for a stretched
    /// clip `<sample>~<stretch in millionths>` (`stretch_parts` takes it apart), so the live
    /// player and the render build the same stretch.
    pub fn build_name(&self) -> String {
        let mut n = if self.stretched() { format!("{}~{}", self.sample, (self.stretch.v * 1e6).round() as i64) } else { self.sample.clone() };
        if self.transposed() {
            n = format!("{n}%{}", (self.transpose.v * 1e6).round() as i64);
        }
        if self.pitched() {
            n = format!("{n}^{}", (self.pitch.v * 1e6).round() as i64);
        }
        self.with_filter(n)
    }
    /// `name` with the clip's filter on its end (`filter_parts` takes it off): `<name>!<mHz>:<Q in
    /// thousandths>`. A clip with no filter keeps its name.
    pub fn with_filter(&self, name: String) -> String {
        if self.filtered() {
            format!("{name}!{}:{}", (self.filter_hz.v * 1000.0).round() as i64, (self.filter_q.v * 1000.0).round() as i64)
        } else {
            name
        }
    }
    /// Whether the clip plays its sample through its own low-pass.
    pub fn filtered(&self) -> bool {
        !self.is_note() && self.filter_hz.v > 0.0
    }
    /// Whether the clip shifts its sample's pitch, length kept.
    pub fn transposed(&self) -> bool {
        !self.is_note() && self.transpose.v != 0.0
    }
    /// Whether the clip plays its sample through a warp map.
    pub fn warped(&self) -> bool {
        !self.is_note() && self.warp
    }
    /// Whether the clip plays its sample pitched (speed and pitch together).
    pub fn pitched(&self) -> bool {
        !self.is_note() && self.pitch.v != 0.0
    }
}

/// A build name -> (the name without a filter, the cutoff in Hz and the resonance, None for a
/// clip with no filter). A filtered clip is `<name>!<mHz>:<Q in thousandths>`, the last part of
/// its name.
pub fn filter_parts(name: &str) -> (&str, Option<(f64, f64)>) {
    if let Some((n, k)) = name.rsplit_once('!') {
        if let Some((hz, q)) = k.split_once(':') {
            if let (Ok(hz), Ok(q)) = (hz.parse::<i64>(), q.parse::<i64>()) {
                return (n, Some((hz as f64 / 1000.0, q as f64 / 1000.0)));
            }
        }
    }
    (name, None)
}

/// A build name without a pitch -> (the name without a transpose, the transpose in semitones,
/// None when it has none). A transposed stretched clip is `<sample>~<stretch>%<transpose>`.
pub fn transpose_parts(name: &str) -> (&str, Option<f64>) {
    match name.rsplit_once('%') {
        Some((n, k)) => match k.parse::<i64>() {
            Ok(k) => (n, Some(k as f64 / 1e6)),
            Err(_) => (name, None),
        },
        None => (name, None),
    }
}

/// A build name (`Clip::build_name`) -> (the name without a pitch, the pitch in semitones, None
/// for an unpitched sample). A pitched stretched clip is `<sample>~<stretch>^<pitch>`.
pub fn pitch_parts(name: &str) -> (&str, Option<f64>) {
    match name.rsplit_once('^') {
        Some((n, k)) => match k.parse::<i64>() {
            Ok(k) => (n, Some(k as f64 / 1e6)),
            Err(_) => (name, None),
        },
        None => (name, None),
    }
}

/// A build name (`Clip::build_name`) -> (sample or slice name, stretch), the stretch None for
/// a plain sample. The name must not have a pitch (`pitch_parts` takes it off first).
pub fn stretch_parts(name: &str) -> (&str, Option<f64>) {
    match name.rsplit_once('~') {
        Some((n, k)) => match k.parse::<i64>() {
            Ok(k) => (n, Some(k as f64 / 1e6)),
            Err(_) => (name, None),
        },
        None => (name, None),
    }
}

/// All clip fields in dataclass order.
pub const CLIP_FIELDS: [&str; 19] = [
    "track", "bars", "sample", "beat", "beats", "gain_db", "start", "loop", "fade_in_ms", "fade_out_ms", "reverse", "notes",
    "octave", "glide_ms", "velocity", "release_ms", "mute", "bend", "bend_range",
];

/// One row of a pattern: a plain track and the song sample its hits play. `steps` is the row's
/// step line (`x - x@80 - | ...`, see `pattern.rs`), always as long as the pattern.
#[derive(Clone, Debug, PartialEq)]
pub struct PatternRow {
    pub track: String,
    pub sample: String,
    pub steps: String,
    /// This row's swing in percent (50 to 80), used instead of the pattern's. None: the row
    /// follows the pattern.
    pub swing: Option<Num>,
}

/// One track's notes in a pattern, as note text (`crate::roll`). `sample` is empty on a track with
/// an instrument or a layer, like a note clip's.
#[derive(Clone, Debug, PartialEq)]
pub struct PatternNotes {
    pub track: String,
    pub sample: String,
    pub notes: String,
    pub octave: i64,
}

/// A named step pattern (the channel rack). `placed` lists the bars where it sits on the
/// playlist; the clips there are made from the pattern (see `pattern.rs`).
#[derive(Clone, Debug, PartialEq)]
pub struct Pattern {
    pub name: String,
    pub bars: i64,
    /// The step grid: `1/16`, `1/8T`, ...
    pub step: String,
    /// Percent: 50 is straight, 66.7 is triplet swing.
    pub swing: Num,
    /// Time signature of each bar of the pattern, empty for 4/4 throughout. A step grid has as
    /// many steps in a bar as fit its beats: 12 sixteenths in 3/4, 14 in 7/8.
    pub sig: Vec<(i64, i64)>,
    pub placed: Vec<i64>,
    pub rows: Vec<PatternRow>,
    /// The notes of the instrument tracks, one part per track (docs/model.md).
    pub notes: Vec<PatternNotes>,
}

/// An effect named by number (1-based) or by name.
#[derive(Clone, Debug, PartialEq)]
pub enum FxRef {
    N(i64),
    Name(String),
}

impl FxRef {
    pub fn pyval(&self) -> PyVal {
        match self {
            FxRef::N(n) => PyVal::Int(*n),
            FxRef::Name(s) => PyVal::Str(s.clone()),
        }
    }
    pub fn str(&self) -> String {
        match self {
            FxRef::N(n) => n.to_string(),
            FxRef::Name(s) => s.clone(),
        }
    }
}

/// Shape of an automation segment, from its point to the next. In the file it is the point's
/// optional third element: none (a straight line), a tension -1..1 (`[9.0, -10.0, 0.5]`) or
/// `"hold"` (keep the value until the next point, then jump).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Bend {
    Line,
    /// Tension -1..1: above 0 starts slow, below 0 starts fast (the engine's `Shape::Curve`).
    Curve(Num),
    Hold,
    /// Half a cosine to the next point (the engine's `Shape::Smooth`). Only an LFO's points have
    /// it; the file's points don't.
    Smooth,
}

impl Bend {
    /// The third element of the point in the file, None for a straight line.
    pub fn pyval(&self) -> Option<PyVal> {
        match self {
            Bend::Line => None,
            Bend::Curve(t) => Some(t.pyval()),
            Bend::Hold => Some(PyVal::Str("hold".into())),
            Bend::Smooth => Some(PyVal::Str("smooth".into())),
        }
    }
}

/// One automation point: a bar position, a value and the shape of the segment after it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutoPoint {
    pub bar: Num,
    pub value: Num,
    pub bend: Bend,
}

impl AutoPoint {
    /// A point with a straight line after it.
    pub fn line(bar: Num, value: Num) -> AutoPoint {
        AutoPoint { bar, value, bend: Bend::Line }
    }
    /// `[bar, value]` or `[bar, value, bend]`, as the file has it.
    pub fn pyval(&self) -> PyVal {
        let mut v = vec![self.bar.pyval(), self.value.pyval()];
        v.extend(self.bend.pyval());
        PyVal::List(v)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Automation {
    pub track: String,
    pub param: String,
    /// Empty on an LFO lane.
    pub points: Vec<AutoPoint>,
    pub fx: Option<FxRef>,
    /// Set: the lane is an LFO, not points.
    pub lfo: Option<Lfo>,
}

/// LFO shapes, synced rates (bars per cycle) and keys an automation lane's `lfo` table takes.
pub const LFO_SHAPES: [&str; 6] = ["sine", "triangle", "saw", "square", "random", "smooth"];
pub const LFO_RATES: [&str; 10] = ["1/16", "1/12", "1/8", "1/6", "1/4", "1/3", "1/2", "1", "2", "4"];
pub const LFO_KEYS: [&str; 7] = ["shape", "rate", "hz", "depth", "center", "phase", "seed"];

/// An automation lane that moves by itself: `value = center + depth * wave`, the wave -1..1.
/// song.py `lfo_points` makes the same points.
#[derive(Clone, Debug, PartialEq)]
pub struct Lfo {
    pub shape: String,
    /// Synced: bars per cycle as written ("1/4" is a quarter of a bar). None when `hz` is set.
    pub rate: Option<String>,
    pub hz: Option<Num>,
    /// How far the value swings each way, in the parameter's values.
    pub depth: Num,
    pub center: Num,
    /// Where in its cycle the wave is at bar 1, in degrees 0..360.
    pub phase: Option<Num>,
    /// Picks the values of the random shape.
    pub seed: Option<Num>,
}

impl Lfo {
    /// The `lfo` table as the file has it (keys in LFO_KEYS order).
    pub fn pyval(&self) -> PyVal {
        let mut m = IndexMap::new();
        m.insert("shape".to_string(), PyVal::Str(self.shape.clone()));
        if let Some(r) = &self.rate {
            m.insert("rate".to_string(), PyVal::Str(r.clone()));
        }
        if let Some(h) = self.hz {
            m.insert("hz".to_string(), h.pyval());
        }
        m.insert("depth".to_string(), self.depth.pyval());
        m.insert("center".to_string(), self.center.pyval());
        if let Some(p) = self.phase {
            m.insert("phase".to_string(), p.pyval());
        }
        if let Some(s) = self.seed {
            m.insert("seed".to_string(), s.pyval());
        }
        PyVal::Dict(m)
    }

    /// The lowest and highest value it reaches (whole numbers stay whole, as in Python).
    pub fn ends(&self) -> [Num; 2] {
        let (c, d) = (self.center, self.depth);
        if c.int && d.int {
            [Num::i((c.v - d.v) as i64), Num::i((c.v + d.v) as i64)]
        } else {
            [Num::f(c.v - d.v), Num::f(c.v + d.v)]
        }
    }

    /// Bars per cycle; `bar_s` is the length of a bar in seconds (for an Hz rate).
    pub fn cycle_bars(&self, bar_s: f64) -> f64 {
        match (&self.rate, self.hz) {
            (Some(r), _) => match r.split_once('/') {
                Some((a, b)) => a.parse::<f64>().unwrap_or(1.0) / b.parse::<f64>().unwrap_or(1.0),
                None => r.parse::<f64>().unwrap_or(1.0),
            },
            (None, Some(h)) => 1.0 / (h.v * bar_s),
            _ => 1.0,
        }
    }

    fn phase0(&self) -> f64 {
        self.phase.map(|p| p.v / 360.0).unwrap_or(0.0)
    }

    fn seed_v(&self) -> u64 {
        self.seed.map(|s| s.v as u64).unwrap_or(0)
    }

    /// The wave (-1..1) `x` (0..1) of the way through cycle `k`.
    pub fn wave(&self, k: i64, x: f64) -> f64 {
        match self.shape.as_str() {
            "sine" => (2.0 * std::f64::consts::PI * x).sin(),
            "triangle" => {
                if x < 0.25 {
                    4.0 * x
                } else if x < 0.75 {
                    2.0 - 4.0 * x
                } else {
                    4.0 * x - 4.0
                }
            }
            "saw" => 2.0 * x - 1.0,
            "square" => {
                if x < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
            "smooth" => {
                let a = lfo_random(self.seed_v(), k);
                a + (lfo_random(self.seed_v(), k + 1) - a) * smooth(x)
            }
            _ => lfo_random(self.seed_v(), k),
        }
    }

    /// The exact value at a bar position.
    pub fn value_at(&self, bar: f64, bar_s: f64) -> f64 {
        let c = (bar - 1.0) / self.cycle_bars(bar_s) + self.phase0();
        let k = c.floor();
        self.center.v + self.depth.v * self.wave(k as i64, c - k)
    }

    /// The lane as points from bar 1 to past the end of bar `bars`: exact corners for triangle,
    /// saw (a jump is two points at one bar), square and random (held), smooth (a random value
    /// each cycle, half a cosine to the next), 32 straight pieces a cycle for sine (fewer when
    /// that would pass 65536 points).
    pub fn points(&self, bars: i64, bar_s: f64) -> Vec<AutoPoint> {
        let l = self.cycle_bars(bar_s);
        let p = self.phase0();
        let k0 = p.floor() as i64;
        let k1 = (bars as f64 / l + p).floor() as i64 + 1;
        let (line, hold) = (Bend::Line, Bend::Hold);
        let marks: Vec<(f64, f64, Bend)> = match self.shape.as_str() {
            "sine" => {
                let mut n: i64 = 32;
                while (k1 - k0) * n > 65536 && n > 4 {
                    n /= 2;
                }
                (0..n).map(|j| (j as f64 / n as f64, (2.0 * std::f64::consts::PI * j as f64 / n as f64).sin(), line)).collect()
            }
            "triangle" => vec![(0.0, 0.0, line), (0.25, 1.0, line), (0.75, -1.0, line)],
            "saw" => vec![(0.0, -1.0, line), (1.0, 1.0, line)],
            "square" => vec![(0.0, 1.0, hold), (0.5, -1.0, hold)],
            "smooth" => vec![(0.0, 0.0, Bend::Smooth)],
            _ => vec![(0.0, 0.0, hold)],
        };
        let random = self.shape == "random" || self.shape == "smooth";
        let mut out = Vec::new();
        for k in k0..=k1 {
            for &(x, w, b) in &marks {
                if k == k1 && x > 0.0 {
                    break;
                }
                let w = if random { lfo_random(self.seed_v(), k) } else { w };
                let bar = 1.0 + (k as f64 + x - p) * l;
                out.push(AutoPoint { bar: Num::f(bar), value: Num::f(self.center.v + self.depth.v * w), bend: b });
            }
        }
        out
    }

    /// The lane as points on a song's bars. An Hz rate keeps its speed in seconds across tempo
    /// changes and time signatures: the points are made in seconds and each goes to its bar.
    pub fn points_on(&self, bars: i64, t: &Timing) -> Vec<AutoPoint> {
        if t.steady() || self.hz.is_none() {
            return self.points(bars, t.bar_s());
        }
        let bar1 = t.bar_time(2.0);
        let bar_of = |s: f64| if s < 0.0 { 1.0 + s / bar1 } else { t.time_bar(s) };
        let mut out = self.points(t.bar_time((bars + 1) as f64).ceil() as i64, 1.0);
        for p in &mut out {
            p.bar = Num::f(bar_of(p.bar.v - 1.0));
        }
        out
    }

    /// The exact value at a bar position on a song's bars (as `points_on`).
    pub fn value_at_on(&self, bar: f64, t: &Timing) -> f64 {
        if t.steady() || self.hz.is_none() {
            return self.value_at(bar, t.bar_s());
        }
        self.value_at(1.0 + t.bar_time(bar), 1.0)
    }
}

/// The random shape's value for cycle `k`: splitmix64 of the seed and the cycle, -1..1.
pub fn lfo_random(seed: u64, k: i64) -> f64 {
    let mut z = ((seed << 32) ^ (k as u64)).wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
}

/// Read an `lfo` table (song.py `_check_lfo`: the checks of its form).
fn lfo_of(v: &PyVal, w: &str) -> R<Lfo> {
    let PyVal::Dict(m) = v else { return fail(w, "must be a table like { shape = \"sine\", rate = \"1/4\", depth = 6.0, center = -6.0 }") };
    keys(v, &LFO_KEYS, w)?;
    for k in ["shape", "depth", "center"] {
        if !m.contains_key(k) {
            return fail(w, &format!("missing {k}"));
        }
    }
    let shape = match &m["shape"] {
        PyVal::Str(s) if LFO_SHAPES.contains(&s.as_str()) => s.clone(),
        o => return fail(w, &format!("shape {}: use {}", o.repr(), LFO_SHAPES.join(", "))),
    };
    if m.contains_key("rate") == m.contains_key("hz") {
        return fail(w, "give rate (bars a cycle, like \"1/4\") or hz, one of them");
    }
    let rate = match m.get("rate") {
        None => None,
        Some(PyVal::Str(s)) if LFO_RATES.contains(&s.as_str()) => Some(s.clone()),
        Some(o) => return fail(w, &format!("rate {}: use {}", o.repr(), LFO_RATES.join(", "))),
    };
    let opt = |k: &str, integer: bool| -> R<Option<Num>> { m.get(k).map(|x| num_of(x, &format!("{w} {k}"), integer)).transpose() };
    let hz = opt("hz", false)?;
    let depth = num_of(&m["depth"], &format!("{w} depth"), false)?;
    let center = num_of(&m["center"], &format!("{w} center"), false)?;
    let phase = opt("phase", false)?;
    let seed = opt("seed", true)?;
    Ok(Lfo { shape, rate, hz, depth, center, phase, seed })
}

/// The ranges song.py `_check_lfo` checks.
fn lfo_chk(l: &Lfo, w: &str) -> R<()> {
    if let Some(h) = l.hz {
        num_chk(h, &format!("{w} hz"), bf(0.01), bi(20))?;
    }
    num_chk(l.depth, &format!("{w} depth"), bi(0), None)?;
    num_chk(l.center, &format!("{w} center"), None, None)?;
    if let Some(p) = l.phase {
        num_chk(p, &format!("{w} phase"), bi(0), bi(360))?;
    }
    if let Some(s) = l.seed {
        num_chk(s, &format!("{w} seed"), bi(0), bi(2147483647))?;
    }
    Ok(())
}

// ---------------------------------------------------------------- checks
pub(crate) fn fail<T>(where_: &str, msg: &str) -> R<T> {
    Err(format!("{where_}: {msg}"))
}

fn keys(d: &PyVal, allowed: &[&str], where_: &str) -> R<()> {
    let PyVal::Dict(m) = d else { return fail(where_, "must be a table") };
    let mut bad: Vec<&String> = m.keys().filter(|k| !allowed.contains(&k.as_str())).collect();
    bad.sort();
    if !bad.is_empty() {
        return fail(
            where_,
            &format!(
                "unknown key{} {}; allowed: {}",
                if bad.len() > 1 { "s" } else { "" },
                bad.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "),
                allowed.join(", ")
            ),
        );
    }
    Ok(())
}

/// A range bound as Python wrote it (`40`, `0.1`, `4.999999`).
#[derive(Clone, Copy)]
pub struct B(pub f64, pub bool);

impl B {
    fn s(&self) -> String {
        if self.1 {
            format!("{}", self.0 as i64)
        } else {
            py::repr_f(self.0)
        }
    }
}

fn bi(v: i64) -> Option<B> {
    Some(B(v as f64, true))
}
fn bf(v: f64) -> Option<B> {
    Some(B(v, false))
}

/// song._num on a value already known to be a number.
fn num_chk(v: Num, where_: &str, lo: Option<B>, hi: Option<B>) -> R<()> {
    let out = !v.v.is_finite() || lo.map(|l| v.v < l.0).unwrap_or(false) || hi.map(|h| v.v > h.0).unwrap_or(false);
    if out {
        return fail(
            where_,
            &format!(
                "{} is outside {} .. {}",
                v.repr(),
                lo.map(|b| b.s()).unwrap_or("None".into()),
                hi.map(|b| b.s()).unwrap_or("None".into())
            ),
        );
    }
    Ok(())
}

/// song._num on any value from the file.
fn num_of(v: &PyVal, where_: &str, integer: bool) -> R<Num> {
    match v {
        PyVal::Int(i) => Ok(Num::i(*i)),
        PyVal::Float(x) if !integer => Ok(Num::f(*x)),
        _ => fail(where_, &format!("must be {}, got {}", if integer { "a whole number" } else { "a number" }, v.repr())),
    }
}

/// The `fx` of an `[[automation]]` or `[[automation_clips]]` table.
fn fx_of(a: &PyVal, w: &str) -> R<Option<FxRef>> {
    match a.get("fx") {
        None => Ok(None),
        Some(PyVal::Int(n)) => Ok(Some(FxRef::N(*n))),
        Some(PyVal::Str(s)) => Ok(Some(FxRef::Name(s.clone()))),
        Some(o) => fail(w, &format!("fx '{}': not in the chain", o.str())),
    }
}

/// The `points` of an `[[automation]]` or `[[automation_clips]]` table.
fn points_of(pl: &[PyVal], w: &str) -> R<Vec<AutoPoint>> {
    let mut points = Vec::new();
    for p in pl {
        let PyVal::List(xy) = p else { return fail(w, &format!("point {}: use [bar, value]", p.repr())) };
        if xy.len() != 2 && xy.len() != 3 {
            return fail(w, &format!("point {}: use [bar, value]", p.repr()));
        }
        let bar = num_of(&xy[0], &format!("{w} bar"), false)?;
        let value = num_of(&xy[1], &format!("{w} value"), false)?;
        let bend = match xy.get(2) {
            None => Bend::Line,
            Some(PyVal::Str(h)) if h == "hold" => Bend::Hold,
            Some(t) => Bend::Curve(num_of(t, &format!("{w} curve"), false)?),
        };
        points.push(AutoPoint { bar, value, bend });
    }
    Ok(points)
}

fn str_chk(v: &str, where_: &str, name: bool) -> R<()> {
    if v.is_empty() {
        return fail(where_, "must be a non-empty string, got ''");
    }
    if name && !name_ok(v) {
        return fail(where_, &format!("'{v}': use letters, digits, '_' and '-' only"));
    }
    Ok(())
}

fn str_of(v: &PyVal, where_: &str) -> R<String> {
    match v {
        PyVal::Str(s) => Ok(s.clone()),
        _ => fail(where_, &format!("must be a non-empty string, got {}", v.repr())),
    }
}

fn bool_of(v: &PyVal, where_: &str) -> R<bool> {
    match v {
        PyVal::Bool(b) => Ok(*b),
        _ => fail(where_, &format!("must be true or false, got {}", v.repr())),
    }
}

fn bars_of(v: &PyVal, where_: &str) -> R<[i64; 2]> {
    if let PyVal::List(l) = v {
        if l.len() == 2 {
            if let (PyVal::Int(a), PyVal::Int(b)) = (&l[0], &l[1]) {
                return Ok([*a, *b]);
            }
        }
    }
    fail(where_, &format!("bars must be [first, last] whole bar numbers, got {}", v.repr()))
}

fn bars_chk(v: [i64; 2], where_: &str, nbars: Option<i64>) -> R<()> {
    if v[0] < 1 || v[1] < v[0] {
        return fail(where_, &format!("bars [{}, {}]: first >= 1 and last >= first", v[0], v[1]));
    }
    if let Some(n) = nbars {
        if v[1] > n {
            return fail(where_, &format!("bars [{}, {}] run past the song's {} bars", v[0], v[1], n));
        }
    }
    Ok(())
}

/// An `accent` list in the file.
fn accent_of(v: &PyVal, where_: &str) -> R<Vec<Num>> {
    let PyVal::List(l) = v else { return fail(where_, &format!("must be a list of velocity scales, got {}", v.repr())) };
    l.iter().map(|x| num_of(x, where_, false)).collect()
}

/// Check a swing and an accent list, a clip's or a track's.
fn feel_chk(swing: Option<Num>, accent: &[Num], w: &str) -> R<()> {
    if let Some(s) = swing {
        num_chk(s, &format!("{w} swing"), bi(50), bf(crate::pattern::SWING_MAX))?;
    }
    if accent.len() > ACCENT_LEN_MAX {
        return fail(w, &format!("accent has {} scales; the most is {ACCENT_LEN_MAX}", accent.len()));
    }
    for a in accent {
        num_chk(*a, &format!("{w} accent"), bi(0), bf(ACCENT_MAX))?;
    }
    Ok(())
}

/// song.key_root_mode.
pub fn key_root_mode(text: &str) -> R<(String, String)> {
    theory::parse_key(text).map_err(|e| format!("song.key: {e}"))
}

fn check_sample(sd: &SampleDef, where_: &str) -> R<()> {
    str_chk(&sd.from, &format!("{where_} from"), false)?;
    for (j, e) in sd.edits.iter().enumerate() {
        if let Err(err) = edit::parse_edit(e) {
            return fail(&format!("{where_} edits[{}]", j + 1), &err);
        }
    }
    check_slices(&sd.slices, where_)?;
    Ok(())
}

/// The key of a `plugin <key>` effect spec (bypassed or not), else None.
pub fn plugin_key_of(spec: &str) -> Option<&str> {
    let t = py::split(spec);
    match t.as_slice() {
        ["plugin", k] | ["plugin", k, "bypass"] => Some(k),
        _ => None,
    }
}

fn check_plugin(p: &PluginInst) -> R<()> {
    let w = format!("plugins.{}", p.key);
    if !fx::plugin_key_ok(&p.key) {
        return fail(&w, "a plugin key is letters, digits, '_' and '-'");
    }
    str_chk(&p.name, &format!("{w} name"), false)?;
    if !PLUGIN_FORMATS.contains(&p.format.as_str()) {
        return fail(&format!("{w} format"), &format!("'{}': use one of {}", p.format, PLUGIN_FORMATS.join(", ")));
    }
    if !p.id.starts_with(&format!("{}:", p.format)) || p.id.len() <= p.format.len() + 1 {
        return fail(&format!("{w} id"), &format!("'{}': a {} plugin id is {}:<id>", p.id, p.format, p.format));
    }
    if !p.state.is_empty() && !state_name_ok(&p.state) {
        return fail(&format!("{w} state"), &format!("'{}': a state file name in the song's .plugins folder, like {}.0123abcd.state", p.state, p.key));
    }
    if p.is_builtin() {
        crate::builtin::check(p).map_err(|e| format!("{w} {e}"))?;
    } else if !p.samples.is_empty() {
        return fail(&w, "samples are for built-in instruments; a hosted plugin keeps them in its state");
    } else if !p.preset.is_empty() && p.state.is_empty() {
        return fail(&w, "preset on a hosted plugin names the factory preset its state came from; it has no state");
    }
    let mut seen = std::collections::HashSet::new();
    for q in &p.params {
        if !seen.insert(q.id) {
            return fail(&format!("{w} params"), &format!("id {} appears twice", q.id));
        }
        if !q.value.v.is_finite() {
            return fail(&format!("{w} params"), &format!("id {}: value {} is not a number", q.id, q.value.repr()));
        }
    }
    Ok(())
}

/// song._fx_index: the 0-based place of an effect named by number or name.
pub fn fx_index(chain: &[String], which: &FxRef, where_: &str) -> R<usize> {
    match which {
        FxRef::N(n) => {
            if !(1..=chain.len() as i64).contains(n) {
                return fail(where_, &format!("fx {}: the chain has {} effects", n, chain.len()));
            }
            Ok((*n - 1) as usize)
        }
        FxRef::Name(w) => {
            let hits: Vec<usize> = chain.iter().enumerate().filter(|(_, s)| py::split(s).first() == Some(&w.as_str())).map(|(k, _)| k).collect();
            if hits.len() != 1 {
                return fail(
                    where_,
                    &format!("fx '{}': {}", w, if hits.is_empty() { "not in the chain" } else { "appears more than once; use its number" }),
                );
            }
            Ok(hits[0])
        }
    }
}

/// (start, end) of a clip in seconds from the song start, and its first beat.
pub fn clip_beats_on(t: &Timing, c: &Clip) -> (f64, f64, f64) {
    if t.steady() {
        let t0 = t.bar_time(c.bars[0] as f64) + (c.beat.v - 1.0) * t.beat_s();
        let t1 = match c.beats {
            Some(b) => t0 + b.v * t.beat_s(),
            None => t.bar_time((c.bars[1] + 1) as f64),
        };
        return (t0, t1, t.beat_at(c.bars[0] as f64) + c.beat.v - 1.0);
    }
    let b0 = t.beat_at(c.bars[0] as f64) + c.beat.v - 1.0;
    let t0 = t.beat_time(b0);
    let t1 = match c.beats {
        Some(b) => t.beat_time(b0 + b.v),
        None => t.bar_time((c.bars[1] + 1) as f64),
    };
    (t0, t1, b0)
}

/// (start, end) of a clip in seconds from the song start.
pub fn clip_span_on(t: &Timing, c: &Clip) -> (f64, f64) {
    let (a, b, _) = clip_beats_on(t, c);
    (a, b)
}

// ---------------------------------------------------------------- the song
/// A named bar of the song (`[[marker]]`). It only marks a place; it changes nothing in the sound.
#[derive(Clone, Debug, PartialEq)]
pub struct Marker {
    pub bar: i64,
    pub name: String,
}

#[derive(Clone, Debug)]
pub struct Song {
    pub info: SongInfo,
    pub samples: IndexMap<String, SampleDef>,
    pub tracks: Vec<Track>,
    pub clips: Vec<Clip>,
    pub automation: Vec<Automation>,
    /// Automation clips (`[[automation_clips]]`), in file order.
    pub automation_clips: Vec<AutoClip>,
    pub patterns: Vec<Pattern>,
    /// Hosted plugins by key, in file order.
    pub plugins: IndexMap<String, PluginInst>,
    /// Tempo changes (`[[tempo]]`), sorted by bar, each from bar 2 on.
    pub tempos: Vec<TempoMark>,
    /// Time signatures (`[[signature]]`), sorted by bar; 4/4 until the first.
    pub sigs: Vec<SigMark>,
    /// Song markers (`[[marker]]`), sorted by bar, one per bar. They change nothing in the sound.
    pub markers: Vec<Marker>,
    pub path: Option<PathBuf>,
}

impl Song {
    pub fn new(info: SongInfo, path: Option<PathBuf>) -> Song {
        Song {
            info,
            samples: IndexMap::new(),
            tracks: vec![],
            clips: vec![],
            automation: vec![],
            automation_clips: vec![],
            patterns: vec![],
            plugins: IndexMap::new(),
            tempos: vec![],
            sigs: vec![],
            markers: vec![],
            path,
        }
    }

    // ------------------------------------------------ plugins
    /// The plugin of effect `j` (0-based) on a track's chain, if that effect is a plugin.
    pub fn fx_plugin(&self, track: &str, j: usize) -> Option<&PluginInst> {
        let t = self.tracks.iter().find(|t| t.name == track)?;
        let spec = t.fx.get(j)?;
        let key = plugin_key_of(spec)?;
        self.plugins.get(key)
    }

    /// A track's plugin instrument.
    pub fn instrument(&self, track: &str) -> Option<&PluginInst> {
        let t = self.tracks.iter().find(|t| t.name == track)?;
        if t.instrument.is_empty() {
            None
        } else {
            self.plugins.get(&t.instrument)
        }
    }

    /// Where each plugin is used: key -> (track, Some(chain index) or None for the instrument).
    pub fn plugin_uses(&self) -> Vec<(String, String, Option<usize>)> {
        let mut out = vec![];
        for t in &self.tracks {
            if !t.instrument.is_empty() {
                out.push((t.instrument.clone(), t.name.clone(), None));
            }
            for (j, f) in t.fx.iter().enumerate() {
                if let Some(k) = plugin_key_of(f) {
                    out.push((k.to_string(), t.name.clone(), Some(j)));
                }
            }
        }
        out
    }

    /// Drop the `[plugins]` tables no chain or instrument uses any more (after an effect, an
    /// instrument or a track goes). Their state files stay for undo.
    pub fn drop_unused_plugins(&mut self) {
        let used: std::collections::HashSet<String> = self.plugin_uses().into_iter().map(|u| u.0).collect();
        self.plugins.retain(|k, _| used.contains(k));
    }

    /// A key no plugin in this song has: 8 hex digits.
    pub fn new_plugin_key(&self) -> String {
        use std::hash::{BuildHasher, Hasher};
        loop {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
            let k = format!("{:08x}", h.finish() as u32);
            if !self.plugins.contains_key(&k) {
                return k;
            }
        }
    }

    /// The folder of this song's plugin state files (None for a song with no path).
    pub fn plugins_dir(&self) -> Option<PathBuf> {
        self.path.as_deref().map(plugins_dir)
    }

    /// The state file of a plugin, when it has one.
    pub fn state_path(&self, p: &PluginInst) -> Option<PathBuf> {
        if p.state.is_empty() {
            return None;
        }
        Some(self.plugins_dir()?.join(&p.state))
    }

    // ------------------------------------------------ timing
    /// The bpm, or DEFAULT_BPM while it is not set.
    pub fn tempo(&self) -> f64 {
        match self.info.bpm {
            Some(b) if b.v != 0.0 => b.v,
            _ => DEFAULT_BPM,
        }
    }
    /// Rendering clips needs the song's own tempo.
    pub fn need_tempo(&self) -> R<()> {
        if self.info.bpm.map(|b| b.v == 0.0).unwrap_or(true) && !self.clips.is_empty() {
            return Err("the song has no BPM yet; set it first: song bpm=140".into());
        }
        Ok(())
    }
    /// The song's timing: its tempo, tempo changes and time signatures.
    pub fn timing(&self) -> Timing {
        // marks that don't check (only while an edit is being checked) time as a steady song
        Timing::new(self.tempo(), &self.tempos, &self.sigs).unwrap_or_else(|_| Timing::new(self.tempo(), &[], &[]).unwrap())
    }
    /// The engine's tempo map at a sample rate.
    pub fn tempo_map(&self, sr: f64) -> engine::time::TempoMap {
        crate::timing::engine_map(sr, self.tempo(), &self.tempos, &self.sigs).unwrap_or_else(|_| engine::time::TempoMap::constant(sr, self.tempo()))
    }
    /// One tempo and 4/4 throughout.
    pub fn steady(&self) -> bool {
        self.tempos.is_empty() && self.sigs.is_empty()
    }
    /// Seconds of one beat at the song tempo (bar 1).
    pub fn beat_s(&self) -> f64 {
        60.0 / self.tempo()
    }
    /// Seconds of one 4/4 bar at the song tempo (bar 1).
    pub fn bar_s(&self) -> f64 {
        4.0 * self.beat_s()
    }
    /// Seconds from the song start to bar position `bar` (1.0 = song start).
    pub fn bar_time(&self, bar: f64) -> f64 {
        if self.steady() {
            return (bar - 1.0) * self.bar_s();
        }
        self.timing().bar_time(bar)
    }
    /// Seconds of the song, to the end of its last bar.
    pub fn length_s(&self) -> f64 {
        self.bar_time((self.info.bars + 1) as f64)
    }
    pub fn clip_span(&self, c: &Clip) -> (f64, f64) {
        clip_span_on(&self.timing(), c)
    }
    /// The name a clip's audio builds under: a warped clip's depends on the song's timing
    /// (`crate::warp::build_name`), any other's is `Clip::build_name`.
    pub fn clip_build_name(&self, t: &Timing, c: &Clip) -> String {
        if c.warped() {
            c.with_filter(crate::warp::build_name(self, t, c))
        } else {
            c.build_name()
        }
    }
    /// The tempo where a clip starts: a sample's stretch edit and beat times build to it.
    pub fn clip_bpm(&self, t: &Timing, c: &Clip) -> f64 {
        if t.steady() {
            return self.tempo();
        }
        let (_, _, b0) = clip_beats_on(t, c);
        t.bpm_from_beat(b0)
    }
    /// The song at one tempo throughout, 4/4: what its samples build with for clips that start
    /// at that tempo.
    pub fn at_bpm(&self, bpm: f64) -> Song {
        let mut s = self.clone();
        s.info.bpm = Some(Num::f(bpm));
        s.tempos.clear();
        s.sigs.clear();
        s
    }
    /// The key of bar `bar`: the key of a section there that has one, else the song key.
    pub fn key_at_bar(&self, bar: i64) -> &str {
        self.info.sections.iter().find(|s| !s.key.is_empty() && s.bars[0] <= bar && bar <= s.bars[1]).map_or(self.info.key.as_str(), |s| s.key.as_str())
    }

    /// The key a note clip's scale degrees read against: the clip's own, else the key of the
    /// section it starts in, else the song key. Every reader of scale degrees goes through this.
    pub fn clip_key<'a>(&'a self, c: &'a Clip) -> &'a str {
        if c.key.is_empty() {
            self.key_at_bar(c.bars[0])
        } else {
            &c.key
        }
    }

    /// How a note clip plays its steps: its swing and accents, else its track's.
    pub fn clip_feel(&self, c: &Clip) -> roll::Feel {
        let t = self.tracks.iter().find(|t| t.name == c.track);
        let swing = c.swing.or(t.and_then(|t| t.swing)).map_or(50.0, |s| s.v);
        let accent = if c.accent.is_empty() { t.map_or(&c.accent, |t| &t.accent) } else { &c.accent };
        roll::Feel { swing, accent: accent.iter().map(|a| a.v).collect() }
    }

    /// The bars a note clip's text lands on: clip bar 0 is the clip's first bar, and each bar is
    /// as long as the song's time signature makes it (docs/guide/notes.md, "Time signatures").
    pub fn clip_meter(&self, c: &Clip) -> roll::Meter {
        roll::Meter::new(c.bars[0], self.sigs.iter().map(|s| (s.bar, s.num, s.den)).collect())
    }

    /// A note clip's text read on its bars, once. A step count from before bars followed the time
    /// signature loads even where it no longer divides its bar (`roll::Fit::Loaded`).
    pub fn clip_roll(&self, c: &Clip) -> Result<roll::Roll, String> {
        roll::parse_on(c.notes.as_deref().unwrap_or(""), &self.clip_meter(c), roll::Fit::Loaded)
    }

    /// Check a note clip's text against every bar it lands on, as `fit` asks.
    pub fn clip_fits(&self, c: &Clip, fit: roll::Fit) -> Result<(), String> {
        let t = roll::Text::read(c.notes.as_deref().unwrap_or(""))?;
        t.fit(&self.clip_meter(c), c.bars[1] - c.bars[0] + 1, fit)
    }

    /// Beats of one pass of a note clip's text, on the bars it starts on (None when it doesn't read).
    pub fn clip_text_beats(&self, c: &Clip) -> Option<f64> {
        let t = roll::Text::read(c.notes.as_deref()?).ok()?;
        Some(self.clip_meter(c).start(t.bars()) as f64 / roll::TICKS_PER_BEAT as f64)
    }

    /// What a note clip's notes depend on outside the clip, for cache keys. Empty when it plays
    /// straight in the song key, so the keys of songs that use neither stay as they were.
    pub fn clip_note_stamp(&self, c: &Clip) -> String {
        if !c.is_note() {
            return String::new();
        }
        let (key, feel) = (self.clip_key(c), self.clip_feel(c));
        if key == self.info.key && feel.is_plain() {
            return String::new();
        }
        format!("key {key} swing {} accent {:?}", feel.swing, feel.accent)
    }

    pub fn section(&self, name: &str) -> R<&Section> {
        self.info.sections.iter().find(|s| s.name == name).ok_or_else(|| {
            let names: Vec<&str> = self.info.sections.iter().map(|s| s.name.as_str()).collect();
            format!("no section '{}'; sections: {}", name, if names.is_empty() { "none".into() } else { names.join(", ") })
        })
    }

    // ------------------------------------------------ lookups
    pub fn track(&self, name: &str) -> R<&Track> {
        self.tracks.iter().find(|t| t.name == name).ok_or_else(|| self.no_track(name))
    }
    pub fn track_mut(&mut self, name: &str) -> R<&mut Track> {
        let e = self.no_track(name);
        self.tracks.iter_mut().find(|t| t.name == name).ok_or(e)
    }
    fn no_track(&self, name: &str) -> String {
        let names: Vec<&str> = self.tracks.iter().map(|t| t.name.as_str()).collect();
        let why = if name == "master" { " (the master isn't a track and takes no effects: render masters the mix by itself)" } else { "" };
        format!("no track '{}'{}; tracks: {}", name, why, if names.is_empty() { "none".into() } else { names.join(", ") })
    }
    pub fn has_track(&self, name: &str) -> bool {
        self.tracks.iter().any(|t| t.name == name)
    }
    pub fn sample(&self, name: &str) -> R<&SampleDef> {
        let base = name.split('.').next().unwrap();
        self.samples.get(base).ok_or_else(|| {
            let mut names: Vec<&String> = self.samples.keys().collect();
            names.sort();
            format!(
                "no sample '{}'; samples: {}",
                base,
                if names.is_empty() { "none".into() } else { names.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ") }
            )
        })
    }
    pub fn clips_on(&self, track: &str) -> Vec<(usize, &Clip)> {
        self.clips.iter().enumerate().filter(|(_, c)| c.track == track).collect()
    }
    /// The track that hosts plugin `key` (its instrument or an effect in its chain).
    pub fn plugin_track(&self, key: &str) -> Option<String> {
        self.plugin_uses().into_iter().find(|u| u.0 == key).map(|u| u.1)
    }

    /// The track whose plugin this strip plays.
    fn output_track(&self, t: &Track) -> Option<String> {
        self.plugin_track(&t.output_source()?.0)
    }

    /// What a track's audio goes on to set: its group, its sends, and the tracks that key on it
    /// or play its plugin's outputs.
    fn route_targets(&self, name: &str) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        for t in &self.tracks {
            if t.name == name {
                if !t.group.is_empty() {
                    out.push(t.group.clone());
                }
                out.extend(t.sends.keys().cloned());
            }
            let keyed = t.sidechain.get("from").and_then(|v| v.as_str()) == Some(name)
                || t.fx.iter().any(|f| fx::key_of(f) == Some(name))
                || self.plugin_keys_of(t).iter().any(|p| self.plugins.get(p).is_some_and(|p| p.key_from == name));
            if keyed || self.output_track(t).as_deref() == Some(name) {
                out.push(t.name.clone());
            }
        }
        out
    }

    /// The keys of the plugins on a track.
    fn plugin_keys_of(&self, t: &Track) -> Vec<String> {
        self.plugin_uses().into_iter().filter(|u| u.1 == t.name).map(|u| u.0).collect()
    }

    /// The tracks on a path from `from` to `to` over every kind of route, or None.
    fn route_path(&self, from: &str, to: &str, seen: &mut Vec<String>) -> Option<Vec<String>> {
        if from == to {
            return Some(vec![to.to_string()]);
        }
        if seen.iter().any(|x| x == from) {
            return None;
        }
        seen.push(from.to_string());
        for n in self.route_targets(from) {
            if let Some(mut p) = self.route_path(&n, to, seen) {
                p.insert(0, from.to_string());
                return Some(p);
            }
        }
        None
    }

    /// The checks of the routes Python doesn't play. A song with none of them gets none of this,
    /// so everything that loaded before still loads.
    fn check_routing(&self) -> R<()> {
        let kind_of = |n: &str| self.tracks.iter().find(|t| t.name == n).map(|t| t.kind.as_str());
        let mut used = false;
        let mut strips: Vec<(String, i64)> = vec![];
        for t in &self.tracks {
            let w = format!("track {}", t.name);
            num_chk(t.stereo_sep, &format!("{w} stereo_sep"), bi(-100), bi(100))?;
            if t.kind != "track" && (t.swing.is_some() || !t.accent.is_empty()) {
                return fail(&w, &format!("swing and accent are for plain tracks; a {} track has no note clips", t.kind));
            }
            feel_chk(t.swing, &t.accent, &w)?;
            used |= t.sends.keys().any(|r| kind_of(r) == Some("track")) || (t.kind == "return" && !t.sends.is_empty()) || !t.output_of.is_empty();
            for f in &t.fx {
                let Some(k) = fx::key_of(f) else { continue };
                used = true;
                if kind_of(k).is_none() {
                    return fail(&w, &format!("effect key '{k}': no such track"));
                }
                if k == t.name {
                    return fail(&w, "an effect can't take its key from its own track");
                }
            }
            if !t.output_of.is_empty() {
                keys(&PyVal::Dict(t.output_of.clone()), &["plugin", "bus"], &format!("{w} output_of"))?;
                let Some((p, bus)) = t.output_source() else { return fail(&format!("{w} output_of"), "needs plugin = <key> and bus = <n>") };
                if t.kind != "track" {
                    return fail(&w, "only a plain track can play a plugin output");
                }
                if !self.plugins.get(&p).is_some_and(|x| x.multi_out) {
                    return fail(&w, &format!("output_of: plugin '{p}' has no extra outputs on"));
                }
                if !(1..=7).contains(&bus) {
                    return fail(&w, &format!("output_of: bus {bus} is outside 1 .. 7"));
                }
                if strips.contains(&(p.clone(), bus)) {
                    return fail(&w, &format!("output_of: output {bus} of {p} already has a strip"));
                }
                strips.push((p, bus));
            }
        }
        for (key, p) in &self.plugins {
            if !p.key_from.is_empty() {
                used = true;
                if kind_of(&p.key_from).is_none() {
                    return fail(&format!("plugins.{key} key_from"), &format!("no track '{}'", p.key_from));
                }
            }
        }
        if !used {
            return Ok(());
        }
        for t in &self.tracks {
            for n in self.route_targets(&t.name) {
                if let Some(path) = self.route_path(&n, &t.name, &mut vec![]) {
                    return fail(&format!("track {}", t.name), &format!("the route to '{n}' would make a loop ({} -> {})", t.name, path.join(" -> ")));
                }
            }
        }
        Ok(())
    }

    /// The path `from -> ... -> to` if `from` feeds `to`, through its output group or a send, else
    /// None. `from == to` is a path of one.
    pub fn feeds_path(&self, from: &str, to: &str) -> Option<Vec<String>> {
        fn walk(song: &Song, at: &str, to: &str, seen: &mut Vec<String>, path: &mut Vec<String>) -> bool {
            path.push(at.to_string());
            if at == to {
                return true;
            }
            if !seen.iter().any(|x| x == at) {
                seen.push(at.to_string());
                if let Some(t) = song.tracks.iter().find(|t| t.name == at) {
                    let next = (!t.group.is_empty()).then_some(&t.group).into_iter().chain(t.sends.keys());
                    for n in next {
                        if walk(song, n, to, seen, path) {
                            return true;
                        }
                    }
                }
            }
            path.pop();
            false
        }
        let (mut seen, mut path) = (vec![], vec![]);
        walk(self, from, to, &mut seen, &mut path).then_some(path)
    }

    pub fn children(&self, group: &str) -> Vec<&Track> {
        self.tracks.iter().filter(|t| t.group == group).collect()
    }

    /// Run an edit and check the song; on a failed check the song is as it was.
    fn checked(&mut self, f: impl FnOnce(&mut Song) -> R<()>) -> R<()> {
        let backup = self.clone();
        let r = f(self).and_then(|_| {
            // a removed effect, instrument or track takes its plugin table with it
            self.drop_unused_plugins();
            self.validate()
        });
        if r.is_err() {
            *self = backup;
        }
        r
    }

    // ------------------------------------------------ edits: song and sections
    /// Song.set_song: change name, genre, bpm, key or bars, then check.
    /// `bpm`: Some(None) clears it.
    pub fn set_song(&mut self, name: Option<String>, genre: Option<String>, bpm: Option<Option<Num>>, key: Option<String>, bars: Option<i64>) -> R<()> {
        self.checked(|s| {
            if let Some(v) = name {
                s.info.name = v;
            }
            if let Some(v) = genre {
                s.info.genre = v;
            }
            if let Some(v) = bpm {
                s.info.bpm = v;
            }
            if let Some(v) = key {
                s.info.key = v;
            }
            if let Some(v) = bars {
                s.info.bars = v;
            }
            Ok(())
        })
    }

    pub fn set_section(&mut self, name: &str, bars: [i64; 2]) -> R<()> {
        str_chk(name, "section name", true)?;
        bars_chk(bars, &format!("section {name}"), Some(self.info.bars))?;
        if let Some(s) = self.info.sections.iter_mut().find(|s| s.name == name) {
            s.bars = bars;
        } else {
            self.info.sections.push(Section { name: name.into(), bars, key: String::new() });
        }
        self.info.sections.sort_by_key(|s| s.bars[0]);
        Ok(())
    }

    /// Set a section's key; an empty key clears it, so its clips read against the song key.
    pub fn set_section_key(&mut self, name: &str, key: &str) -> R<()> {
        if !key.is_empty() {
            key_root_mode(key)?;
        }
        self.section(name)?;
        if let Some(s) = self.info.sections.iter_mut().find(|s| s.name == name) {
            s.key = key.to_string();
        }
        Ok(())
    }

    pub fn remove_section(&mut self, name: &str) -> R<()> {
        self.section(name)?;
        self.info.sections.retain(|s| s.name != name);
        Ok(())
    }

    // ------------------------------------------------ edits: tempo and time signatures
    /// Set the tempo from bar `bar` on (Some), or take that bar's tempo change out (None).
    /// `ramp`: it ramps to the tempo from the start of the previous change's bar.
    pub fn set_tempo(&mut self, bar: i64, bpm: Option<Num>, ramp: bool) -> R<()> {
        if bpm.is_none() && !self.tempos.iter().any(|t| t.bar == bar) {
            return Err(format!("no tempo change at bar {bar}"));
        }
        self.checked(|s| {
            s.tempos.retain(|t| t.bar != bar);
            if let Some(b) = bpm {
                s.tempos.push(TempoMark { bar, bpm: b, ramp });
                s.tempos.sort_by_key(|t| t.bar);
            }
            Ok(())
        })
    }

    /// Set the time signature from bar `bar` on (Some), or take that bar's change out (None).
    pub fn set_signature(&mut self, bar: i64, sig: Option<(i64, i64)>) -> R<()> {
        if sig.is_none() && !self.sigs.iter().any(|t| t.bar == bar) {
            return Err(format!("no time signature change at bar {bar}"));
        }
        self.checked(|s| {
            s.sigs.retain(|t| t.bar != bar);
            if let Some((num, den)) = sig {
                s.sigs.push(SigMark { bar, num, den });
                s.sigs.sort_by_key(|t| t.bar);
            }
            s.fit_clips_to_bars();
            Ok(())
        })
    }

    /// After a time signature change: a clip that now starts past the end of its first bar goes
    /// on to the bar it plays in, at the same distance from the bar's start as before, and a
    /// clip's bars grow to hold its length. A clip that still fits is not touched.
    fn fit_clips_to_bars(&mut self) {
        let t = self.timing();
        let last = self.info.bars;
        for c in &mut self.clips {
            let mut moved = false;
            loop {
                let bb = t.bar_beats(c.bars[0]);
                if c.beat.v <= 1.0 + bb - 1e-6 || c.bars[0] >= last {
                    break;
                }
                let beat = (c.beat.v - bb).max(1.0);
                c.beat = Num::f(beat);
                c.bars[0] += 1;
                moved = true;
            }
            if moved && c.bars[1] < c.bars[0] {
                c.bars[1] = c.bars[0];
            }
            if let Some(b) = c.beats {
                while t.span_beats(c.bars[0], c.bars[1]) < b.v - 1e-9 && c.bars[1] < last {
                    c.bars[1] += 1;
                }
            }
        }
    }

    // ------------------------------------------------ edits: markers
    /// Name bar `bar` (Some), or take that bar's marker out (None).
    pub fn set_marker(&mut self, bar: i64, name: Option<String>) -> R<()> {
        if name.is_none() && !self.markers.iter().any(|m| m.bar == bar) {
            return Err(format!("no marker at bar {bar}"));
        }
        self.checked(|s| {
            s.markers.retain(|m| m.bar != bar);
            if let Some(name) = name {
                s.markers.push(Marker { bar, name });
                s.markers.sort_by_key(|m| m.bar);
            }
            Ok(())
        })
    }

    /// Move the marker at bar `from` to bar `to`.
    pub fn move_marker(&mut self, from: i64, to: i64) -> R<()> {
        let Some(m) = self.markers.iter().find(|m| m.bar == from).cloned() else { return Err(format!("no marker at bar {from}")) };
        if from != to && self.markers.iter().any(|m| m.bar == to) {
            return Err(format!("bar {to} already has a marker"));
        }
        self.checked(|s| {
            s.markers.retain(|m| m.bar != from);
            s.markers.push(Marker { bar: to, name: m.name });
            s.markers.sort_by_key(|m| m.bar);
            Ok(())
        })
    }

    // ------------------------------------------------ edits: samples
    pub fn set_sample(&mut self, name: &str, from: &str, edits: Vec<String>) -> R<()> {
        str_chk(name, "sample name", true)?;
        // the slice settings stay while the sample keeps its source
        let slices = self.samples.get(name).filter(|o| o.from == from).map(|o| o.slices.clone()).unwrap_or_default();
        let sd = SampleDef { name: name.into(), from: from.into(), edits, slices };
        check_sample(&sd, &format!("samples.{name}"))?;
        self.samples.insert(name.into(), sd);
        Ok(())
    }

    /// Replace the per-slice settings of a sample; entries with every value at the default drop out.
    pub fn set_slice_settings(&mut self, name: &str, mut slices: Vec<SliceSet>) -> R<()> {
        self.sample(name)?;
        slices.retain(|s| !s.is_default());
        slices.sort_by_key(|s| s.slice);
        check_slices(&slices, &format!("samples.{name}"))?;
        self.samples[name].slices = slices;
        Ok(())
    }

    pub fn remove_sample(&mut self, name: &str) -> R<()> {
        self.sample(name)?;
        let frozen: Vec<&str> = self.tracks.iter().filter(|t| t.frozen == name).map(|t| t.name.as_str()).collect();
        if !frozen.is_empty() {
            return fail(&format!("samples.{name}"), &format!("it is the frozen sound of {}; unfreeze it first", frozen.join(", ")));
        }
        let used: Vec<usize> =
            self.clips.iter().enumerate().filter(|(_, c)| c.sample.split('.').next().unwrap() == name).map(|(i, _)| i).collect();
        if !used.is_empty() {
            return fail(
                &format!("samples.{name}"),
                &format!("still used by clips [{}]; remove them first", used.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(", ")),
            );
        }
        let rows: Vec<&str> = self.patterns.iter().filter(|p| p.rows.iter().any(|r| r.sample == name) || p.notes.iter().any(|n| n.sample == name)).map(|p| p.name.as_str()).collect();
        if !rows.is_empty() {
            return fail(&format!("samples.{name}"), &format!("still used by pattern {}; change or remove the row first", rows.join(", ")));
        }
        let inst: Vec<String> = self
            .plugin_uses()
            .into_iter()
            .filter(|(k, _, _)| self.plugins[k].samples.iter().any(|n| n.split('.').next() == Some(name)))
            .map(|(_, t, _)| t)
            .collect();
        if !inst.is_empty() {
            return fail(&format!("samples.{name}"), &format!("still used by the instrument on {}; change it first", inst.join(", ")));
        }
        self.samples.shift_remove(name);
        Ok(())
    }

    // ------------------------------------------------ edits: tracks
    pub fn add_track(&mut self, t: Track) -> R<()> {
        if self.has_track(&t.name) {
            return fail(&format!("track {}", t.name), "already exists");
        }
        self.checked(|s| {
            s.tracks.push(t);
            Ok(())
        })
    }

    /// Song.set_track: change a track with `f`, then check.
    pub fn set_track(&mut self, name: &str, f: impl FnOnce(&mut Track)) -> R<()> {
        self.track(name)?;
        self.checked(|s| {
            f(s.track_mut(name)?);
            Ok(())
        })
    }

    pub fn rename_track(&mut self, name: &str, new: &str) -> R<()> {
        self.track(name)?;
        if self.has_track(new) {
            return fail(&format!("track {new}"), "already exists");
        }
        self.track_mut(name)?.name = new.into();
        for o in self.tracks.iter_mut() {
            if o.group == name {
                o.group = new.into();
            }
            if o.sends.contains_key(name) {
                o.sends = o.sends.iter().map(|(k, v)| (if k == name { new.to_string() } else { k.clone() }, *v)).collect();
                o.pre_sends = o.pre_sends.iter().map(|k| if k == name { new.to_string() } else { k.clone() }).collect();
            }
            for f in o.fx.iter_mut() {
                if fx::key_of(f) == Some(name) {
                    *f = fx::with_key(f, Some(new));
                }
            }
            if o.sidechain.get("from").and_then(|v| v.as_str()) == Some(name) {
                o.sidechain.insert("from".into(), PyVal::Str(new.into()));
            }
            for l in o.layer.iter_mut() {
                if l.get("track").and_then(|v| v.as_str()) == Some(name) {
                    l.insert("track".into(), PyVal::Str(new.into()));
                }
            }
        }
        for c in self.clips.iter_mut() {
            if c.track == name {
                c.track = new.into();
            }
        }
        let (old_send, new_send) = (send_param(name), send_param(new));
        for a in self.automation.iter_mut() {
            if a.track == name {
                a.track = new.into();
            }
            if a.fx.is_none() && a.param == old_send {
                a.param = new_send.clone();
            }
        }
        for c in self.automation_clips.iter_mut() {
            if c.track == name {
                c.track = new.into();
            }
            if c.fx.is_none() && c.param == old_send {
                c.param = new_send.clone();
            }
        }
        for p in self.patterns.iter_mut() {
            for r in p.rows.iter_mut().filter(|r| r.track == name) {
                r.track = new.into();
            }
            for n in p.notes.iter_mut().filter(|n| n.track == name) {
                n.track = new.into();
            }
        }
        self.validate()
    }

    pub fn remove_track(&mut self, name: &str, with_clips: bool) -> R<()> {
        self.track(name)?;
        let n = self.clips_on(name).len();
        if n > 0 && !with_clips {
            return fail(&format!("track {name}"), &format!("has {n} clips; remove them, or remove the track with them: track remove {name} clips"));
        }
        let users: Vec<&str> = self
            .tracks
            .iter()
            .filter(|t| {
                t.group == name
                    || t.sends.contains_key(name)
                    || t.sidechain.get("from").and_then(|v| v.as_str()) == Some(name)
                    || t.fx.iter().any(|f| fx::key_of(f) == Some(name))
                    || self.output_track(t).as_deref() == Some(name)
            })
            .map(|t| t.name.as_str())
            .collect();
        if !users.is_empty() {
            return fail(&format!("track {name}"), &format!("used by {} (group, send or sidechain)", users.join(", ")));
        }
        let layers: Vec<&str> = self.tracks.iter().filter(|t| t.layer.iter().any(|l| l.get("track").and_then(|v| v.as_str()) == Some(name))).map(|t| t.name.as_str()).collect();
        if !layers.is_empty() {
            return fail(&format!("track {name}"), &format!("is in the layer of {}; take it out first: track layer {} remove {name}", layers.join(", "), layers[0]));
        }
        let rows: Vec<&str> = self.patterns.iter().filter(|p| p.rows.iter().any(|r| r.track == name) || p.notes.iter().any(|n| n.track == name)).map(|p| p.name.as_str()).collect();
        if !rows.is_empty() {
            return fail(&format!("track {name}"), &format!("has a row in pattern {}; remove the row first: pattern row <pattern> {name} remove", rows.join(", ")));
        }
        let frozen = self.track(name)?.frozen.clone();
        self.tracks.retain(|t| t.name != name);
        self.clips.retain(|c| c.track != name);
        self.automation.retain(|a| a.track != name);
        self.automation_clips.retain(|c| c.track != name);
        self.drop_unused_plugins();
        if !frozen.is_empty() {
            self.samples.shift_remove(&frozen);
        }
        Ok(())
    }

    pub fn set_fx(&mut self, track: &str, chain: Vec<String>) -> R<()> {
        self.set_track(track, |t| t.fx = chain)
    }

    /// Insert an effect (at = 1-based place, default the end). Automation that points at a later
    /// effect by number moves with it.
    pub fn add_fx(&mut self, track: &str, spec: &str, at: Option<i64>) -> R<()> {
        let mut ch = self.track(track)?.fx.clone();
        let pos = match at {
            None => ch.len(),
            Some(a) => (a - 1).clamp(0, ch.len() as i64) as usize,
        };
        ch.insert(pos, spec.into());
        let old = (self.automation.clone(), self.automation_clips.clone());
        for f in self.fx_refs(track) {
            if let Some(FxRef::N(n)) = f {
                if *n - 1 >= pos as i64 {
                    *n += 1;
                }
            }
        }
        let r = self.set_fx(track, ch);
        if r.is_err() {
            (self.automation, self.automation_clips) = old;
        }
        r
    }

    /// Remove an effect and its automation. Automation that points at a later effect by number
    /// moves with it.
    pub fn remove_fx(&mut self, track: &str, which: &FxRef) -> R<()> {
        let mut ch = self.track(track)?.fx.clone();
        let i = fx_index(&ch, which, &format!("track {track}"))?;
        let old = self.automation.clone();
        let mut keep = Vec::new();
        for mut a in std::mem::take(&mut self.automation) {
            if a.track == track {
                if let Some(f) = &a.fx {
                    let j = match fx_index(&ch, f, "") {
                        Ok(j) => j,
                        Err(e) => {
                            self.automation = old;
                            return Err(e);
                        }
                    };
                    if j == i {
                        continue;
                    }
                    if let Some(FxRef::N(n)) = &mut a.fx {
                        if j > i {
                            *n -= 1;
                        }
                    }
                }
            }
            keep.push(a);
        }
        self.automation = keep;
        let old_clips = self.automation_clips.clone();
        let mut keep = Vec::new();
        for mut c in std::mem::take(&mut self.automation_clips) {
            if c.track == track {
                if let Some(f) = &c.fx {
                    let j = match fx_index(&ch, f, "") {
                        Ok(j) => j,
                        Err(e) => {
                            self.automation = old;
                            self.automation_clips = old_clips;
                            return Err(e);
                        }
                    };
                    if j == i {
                        continue;
                    }
                    if let Some(FxRef::N(n)) = &mut c.fx {
                        if j > i {
                            *n -= 1;
                        }
                    }
                }
            }
            keep.push(c);
        }
        self.automation_clips = keep;
        ch.remove(i);
        let r = self.set_fx(track, ch);
        if r.is_err() {
            self.automation = old;
            self.automation_clips = old_clips;
        }
        r
    }

    /// Move the effect at place `from` to place `to` (0-based places in the chain). Automation
    /// that points at an effect by number follows the effect it points at.
    pub fn move_fx(&mut self, track: &str, from: usize, to: usize) -> R<()> {
        let mut ch = self.track(track)?.fx.clone();
        if from >= ch.len() || to >= ch.len() {
            return fail(&format!("track {track}"), &format!("the chain has {} effects", ch.len()));
        }
        let spec = ch.remove(from);
        ch.insert(to, spec);
        let old = (self.automation.clone(), self.automation_clips.clone());
        for f in self.fx_refs(track) {
            if let Some(FxRef::N(n)) = f {
                let j = (*n - 1) as usize;
                let k = if j == from {
                    to
                } else if from < to && j > from && j <= to {
                    j - 1
                } else if to < from && j >= to && j < from {
                    j + 1
                } else {
                    j
                };
                *n = k as i64 + 1;
            }
        }
        let r = self.set_fx(track, ch);
        if r.is_err() {
            (self.automation, self.automation_clips) = old;
        }
        r
    }

    // ------------------------------------------------ edits: clips
    pub fn add_clip(&mut self, c: Clip) -> R<usize> {
        self.checked(|s| {
            s.clips.push(c);
            Ok(())
        })?;
        Ok(self.clips.len() - 1)
    }

    pub fn set_clip(&mut self, index: usize, f: impl FnOnce(&mut Clip)) -> R<()> {
        self.checked(|s| {
            f(&mut s.clips[index]);
            Ok(())
        })
    }

    pub fn remove_clip(&mut self, index: usize) -> R<()> {
        if index >= self.clips.len() {
            return fail("clips", &format!("no clip {index}"));
        }
        self.clips.remove(index);
        Ok(())
    }

    // ------------------------------------------------ edits: automation
    pub fn set_automation(&mut self, track: &str, param: &str, points: Vec<AutoPoint>, fx: Option<FxRef>) -> R<()> {
        let a = Automation { track: track.into(), param: param.into(), points, fx: fx.clone(), lfo: None };
        self.put_lane(a)
    }

    /// Add or replace a lane with an LFO.
    pub fn set_lfo(&mut self, track: &str, param: &str, lfo: Lfo, fx: Option<FxRef>) -> R<()> {
        self.put_lane(Automation { track: track.into(), param: param.into(), points: vec![], fx, lfo: Some(lfo) })
    }

    /// A lane's points; an LFO lane's made from the LFO over the song (`Lfo::points`, or
    /// `Lfo::points_on` for an Hz rate in a song with tempo changes or time signatures).
    pub fn lane_points(&self, a: &Automation) -> Vec<AutoPoint> {
        match &a.lfo {
            Some(l) if self.steady() => l.points(self.info.bars, self.bar_s()),
            Some(l) => l.points_on(self.info.bars, &self.timing()),
            None => a.points.clone(),
        }
    }

    /// The `fx` of each lane and automation clip on a track, to renumber when the chain changes.
    fn fx_refs(&mut self, track: &str) -> impl Iterator<Item = &mut Option<FxRef>> {
        let (t, t2) = (track.to_string(), track.to_string());
        self.automation.iter_mut().filter(move |a| a.track == t).map(|a| &mut a.fx).chain(self.automation_clips.iter_mut().filter(move |c| c.track == t2).map(|c| &mut c.fx))
    }

    pub fn add_auto_clip(&mut self, c: AutoClip) -> R<()> {
        self.checked(|s| {
            s.automation_clips.push(c);
            Ok(())
        })
    }

    pub fn set_auto_clip(&mut self, index: usize, c: AutoClip) -> R<()> {
        self.checked(|s| {
            s.automation_clips[index] = c;
            Ok(())
        })
    }

    fn put_lane(&mut self, a: Automation) -> R<()> {
        let (track, param, fx) = (a.track.clone(), a.param.clone(), a.fx.clone());
        self.checked(|s| {
            s.automation.retain(|o| !(o.track == track && o.param == param && o.fx == fx));
            s.automation.push(a);
            Ok(())
        })
    }

    pub fn remove_automation(&mut self, track: &str, param: &str, fx: Option<FxRef>) -> R<()> {
        let n = self.automation.len();
        self.automation.retain(|o| !(o.track == track && o.param == param && o.fx == fx));
        if self.automation.len() == n {
            return fail(&format!("automation {track} {param}"), "no such lane");
        }
        Ok(())
    }

    // ------------------------------------------------ load, check, save
    pub fn load(path: &Path) -> R<Song> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {}", file_name(path), e))?;
        Song::loads(&text, Some(path))
    }

    /// Read song text. A TOML error reads `<file>: not valid TOML: ...`.
    pub fn loads(text: &str, path: Option<&Path>) -> R<Song> {
        let v: toml::Value = match text.parse::<toml::Table>() {
            Ok(t) => toml::Value::Table(t),
            Err(e) => {
                let name = path.map(file_name).unwrap_or_default();
                return Err(format!("{}: not valid TOML: {}", name, toml_err(&e, text)));
            }
        };
        Song::from_value(&PyVal::from_toml(&v), path)
    }

    pub fn from_value(d: &PyVal, path: Option<&Path>) -> R<Song> {
        keys(d, &["song", "tempo", "signature", "marker", "samples", "plugins", "tracks", "clips", "automation", "automation_clips", "patterns"], "file")?;
        let Some(sd) = d.get("song") else { return fail("file", "needs a [song] table") };
        keys(sd, &["name", "genre", "bpm", "key", "bars", "sections"], "song")?;
        for k in ["name", "bars"] {
            if sd.get(k).is_none() {
                return fail("song", &format!("missing {k}"));
            }
        }
        fn list(v: Option<&PyVal>) -> &[PyVal] {
            match v {
                Some(PyVal::List(l)) => l.as_slice(),
                _ => &[],
            }
        }
        let mut secs = Vec::new();
        for (i, s) in list(sd.get("sections")).iter().enumerate() {
            let w = format!("song.sections[{i}]");
            keys(s, &["name", "bars", "key"], &w)?;
            let (Some(n), Some(b)) = (s.get("name"), s.get("bars")) else { return fail(&w, "needs name and bars") };
            let name = str_of(n, "section name")?;
            let key = match s.get("key") {
                None => String::new(),
                Some(k) => str_of(k, &format!("section {name} key"))?,
            };
            secs.push(Section { bars: bars_of(b, &format!("section {name}"))?, name, key });
        }
        let info = SongInfo {
            name: str_of(sd.get("name").unwrap(), "song.name")?,
            genre: match sd.get("genre") {
                None => String::new(),
                Some(PyVal::Str(g)) if g.is_empty() => String::new(),
                Some(g) => str_of(g, "song.genre")?,
            },
            bpm: match sd.get("bpm") {
                None => None,
                Some(b) => Some(num_of(b, "song.bpm", false)?),
            },
            bars: num_of(sd.get("bars").unwrap(), "song.bars", true)?.v as i64,
            key: match sd.get("key") {
                None => String::new(),
                Some(PyVal::Str(s)) => s.clone(),
                Some(other) => return Err(format!("song.key: must be a key like 'F minor', got {}", other.repr())),
            },
            sections: secs,
        };
        let mut samples = IndexMap::new();
        if let Some(PyVal::Dict(m)) = d.get("samples") {
            for (name, s) in m {
                let w = format!("samples.{name}");
                keys(s, &["from", "edits", "slices"], &w)?;
                let Some(fr) = s.get("from") else { return fail(&w, "missing from") };
                let from = str_of(fr, &format!("{w} from"))?;
                let edits = match s.get("edits") {
                    None => vec![],
                    Some(PyVal::List(l)) => {
                        let mut out = vec![];
                        for (j, e) in l.iter().enumerate() {
                            match e {
                                PyVal::Str(x) => out.push(x.clone()),
                                _ => return fail(&format!("{w} edits[{}]", j + 1), "empty edit"),
                            }
                        }
                        out
                    }
                    Some(_) => return fail(&w, "edits must be a list of strings"),
                };
                let slices = match s.get("slices") {
                    None => vec![],
                    Some(PyVal::List(l)) => {
                        let mut out = vec![];
                        for (j, e) in l.iter().enumerate() {
                            let ew = format!("{w} slices[{}]", j + 1);
                            keys(e, &["slice", "pitch", "gain_db", "reverse"], &ew)?;
                            let Some(i) = e.get("slice") else { return fail(&ew, "missing slice") };
                            let slice = num_of(i, &format!("{ew} slice"), true)?.v as i64;
                            let n = |k: &str| -> R<Num> {
                                match e.get(k) {
                                    None => Ok(Num::i(0)),
                                    Some(x) => num_of(x, &format!("{ew} {k}"), false),
                                }
                            };
                            let reverse = match e.get("reverse") {
                                None => false,
                                Some(x) => bool_of(x, &format!("{ew} reverse"))?,
                            };
                            out.push(SliceSet { slice, pitch: n("pitch")?, gain_db: n("gain_db")?, reverse });
                        }
                        out.retain(|x| !x.is_default());
                        out.sort_by_key(|x| x.slice);
                        out
                    }
                    Some(_) => return fail(&w, "slices must be a list of tables"),
                };
                samples.insert(name.clone(), SampleDef { name: name.clone(), from, edits, slices });
            }
        }
        let tables = |k: &str| -> R<&[PyVal]> {
            match d.get(k) {
                None => Ok(&[]),
                Some(PyVal::List(l)) if l.iter().all(|x| matches!(x, PyVal::Dict(_))) => Ok(l.as_slice()),
                Some(_) => fail(k, &format!("must be [[{k}]] tables")),
            }
        };
        let mut tempos = vec![];
        for (i, t) in tables("tempo")?.iter().enumerate() {
            let w = format!("tempo[{i}]");
            keys(t, &["bar", "bpm", "ramp"], &w)?;
            let (Some(b), Some(v)) = (t.get("bar"), t.get("bpm")) else { return fail(&w, "needs bar and bpm") };
            let ramp = match t.get("ramp") {
                None => false,
                Some(PyVal::Bool(r)) => *r,
                Some(o) => return fail(&format!("{w} ramp"), &format!("must be true or false, not {}", o.repr())),
            };
            tempos.push(TempoMark { bar: num_of(b, &format!("{w} bar"), true)?.v as i64, bpm: num_of(v, &format!("{w} bpm"), false)?, ramp });
        }
        let mut sigs = vec![];
        for (i, t) in tables("signature")?.iter().enumerate() {
            let w = format!("signature[{i}]");
            keys(t, &["bar", "num", "den"], &w)?;
            let (Some(b), Some(n), Some(dn)) = (t.get("bar"), t.get("num"), t.get("den")) else { return fail(&w, "needs bar, num and den") };
            sigs.push(SigMark {
                bar: num_of(b, &format!("{w} bar"), true)?.v as i64,
                num: num_of(n, &format!("{w} num"), true)?.v as i64,
                den: num_of(dn, &format!("{w} den"), true)?.v as i64,
            });
        }
        let mut markers = vec![];
        for (i, t) in tables("marker")?.iter().enumerate() {
            let w = format!("marker[{i}]");
            keys(t, &["bar", "name"], &w)?;
            let (Some(b), Some(n)) = (t.get("bar"), t.get("name")) else { return fail(&w, "needs bar and name") };
            let PyVal::Str(name) = n else { return fail(&format!("{w} name"), &format!("must be text, got {}", n.repr())) };
            markers.push(Marker { bar: num_of(b, &format!("{w} bar"), true)?.v as i64, name: name.clone() });
        }
        let mut plugins = IndexMap::new();
        match d.get("plugins") {
            None => {}
            Some(PyVal::Dict(m)) => {
                for (key, p) in m {
                    let w = format!("plugins.{key}");
                    keys(p, &PLUGIN_KEYS, &w)?;
                    let s = |k: &str, need: bool| -> R<String> {
                        match p.get(k) {
                            None if need => fail(&w, &format!("missing {k}")),
                            None => Ok(String::new()),
                            Some(PyVal::Str(x)) => Ok(x.clone()),
                            Some(o) => fail(&format!("{w} {k}"), &format!("must be text, got {}", o.repr())),
                        }
                    };
                    let mut params = vec![];
                    match p.get("params") {
                        None => {}
                        Some(PyVal::List(l)) => {
                            for q in l {
                                keys(q, &["id", "name", "value"], &format!("{w} params"))?;
                                let id = match q.get("id") {
                                    Some(PyVal::Int(n)) if (0..=u32::MAX as i64).contains(n) => *n as u32,
                                    o => return fail(&format!("{w} params"), &format!("id {}: a parameter id is a whole number 0..4294967295", o.map(|v| v.repr()).unwrap_or("missing".into()))),
                                };
                                let name = match q.get("name") {
                                    None => String::new(),
                                    Some(PyVal::Str(x)) => x.clone(),
                                    Some(o) => return fail(&format!("{w} params"), &format!("id {id}: name must be text, got {}", o.repr())),
                                };
                                let Some(v) = q.get("value") else { return fail(&format!("{w} params"), &format!("id {id}: missing value")) };
                                params.push(PluginParam { id, name, value: num_of(v, &format!("{w} params id {id}"), false)? });
                            }
                        }
                        Some(_) => return fail(&w, "params must be a list of { id, name, value }"),
                    }
                    plugins.insert(
                        key.clone(),
                        PluginInst {
                            key: key.clone(),
                            name: s("name", true)?,
                            id: s("id", true)?,
                            format: s("format", true)?,
                            vendor: s("vendor", false)?,
                            version: s("version", false)?,
                            state: s("state", false)?,
                            preset: s("preset", false)?,
                            samples: match p.get("samples") {
                                None => vec![],
                                Some(PyVal::List(l)) => {
                                    let mut v = vec![];
                                    for x in l {
                                        match x {
                                            PyVal::Str(t) => v.push(t.clone()),
                                            o => return fail(&format!("{w} samples"), &format!("must be sample names, got {}", o.repr())),
                                        }
                                    }
                                    v
                                }
                                Some(o) => return fail(&format!("{w} samples"), &format!("must be a list of sample names, got {}", o.repr())),
                            },
                            params,
                            key_from: s("key_from", false)?,
                            multi_out: match p.get("multi_out") {
                                None => false,
                                Some(x) => bool_of(x, &format!("{w} multi_out"))?,
                            },
                        },
                    );
                }
            }
            Some(_) => return fail("plugins", "must be tables [plugins.<key>]"),
        }
        let mut tracks = Vec::new();
        for (i, t) in list(d.get("tracks")).iter().enumerate() {
            keys(t, &TRACK_KEYS, &format!("tracks[{i}]"))?;
            let Some(n) = t.get("name") else { return fail(&format!("tracks[{i}]"), "missing name") };
            let name = n.str();
            let w = format!("track {name}");
            let mut tr = Track::new(&str_of(n, &w)?);
            if let Some(v) = t.get("kind") {
                tr.kind = match v {
                    PyVal::Str(s) => s.clone(),
                    o => return fail(&w, &format!("kind '{}': use one of {}", o.str(), KINDS.join(", "))),
                };
            }
            if let Some(v) = t.get("group") {
                tr.group = match v {
                    PyVal::Str(s) => s.clone(),
                    o if !o.truthy() => String::new(),
                    o => return fail(&w, &format!("group '{}' is not a group track", o.str())),
                };
            }
            if let Some(v) = t.get("volume_db") {
                tr.volume_db = num_of(v, &format!("{w} volume_db"), false)?;
            }
            if let Some(v) = t.get("pan") {
                tr.pan = num_of(v, &format!("{w} pan"), false)?;
            }
            if let Some(v) = t.get("mute") {
                tr.mute = bool_of(v, &format!("{w} mute"))?;
            }
            if let Some(v) = t.get("color") {
                tr.color = match v {
                    PyVal::Str(s) => s.clone(),
                    o => return fail(&format!("{w} color"), &format!("use #rrggbb, got {}", o.repr())),
                };
            }
            if let Some(v) = t.get("instrument") {
                tr.instrument = match v {
                    PyVal::Str(s) => s.clone(),
                    o => return fail(&format!("{w} instrument"), &format!("must be the key of a [plugins] table, got {}", o.repr())),
                };
            }
            if let Some(v) = t.get("layer") {
                let PyVal::List(l) = v else { return fail(&format!("{w} layer"), "must be a list of tables [{ track = <name> }, ...]") };
                for (j, e) in l.iter().enumerate() {
                    let PyVal::Dict(d) = e else { return fail(&format!("{w} layer[{}]", j + 1), "must be a table { track = <name> }") };
                    tr.layer.push(d.clone());
                }
            }
            if let Some(v) = t.get("arp") {
                let PyVal::Dict(d) = v else { return fail(&format!("{w} arp"), "must be a table { mode = \"up\", rate = \"1/16\" }") };
                tr.arp = d.clone();
            }
            if let Some(v) = t.get("polarity") {
                tr.polarity = bool_of(v, &format!("{w} polarity"))?;
            }
            if let Some(v) = t.get("stereo_sep") {
                tr.stereo_sep = num_of(v, &format!("{w} stereo_sep"), false)?;
            }
            if let Some(v) = t.get("swing") {
                tr.swing = Some(num_of(v, &format!("{w} swing"), false)?);
            }
            if let Some(v) = t.get("accent") {
                tr.accent = accent_of(v, &format!("{w} accent"))?;
            }
            if let Some(v) = t.get("job") {
                tr.job = str_of(v, &format!("{w} job"))?.to_string();
            }
            if let Some(v) = t.get("raw") {
                tr.raw = str_of(v, &format!("{w} raw"))?.to_string();
            }
            if let Some(v) = t.get("output_of") {
                let PyVal::Dict(d) = v else { return fail(&format!("{w} output_of"), "must be a table { plugin = <key>, bus = <n> }") };
                tr.output_of = d.clone();
            }
            if let Some(v) = t.get("frozen") {
                tr.frozen = match v {
                    PyVal::Str(s) => s.clone(),
                    o => return fail(&format!("{w} frozen"), &format!("must be the name of a song sample, got {}", o.repr())),
                };
            }
            if let Some(v) = t.get("fx") {
                let PyVal::List(l) = v else { return fail(&w, "fx must be a list of effect strings") };
                for (j, e) in l.iter().enumerate() {
                    match e {
                        PyVal::Str(x) => tr.fx.push(x.clone()),
                        _ => return fail(&format!("{w} fx[{}]", j + 1), "empty effect"),
                    }
                }
            }
            if let Some(v) = t.get("sends") {
                let PyVal::Dict(m) = v else { return fail(&w, "sends must be a table { <track> = <dB> }") };
                for (r, db) in m {
                    let at = format!("{w} sends.{r}");
                    match db {
                        // { db = -12.0, pre = true }: a send taken before the fader
                        PyVal::Dict(d) => {
                            keys(db, &["db", "pre"], &at)?;
                            let Some(x) = d.get("db") else { return fail(&at, "missing db") };
                            tr.sends.insert(r.clone(), num_of(x, &format!("{at} db"), false)?);
                            if let Some(p) = d.get("pre") {
                                if bool_of(p, &format!("{at} pre"))? {
                                    tr.pre_sends.insert(r.clone());
                                }
                            }
                        }
                        _ => {
                            tr.sends.insert(r.clone(), num_of(db, &at, false)?);
                        }
                    }
                }
            }
            if let Some(v) = t.get("sidechain") {
                match v {
                    PyVal::Dict(m) => tr.sidechain = m.clone(),
                    o if !o.truthy() => {}
                    _ => return fail(&format!("{w} sidechain"), "must be a table"),
                }
            }
            tracks.push(tr);
        }
        let mut clips = Vec::new();
        for (i, c) in list(d.get("clips")).iter().enumerate() {
            let pat = c.get("pattern").is_some();
            let note = c.get("notes").is_some();
            let allowed: &[&str] = if pat { &PATTERN_CLIP_KEYS } else if note { &NOTE_CLIP_KEYS } else { &AUDIO_CLIP_KEYS };
            keys(c, allowed, &format!("clips[{i}] ({} clip)", if pat { "pattern" } else if note { "note" } else { "audio" }))?;
            for k in if pat { &["track", "bars"][..] } else { &["track", "bars", "sample"][..] } {
                if c.get(k).is_none() {
                    return fail(&format!("clips[{i}]"), &format!("missing {k}"));
                }
            }
            let w = format!("clips[{i}]");
            let track = match c.get("track").unwrap() {
                PyVal::Str(s) => s.clone(),
                o => return fail(&w, &format!("no track '{}'", o.str())),
            };
            let sample = match c.get("sample") {
                None => String::new(),
                Some(PyVal::Str(s)) => s.clone(),
                Some(o) => return fail(&w, &format!("sample {}: not a sample name", o.repr())),
            };
            let mut cl = Clip::new(&track, bars_of(c.get("bars").unwrap(), &w)?, &sample);
            let n = |k: &str, int: bool| -> R<Option<Num>> {
                match c.get(k) {
                    None => Ok(None),
                    Some(v) => num_of(v, &format!("{w} {k}"), int).map(Some),
                }
            };
            if pat {
                match c.get("pattern") {
                    Some(PyVal::Str(s)) if !s.is_empty() => cl.pattern = s.clone(),
                    _ => return fail(&w, "pattern must be the name of a pattern"),
                }
                if let Some(v) = n("pattern_start", false)? {
                    cl.pattern_start = v;
                }
            }
            if let Some(v) = n("beat", false)? {
                cl.beat = v;
            }
            if let Some(v) = n("beats", false)? {
                cl.beats = Some(v);
            }
            if let Some(v) = n("gain_db", false)? {
                cl.gain_db = v;
            }
            if let Some(v) = n("start", false)? {
                cl.start = v;
            }
            if let Some(v) = n("fade_in_ms", false)? {
                cl.fade_in_ms = v;
            }
            if let Some(v) = n("fade_out_ms", false)? {
                cl.fade_out_ms = v;
            }
            if let Some(v) = n("glide_ms", false)? {
                cl.glide_ms = v;
            }
            if let Some(v) = n("release_ms", false)? {
                cl.release_ms = v;
            }
            if let Some(v) = n("stretch", false)? {
                cl.stretch = v;
            }
            if let Some(v) = n("pan", false)? {
                cl.pan = v;
            }
            if let Some(v) = n("pitch", false)? {
                cl.pitch = v;
            }
            if let Some(v) = n("transpose", false)? {
                cl.transpose = v;
            }
            if let Some(v) = n("filter_hz", false)? {
                cl.filter_hz = v;
            }
            if let Some(v) = n("filter_q", false)? {
                cl.filter_q = v;
            }
            if let Some(v) = c.get("warp") {
                cl.warp = bool_of(v, &format!("{w} warp"))?;
            }
            if let Some(v) = n("warp_bpm", false)? {
                cl.warp_bpm = v;
            }
            if let Some(v) = c.get("warp_markers") {
                let PyVal::List(pl) = v else { return fail(&w, "warp_markers must be a list of [sample seconds, beat]") };
                for p in pl {
                    let PyVal::List(xy) = p else { return fail(&w, &format!("warp marker {}: use [sample seconds, beat]", p.repr())) };
                    if xy.len() != 2 {
                        return fail(&w, &format!("warp marker {}: use [sample seconds, beat]", p.repr()));
                    }
                    let sample = num_of(&xy[0], &format!("{w} warp marker seconds"), false)?;
                    let beat = num_of(&xy[1], &format!("{w} warp marker beat"), false)?;
                    cl.warp_markers.push(WarpMarker { sample, beat });
                }
            }
            if let Some(v) = n("octave", true)? {
                cl.octave = v.v as i64;
            }
            if let Some(v) = n("velocity", true)? {
                cl.velocity = v.v as i64;
            }
            if let Some(v) = c.get("fade_curve") {
                cl.fade_curve = str_of(v, &format!("{w} fade_curve"))?;
            }
            if let Some(v) = c.get("take_group") {
                cl.take_group = str_of(v, &format!("{w} take_group"))?;
            }
            if let Some(v) = n("take", true)? {
                cl.take = v.v as i64;
            }
            if let Some(v) = c.get("name") {
                cl.name = str_of(v, &format!("{w} name"))?;
            }
            if let Some(v) = c.get("color") {
                cl.color = str_of(v, &format!("{w} color"))?;
            }
            if let Some(v) = c.get("loop") {
                cl.r#loop = bool_of(v, &format!("{w} loop"))?;
            }
            if let Some(v) = c.get("reverse") {
                cl.reverse = bool_of(v, &format!("{w} reverse"))?;
            }
            if let Some(v) = c.get("mute") {
                cl.mute = bool_of(v, &format!("{w} mute"))?;
            }
            if let Some(v) = c.get("notes") {
                cl.notes = Some(match v {
                    PyVal::Str(s) => s.clone(),
                    _ => return fail(&w, "notes: note text is empty"),
                });
            }
            if let Some(v) = n("swing", false)? {
                cl.swing = Some(v);
            }
            if let Some(v) = c.get("accent") {
                cl.accent = accent_of(v, &format!("{w} accent"))?;
            }
            if let Some(v) = c.get("key") {
                cl.key = str_of(v, &format!("{w} key"))?;
            }
            if let Some(v) = n("bend_range", true)? {
                cl.bend_range = v.v as i64;
            }
            if let Some(v) = c.get("bend") {
                let PyVal::List(pl) = v else { return fail(&w, "bend must be a list of [beat, semitones]") };
                for p in pl {
                    let PyVal::List(xy) = p else { return fail(&w, &format!("bend point {}: use [beat, semitones]", p.repr())) };
                    if xy.len() != 2 && xy.len() != 3 {
                        return fail(&w, &format!("bend point {}: use [beat, semitones]", p.repr()));
                    }
                    let beat = num_of(&xy[0], &format!("{w} bend beat"), false)?;
                    let semis = num_of(&xy[1], &format!("{w} bend semitones"), false)?;
                    let shape = match xy.get(2) {
                        None => Bend::Line,
                        Some(PyVal::Str(h)) if h == "hold" => Bend::Hold,
                        Some(t) => Bend::Curve(num_of(t, &format!("{w} bend curve"), false)?),
                    };
                    cl.bend.push(BendPoint { beat, semis, shape });
                }
            }
            if let Some(v) = c.get("bend_loop") {
                cl.bend_loop = bool_of(v, &format!("{w} bend_loop"))?;
            }
            if let Some(v) = c.get("controllers") {
                let wl = format!("{w} controllers");
                let PyVal::List(ls) = v else { return fail(&wl, "must be a list of { lane, points }") };
                for l in ls {
                    if !matches!(l, PyVal::Dict(_)) {
                        return fail(&wl, "each entry is { lane = \"cc1\", points = [[beat, value], ...] }");
                    }
                    keys(l, &["lane", "points"], &wl)?;
                    let lane = match l.get("lane") {
                        Some(n) => str_of(n, &format!("{wl} lane"))?,
                        None => return fail(&wl, "a lane needs a name"),
                    };
                    let Some(PyVal::List(pl)) = l.get("points") else { return fail(&wl, "points must be a list of [beat, value]") };
                    let mut points = vec![];
                    for p in pl {
                        let PyVal::List(xy) = p else { return fail(&wl, &format!("point {}: use [beat, value]", p.repr())) };
                        if xy.len() != 2 && xy.len() != 3 {
                            return fail(&wl, &format!("point {}: use [beat, value]", p.repr()));
                        }
                        let beat = num_of(&xy[0], &format!("{wl} beat"), false)?;
                        let value = num_of(&xy[1], &format!("{wl} value"), false)?;
                        let shape = match xy.get(2) {
                            None => Bend::Line,
                            Some(PyVal::Str(h)) if h == "hold" => Bend::Hold,
                            Some(t) => Bend::Curve(num_of(t, &format!("{wl} curve"), false)?),
                        };
                        points.push(BendPoint { beat, semis: value, shape });
                    }
                    cl.controllers.push(CtlLane { lane, points });
                }
            }
            clips.push(cl);
        }
        let mut autos = Vec::new();
        for (i, a) in list(d.get("automation")).iter().enumerate() {
            keys(a, &["track", "param", "fx", "points", "lfo"], &format!("automation[{i}]"))?;
            for k in ["track", "param", "points"] {
                if a.get(k).is_none() && !(k == "points" && a.get("lfo").is_some()) {
                    return fail(&format!("automation[{i}]"), &format!("missing {k}"));
                }
            }
            let track = a.get("track").unwrap().str();
            let param = a.get("param").unwrap().str();
            let w = format!("automation[{i}] ({track} {param})");
            let fx = fx_of(a, &w)?;
            if let Some(l) = a.get("lfo") {
                if a.get("points").is_some() {
                    return fail(&w, "an LFO lane has no points");
                }
                let lfo = lfo_of(l, &format!("{w} lfo"))?;
                autos.push(Automation { track, param, points: vec![], fx, lfo: Some(lfo) });
                continue;
            }
            let PyVal::List(pl) = a.get("points").unwrap() else { return fail(&w, "points must be a list of [bar, value]") };
            if pl.is_empty() {
                return fail(&w, "points must be a list of [bar, value]");
            }
            let points = points_of(pl, &w)?;
            autos.push(Automation { track, param, points, fx, lfo: None });
        }
        let mut auto_clips = Vec::new();
        for (i, a) in list(d.get("automation_clips")).iter().enumerate() {
            keys(a, &["track", "param", "fx", "start", "len", "offset", "points"], &format!("automation_clips[{i}]"))?;
            for k in ["track", "param", "start", "len", "points"] {
                if a.get(k).is_none() {
                    return fail(&format!("automation_clips[{i}]"), &format!("missing {k}"));
                }
            }
            let track = a.get("track").unwrap().str();
            let param = a.get("param").unwrap().str();
            let w = format!("automation_clips[{i}] ({track} {param})");
            let fx = fx_of(a, &w)?;
            let start = num_of(a.get("start").unwrap(), &format!("{w} start"), false)?;
            let len = num_of(a.get("len").unwrap(), &format!("{w} len"), false)?;
            let offset = match a.get("offset") {
                None => Num::f(0.0),
                Some(o) => num_of(o, &format!("{w} offset"), false)?,
            };
            let PyVal::List(pl) = a.get("points").unwrap() else { return fail(&w, "points must be a list of [bar, value]") };
            if pl.is_empty() {
                return fail(&w, "points must be a list of [bar, value]");
            }
            let points = points_of(pl, &w)?;
            auto_clips.push(AutoClip { track, param, fx, start, len, offset, points });
        }
        let mut patterns = Vec::new();
        for (i, p) in list(d.get("patterns")).iter().enumerate() {
            patterns.push(crate::pattern::from_value(p, i)?);
        }
        let s = Song { info, samples, tracks, clips, automation: autos, automation_clips: auto_clips, patterns, plugins, tempos, sigs, markers, path: path.map(|p| p.to_path_buf()) };
        s.validate()?;
        Ok(s)
    }

    /// Check the `[[tempo]]` and `[[signature]]` lists.
    fn check_tempo_marks(&self) -> R<()> {
        let bars = self.info.bars;
        if !self.tempos.is_empty() && self.info.bpm.map(|b| b.v == 0.0).unwrap_or(true) {
            return fail("tempo", "tempo changes need the song BPM; set it first: song bpm=140");
        }
        let mut last = 1;
        for t in &self.tempos {
            let w = format!("tempo at bar {}", t.bar);
            if t.bar == 1 {
                return fail(&w, "bar 1 plays at the song BPM; set it with song bpm=");
            }
            if t.bar < 1 || t.bar > bars {
                return fail(&w, &format!("bar {} is outside the song's bars 1 .. {bars}", t.bar));
            }
            if t.bar <= last {
                return fail(&w, "tempo changes go in bar order, one per bar");
            }
            last = t.bar;
            num_chk(t.bpm, &format!("{w} bpm"), bi(40), bi(300))?;
        }
        let mut last = 0;
        for s in &self.sigs {
            let w = format!("signature at bar {}", s.bar);
            if s.bar < 1 || s.bar > bars {
                return fail(&w, &format!("bar {} is outside the song's bars 1 .. {bars}", s.bar));
            }
            if s.bar <= last {
                return fail(&w, "time signatures go in bar order, one per bar");
            }
            last = s.bar;
            if !(1..=64).contains(&s.num) || !SIG_DENS.contains(&s.den) {
                return fail(&w, &format!("{}/{} is not a time signature; use 1 .. 64 beats over 1, 2, 4, 8, 16 or 32", s.num, s.den));
            }
        }
        let mut last = 0;
        for m in &self.markers {
            let w = format!("marker at bar {}", m.bar);
            if m.bar < 1 {
                return fail(&w, &format!("bar {} is before bar 1", m.bar));
            }
            if m.bar <= last {
                return fail(&w, "markers go in bar order, one per bar");
            }
            last = m.bar;
            str_chk(&m.name, &format!("{w} name"), false)?;
        }
        Ok(())
    }

    /// Check every value and every cross-reference. The error names the place and the fix.
    pub fn validate(&self) -> R<()> {
        let i = &self.info;
        str_chk(&i.name, "song.name", true)?;
        if !i.genre.is_empty() {
            str_chk(&i.genre, "song.genre", true)?;
        }
        if let Some(b) = i.bpm {
            num_chk(b, "song.bpm", bi(40), bi(300))?;
        }
        num_chk(Num::i(i.bars), "song.bars", bi(1), bi(2000))?;
        if !i.key.is_empty() {
            key_root_mode(&i.key)?;
        } else if self.clips.iter().any(|c| c.is_note() && self.clip_key(c).is_empty()) {
            return fail("song.key", "note clips need the song key; set it first: song key=\"F minor\"");
        }
        let mut seen = std::collections::HashSet::new();
        for s in &i.sections {
            str_chk(&s.name, "section name", true)?;
            if !seen.insert(s.name.clone()) {
                return fail(&format!("section {}", s.name), "appears twice");
            }
            bars_chk(s.bars, &format!("section {}", s.name), Some(i.bars))?;
            if !s.key.is_empty() {
                key_root_mode(&s.key)?;
            }
        }
        self.check_tempo_marks()?;
        for (name, sd) in &self.samples {
            str_chk(name, &format!("samples.{name}"), true)?;
            check_sample(sd, &format!("samples.{name}"))?;
        }
        let mut names = std::collections::HashSet::new();
        for t in &self.tracks {
            let w = format!("track {}", t.name);
            str_chk(&t.name, &w, true)?;
            if !names.insert(t.name.clone()) {
                return fail(&w, "appears twice");
            }
            if !KINDS.contains(&t.kind.as_str()) {
                return fail(&w, &format!("kind '{}': use one of {}", t.kind, KINDS.join(", ")));
            }
            num_chk(t.volume_db, &format!("{w} volume_db"), bi(-120), bi(12))?;
            num_chk(t.pan, &format!("{w} pan"), bi(-1), bi(1))?;
            if !color_ok(&t.color) {
                return fail(&format!("{w} color"), &format!("'{}': use #rrggbb", t.color));
            }
            for (j, spec) in t.fx.iter().enumerate() {
                match fx::parse(spec) {
                    Err(e) => return fail(&format!("{w} fx[{}]", j + 1), &e),
                    Ok(e) => {
                        if let Some(k) = &e.plugin {
                            if !self.plugins.contains_key(k) {
                                return fail(&format!("{w} fx[{}]", j + 1), &format!("plugin {k}: no [plugins.{k}] table"));
                            }
                        }
                    }
                }
            }
            if !t.instrument.is_empty() {
                if t.kind != "track" {
                    return fail(&w, &format!("a {} track has no instrument; note clips go on plain tracks", t.kind));
                }
                if !self.plugins.contains_key(&t.instrument) {
                    return fail(&format!("{w} instrument"), &format!("'{}': no [plugins.{}] table", t.instrument, t.instrument));
                }
            }
            crate::layer::check_layer(self, t)?;
            if !t.arp.is_empty() {
                if t.kind != "track" || t.instrument.is_empty() {
                    return fail(&w, "the arpeggiator is for instrument tracks (track set <name> instrument=synth)");
                }
                crate::layer::arp_of(t)?;
            }
            if !t.frozen.is_empty() {
                if t.kind != "track" {
                    return fail(&w, &format!("a {} track can't be frozen; only plain tracks can", t.kind));
                }
                self.sample(&t.frozen).map_err(|e| format!("{w} frozen: {e}"))?;
            }
        }
        for p in self.plugins.values() {
            check_plugin(p)?;
        }
        let mut used: IndexMap<String, usize> = IndexMap::new();
        for (k, _, _) in self.plugin_uses() {
            *used.entry(k).or_default() += 1;
        }
        for k in self.plugins.keys() {
            match used.get(k).copied().unwrap_or(0) {
                0 => return fail(&format!("plugins.{k}"), &format!("no track uses it; remove the table or add plugin {k} to a chain")),
                1 => {}
                _ => return fail(&format!("plugins.{k}"), "is used in more than one place; each plugin is one instance, in one chain or as one instrument"),
            }
        }
        // built-in instruments: on a track's instrument only, and their samples are the song's
        for (k, _, at) in self.plugin_uses() {
            let p = &self.plugins[&k];
            if !p.is_builtin() {
                continue;
            }
            if at.is_some() {
                return fail(&format!("plugins.{k}"), &format!("{} is an instrument; it goes on a track's instrument, not in an effect chain", p.name));
            }
            for n in p.samples.iter().filter(|n| !n.is_empty()) {
                let base = n.split('.').next().unwrap_or("");
                if !self.samples.contains_key(base) {
                    return fail(&format!("plugins.{k} samples"), &format!("'{n}': no sample '{base}' in the song"));
                }
            }
        }
        let kind_of = |n: &str| self.tracks.iter().find(|t| t.name == n).map(|t| t.kind.as_str());
        for t in &self.tracks {
            let w = format!("track {}", t.name);
            if !t.group.is_empty() {
                if kind_of(&t.group) != Some("group") {
                    return fail(&w, &format!("group '{}' is not a group track", t.group));
                }
                if t.kind == "return" {
                    return fail(&w, "a return track feeds the master, not a group");
                }
            }
            for (r, db) in &t.sends {
                if kind_of(r).is_none() {
                    return fail(&w, &format!("send to '{r}': no such track"));
                }
                num_chk(*db, &format!("{w} sends.{r}"), bi(-120), bi(6))?;
            }
            if !t.sidechain.is_empty() {
                keys(&PyVal::Dict(t.sidechain.clone()), &["from", "depth_db", "attack_ms", "release_ms"], &format!("{w} sidechain"))?;
                let src = t.sidechain.get("from");
                let src_name = src.and_then(|v| v.as_str());
                if src_name.map(|n| kind_of(n).is_none()).unwrap_or(true) {
                    let shown = src.map(|v| v.str()).unwrap_or("None".into());
                    return fail(&w, &format!("sidechain from '{shown}': no such track"));
                }
                if src_name == Some(t.name.as_str()) {
                    return fail(&w, "can't sidechain from itself");
                }
                for (k, lo, hi) in [("depth_db", bi(0), bi(48)), ("attack_ms", bf(0.1), bi(100)), ("release_ms", bi(5), bi(2000))] {
                    let v = match t.sidechain.get(k) {
                        None => Num::f(SIDECHAIN_DEFAULTS.iter().find(|(n, _)| *n == k).unwrap().1),
                        Some(x) => num_of(x, &format!("{w} sidechain {k}"), false)?,
                    };
                    num_chk(v, &format!("{w} sidechain {k}"), lo, hi)?;
                }
            }
        }
        // a send into a group must not feed back into the track that sends: edges are the
        // output (track to its group) and the sends
        for t in &self.tracks {
            for r in t.sends.keys() {
                if let Some(path) = self.feeds_path(r, &t.name) {
                    return fail(
                        &format!("track {}", t.name),
                        &format!("send to '{r}' would make a loop ({} -> {})", t.name, path.join(" -> ")),
                    );
                }
            }
        }
        self.check_routing()?;
        for t in &self.tracks {
            let (mut g, mut hops) = (t.group.clone(), 0);
            while !g.is_empty() {
                hops += 1;
                if hops > self.tracks.len() {
                    return fail(&format!("track {}", t.name), "groups feed each other in a loop");
                }
                g = self.track(&g)?.group.clone();
            }
        }
        for (k, c) in self.clips.iter().enumerate() {
            let w = format!("clips[{k}]");
            let Some(kind) = kind_of(&c.track) else { return fail(&w, &format!("no track '{}'", c.track)) };
            if kind != "track" {
                return fail(&w, &format!("'{}' is a {} track; clips go on plain tracks", c.track, kind));
            }
            bars_chk(c.bars, &w, Some(i.bars))?;
            let plays_plugin = c.is_note() && self.tracks.iter().any(|t| t.name == c.track && (!t.instrument.is_empty() || !t.layer.is_empty()));
            if c.is_pattern() {
                crate::pattern::check_clip(self, &w, c)?;
            } else if plays_plugin {
                if !c.sample.is_empty() {
                    let what = if self.tracks.iter().any(|t| t.name == c.track && t.instrument.is_empty()) { "its layer" } else { "its plugin instrument" };
                    return fail(&w, &format!("{} plays {what}; its note clips have no sample (sample = \"\")", c.track));
                }
            } else if c.sample.is_empty() && c.is_note() {
                return fail(&w, &format!("a note clip needs a sample, or a plugin instrument on {} (track set {} instrument=plugin:\"<name>\")", c.track, c.track));
            } else {
                self.sample(&c.sample)?;
            }
            if let Some((_, sl)) = c.sample.split_once('.') {
                if !py::is_digits(sl) {
                    return fail(&w, &format!("sample '{}': a slice is <sample>.<number>", c.sample));
                }
            }
            let tm = self.timing();
            num_chk(c.beat, &format!("{w} beat"), bi(1), bf(py::round(tm.bar_beats(c.bars[0]) + 1.0 - 1e-6, 6)))?;
            if let Some(b) = c.beats {
                let span = tm.span_beats(c.bars[0], c.bars[1]);
                let hi = if span == span.trunc() { bi(span as i64) } else { bf(span) };
                num_chk(b, &format!("{w} beats"), bf(1.0 / 64.0), hi)?;
            }
            num_chk(c.gain_db, &format!("{w} gain_db"), bi(-60), bi(12))?;
            if c.take_group.is_empty() != (c.take == 0) || c.take < 0 {
                return fail(&format!("{w} take"), "take_group and take (1 or more) go together");
            }
            if let Some(notes) = &c.notes {
                if let Err(e) = crate::roll::Text::read(notes).and_then(|t| t.fit(&self.clip_meter(c), c.bars[1] - c.bars[0] + 1, crate::roll::Fit::Loaded)) {
                    return fail(&w, &format!("notes: {e}"));
                }
                num_chk(Num::i(c.octave), &format!("{w} octave"), bi(-1), bi(8))?;
                feel_chk(c.swing, &c.accent, &w)?;
                if !c.key.is_empty() {
                    key_root_mode(&c.key)?;
                }
                num_chk(c.glide_ms, &format!("{w} glide_ms"), bi(0), bi(2000))?;
                num_chk(Num::i(c.velocity), &format!("{w} velocity"), bi(1), bi(127))?;
                num_chk(c.release_ms, &format!("{w} release_ms"), bi(1), bi(5000))?;
                num_chk(Num::i(c.bend_range), &format!("{w} bend_range"), bi(1), bi(BEND_RANGE_MAX))?;
                let r = c.bend_range;
                let mut last = 0.0;
                for p in &c.bend {
                    num_chk(p.beat, &format!("{w} bend beat"), bi(0), None)?;
                    num_chk(p.semis, &format!("{w} bend semitones"), bi(-r), bi(r))?;
                    if let Bend::Curve(t) = p.shape {
                        num_chk(t, &format!("{w} bend curve"), bi(-1), bi(1))?;
                    }
                    if p.beat.v < last {
                        return fail(&w, "bend points must be in beat order");
                    }
                    last = p.beat.v;
                }
                for (i, l) in c.controllers.iter().enumerate() {
                    let wl = format!("{w} controllers[{i}] ({})", l.lane);
                    if CtlTarget::parse(&l.lane).is_none() {
                        return fail(&wl, "lane must be cc0-cc127, pressure, or pressure:<key>, expression:<key>, brightness:<key>, vibrato:<key>");
                    }
                    if c.controllers[..i].iter().any(|o| o.lane == l.lane) {
                        return fail(&wl, "a clip has one lane of each kind");
                    }
                    if l.points.is_empty() {
                        return fail(&wl, "a lane needs a point");
                    }
                    let mut last = 0.0;
                    for p in &l.points {
                        num_chk(p.beat, &format!("{wl} beat"), bi(0), None)?;
                        num_chk(p.semis, &format!("{wl} value"), bi(0), bi(CTL_MAX as i64))?;
                        if let Bend::Curve(t) = p.shape {
                            num_chk(t, &format!("{wl} curve"), bi(-1), bi(1))?;
                        }
                        if p.beat.v < last {
                            return fail(&wl, "points must be in beat order");
                        }
                        last = p.beat.v;
                    }
                }
            } else {
                num_chk(c.start, &format!("{w} start"), bi(0), bi(36000))?;
                num_chk(c.fade_in_ms, &format!("{w} fade_in_ms"), bi(0), bi(60000))?;
                num_chk(c.fade_out_ms, &format!("{w} fade_out_ms"), bi(0), bi(60000))?;
                num_chk(c.stretch, &format!("{w} stretch"), bf(STRETCH_RANGE.0), bf(STRETCH_RANGE.1))?;
                num_chk(c.pan, &format!("{w} pan"), bi(-1), bi(1))?;
                num_chk(c.pitch, &format!("{w} pitch"), bf(CLIP_PITCH_RANGE.0), bf(CLIP_PITCH_RANGE.1))?;
                num_chk(c.transpose, &format!("{w} transpose"), bf(CLIP_PITCH_RANGE.0), bf(CLIP_PITCH_RANGE.1))?;
                if c.filter_hz.v != 0.0 {
                    num_chk(c.filter_hz, &format!("{w} filter_hz"), bf(CLIP_FILTER_HZ.0), bf(CLIP_FILTER_HZ.1))?;
                }
                num_chk(c.filter_q, &format!("{w} filter_q"), bf(CLIP_FILTER_Q.0), bf(CLIP_FILTER_Q.1))?;
                if c.filter_hz.v == 0.0 && c.filter_q.v != CLIP_FILTER_Q_DEFAULT {
                    return fail(&w, "filter_q needs a filter_hz");
                }
                if c.warp_bpm.v != 0.0 || c.warp {
                    num_chk(c.warp_bpm, &format!("{w} warp_bpm"), bf(WARP_BPM_RANGE.0), bf(WARP_BPM_RANGE.1))?;
                }
                if c.warp && (c.stretch.v != 1.0 || c.pitch.v != 0.0) {
                    return fail(&w, "a warped clip can't also have stretch or pitch: use warp_bpm, markers and transpose");
                }
                let (mut ls, mut lb) = (0.0, 0.0);
                for m in &c.warp_markers {
                    num_chk(m.sample, &format!("{w} warp marker seconds"), bi(0), bi(36000))?;
                    num_chk(m.beat, &format!("{w} warp marker beat"), bi(0), bi(100000))?;
                    if m.sample.v <= ls || m.beat.v <= lb {
                        return fail(&w, "warp markers must rise in both sample seconds and beats");
                    }
                    if c.warp_bpm.v != 0.0 {
                        let speed = (m.sample.v - ls) / (m.beat.v - lb) * c.warp_bpm.v / 60.0;
                        if !(crate::warp::WARP_SPEED_RANGE.0..=crate::warp::WARP_SPEED_RANGE.1).contains(&speed) {
                            return fail(&w, "a warp marker stretches the sample more than 16 times from its tempo");
                        }
                    }
                    (ls, lb) = (m.sample.v, m.beat.v);
                }
                if !FADE_CURVES.contains(&c.fade_curve.as_str()) {
                    return fail(&format!("{w} fade_curve"), &format!("{} is not one of {}", py::json_str(&c.fade_curve, false), FADE_CURVES.join(", ")));
                }
                if c.name.chars().count() > CLIP_NAME_MAX || c.name.chars().any(char::is_control) {
                    return fail(&format!("{w} name"), &format!("use one line of up to {CLIP_NAME_MAX} characters"));
                }
                if !color_ok(&c.color) {
                    return fail(&format!("{w} color"), &format!("'{}': use #rrggbb", c.color));
                }
            }
        }
        crate::pattern::check_all(self)?;
        // a clip's target and values get a lane's checks; its bars are checked after the loop
        let clip_lanes: Vec<(String, Automation)> = self
            .automation_clips
            .iter()
            .enumerate()
            .map(|(k, c)| {
                let points = c.points.iter().map(|p| AutoPoint { bar: Num::i(1), ..*p }).collect();
                (format!("automation_clips[{k}] ({} {})", c.track, c.param), Automation { track: c.track.clone(), param: c.param.clone(), points, fx: c.fx.clone(), lfo: None })
            })
            .collect();
        let lanes = self.automation.iter().enumerate().map(|(k, a)| (format!("automation[{k}] ({} {})", a.track, a.param), a));
        for (w, a) in lanes.chain(clip_lanes.iter().map(|(w, a)| (w.clone(), a))) {
            if kind_of(&a.track).is_none() {
                return fail(&w, &format!("no track '{}'", a.track));
            }
            // the values to range-check: the points', or the lowest and highest of the LFO
            let vals: Vec<Num> = match &a.lfo {
                Some(l) => {
                    lfo_chk(l, &format!("{w} lfo"))?;
                    l.ends().to_vec()
                }
                None => a.points.iter().map(|p| p.value).collect(),
            };
            if a.points.is_empty() && a.lfo.is_none() {
                return fail(&w, "points must be a list of [bar, value]");
            }
            let mut last = -1.0;
            for p in &a.points {
                num_chk(p.bar, &format!("{w} bar"), bi(1), bi(i.bars + 1))?;
                num_chk(p.value, &format!("{w} value"), None, None)?;
                if let Bend::Curve(t) = p.bend {
                    num_chk(t, &format!("{w} curve"), bi(-1), bi(1))?;
                }
                if p.bar.v < last {
                    return fail(&w, "points must be in bar order");
                }
                last = p.bar.v;
            }
            match &a.fx {
                None => {
                    if let Some(r) = a.param.strip_prefix(SEND_PARAM) {
                        if !self.track(&a.track)?.sends.contains_key(r) {
                            return fail(&w, &format!("{} has no send to {r}", a.track));
                        }
                    } else if !TRACK_PARAMS.contains(&a.param.as_str()) {
                        return fail(&w, &format!("track param '{}': use {}, send:<return>, or set fx", a.param, TRACK_PARAMS.join(", ")));
                    }
                    let (lo, hi) = match a.param.as_str() {
                        "volume_db" => (-120, 12),
                        p if p.starts_with(SEND_PARAM) => (-120, 6),
                        "polarity" => (0, 1),
                        "stereo_sep" => (-100, 100),
                        _ => (-1, 1),
                    };
                    for v in &vals {
                        num_chk(*v, &format!("{w} value"), bi(lo), bi(hi))?;
                    }
                }
                Some(f) => {
                    let id_param = || -> R<()> {
                        if a.param.is_empty() || !a.param.chars().all(|c| c.is_ascii_digit()) || a.param.parse::<u32>().is_err() {
                            return fail(&w, &format!("a plugin lane's param is the plugin's parameter id, got '{}'", a.param));
                        }
                        Ok(())
                    };
                    if *f == FxRef::Name(INSTRUMENT_FX.into()) {
                        if self.track(&a.track)?.instrument.is_empty() {
                            return fail(&w, &format!("fx 'instrument': {} has no plugin instrument", a.track));
                        }
                        id_param()?;
                        continue;
                    }
                    let chain = &self.track(&a.track)?.fx;
                    let j = fx_index(chain, f, &w)?;
                    let eff = fx::parse(&chain[j])?;
                    if eff.is_plugin() {
                        id_param()?;
                        continue;
                    }
                    let reprs: Vec<String> = vals.iter().map(|v| v.repr()).collect();
                    let vals: Vec<f64> = vals.iter().map(|v| v.v).collect();
                    if let Err(e) = eff.check_auto(&a.param, &vals, &reprs) {
                        return fail(&w, &e);
                    }
                }
            }
        }
        for (k, c) in self.automation_clips.iter().enumerate() {
            let w = format!("automation_clips[{k}] ({} {})", c.track, c.param);
            num_chk(c.start, &format!("{w} start"), bi(1), bi(i.bars + 1))?;
            num_chk(c.len, &format!("{w} len"), None, None)?;
            if c.len.v <= 0.0 {
                return fail(&format!("{w} len"), "must be above 0");
            }
            if c.end() > (i.bars + 1) as f64 + 1e-9 {
                return fail(&w, &format!("ends at bar {}, after the song's end", py::g(c.end())));
            }
            num_chk(c.offset, &format!("{w} offset"), bi(0), None)?;
            let mut last = -1.0;
            for p in &c.points {
                if !p.bar.v.is_finite() || p.bar.v < 0.0 || p.bar.v < last {
                    return fail(&w, "points must be in bar order, from 0");
                }
                last = p.bar.v;
            }
        }
        Ok(())
    }

    // ------------------------------------------------ writing
    /// The song as song.py writes it.
    pub fn dumps(&self) -> String {
        let i = &self.info;
        let mut out: Vec<String> = vec!["[song]".into()];
        out.push(format!("name = {}", py::json_str(&i.name, false)));
        // genre, bpm and key stay out until set
        if !i.genre.is_empty() {
            out.push(format!("genre = {}", py::json_str(&i.genre, false)));
        }
        if let Some(b) = i.bpm {
            out.push(format!("bpm = {}", val(&b.pyval())));
        }
        if !i.key.is_empty() {
            out.push(format!("key = {}", py::json_str(&i.key, false)));
        }
        out.push(format!("bars = {}", i.bars));
        if !i.sections.is_empty() {
            out.push("sections = [".into());
            for s in &i.sections {
                let key = if s.key.is_empty() { String::new() } else { format!(", key = {}", py::json_str(&s.key, false)) };
                out.push(format!("  {{ name = {}, bars = [{}, {}]{key} }},", py::json_str(&s.name, false), s.bars[0], s.bars[1]));
            }
            out.push("]".into());
        }
        for t in &self.tempos {
            out.push(String::new());
            out.push("[[tempo]]".into());
            out.push(format!("bar = {}", t.bar));
            out.push(format!("bpm = {}", val(&t.bpm.pyval())));
            if t.ramp {
                out.push("ramp = true".into());
            }
        }
        for s in &self.sigs {
            out.push(String::new());
            out.push("[[signature]]".into());
            out.push(format!("bar = {}", s.bar));
            out.push(format!("num = {}", s.num));
            out.push(format!("den = {}", s.den));
        }
        for m in &self.markers {
            out.push(String::new());
            out.push("[[marker]]".into());
            out.push(format!("bar = {}", m.bar));
            out.push(format!("name = {}", py::json_str(&m.name, false)));
        }
        for (n, s) in &self.samples {
            out.push(String::new());
            out.push(format!("[samples.{n}]"));
            out.push(format!("from = {}", py::json_str(&s.from, false)));
            out.push(list_lines("edits", &s.edits));
            if !s.slices.is_empty() {
                out.push("slices = [".into());
                for x in &s.slices {
                    out.push(format!("  {},", val(&x.pyval())));
                }
                out.push("]".into());
            }
        }
        for (k, p) in &self.plugins {
            out.push(String::new());
            out.push(format!("[plugins.{k}]"));
            out.push(format!("name = {}", py::json_str(&p.name, false)));
            out.push(format!("id = {}", py::json_str(&p.id, false)));
            out.push(format!("format = {}", py::json_str(&p.format, false)));
            for (n, v) in [("vendor", &p.vendor), ("version", &p.version), ("state", &p.state), ("preset", &p.preset)] {
                if !v.is_empty() {
                    out.push(format!("{n} = {}", py::json_str(v, false)));
                }
            }
            if !p.samples.is_empty() {
                out.push(format!("samples = {}", val(&PyVal::List(p.samples.iter().map(|x| PyVal::Str(x.clone())).collect()))));
            }
            if !p.key_from.is_empty() {
                out.push(format!("key_from = {}", py::json_str(&p.key_from, false)));
            }
            if p.multi_out {
                out.push("multi_out = true".into());
            }
            if !p.params.is_empty() {
                out.push("params = [".into());
                for q in &p.params {
                    let mut d = IndexMap::new();
                    d.insert("id".to_string(), PyVal::Int(q.id as i64));
                    d.insert("name".to_string(), PyVal::Str(q.name.clone()));
                    d.insert("value".to_string(), PyVal::Float(q.value.v));
                    out.push(format!("  {},", val(&PyVal::Dict(d))));
                }
                out.push("]".into());
            }
        }
        for t in &self.tracks {
            out.push(String::new());
            out.push("[[tracks]]".into());
            out.push(format!("name = {}", py::json_str(&t.name, false)));
            if t.kind != "track" {
                out.push(format!("kind = {}", py::json_str(&t.kind, false)));
            }
            if !t.group.is_empty() {
                out.push(format!("group = {}", py::json_str(&t.group, false)));
            }
            if t.volume_db.v != 0.0 {
                out.push(format!("volume_db = {}", val(&t.volume_db.pyval())));
            }
            if t.pan.v != 0.0 {
                out.push(format!("pan = {}", val(&t.pan.pyval())));
            }
            if t.mute {
                out.push("mute = true".into());
            }
            if !t.color.is_empty() {
                out.push(format!("color = {}", py::json_str(&t.color, false)));
            }
            if !t.frozen.is_empty() {
                out.push(format!("frozen = {}", py::json_str(&t.frozen, false)));
            }
            if t.polarity {
                out.push("polarity = true".into());
            }
            if t.stereo_sep.v != 0.0 {
                out.push(format!("stereo_sep = {}", val(&t.stereo_sep.pyval())));
            }
            if !t.job.is_empty() {
                out.push(format!("job = {}", py::json_str(&t.job, false)));
            }
            if !t.raw.is_empty() {
                out.push(format!("raw = {}", py::json_str(&t.raw, false)));
            }
            if let Some(s) = t.swing {
                out.push(format!("swing = {}", val(&s.pyval())));
            }
            if !t.accent.is_empty() {
                out.push(format!("accent = {}", val(&PyVal::List(t.accent.iter().map(|a| a.pyval()).collect()))));
            }
            if !t.output_of.is_empty() {
                out.push(format!("output_of = {}", val(&PyVal::Dict(t.output_of.clone()))));
            }
            if !t.instrument.is_empty() {
                out.push(format!("instrument = {}", py::json_str(&t.instrument, false)));
            }
            if !t.layer.is_empty() {
                out.push(format!("layer = {}", val(&PyVal::List(t.layer.iter().map(|d| PyVal::Dict(d.clone())).collect()))));
            }
            if !t.arp.is_empty() {
                out.push(format!("arp = {}", val(&PyVal::Dict(t.arp.clone()))));
            }
            if !t.sends.is_empty() {
                let d: IndexMap<String, PyVal> = t
                    .sends
                    .iter()
                    .map(|(k, v)| {
                        let x = if t.pre_sends.contains(k) {
                            PyVal::Dict(IndexMap::from([("db".to_string(), v.pyval()), ("pre".to_string(), PyVal::Bool(true))]))
                        } else {
                            v.pyval()
                        };
                        (k.clone(), x)
                    })
                    .collect();
                out.push(format!("sends = {}", val(&PyVal::Dict(d))));
            }
            if !t.sidechain.is_empty() {
                out.push(format!("sidechain = {}", val(&PyVal::Dict(t.sidechain.clone()))));
            }
            if !t.fx.is_empty() {
                out.push(list_lines("fx", &t.fx));
            }
        }
        for c in &self.clips {
            out.push(String::new());
            out.push("[[clips]]".into());
            let ks: &[&str] = if c.is_pattern() { &PATTERN_CLIP_KEYS } else if c.is_note() { &NOTE_CLIP_KEYS } else { &AUDIO_CLIP_KEYS };
            for k in ks {
                let v = c.field(k);
                if !["track", "bars", "sample"].contains(k) && v == Clip::default_of(k) && !matches!(v, PyVal::None) {
                    continue;
                }
                if matches!(v, PyVal::None) {
                    continue;
                }
                out.push(format!("{k} = {}", val(&v)));
            }
        }
        for a in &self.automation {
            out.push(String::new());
            out.push("[[automation]]".into());
            out.push(format!("track = {}", py::json_str(&a.track, false)));
            out.push(format!("param = {}", py::json_str(&a.param, false)));
            if let Some(f) = &a.fx {
                out.push(format!("fx = {}", val(&f.pyval())));
            }
            match &a.lfo {
                Some(l) => out.push(format!("lfo = {}", val(&l.pyval()))),
                None => {
                    let pts = PyVal::List(a.points.iter().map(|p| p.pyval()).collect());
                    out.push(format!("points = {}", val(&pts)));
                }
            }
        }
        for c in &self.automation_clips {
            out.push(String::new());
            out.push("[[automation_clips]]".into());
            out.push(format!("track = {}", py::json_str(&c.track, false)));
            out.push(format!("param = {}", py::json_str(&c.param, false)));
            if let Some(f) = &c.fx {
                out.push(format!("fx = {}", val(&f.pyval())));
            }
            out.push(format!("start = {}", val(&c.start.pyval())));
            out.push(format!("len = {}", val(&c.len.pyval())));
            if c.offset.v != 0.0 {
                out.push(format!("offset = {}", val(&c.offset.pyval())));
            }
            let pts = PyVal::List(c.points.iter().map(|p| p.pyval()).collect());
            out.push(format!("points = {}", val(&pts)));
        }
        for p in &self.patterns {
            out.push(String::new());
            out.extend(crate::pattern::dump(p));
        }
        out.join("\n") + "\n"
    }

    /// Check, write through a temp file (`<name>.tmp` beside it, as song.py does) and keep the path.
    pub fn save(&mut self, path: &Path) -> R<()> {
        let text = self.dumps();
        self.save_text(path, text).map(|_| ())
    }

    /// `save` with the song's `dumps()` made already. -> the text written.
    pub fn save_text(&mut self, path: &Path, text: String) -> R<String> {
        self.validate()?;
        Song::loads(&text, None)?;
        crate::durable::write(path, &with_suffix_tmp(path), text.as_bytes())?;
        self.path = Some(path.to_path_buf());
        Ok(text)
    }
}

/// Path.with_suffix(".tmp"): `t.song.toml` -> `t.song.tmp`.
pub fn with_suffix_tmp(path: &Path) -> PathBuf {
    path.with_extension("tmp")
}

pub fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

/// A TOML error in one line, with tomllib's "(at line L, column C)". The Rust TOML reader words
/// the message itself differently from tomllib.
pub fn toml_err(e: &toml::de::Error, text: &str) -> String {
    let msg = e.message().trim().replace('\n', " ");
    match e.span() {
        Some(sp) => {
            let before = &text[..sp.start.min(text.len())];
            let line = before.matches('\n').count() + 1;
            let col = before.rsplit('\n').next().map(|l| l.chars().count()).unwrap_or(0) + 1;
            format!("{msg} (at line {line}, column {col})")
        }
        None => msg,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SONG: &str = "[song]\nname = \"t\"\ngenre = \"riddim\"\nbpm = 140.0\nkey = \"D# minor\"\nbars = 8\nsections = [\n  { name = \"drop\", bars = [1, 8] },\n]\n\n[samples.k]\nfrom = \"a/b.wav\"\nedits = [\n  \"tune D#1\",\n  \"fade out 20ms\",\n]\n\n[[tracks]]\nname = \"drums\"\nkind = \"group\"\nvolume_db = -3.0\n\n[[tracks]]\nname = \"kick\"\ngroup = \"drums\"\nsidechain = { from = \"drums\", depth_db = 6.0 }\nfx = [\n  \"clip 4dB\",\n]\n\n[[clips]]\ntrack = \"kick\"\nbars = [1, 1]\nsample = \"k\"\nbeat = 2.5\nbeats = 0.5\n\n[[automation]]\ntrack = \"kick\"\nparam = \"volume_db\"\npoints = [[1.0, 0.0], [8.9, -10.0]]\n";

    #[test]
    fn round_trip_is_byte_identical() {
        let s = Song::loads(SONG, None).unwrap();
        assert_eq!(s.dumps(), SONG);
    }

    #[test]
    fn unknown_keys_are_errors() {
        let bad = SONG.replace("bars = 8\n", "bars = 8\ntempo = 3\n");
        assert_eq!(Song::loads(&bad, None).unwrap_err(), "song: unknown key tempo; allowed: name, genre, bpm, key, bars, sections");
        let bad = SONG.replace("bpm = 140.0", "bpm = 500");
        assert_eq!(Song::loads(&bad, None).unwrap_err(), "song.bpm: 500 is outside 40 .. 300");
        let bad = SONG.replace("beat = 2.5", "beat = 5.0");
        assert_eq!(Song::loads(&bad, None).unwrap_err(), "clips[0] beat: 5.0 is outside 1 .. 4.999999");
    }

    #[test]
    fn clip_limits_follow_the_bar() {
        let at = SONG.find("
[samples.").expect("SONG has samples");
        let sigs = "
[[signature]]
bar = 3
num = 7
den = 8

[[signature]]
bar = 5
num = 5
den = 4

[[signature]]
bar = 7
num = 12
den = 8
";
        let base = format!("{}{sigs}{}", &SONG[..at], &SONG[at..]);
        // the clip is bars [1, 1] beat 2.5 beats 0.5 in `base`; put it somewhere else
        let with = |bars: &str, beat: &str, beats: &str| {
            base.replace("bars = [1, 1]
sample = \"k\"
beat = 2.5
beats = 0.5", &format!("bars = {bars}
sample = \"k\"
beat = {beat}
beats = {beats}"))
        };
        let ok = |t: String| Song::loads(&t, None).map(|_| ());
        let err = |t: String| Song::loads(&t, None).unwrap_err();
        // 7/8 bar (3.5 beats): 4.49 is in, 4.5 is not
        assert!(ok(with("[3, 3]", "4.49", "0.5")).is_ok());
        assert_eq!(err(with("[3, 3]", "4.5", "0.5")), "clips[0] beat: 4.5 is outside 1 .. 4.499999");
        // 5/4 bar (5 beats): 5.5 is in
        assert!(ok(with("[5, 5]", "5.5", "0.5")).is_ok());
        assert_eq!(err(with("[5, 5]", "6.0", "0.5")), "clips[0] beat: 6.0 is outside 1 .. 5.999999");
        // 12/8 bar (6 beats)
        assert!(ok(with("[7, 7]", "6.99", "0.5")).is_ok());
        assert_eq!(err(with("[7, 7]", "7.0", "0.5")), "clips[0] beat: 7.0 is outside 1 .. 6.999999");
        // steady 4/4 bar inside a song with signatures
        assert!(ok(with("[1, 1]", "4.99", "0.5")).is_ok());
        assert_eq!(err(with("[1, 1]", "5.0", "0.5")), "clips[0] beat: 5.0 is outside 1 .. 4.999999");
        // lengths: the real beats in the span
        assert!(ok(with("[3, 3]", "1.0", "3.5")).is_ok());
        assert_eq!(err(with("[3, 3]", "1.0", "3.6")), "clips[0] beats: 3.6 is outside 0.015625 .. 3.5");
        assert!(ok(with("[3, 5]", "1.0", "12.0")).is_ok());
        assert_eq!(err(with("[3, 5]", "1.0", "12.5")), "clips[0] beats: 12.5 is outside 0.015625 .. 12");
        assert!(ok(with("[7, 8]", "1.0", "12.0")).is_ok());
        assert_eq!(err(with("[7, 8]", "1.0", "12.5")), "clips[0] beats: 12.5 is outside 0.015625 .. 12");
        // no signatures: the old numbers
        let plain = SONG.replace("beats = 0.5", "beats = 4.5");
        assert_eq!(Song::loads(&plain, None).unwrap_err(), "clips[0] beats: 4.5 is outside 0.015625 .. 4");
    }

    #[test]
    fn markers_round_trip_and_checks() {
        let plain = Song::loads(SONG, None).unwrap();
        assert!(plain.markers.is_empty() && !SONG.contains("[[marker]]"));
        assert_eq!(plain.dumps(), SONG);
        let at = SONG.find("
[samples.").expect("SONG has samples");
        let marks = "
[[marker]]
bar = 1
name = \"Intro\"

[[marker]]
bar = 5
name = \"Big \\\"Drop\\\"\"
";
        let sig = "
[[signature]]
bar = 3
num = 7
den = 8
";
        let text = format!("{}{sig}{marks}{}", &SONG[..at], &SONG[at..]);
        let s = Song::loads(&text, None).unwrap();
        assert_eq!(s.markers, vec![Marker { bar: 1, name: "Intro".into() }, Marker { bar: 5, name: "Big \"Drop\"".into() }]);
        assert_eq!(s.dumps(), text);
        // markers change nothing in the timing
        assert!(s.timing().bar_time(5.0) > 0.0 && Song::loads(&format!("{}{sig}{}", &SONG[..at], &SONG[at..]), None).unwrap().timing().bar_time(5.0) == s.timing().bar_time(5.0));
        let err = |t: String| Song::loads(&t, None).unwrap_err();
        assert_eq!(err(text.replace("bar = 1
", "bar = 0
")), "marker at bar 0: bar 0 is before bar 1");
        assert_eq!(err(text.replace("bar = 5
", "bar = 1
")), "marker at bar 1: markers go in bar order, one per bar");
        assert!(err(text.replace("name = \"Intro\"", "name = \"\"")).contains("must be a non-empty string"));
        assert!(err(text.replace("name = \"Intro\"", "name = 3")).contains("must be text"));
        assert!(err(text.replace("name = \"Intro\"
", "")).contains("needs bar and name"));
        assert!(err(text.replace("name = \"Intro\"", "name = \"Intro\"
foo = 1")).contains("unknown key foo"));
    }

    #[test]
    fn ints_stay_ints() {
        let t = SONG.replace("volume_db = -3.0", "volume_db = -3");
        assert_eq!(Song::loads(&t, None).unwrap().dumps(), t);
    }

    const PLAIN_POINTS: &str = "points = [[1.0, 0.0], [8.9, -10.0]]";

    /// A note clip on an instrument track, with `extra` lines after its notes.
    fn bend_song(extra: &str) -> String {
        format!("[song]\nname = \"t\"\nbpm = 120.0\nkey = \"C minor\"\nbars = 4\n\n[plugins.s]\nname = \"Synth\"\nid = \"builtin:synth\"\nformat = \"builtin\"\n\n[[tracks]]\nname = \"lead\"\ninstrument = \"s\"\n\n[[clips]]\ntrack = \"lead\"\nbars = [1, 2]\nsample = \"\"\nnotes = \"1 . . . | 5 . . .\"\n{extra}")
    }

    #[test]
    fn note_clip_bend_round_trips() {
        // no bend: the file is as before, byte for byte
        let t = bend_song("");
        let s = Song::loads(&t, None).unwrap();
        assert!(s.clips[0].bend.is_empty() && s.clips[0].bend_range == BEND_RANGE);
        assert_eq!(s.dumps(), t);
        let t = bend_song("bend = [[0.0, 0.0], [1.5, 2.0, -0.5], [4.0, -1.25, \"hold\"], [6.0, 0.0]]\nbend_range = 12\n");
        let s = Song::loads(&t, None).unwrap();
        assert_eq!(s.dumps(), t);
        let b = &s.clips[0].bend;
        assert_eq!(b.len(), 4);
        assert_eq!((b[1].beat.v, b[1].semis.v, b[1].shape), (1.5, 2.0, Bend::Curve(Num::f(-0.5))));
        assert_eq!(b[2].shape, Bend::Hold);
        assert_eq!(s.clips[0].bend_range, 12);
        // the curve between points: line, power curve (as the engine's), hold, held at the ends
        assert_eq!(bend_at(b, 0.75), 1.0);
        assert!((bend_at(b, 1.5 + 1.25) - (2.0 + (-3.25) * 0.5f64.powf(8f64.powf(-0.5)))).abs() < 1e-12);
        assert_eq!(bend_at(b, 5.0), -1.25);
        assert_eq!(bend_at(b, 9.0), 0.0);
        assert_eq!(bend_at(&b[1..], 0.0), 2.0);
        assert_eq!(bend_at(&[], 1.0), 0.0);
    }

    #[test]
    fn bad_bends_are_errors() {
        let e = |x: &str| Song::loads(&bend_song(x), None).unwrap_err();
        assert_eq!(e("bend = [[0.0, 3.0]]\n"), "clips[0] bend semitones: 3.0 is outside -2 .. 2");
        assert_eq!(e("bend = [[0.0, 3.0]]\nbend_range = 49\n"), "clips[0] bend_range: 49 is outside 1 .. 48");
        assert_eq!(e("bend = [[-1.0, 0.0]]\n"), "clips[0] bend beat: -1.0 is outside 0 .. None");
        assert_eq!(e("bend = [[2.0, 0.0], [1.0, 0.0]]\n"), "clips[0]: bend points must be in beat order");
        assert_eq!(e("bend = [[0.0, 0.0, 2]]\n"), "clips[0] bend curve: 2 is outside -1 .. 1");
        assert_eq!(e("bend = [[0.0]]\n"), "clips[0]: bend point [0.0]: use [beat, semitones]");
        assert_eq!(e("bend = 3\n"), "clips[0]: bend must be a list of [beat, semitones]");
    }

    #[test]
    fn curved_points_round_trip() {
        // plain points stay two elements (the SONG round trip above); curves and holds are a third
        for pts in [
            "points = [[1.0, 0.0, 0.5], [8.9, -10.0]]",
            "points = [[1.0, 0.0, \"hold\"], [4.0, -6.0, -1], [8.9, -10.0, 0.0]]",
            "points = [[1.0, 0.0], [4.0, -6.0, -0.25], [8.9, -10.0]]",
        ] {
            let t = SONG.replace(PLAIN_POINTS, pts);
            let s = Song::loads(&t, None).unwrap();
            assert_eq!(s.dumps(), t, "{pts}");
        }
        let s = Song::loads(&SONG.replace(PLAIN_POINTS, "points = [[1.0, 0.0, \"hold\"], [4.0, -6.0, -0.25], [8.9, -10.0]]"), None).unwrap();
        let b: Vec<Bend> = s.automation[0].points.iter().map(|p| p.bend).collect();
        assert_eq!(b, [Bend::Hold, Bend::Curve(Num::f(-0.25)), Bend::Line]);
    }

    #[test]
    fn bad_curves_are_errors() {
        let e = |pts: &str| Song::loads(&SONG.replace(PLAIN_POINTS, pts), None).unwrap_err();
        assert_eq!(e("points = [[1.0, 0.0, 1.5], [8.9, -10.0]]"), "automation[0] (kick volume_db) curve: 1.5 is outside -1 .. 1");
        assert_eq!(e("points = [[1.0, 0.0, \"step\"], [8.9, -10.0]]"), "automation[0] (kick volume_db) curve: must be a number, got 'step'");
        assert_eq!(e("points = [[1.0, 0.0, 0.5, 1.0], [8.9, -10.0]]"), "automation[0] (kick volume_db): point [1.0, 0.0, 0.5, 1.0]: use [bar, value]");
    }

    /// The same tables and messages as test_daw.py `test_lfo_lanes`.
    pub const LFO_ERRORS: [(&str, &str); 10] = [
        ("lfo = { shape = \"wobble\", rate = \"1/4\", depth = 3, center = -6 }", " lfo: shape 'wobble': use sine, triangle, saw, square, random, smooth"),
        ("lfo = { shape = \"sine\", depth = 3, center = -6 }", " lfo: give rate (bars a cycle, like \"1/4\") or hz, one of them"),
        ("lfo = { shape = \"sine\", rate = \"1/5\", depth = 3, center = -6 }", " lfo: rate '1/5': use 1/16, 1/12, 1/8, 1/6, 1/4, 1/3, 1/2, 1, 2, 4"),
        ("lfo = { shape = \"sine\", hz = 30, depth = 3, center = -6 }", " lfo hz: 30 is outside 0.01 .. 20"),
        ("lfo = { shape = \"sine\", rate = \"1\", depth = -1, center = -6 }", " lfo depth: -1 is outside 0 .. None"),
        ("lfo = { shape = \"sine\", rate = \"1\", depth = 10, center = 6 }", " value: 16 is outside -120 .. 12"),
        ("lfo = { shape = \"sine\", rate = \"1\", center = 6 }", " lfo: missing depth"),
        ("lfo = { shape = \"sine\", rate = \"1\", depth = 1, center = 0, wobble = 1 }", " lfo: unknown key wobble; allowed: shape, rate, hz, depth, center, phase, seed"),
        ("lfo = { shape = \"random\", rate = \"1\", depth = 1, center = 0, seed = 1.5 }", " lfo seed: must be a whole number, got 1.5"),
        ("lfo = { shape = \"sine\", rate = \"1\", depth = 1, center = 0 }\npoints = [[1.0, 0.0]]", ": an LFO lane has no points"),
    ];

    #[test]
    fn lfo_lanes_read_write_and_errors() {
        // keys are written in one order, and only those given
        for l in [
            "lfo = { shape = \"sine\", rate = \"1/4\", depth = 6.0, center = -6.0 }",
            "lfo = { shape = \"square\", hz = 2, depth = 3, center = -3, phase = 90 }",
            "lfo = { shape = \"random\", rate = \"4\", depth = 1.5, center = -2.5, phase = 45.5, seed = 9 }",
        ] {
            let t = SONG.replace(PLAIN_POINTS, l);
            let s = Song::loads(&t, None).unwrap();
            assert_eq!(s.dumps(), t, "{l}");
            assert!(s.automation[0].points.is_empty() && s.automation[0].lfo.is_some());
        }
        let t = SONG.replace(PLAIN_POINTS, "lfo = { center = -6, depth = 6, rate = \"1\", shape = \"saw\" }");
        assert!(Song::loads(&t, None).unwrap().dumps().contains("lfo = { shape = \"saw\", rate = \"1\", depth = 6, center = -6 }"));
        for (l, m) in LFO_ERRORS {
            let e = Song::loads(&SONG.replace(PLAIN_POINTS, l), None).unwrap_err();
            assert_eq!(e, format!("automation[0] (kick volume_db){m}"), "{l}");
        }
    }
}
