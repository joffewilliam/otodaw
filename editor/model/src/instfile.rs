//! Instrument files (docs/instrument_files.md): one folder per instrument with an
//! `instrument.toml` and its audio. This module reads the definitions, and finds the folders
//! they live in (`named.rs` finds one by its name). It reads no audio: the player
//! (`instruments::Sampler::instrument`) gets its zones from `songrender::instfile`.
//!
//! In a song an instrument file is a built-in instrument with the id `builtin:inst:<id>`
//! (`builtin.rs`).

use crate::seams::SoundFacts;
use crate::settings::Settings;
use crate::song::toml_err;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// The definition's file name in an instrument's folder.
pub const FILE: &str = "instrument.toml";
/// A song's plugin id for instrument `<id>` is `builtin:inst:<id>`.
pub const ID_PREFIX: &str = "builtin:inst:";
/// The folder of instrument folders in the code folder (a checkout) or the install folder.
pub const FOLDER: &str = "instruments";
/// Most zones that may cover one key at one velocity (velocity layers that overlap, round robin).
pub const MAX_ZONES_PER_NOTE: usize = 32;
/// Names a command already gives another meaning.
const TAKEN: [&str; 6] = ["synth", "drums", "sampler", "none", "samples", "plugin"];

const TOP_KEYS: [&str; 15] = ["id", "name", "family", "kind", "programs", "words", "range", "licence", "credit", "gain_db", "loop_crossfade_ms", "envelope", "zones", "key_names", "sound"];
const SOUND_KEYS: [&str; 12] = ["tone", "attack_ms", "sustains", "hold_ms", "decay_ms", "mean_hz", "noise", "low", "high", "pitch", "off_semis", "off_cents"];
/// The words `[sound] tone` and `pitch` take.
pub const TONES: [&str; 3] = ["dark", "warm", "bright"];
const PITCHES: [&str; 4] = ["follows", "fixed", "many", "none"];
const ENV_KEYS: [&str; 4] = ["attack_ms", "decay_ms", "sustain", "release_ms"];
const ZONE_KEYS: [&str; 10] = ["file", "root", "keys", "vel", "rr", "tune", "gain_db", "loop", "one_shot", "choke"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Zones follow the keyboard: a note sounds at its key's pitch.
    Pitched,
    /// A drum kit: each key is its own sound, hits play to their end.
    Kit,
}

/// The envelope a new track gets (the Attack and Release values start here).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Envelope {
    pub attack_ms: f64,
    pub decay_ms: f64,
    pub sustain: f64,
    pub release_ms: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ZoneDef {
    /// The audio file, relative to the instrument's folder.
    pub file: String,
    /// The key the file sounds at.
    pub root: f64,
    /// Lowest and highest key, inclusive.
    pub keys: (u8, u8),
    /// Lowest and highest velocity, 0 to 127, inclusive.
    pub vel: (u8, u8),
    /// Round-robin slot, from 1: zones with the same keys and velocities play in turn.
    pub rr: u32,
    /// Cents added to the pitch.
    pub tune: f64,
    pub gain_db: f64,
    /// Loop start and end in frames of the file (the end is the first frame after the loop).
    pub loop_frames: Option<(u64, u64)>,
    pub one_shot: bool,
    /// 0 = none.
    pub choke: u8,
}

impl ZoneDef {
    /// The zone plays this key at this velocity (0..1).
    pub fn covers(&self, key: u8, vel: f32) -> bool {
        let (lo, hi) = self.vel_share();
        key >= self.keys.0 && key <= self.keys.1 && vel >= lo - 1e-6 && vel <= hi + 1e-6
    }
    /// The velocity range as shares of full velocity. Each whole velocity owns half a step on
    /// both sides, so layers that meet (1-63, 64-127) leave no gap a note falls into; the upper
    /// end stops just short of the next layer's start, so no velocity is in two layers.
    pub fn vel_share(&self) -> (f32, f32) {
        let hi = if self.vel.1 >= 127 { 1.0 } else { (self.vel.1 as f32 + 0.5) / 127.0 - 1e-4 };
        (((self.vel.0 as f32 - 0.5) / 127.0).max(0.0), hi)
    }
}

/// One instrument file, read and checked.
#[derive(Clone, Debug, PartialEq)]
pub struct Def {
    pub id: String,
    /// The name a user sees and loads it by.
    pub name: String,
    pub family: String,
    /// General MIDI programs it stands for, 0 to 127.
    pub programs: Vec<u8>,
    /// More words a search finds it by.
    pub words: Vec<String>,
    pub kind: Kind,
    /// Lowest and highest key it plays.
    pub range: (u8, u8),
    pub licence: String,
    pub credit: String,
    pub gain_db: f64,
    pub loop_crossfade_ms: f64,
    pub envelope: Envelope,
    pub zones: Vec<ZoneDef>,
    /// A kit's name for each key.
    pub key_names: BTreeMap<u8, String>,
    /// What it sounds like, measured when it was built (`[sound]`). None: the app measures it.
    pub sound: Option<SoundFacts>,
    /// The instrument's folder.
    pub dir: PathBuf,
    /// Changes when the definition's text changes.
    pub stamp: String,
}

impl Def {
    /// The id a song's plugin table has for it.
    pub fn plugin_id(&self) -> String {
        format!("{ID_PREFIX}{}", self.id)
    }
    /// The zones a note at `key` and velocity `vel` (0..1) can play: every round-robin slot of
    /// the layer that covers it, or of the nearest layer when it falls between two.
    pub fn zones_for(&self, key: u8, vel: f32) -> Vec<usize> {
        let fit: Vec<usize> = (0..self.zones.len()).filter(|&i| self.zones[i].covers(key, vel)).collect();
        if !fit.is_empty() {
            return fit;
        }
        let on_key = |z: &ZoneDef| key >= z.keys.0 && key <= z.keys.1;
        let gap = |z: &ZoneDef| {
            let (lo, hi) = z.vel_share();
            if vel < lo { lo - vel } else { (vel - hi).max(0.0) }
        };
        let Some(near) = self.zones.iter().filter(|z| on_key(z)).min_by(|a, b| gap(a).total_cmp(&gap(b))) else { return vec![] };
        (0..self.zones.len()).filter(|&i| on_key(&self.zones[i]) && self.zones[i].vel == near.vel).collect()
    }
    /// The keys it plays: `C2-A5`, or a kit's keys with their names: `C1 Kick, D1 Snare`.
    pub fn keys_text(&self) -> String {
        if self.kind == Kind::Kit {
            let mut keys: Vec<u8> = self.zones.iter().flat_map(|z| z.keys.0..=z.keys.1).collect();
            keys.sort_unstable();
            keys.dedup();
            return keys
                .iter()
                .map(|k| match self.key_names.get(k) {
                    Some(n) => format!("{} {n}", key_name(*k)),
                    None => key_name(*k),
                })
                .collect::<Vec<_>>()
                .join(", ");
        }
        format!("{}-{}", key_name(self.range.0), key_name(self.range.1))
    }
}

/// A key as a note name: 60 -> C4.
pub fn key_name(key: u8) -> String {
    crate::roll::midi_name(key as i64)
}

fn stamp_of(text: &str) -> String {
    // FNV-1a, 64 bits: the same on every computer and in every build
    let mut h: u64 = 0xcbf29ce484222325;
    for b in text.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

pub fn id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') && !TAKEN.contains(&id)
}

fn num(v: &toml::Value) -> Option<f64> {
    match v {
        toml::Value::Integer(i) => Some(*i as f64),
        toml::Value::Float(f) if f.is_finite() => Some(*f),
        _ => None,
    }
}

fn key_of(v: &toml::Value) -> Option<u8> {
    match v {
        toml::Value::Integer(i) if (0..=127).contains(i) => Some(*i as u8),
        _ => None,
    }
}

fn pair(v: &toml::Value) -> Option<(u8, u8)> {
    match v.as_array()?.as_slice() {
        [a, b] => {
            let (a, b) = (key_of(a)?, key_of(b)?);
            (a <= b).then_some((a, b))
        }
        _ => None,
    }
}

fn unknown(t: &toml::Table, known: &[&str], what: &str) -> Result<(), String> {
    match t.keys().find(|k| !known.contains(&k.as_str())) {
        Some(k) => Err(format!("{what}: unknown key '{k}'; the keys are {}", known.join(", "))),
        None => Ok(()),
    }
}

/// Read a definition's text. `dir` is the instrument's folder; its name must be the id.
pub fn parse(text: &str, dir: &Path) -> Result<Def, String> {
    let t: toml::Table = text.parse().map_err(|e| format!("not valid TOML: {}", toml_err(&e, text)))?;
    unknown(&t, &TOP_KEYS, "the file")?;
    let text_of = |k: &str, need: bool| -> Result<String, String> {
        match t.get(k) {
            Some(toml::Value::String(s)) if !s.trim().is_empty() => Ok(s.trim().to_string()),
            None if !need => Ok(String::new()),
            Some(toml::Value::String(_)) if !need => Ok(String::new()),
            _ => Err(format!("{k}: a text in quotes is needed")),
        }
    };
    let number = |t: &toml::Table, k: &str, default: f64, lo: f64, hi: f64, what: &str| -> Result<f64, String> {
        match t.get(k) {
            None => Ok(default),
            Some(v) => num(v).filter(|x| *x >= lo && *x <= hi).ok_or_else(|| format!("{what}{k}: a number from {lo} to {hi}")),
        }
    };
    let folder = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let id = match t.get("id") {
        None => folder.clone(),
        Some(_) => text_of("id", true)?,
    };
    if !id_ok(&id) {
        return Err(format!("id '{id}': use lower-case letters, digits and '_' (not {})", TAKEN.join(", ")));
    }
    if id != folder {
        return Err(format!("id '{id}': the folder must have the same name, and it is '{folder}'"));
    }
    let name = text_of("name", true)?;
    if name.contains('"') || name.contains('\n') || name.contains(':') || TAKEN.contains(&name.to_lowercase().as_str()) {
        return Err(format!("name '{name}': no quote marks, colons or line breaks, and not {}", TAKEN.join(", ")));
    }
    let family = text_of("family", true)?.to_lowercase();
    let kind = match text_of("kind", true)?.as_str() {
        "pitched" => Kind::Pitched,
        "kit" => Kind::Kit,
        k => return Err(format!("kind '{k}': use \"pitched\" or \"kit\"")),
    };
    let programs = match t.get("programs") {
        None => vec![],
        Some(toml::Value::Array(a)) => a.iter().map(|v| key_of(v).ok_or("programs: a list of General MIDI program numbers from 0 to 127".to_string())).collect::<Result<Vec<u8>, String>>()?,
        Some(_) => return Err("programs: a list of General MIDI program numbers from 0 to 127".into()),
    };
    let words = match t.get("words") {
        None => vec![],
        Some(toml::Value::Array(a)) => a.iter().map(|v| v.as_str().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).ok_or("words: a list of words in quotes".to_string())).collect::<Result<Vec<String>, String>>()?,
        Some(_) => return Err("words: a list of words in quotes".into()),
    };
    let envelope = match t.get("envelope") {
        None => toml::Table::new(),
        Some(toml::Value::Table(e)) => e.clone(),
        Some(_) => return Err("envelope: a table ([envelope])".into()),
    };
    unknown(&envelope, &ENV_KEYS, "envelope")?;
    let envelope = Envelope {
        attack_ms: number(&envelope, "attack_ms", 1.0, 0.0, 10000.0, "envelope ")?,
        decay_ms: number(&envelope, "decay_ms", 0.0, 0.0, 20000.0, "envelope ")?,
        sustain: number(&envelope, "sustain", 1.0, 0.0, 1.0, "envelope ")?,
        release_ms: number(&envelope, "release_ms", if kind == Kind::Kit { 50.0 } else { 200.0 }, 0.0, 20000.0, "envelope ")?,
    };
    let Some(toml::Value::Array(zs)) = t.get("zones") else { return Err("zones: at least one [[zones]] table is needed".into()) };
    if zs.is_empty() {
        return Err("zones: at least one [[zones]] table is needed".into());
    }
    let mut zones = vec![];
    for (i, z) in zs.iter().enumerate() {
        let w = format!("zone {} ", i + 1);
        let Some(z) = z.as_table() else { return Err(format!("{w}is not a table")) };
        unknown(z, &ZONE_KEYS, w.trim())?;
        let file = match z.get("file") {
            Some(toml::Value::String(f)) if !f.trim().is_empty() => f.trim().replace('\\', "/"),
            _ => return Err(format!("{w}file: the audio file's name in quotes is needed")),
        };
        let ext = file.rsplit('.').next().unwrap_or("").to_lowercase();
        if file.starts_with('/') || file.contains(':') || file.split('/').any(|p| p == ".." || p.is_empty()) || !["flac", "wav"].contains(&ext.as_str()) {
            return Err(format!("{w}file '{file}': a .flac or .wav file inside the instrument's folder"));
        }
        let keys = match (z.get("keys"), z.get("root")) {
            (Some(v), _) => pair(v).ok_or_else(|| format!("{w}keys: [lowest, highest] as MIDI keys from 0 to 127"))?,
            (None, Some(r)) => {
                let k = key_of(r).ok_or_else(|| format!("{w}keys: [lowest, highest] is needed when root is not a whole key"))?;
                (k, k)
            }
            (None, None) => return Err(format!("{w}needs keys = [lowest, highest] or root")),
        };
        let root = match z.get("root") {
            None => keys.0 as f64,
            Some(v) => num(v).filter(|x| (0.0..=127.0).contains(x)).ok_or_else(|| format!("{w}root: the MIDI key the file sounds at, from 0 to 127"))?,
        };
        let vel = match z.get("vel") {
            None => (0, 127),
            Some(v) => pair(v).ok_or_else(|| format!("{w}vel: [lowest, highest] as velocities from 0 to 127"))?,
        };
        let rr = match z.get("rr") {
            None => 1,
            Some(toml::Value::Integer(n)) if (1..=MAX_ZONES_PER_NOTE as i64).contains(n) => *n as u32,
            Some(_) => return Err(format!("{w}rr: a round-robin slot from 1 to {MAX_ZONES_PER_NOTE}")),
        };
        let choke = match z.get("choke") {
            None => 0,
            Some(toml::Value::Integer(n)) if (0..=16).contains(n) => *n as u8,
            Some(_) => return Err(format!("{w}choke: a group from 1 to 16, or 0 for none")),
        };
        let one_shot = match z.get("one_shot") {
            None => kind == Kind::Kit,
            Some(toml::Value::Boolean(b)) => *b,
            Some(_) => return Err(format!("{w}one_shot: true or false")),
        };
        let loop_frames = match z.get("loop") {
            None => None,
            Some(toml::Value::Array(a)) => match a.as_slice() {
                [toml::Value::Integer(s), toml::Value::Integer(e)] if *s >= 0 && e > s => Some((*s as u64, *e as u64)),
                _ => return Err(format!("{w}loop: [start, end] in frames of the file, start before end")),
            },
            Some(_) => return Err(format!("{w}loop: [start, end] in frames of the file, start before end")),
        };
        if loop_frames.is_some() && one_shot {
            return Err(format!("{w}has a loop and is a one-shot; a one-shot plays to its end"));
        }
        zones.push(ZoneDef { file, root, keys, vel, rr, tune: number(z, "tune", 0.0, -1200.0, 1200.0, &w)?, gain_db: number(z, "gain_db", 0.0, -60.0, 24.0, &w)?, loop_frames, one_shot, choke });
    }
    for key in 0..=127u8 {
        for vel in 0..=127u8 {
            let n = zones.iter().filter(|z| key >= z.keys.0 && key <= z.keys.1 && vel >= z.vel.0 && vel <= z.vel.1).count();
            if n > MAX_ZONES_PER_NOTE {
                return Err(format!("{n} zones cover key {key} at velocity {vel}; {MAX_ZONES_PER_NOTE} is the most"));
            }
        }
    }
    let span = (zones.iter().map(|z| z.keys.0).min().unwrap_or(0), zones.iter().map(|z| z.keys.1).max().unwrap_or(127));
    let range = match t.get("range") {
        None => span,
        Some(v) => pair(v).ok_or("range: [lowest, highest] as MIDI keys from 0 to 127")?,
    };
    let mut key_names = BTreeMap::new();
    match t.get("key_names") {
        None => {}
        Some(toml::Value::Table(k)) => {
            if kind != Kind::Kit {
                return Err("key_names: only a kit names its keys".into());
            }
            for (key, v) in k {
                let n = key.parse::<u8>().ok().filter(|n| *n <= 127).ok_or_else(|| format!("key_names: '{key}' is not a MIDI key from 0 to 127"))?;
                let name = v.as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| format!("key_names {key}: a name in quotes"))?;
                key_names.insert(n, name.to_string());
            }
        }
        Some(_) => return Err("key_names: a table ([key_names]) of key = \"name\"".into()),
    }
    let sound = match t.get("sound") {
        None => None,
        Some(toml::Value::Table(v)) => Some(sound_of(v)?),
        Some(_) => return Err("sound: a table ([sound])".into()),
    };
    Ok(Def {
        id,
        name,
        family,
        programs,
        words,
        kind,
        range,
        licence: text_of("licence", true)?,
        credit: text_of("credit", false)?,
        gain_db: number(&t, "gain_db", 0.0, -60.0, 12.0, "")?,
        loop_crossfade_ms: number(&t, "loop_crossfade_ms", 10.0, 0.0, 1000.0, "")?,
        envelope,
        zones,
        key_names,
        sound,
        dir: dir.to_path_buf(),
        stamp: stamp_of(text),
    })
}

/// The `[sound]` table: what a test note measured (docs/instrument_files.md, "What it sounds
/// like").
fn sound_of(v: &toml::Table) -> Result<SoundFacts, String> {
    unknown(v, &SOUND_KEYS, "sound")?;
    let number = |k: &str, need: bool, lo: f64, hi: f64| -> Result<f64, String> {
        match v.get(k) {
            None if !need => Ok(0.0),
            Some(x) => num(x).filter(|x| *x >= lo && *x <= hi).ok_or_else(|| format!("sound {k}: a number from {lo} to {hi}")),
            None => Err(format!("sound {k}: a number from {lo} to {hi} is needed")),
        }
    };
    let whole = |k: &str, need: bool, lo: f64, hi: f64| -> Result<i64, String> {
        let x = number(k, need, lo, hi)?;
        if x.fract() != 0.0 {
            return Err(format!("sound {k}: a whole number"));
        }
        Ok(x as i64)
    };
    let word = |k: &str, need: bool, of: &[&str]| -> Result<String, String> {
        match v.get(k) {
            None if !need => Ok(String::new()),
            Some(toml::Value::String(s)) if of.contains(&s.as_str()) => Ok(s.clone()),
            _ => Err(format!("sound {k}: one of {}", of.join(", "))),
        }
    };
    let sustains = match v.get("sustains") {
        Some(toml::Value::Boolean(b)) => *b,
        _ => return Err("sound sustains: true or false is needed".into()),
    };
    let (low, high) = (whole("low", true, 0.0, 127.0)?, whole("high", true, 0.0, 127.0)?);
    if low > high {
        return Err("sound low: not above high".into());
    }
    Ok(SoundFacts {
        sounds: true,
        low,
        high,
        attack_ms: whole("attack_ms", true, 0.0, 60000.0)?,
        sustains,
        hold_ms: whole("hold_ms", false, 0.0, 3600000.0)?,
        tone: word("tone", true, &TONES)?,
        load_ms: 0,
        fingerprint: String::new(),
        mean_hz: number("mean_hz", false, 0.0, 24000.0)?,
        decay_ms: whole("decay_ms", false, 0.0, 600000.0)?,
        noise: number("noise", false, 0.0, 1.0)?,
        pitch: word("pitch", false, &PITCHES)?,
        off_semis: whole("off_semis", false, -127.0, 127.0)?,
        off_cents: number("off_cents", false, -50.0, 50.0)?,
        not_loaded: false,
    })
}

/// Read `<dir>/instrument.toml`.
pub fn read(dir: &Path) -> Result<Def, String> {
    let file = dir.join(FILE);
    let text = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    parse(&text, dir).map_err(|e| format!("{}: {e}", file.display()))
}

/// The instruments of some folders.
#[derive(Clone, Debug, Default)]
pub struct Library {
    /// In name order.
    pub defs: Vec<Arc<Def>>,
    /// Instrument folders that could not be read, and why.
    pub errors: Vec<String>,
}

fn plain(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

impl Library {
    /// Read every instrument folder in `folders`. An instrument whose id or name an earlier one
    /// has is left out and named in `errors`.
    pub fn scan(folders: &[PathBuf]) -> Library {
        let mut lib = Library::default();
        for folder in folders {
            let Ok(rd) = std::fs::read_dir(folder) else { continue };
            let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.join(FILE).is_file()).collect();
            dirs.sort();
            for d in dirs {
                match read(&d) {
                    Ok(def) => {
                        if let Some(o) = lib.defs.iter().find(|o| o.id == def.id || plain(&o.name) == plain(&def.name)) {
                            lib.errors.push(format!("{}: '{}' is already the instrument in {}", d.display(), def.name, o.dir.display()));
                        } else {
                            lib.defs.push(Arc::new(def));
                        }
                    }
                    Err(e) => lib.errors.push(e),
                }
            }
        }
        lib.defs.sort_by(|a, b| plain(&a.name).cmp(&plain(&b.name)));
        lib
    }

    pub fn get(&self, id: &str) -> Option<&Arc<Def>> {
        self.defs.iter().find(|d| d.id == id)
    }

    /// The instrument a song's plugin id names.
    pub fn of_plugin(&self, plugin_id: &str) -> Option<&Arc<Def>> {
        self.get(plugin_id.strip_prefix(ID_PREFIX)?)
    }

}

// ------------------------------------------------------------------ where the instruments live

/// The folders of instrument folders: the one that comes with the app (`<code>/instruments`:
/// the repository in a checkout, the install folder in an installed app), then the settings'
/// `instrument_folders`.
pub fn folders(settings: &Settings) -> Vec<PathBuf> {
    let mut out = vec![settings.code.join(FOLDER)];
    for f in &settings.instrument_folders {
        if !out.contains(f) {
            out.push(f.clone());
        }
    }
    out
}

static FOLDERS: Mutex<Option<Vec<PathBuf>>> = Mutex::new(None);

/// Use these folders instead of the settings' (tests, and programs with their own). None goes
/// back to the settings.
pub fn set_folders(folders: Option<Vec<PathBuf>>) {
    *FOLDERS.lock().unwrap_or_else(|e| e.into_inner()) = folders;
    look_again();
}

/// How long a look at the folders is trusted: a song's mapping asks for the instruments many
/// times in a row.
const LOOK_EVERY: std::time::Duration = std::time::Duration::from_millis(300);
static LOOKED: Mutex<Vec<(Vec<PathBuf>, std::time::Instant)>> = Mutex::new(Vec::new());
static OWN: Mutex<Option<(Vec<PathBuf>, std::time::Instant)>> = Mutex::new(None);

/// Read the folders on the next call, not up to `LOOK_EVERY` later (after a change the caller
/// made itself).
pub fn look_again() {
    LOOKED.lock().unwrap_or_else(|e| e.into_inner()).clear();
    *OWN.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn chosen() -> Option<Vec<PathBuf>> {
    FOLDERS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

type Stamp = Vec<(PathBuf, Option<std::time::SystemTime>, u64)>;

/// What `scan` would read: every definition file with its time and size.
fn stamp(folders: &[PathBuf]) -> Stamp {
    let mut out = vec![];
    for f in folders {
        let Ok(rd) = std::fs::read_dir(f) else { continue };
        for e in rd.flatten() {
            let file = e.path().join(FILE);
            if let Ok(m) = std::fs::metadata(&file) {
                out.push((file, m.modified().ok(), m.len()));
            }
        }
    }
    out.sort();
    out
}

/// The instruments in `folders`, read again when a definition was added, removed or changed.
pub fn library_of(folders: &[PathBuf]) -> Arc<Library> {
    static KEPT: OnceLock<Mutex<Vec<(Vec<PathBuf>, Stamp, Arc<Library>)>>> = OnceLock::new();
    let mut kept = KEPT.get_or_init(|| Mutex::new(vec![])).lock().unwrap_or_else(|e| e.into_inner());
    {
        let mut looked = LOOKED.lock().unwrap_or_else(|e| e.into_inner());
        if looked.iter().any(|l| l.0 == folders && l.1.elapsed() < LOOK_EVERY) {
            if let Some(k) = kept.iter().find(|k| k.0 == folders) {
                return k.2.clone();
            }
        }
        looked.retain(|l| l.0 != folders);
        looked.push((folders.to_vec(), std::time::Instant::now()));
    }
    let now = stamp(folders);
    if let Some(k) = kept.iter().find(|k| k.0 == folders && k.1 == now) {
        return k.2.clone();
    }
    let lib = Arc::new(Library::scan(folders));
    kept.retain(|k| k.0 != folders);
    kept.push((folders.to_vec(), now, lib.clone()));
    lib
}

/// The instruments a session with these settings has.
pub fn library_in(settings: &Settings) -> Arc<Library> {
    library_of(&chosen().unwrap_or_else(|| folders(settings)))
}

/// The instruments of this program: `set_folders`, else the settings file's.
pub fn library() -> Arc<Library> {
    if let Some(f) = chosen() {
        return library_of(&f);
    }
    let mut own = OWN.lock().unwrap_or_else(|e| e.into_inner());
    let f = match own.as_ref().filter(|o| o.1.elapsed() < LOOK_EVERY) {
        Some(o) => o.0.clone(),
        None => {
            let f = match crate::settings::load(None) {
                Ok(s) => folders(&s),
                // a settings file that doesn't read still leaves the instruments that come with the app
                Err(_) => vec![crate::paths::code_dir().join(FOLDER)],
            };
            *own = Some((f.clone(), std::time::Instant::now()));
            f
        }
    };
    drop(own);
    library_of(&f)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIANO: &str = r#"
name = "Grand piano"
family = "Piano"
kind = "pitched"
programs = [0, 1]
words = ["acoustic", "Keys"]
range = [21, 108]
licence = "CC0-1.0"
credit = "Recorded by nobody"
gain_db = -3
loop_crossfade_ms = 20

[envelope]
attack_ms = 2
release_ms = 400

[[zones]]
file = "a1_soft.flac"
root = 33
keys = [21, 40]
vel = [0, 63]

[[zones]]
file = "a1_hard.flac"
root = 33
keys = [21, 40]
vel = [64, 127]
rr = 1
tune = -4.5
gain_db = 1.5
loop = [1000, 9000]

[[zones]]
file = "a1_hard_b.wav"
root = 33
keys = [21, 40]
vel = [64, 127]
rr = 2
"#;

    #[test]
    fn a_definition_is_read_with_its_defaults() {
        let d = parse(PIANO, Path::new("x/grand_piano")).unwrap();
        assert_eq!((d.id.as_str(), d.name.as_str(), d.family.as_str(), d.kind), ("grand_piano", "Grand piano", "piano", Kind::Pitched));
        assert_eq!((d.programs.clone(), d.words.clone(), d.range), (vec![0, 1], vec!["acoustic".to_string(), "keys".to_string()], (21, 108)));
        assert_eq!((d.licence.as_str(), d.credit.as_str(), d.gain_db, d.loop_crossfade_ms), ("CC0-1.0", "Recorded by nobody", -3.0, 20.0));
        assert_eq!(d.envelope, Envelope { attack_ms: 2.0, decay_ms: 0.0, sustain: 1.0, release_ms: 400.0 });
        assert_eq!(d.zones.len(), 3);
        assert_eq!(d.zones[0], ZoneDef { file: "a1_soft.flac".into(), root: 33.0, keys: (21, 40), vel: (0, 63), rr: 1, tune: 0.0, gain_db: 0.0, loop_frames: None, one_shot: false, choke: 0 });
        assert_eq!(d.zones[1], ZoneDef { file: "a1_hard.flac".into(), root: 33.0, keys: (21, 40), vel: (64, 127), rr: 1, tune: -4.5, gain_db: 1.5, loop_frames: Some((1000, 9000)), one_shot: false, choke: 0 });
        assert_eq!(d.plugin_id(), "builtin:inst:grand_piano");
        // the same text gives the same stamp; another text another
        assert_eq!(d.stamp, parse(PIANO, Path::new("y/grand_piano")).unwrap().stamp);
        assert_ne!(d.stamp, parse(&PIANO.replace("-4.5", "-4"), Path::new("x/grand_piano")).unwrap().stamp);
    }

    #[test]
    fn a_kit_names_its_keys_and_its_hits_are_one_shots() {
        let text = "name = \"Rock kit\"\nfamily = \"drums\"\nkind = \"kit\"\nlicence = \"CC0-1.0\"\n\n[key_names]\n36 = \"Kick\"\n42 = \"Closed hi-hat\"\n46 = \"Open hi-hat\"\n\n[[zones]]\nfile = \"kick.wav\"\nroot = 36\n\n[[zones]]\nfile = \"hat_closed.wav\"\nroot = 42\nchoke = 1\n\n[[zones]]\nfile = \"hat_open.wav\"\nkeys = [46, 46]\nchoke = 1\n";
        let d = parse(text, Path::new("rock_kit")).unwrap();
        assert_eq!(d.kind, Kind::Kit);
        assert_eq!(d.range, (36, 46));
        assert_eq!(d.key_names.get(&42).map(String::as_str), Some("Closed hi-hat"));
        assert!(d.zones.iter().all(|z| z.one_shot));
        assert_eq!(d.zones.iter().map(|z| (z.keys, z.root, z.choke)).collect::<Vec<_>>(), [((36, 36), 36.0, 0), ((42, 42), 42.0, 1), ((46, 46), 46.0, 1)]);
        assert_eq!(d.envelope.release_ms, 50.0);
    }

    #[test]
    fn what_is_wrong_in_a_definition_is_said() {
        let bad = |change: &dyn Fn(&str) -> String, want: &str| {
            let e = parse(&change(PIANO), Path::new("x/grand_piano")).unwrap_err();
            assert!(e.contains(want), "{e}");
        };
        bad(&|t| t.replace("kind = \"pitched\"", "kind = \"synth\""), "use \"pitched\" or \"kit\"");
        bad(&|t| t.replace("family = \"Piano\"\n", ""), "family: a text in quotes is needed");
        bad(&|t| t.replace("vel = [0, 63]", "vel = [70, 63]"), "zone 1 vel: [lowest, highest]");
        bad(&|t| t.replace("file = \"a1_soft.flac\"", "file = \"../a1.flac\""), "inside the instrument's folder");
        bad(&|t| t.replace("file = \"a1_soft.flac\"", "file = \"a1.mp3\""), "a .flac or .wav file");
        bad(&|t| t.replace("rr = 2", "rr = 0"), "zone 3 rr");
        bad(&|t| t.replace("loop = [1000, 9000]", "loop = [9000, 1000]"), "zone 2 loop");
        bad(&|t| t.replace("gain_db = -3", "volume = -3"), "unknown key 'volume'");
        bad(&|t| t.replace("tune = -4.5", "pitch = -4.5"), "zone 2: unknown key 'pitch'");
        bad(&|t| format!("id = \"piano\"\n{t}"), "the folder must have the same name");
        bad(&|t| t.replace("name = \"Grand piano\"", "name = \"Synth\""), "name 'Synth'");
        bad(&|t| format!("{t}\n[key_names]\n36 = \"Kick\"\n"), "only a kit names its keys");
        assert!(parse(PIANO, Path::new("x/Grand Piano")).unwrap_err().contains("id 'Grand Piano'"));
    }

    #[test]
    fn the_measured_sound_is_read_from_the_definition() {
        assert_eq!(parse(PIANO, Path::new("x/grand_piano")).unwrap().sound, None);
        let with = |sound: &str| parse(&PIANO.replace("
[envelope]", &format!("
[sound]
{sound}

[envelope]")), Path::new("x/grand_piano"));
        let f = with("tone = \"warm\"
attack_ms = 12
sustains = false
decay_ms = 900
mean_hz = 812.5
noise = 0.02
low = 21
high = 40
pitch = \"follows\"
off_cents = -3.5").unwrap().sound.unwrap();
        assert_eq!(f, SoundFacts { sounds: true, low: 21, high: 40, attack_ms: 12, sustains: false, tone: "warm".into(), mean_hz: 812.5, decay_ms: 900, noise: 0.02, pitch: "follows".into(), off_cents: -3.5, ..Default::default() });
        // the needed keys alone
        let f = with("tone = \"dark\"
attack_ms = 1
sustains = true
low = 30
high = 31").unwrap().sound.unwrap();
        assert_eq!((f.tone.as_str(), f.attack_ms, f.sustains, f.hold_ms, f.low, f.high, f.pitch.as_str()), ("dark", 1, true, 0, 30, 31, ""));
        // a held note that ends with its recording
        let f = with("tone = \"dark\"
attack_ms = 1
sustains = true
hold_ms = 5940
low = 30
high = 31").unwrap().sound.unwrap();
        assert_eq!((f.sustains, f.hold_ms), (true, 5940));
        for (sound, want) in [
            ("tone = \"loud\"
attack_ms = 1
sustains = true
low = 30
high = 31", "sound tone: one of dark, warm, bright"),
            ("tone = \"dark\"
sustains = true
low = 30
high = 31", "sound attack_ms: a number from 0 to 60000 is needed"),
            ("tone = \"dark\"
attack_ms = 1
low = 30
high = 31", "sound sustains: true or false is needed"),
            ("tone = \"dark\"
attack_ms = 1
sustains = true
low = 40
high = 31", "sound low: not above high"),
            ("tone = \"dark\"
attack_ms = 1.5
sustains = true
low = 30
high = 31", "sound attack_ms: a whole number"),
            ("tone = \"dark\"
attack_ms = 1
sustains = true
low = 30
high = 31
loud = 1", "sound: unknown key 'loud'"),
        ] {
            let e = with(sound).unwrap_err();
            assert!(e.contains(want), "{e}");
        }
    }

    #[test]
    fn a_note_finds_its_zones() {
        let d = parse(PIANO, Path::new("x/grand_piano")).unwrap();
        assert_eq!(d.zones_for(30, 0.2), [0]);
        // both round-robin slots of the hard layer
        assert_eq!(d.zones_for(30, 0.9), [1, 2]);
        // 63.5 of 127 is where the layers meet: only the upper one takes it
        assert_eq!(d.zones_for(30, 0.5), [1, 2]);
        assert_eq!(d.zones_for(30, 0.4999), [0]);
        assert!(d.zones_for(60, 0.5).is_empty());
        // a velocity no layer covers takes the nearest one
        let gap = parse(&PIANO.replace("vel = [0, 63]", "vel = [20, 40]"), Path::new("x/grand_piano")).unwrap();
        assert_eq!(gap.zones_for(30, 0.01), [0]);
        assert_eq!(gap.zones_for(30, 0.45), [1, 2]);
    }
}
