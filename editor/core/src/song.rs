//! Reads the TOML song file (tools/music/daw/song.py) for the timeline and the player. The
//! editor never writes it; song.py checks every value, so this reader takes what it needs and
//! leaves the rest (samples, effects, sends).

use crate::mixer::BarGrid;
use music_model::song::Num;
use music_model::timing::{engine_map, SigMark, TempoMark};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Timing of a song whose bpm is not set yet (song.py DEFAULT_BPM).
pub const DEFAULT_BPM: f64 = 120.0;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Section {
    pub name: String,
    pub bars: [u32; 2],
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Info {
    pub name: String,
    #[serde(default)]
    pub genre: String,
    /// 0 while a new project has no tempo yet (song.py: timing uses DEFAULT_BPM then).
    #[serde(default)]
    pub bpm: f64,
    #[serde(default)]
    pub key: String,
    pub bars: u32,
    #[serde(default)]
    pub sections: Vec<Section>,
}

fn kind_track() -> String {
    "track".into()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Track {
    pub name: String,
    #[serde(default = "kind_track")]
    pub kind: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub volume_db: f64,
    #[serde(default)]
    pub pan: f64,
    #[serde(default)]
    pub mute: bool,
    /// `#rrggbb` the timeline draws the track in; empty = its own palette color.
    #[serde(default)]
    pub color: String,
    /// Send level in dB per return, `{ verb = -14.0 }`. The mixer view shows them.
    #[serde(default)]
    pub sends: toml::Table,
    /// `{ from = "kick", depth_db, attack_ms, release_ms }`; absent: not ducked.
    #[serde(default)]
    pub sidechain: Option<toml::Table>,
    /// The effect chain as the song file holds it (`eq lowcut 120Hz`, `ott 35% bypass`).
    #[serde(default)]
    pub fx: Vec<String>,
    /// The key of the `[plugins]` table that plays the note clips ("" = their samples).
    #[serde(default)]
    pub instrument: String,
    /// The instrument tracks a layer track plays its note clips on, as the file holds them
    /// (`track`, `db`, `low`, `high`, `vel_low`, `vel_high`); empty = not a layer track.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layer: Vec<toml::Table>,
    /// The arpeggiator (`mode`, `rate`, `gate`, `octaves`, `seed`); absent = off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arp: Option<toml::Table>,
    /// Flip the polarity.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub polarity: bool,
    /// Stereo separation in percent, -100 to 100.
    #[serde(default, skip_serializing_if = "is_zero_f")]
    pub stereo_sep: f64,
    /// `{ plugin, bus }`: the strip plays a plugin's extra output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_of: Option<toml::Table>,
    /// The song sample the track plays while frozen ("" = not frozen).
    #[serde(default)]
    pub frozen: String,
    /// The swing of the track's note clips, 50 to 80; a clip's own swing comes first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swing: Option<f64>,
    /// The velocity scales of the track's note clips, one a step.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accent: Vec<f64>,
    /// What the track does in the song, as the agent stated it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub job: String,
    /// Why the track has no effects on purpose.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub raw: String,
}

fn one() -> f64 {
    1.0
}

fn declick() -> f64 {
    2.0
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Clip {
    pub track: String,
    pub bars: [u32; 2],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swing: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accent: Vec<f64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    #[serde(default)]
    pub sample: String,
    #[serde(default = "one")]
    pub beat: f64,
    #[serde(default)]
    pub beats: Option<f64>,
    #[serde(default)]
    pub gain_db: f64,
    #[serde(default)]
    pub notes: Option<String>,
    /// Audio clips: seconds into the sample where the clip starts, whether it repeats the sample
    /// to fill its length, the declick fades and whether it plays backwards (song.py).
    #[serde(default)]
    pub start: f64,
    #[serde(default, rename = "loop")]
    pub looped: bool,
    #[serde(default = "declick")]
    pub fade_in_ms: f64,
    #[serde(default = "declick")]
    pub fade_out_ms: f64,
    #[serde(default)]
    pub reverse: bool,
    /// Note clips: the base octave of the scale degrees, the clip velocity, glide and release
    /// (song.py), for the piano roll; the timeline copies and pastes clips with them.
    #[serde(default = "octave_one")]
    pub octave: i64,
    #[serde(default = "vel_full")]
    pub velocity: i64,
    #[serde(default)]
    pub glide_ms: f64,
    #[serde(default = "release")]
    pub release_ms: f64,
    /// A muted clip stays in the song and doesn't play; the timeline draws it faded.
    #[serde(default)]
    pub mute: bool,
    /// Note clips: the pitch bend curve, `[beat from the clip start, semitones]` or with a third
    /// element (a curve -1..1 or "hold"), and the semitones at full bend (editor/model `BendPoint`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bend: Vec<Vec<toml::Value>>,
    #[serde(default = "bend_range")]
    pub bend_range: i64,
    /// Note clips: the bend curve repeats with the note text (editor/model `Clip::bend_loop`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bend_loop: bool,
    /// Note clips: the controller lanes, `{ lane = "cc1", points = [[beat, value], ...] }`
    /// (editor/model `CtlLane`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controllers: Vec<toml::Value>,
    /// A pattern clip: the pattern it plays as one block, and the beat of the pattern where it
    /// starts (editor/model `Clip`). Empty and 0 on every other clip.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pattern: String,
    #[serde(default, skip_serializing_if = "is_zero_f")]
    pub pattern_start: f64,
    /// Audio clips: how many times as long the clip plays its sample, pitch kept (1 = as
    /// recorded); the timeline labels it, and paste and stretch drags start from it.
    #[serde(default = "one")]
    pub stretch: f64,
    /// Audio clips: a balance like a track's (-1..1) and the pitch in semitones with the speed
    /// (channel rack step marks; 0: none).
    #[serde(default, skip_serializing_if = "is_zero_f")]
    pub pan: f64,
    #[serde(default, skip_serializing_if = "is_zero_f")]
    pub pitch: f64,
    /// Audio clips: the pitch shift in semitones, length kept (0: none).
    #[serde(default, skip_serializing_if = "is_zero_f")]
    pub transpose: f64,
    /// Audio clips: a low-pass on this clip alone, its cutoff in Hz (0: none) and its resonance
    /// (channel rack step marks f and q).
    #[serde(default, skip_serializing_if = "is_zero_f")]
    pub filter_hz: f64,
    #[serde(default = "filter_q", skip_serializing_if = "is_filter_q")]
    pub filter_q: f64,
    /// Audio clips: the clip follows the song's tempo (`warp`), the tempo of its sample
    /// (`warp_bpm`, 0 until it has been warped) and its markers as `[sample seconds, beat]`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub warp: bool,
    #[serde(default, skip_serializing_if = "is_zero_f")]
    pub warp_bpm: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warp_markers: Vec<[f64; 2]>,
    /// Audio clips: "linear" or "equal_power" fades (a crossfade is two equal-power fades).
    #[serde(default = "linear")]
    pub fade_curve: String,
    /// The recording pass this clip is a take of ("" for no group) and which take it is (0: none).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub take_group: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub take: i64,
    /// An audio clip's name and colour on the timeline ("" for the sample's name and the track's colour).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub color: String,
}

fn is_zero_f(n: &f64) -> bool {
    *n == 0.0
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

fn linear() -> String {
    "linear".into()
}

fn bend_range() -> i64 {
    2
}

fn octave_one() -> i64 {
    1
}

fn vel_full() -> i64 {
    127
}

fn release() -> f64 {
    30.0
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Automation {
    pub track: String,
    pub param: String,
    #[serde(default)]
    pub fx: Option<toml::Value>,
    /// `[bar, value]`, or `[bar, value, curve]` with a tension -1..1 or "hold" for the segment
    /// to the next point (editor/model/src/song.rs `AutoPoint`).
    #[serde(default)]
    pub points: Vec<Vec<toml::Value>>,
    /// An LFO lane's `lfo` table (editor/model/src/song.rs `Lfo`); such a lane has no points.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lfo: Option<toml::Value>,
}

/// One row of a named pattern (editor/model/src/pattern.rs): a track, the sample its hits play and
/// its step line. The channel rack shows these; the player only needs the clips made from them.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PatternRow {
    pub track: String,
    pub sample: String,
    pub steps: String,
    /// The row's own swing in percent; absent: the row follows the pattern's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swing: Option<f64>,
}

fn filter_q() -> f64 {
    0.7
}

fn is_filter_q(v: &f64) -> bool {
    *v == 0.7
}

fn step_16() -> String {
    "1/16".into()
}

fn straight() -> f64 {
    50.0
}

/// One track's notes in a pattern (editor/model `PatternNotes`). `octave` is 1 when left out.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PatternNotes {
    pub track: String,
    #[serde(default)]
    pub sample: String,
    pub notes: String,
    #[serde(default = "one_i")]
    pub octave: i64,
}

fn one_i() -> i64 {
    1
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pattern {
    pub name: String,
    #[serde(default = "pattern_bars")]
    pub bars: u32,
    #[serde(default = "step_16")]
    pub step: String,
    #[serde(default = "straight")]
    pub swing: f64,
    /// Each bar's signature; the page needs it for a pattern's length.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sig: Vec<String>,
    #[serde(default)]
    pub placed: Vec<u32>,
    #[serde(default)]
    pub rows: Vec<PatternRow>,
    /// The notes of the instrument tracks; the window needs them for the piano roll and the
    /// clip previews.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<PatternNotes>,
}

fn pattern_bars() -> u32 {
    1
}

/// A `[[tempo]]` row: the tempo from the start of a bar on. `ramp`: it ramps there from the
/// start of the previous change's bar (sent to the window only when set).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TempoRow {
    pub bar: i64,
    pub bpm: f64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ramp: bool,
}

/// A `[[signature]]` row: the time signature from the start of a bar on.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SigRow {
    pub bar: i64,
    pub num: i64,
    pub den: i64,
}

/// A `[[automation_clips]]` table: a piece of automation placed on the playlist
/// (editor/model/src/autoclip.rs).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AutomationClip {
    pub track: String,
    pub param: String,
    #[serde(default)]
    pub fx: Option<toml::Value>,
    pub start: f64,
    pub len: f64,
    #[serde(default)]
    pub offset: f64,
    /// `[bars from the clip's point 0, value]`, as a lane's points.
    #[serde(default)]
    pub points: Vec<Vec<toml::Value>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Song {
    pub song: Info,
    #[serde(default)]
    pub tracks: Vec<Track>,
    #[serde(default)]
    pub clips: Vec<Clip>,
    #[serde(default)]
    pub automation: Vec<Automation>,
    #[serde(default)]
    pub automation_clips: Vec<AutomationClip>,
    #[serde(default)]
    pub patterns: Vec<Pattern>,
    /// The song's samples by name. The channel rack lists the names in its Add row menu; the
    /// player does not read the definitions.
    #[serde(default)]
    pub samples: std::collections::BTreeMap<String, toml::Value>,
    /// Hosted plugins and built-in instruments by key, as the file has them; the instrument
    /// panel reads a track's instrument here.
    #[serde(default)]
    pub plugins: std::collections::BTreeMap<String, toml::Value>,
    /// Tempo changes (`[[tempo]]`), sorted by bar; the playlist draws and places by them
    /// (src/playlist/timing.ts) and the mixer's bar grid follows them.
    #[serde(default, rename = "tempo")]
    pub tempos: Vec<TempoRow>,
    /// Time signatures (`[[signature]]`), sorted by bar; 4/4 until the first.
    #[serde(default, rename = "signature")]
    pub sigs: Vec<SigRow>,
    /// Markers (`[[marker]]`), as the file has them, for the playlist.
    #[serde(default, rename = "marker")]
    pub markers: Vec<toml::Value>,
}

impl Song {
    pub fn parse(text: &str) -> Result<Song, String> {
        let s: Song = toml::from_str(text).map_err(|e| e.to_string())?;
        if !(s.song.bpm >= 0.0) || s.song.bars == 0 {
            return Err("the song needs bars".into());
        }
        Ok(s)
    }

    /// The bpm, or DEFAULT_BPM while it is not set (the same rule as song.py).
    pub fn tempo(&self) -> f64 {
        if self.song.bpm > 0.0 {
            self.song.bpm
        } else {
            DEFAULT_BPM
        }
    }

    pub fn load(path: &Path) -> Result<Song, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Song::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The bar lines: with tempo changes and signatures from the song's tempo map, else equal
    /// 4/4 bars.
    pub fn grid(&self, sr: u32) -> BarGrid {
        if self.tempos.is_empty() && self.sigs.is_empty() {
            return BarGrid::new(self.tempo(), self.song.bars, sr);
        }
        let tempos: Vec<TempoMark> = self.tempos.iter().map(|t| TempoMark { bar: t.bar, bpm: Num::f(t.bpm), ramp: t.ramp }).collect();
        let sigs: Vec<SigMark> = self.sigs.iter().map(|g| SigMark { bar: g.bar, num: g.num, den: g.den }).collect();
        match engine_map(sr as f64, self.tempo(), &tempos, &sigs) {
            Ok(m) => BarGrid::with_map(self.tempo(), self.song.bars, m),
            // marks the player can't use (the song file is being edited): one tempo
            Err(_) => BarGrid::new(self.tempo(), self.song.bars, sr),
        }
    }

    pub fn track(&self, name: &str) -> Option<&Track> {
        self.tracks.iter().find(|t| t.name == name)
    }

    /// Whether a track's volume or pan is automated (song.py: automation without fx).
    pub fn automated(&self, name: &str) -> bool {
        self.automation.iter().any(|a| a.track == name && a.fx.is_none()) || self.automation_clips.iter().any(|c| c.track == name && c.fx.is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_test_song() {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/music/songs/riddim_01.song.toml");
        let s = Song::load(&p).unwrap();
        assert_eq!((s.song.bars, s.song.bpm), (86, 140.0));
        assert_eq!(s.song.sections.len(), 13);
        assert_eq!(s.tracks.len(), 37);
        assert_eq!(s.clips.len(), 932);
        assert_eq!(s.track("bdesign").unwrap().kind, "group");
        assert!(s.automated("music") && !s.automated("zap"));
    }

    #[test]
    fn reads_warp_keys_written_as_whole_numbers() {
        let t = "[song]
name = \"x\"
bars = 4

[samples.a]
src = \"a.wav\"

[[tracks]]
name = \"t\"

[[clips]]
track = \"t\"
bars = [1, 1]
sample = \"a\"
transpose = 3
warp = true
warp_bpm = 120
warp_markers = [[1, 2], [1.5, 4]]
";
        let c = &Song::parse(t).unwrap().clips[0];
        assert_eq!((c.transpose, c.warp, c.warp_bpm), (3.0, true, 120.0));
        assert_eq!(c.warp_markers, vec![[1.0, 2.0], [1.5, 4.0]]);
    }

    #[test]
    fn reads_patterns() {
        let t = "[song]\nname = \"x\"\nbars = 4\n\n[[patterns]]\nname = \"a\"\nbars = 2\nswing = 58.0\nplaced = [1, 3]\nrows = [\n  { track = \"k\", sample = \"s\", steps = \"x -\" },\n]\n\n[[patterns]]\nname = \"b\"\n";
        let s = Song::parse(t).unwrap();
        assert_eq!(s.patterns.len(), 2);
        let (a, b) = (&s.patterns[0], &s.patterns[1]);
        assert_eq!((a.bars, a.step.as_str(), a.swing, a.placed.clone(), a.rows[0].steps.as_str()), (2, "1/16", 58.0, vec![1, 3], "x -"));
        assert_eq!((b.bars, b.swing, b.rows.len()), (1, 50.0, 0));
        let t = "[song]\nname = \"x\"\nbars = 4\n\n[samples.kick]\nsrc = \"a.wav\"\n\n[samples.snare]\nsrc = \"b.wav\"\n";
        let names: Vec<_> = Song::parse(t).unwrap().samples.keys().cloned().collect();
        assert_eq!(names, vec!["kick", "snare"]);
    }

    #[test]
    fn passes_tempo_changes_signatures_and_markers_to_the_window() {
        let t = "[song]\nname = \"x\"\nbpm = 120.0\nbars = 32\n\n[[tempo]]\nbar = 17\nbpm = 150.0\n\n[[signature]]\nbar = 9\nnum = 7\nden = 8\n\n[[marker]]\nbar = 9\nname = \"Drop\"\n";
        let v = serde_json::to_value(Song::parse(t).unwrap()).unwrap();
        assert_eq!(v["tempo"], serde_json::json!([{ "bar": 17, "bpm": 150.0 }]));
        assert_eq!(v["signature"], serde_json::json!([{ "bar": 9, "num": 7, "den": 8 }]));
        assert_eq!(v["marker"], serde_json::json!([{ "bar": 9, "name": "Drop" }]));
        let v = serde_json::to_value(Song::parse("[song]\nname = \"x\"\nbars = 4\n").unwrap()).unwrap();
        assert_eq!(v["tempo"], serde_json::json!([]));
    }

    #[test]
    fn passes_a_clips_stretch_to_the_window() {
        let t = "[song]\nname = \"x\"\nbars = 4\n\n[[clips]]\ntrack = \"a\"\nbars = [1, 1]\nsample = \"s\"\nstretch = 1.5\n\n[[clips]]\ntrack = \"a\"\nbars = [2, 2]\nsample = \"s\"\n";
        let v = serde_json::to_value(Song::parse(t).unwrap()).unwrap();
        assert_eq!(v["clips"][0]["stretch"], 1.5);
        assert_eq!(v["clips"][1]["stretch"], 1.0);
    }

    #[test]
    fn reads_a_new_project_with_no_tempo_or_key() {
        let s = Song::parse("[song]\nname = \"untitled_1\"\nbars = 64\n").unwrap();
        assert_eq!((s.song.bpm, s.song.key.as_str(), s.song.genre.as_str()), (0.0, "", ""));
        assert_eq!(s.tempo(), DEFAULT_BPM);
        assert!(Song::parse("[song]\nname = \"x\"\nbars = 0\n").is_err());
    }

    /// The page reads the song as JSON from this reader; a key the structs drop never reaches it.
    /// Every key the song file allows (the model's key lists) is set here and must come back.
    #[test]
    fn the_window_gets_every_key_the_song_file_allows() {
        use music_model::song::{AUDIO_CLIP_KEYS, NOTE_CLIP_KEYS, PATTERN_CLIP_KEYS, TRACK_KEYS};
        let text = "[song]
name = \"x\"
genre = \"g\"
bpm = 120.0
key = \"C minor\"
bars = 8
sections = [{ name = \"a\", bars = [1, 4] }]

[samples.s]
from = \"s.wav\"

[plugins.syn]
name = \"Synth\"
id = \"builtin:synth\"
format = \"builtin\"
multi_out = true

[[tracks]]
name = \"g\"
kind = \"group\"

[[tracks]]
name = \"verb\"
kind = \"return\"

[[tracks]]
name = \"inst\"
instrument = \"syn\"
arp = { mode = \"up\", rate = \"1/16\", gate = 0.5, octaves = 2, seed = 3 }

[[tracks]]
name = \"lay\"
kind = \"track\"
group = \"g\"
volume_db = -3.0
pan = 0.25
mute = true
color = \"#336699\"
layer = [{ track = \"inst\", db = -3.0, low = 10, high = 100, vel_low = 5, vel_high = 120 }]
polarity = true
stereo_sep = 40.0
output_of = { plugin = \"syn\", bus = 1 }
sends = { verb = -14.0 }
sidechain = { from = \"inst\", depth_db = 6.0 }
fx = [\"eq lowcut 120Hz\"]
swing = 62.0
accent = [1.2, 0.8]
job = \"pad\"
raw = \"left dry on purpose\"

[[tracks]]
name = \"frz\"
frozen = \"s\"

[[clips]]
track = \"inst\"
bars = [1, 1]
sample = \"s\"
beat = 2.0
beats = 3.0
start = 0.5
loop = true
gain_db = -2.0
fade_in_ms = 5.0
fade_out_ms = 6.0
reverse = true
mute = true
stretch = 1.5
fade_curve = \"equal_power\"
pan = 0.5
pitch = 2.0
filter_hz = 800.0
filter_q = 4.0
take_group = \"pass\"
take = 2
name = \"Loop A\"
color = \"#e0a030\"

[[clips]]
track = \"inst\"
bars = [2, 2]
sample = \"\"
beat = 2.0
beats = 3.0
notes = \"1 2\"
octave = 2
glide_ms = 4.0
velocity = 100
release_ms = 40.0
gain_db = -1.0
mute = true
bend = [[0.0, 1.0]]
bend_range = 4
bend_loop = true
swing = 60.0
accent = [1.1]
key = \"D minor\"
controllers = [{ lane = \"cc1\", points = [[0.0, 1.0]] }]
take_group = \"pass\"
take = 1

[[clips]]
track = \"inst\"
bars = [3, 3]
sample = \"s\"
transpose = 3.0
warp = true
warp_bpm = 100.0
warp_markers = [[1.0, 2.0]]

[[clips]]
track = \"inst\"
bars = [4, 4]
pattern = \"p\"
beat = 2.0
beats = 3.0
pattern_start = 1.0
loop = true
mute = true

[[patterns]]
name = \"p\"
bars = 1
step = \"1/4\"
sig = [\"3/4\"]
rows = [
  { track = \"inst\", sample = \"s\", steps = \"x - x\", swing = 62.0 },
]
notes = [
  { track = \"inst\", notes = \"1 - 5\", octave = 2 },
]
";
        let v = serde_json::to_value(Song::parse(text).unwrap()).unwrap();
        let has = |o: &serde_json::Value, keys: &[&str], what: &str| {
            for k in keys {
                assert!(o.get(*k).is_some(), "{what}: the window never gets `{k}`");
            }
        };
        has(&v, &["song", "tempo", "signature", "marker", "samples", "plugins", "tracks", "clips", "automation", "automation_clips", "patterns"], "song");
        has(&v["song"], &["name", "genre", "bpm", "key", "bars", "sections"], "[song]");
        // a layer track has no arpeggiator and an instrument track no layer: each holds its own
        let (lay, inst): (Vec<&str>, Vec<&str>) = (TRACK_KEYS.iter().copied().filter(|k| *k != "arp" && *k != "frozen").collect(), vec!["name", "instrument", "arp"]);
        has(&v["tracks"][3], &lay, "layer track");
        has(&v["tracks"][2], &inst, "instrument track");
        has(&v["tracks"][4], &["frozen"], "frozen track");
        // a warped clip can't also stretch or pitch, so the warp keys are on a clip of their own
        for k in AUDIO_CLIP_KEYS {
            assert!(v["clips"][0].get(k).is_some() || v["clips"][2].get(k).is_some(), "audio clip: the window never gets `{k}`");
        }
        has(&v["clips"][1], &NOTE_CLIP_KEYS, "note clip");
        has(&v["clips"][3], &PATTERN_CLIP_KEYS, "pattern clip");
        has(&v["patterns"][0], &["name", "bars", "step", "sig", "notes"], "pattern");
        has(&v["patterns"][0]["notes"][0], &["track", "sample", "notes", "octave"], "pattern notes");
        assert_eq!(v["clips"][0]["filter_hz"], 800.0);
        assert_eq!(v["clips"][0]["filter_q"], 4.0);
        assert_eq!(v["patterns"][0]["rows"][0]["swing"], 62.0);
        assert_eq!(v["tracks"][3]["layer"][0]["vel_high"], 120);
        assert_eq!(v["tracks"][2]["arp"]["rate"], "1/16");
        assert_eq!(v["clips"][0]["pan"], 0.5);
        assert_eq!(v["clips"][0]["pitch"], 2.0);
        // the file the test reads is one the song checker accepts too
        music_model::song::Song::loads(text, None).unwrap();
    }
}
