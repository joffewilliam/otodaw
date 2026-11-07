//! The sample library index and its search: the part of `tools/music/daw/library.py` the browser
//! needs. It reads the index file `library.py` writes (`<tools>/cache/library_index.json`) and
//! answers the `find` query syntax with the same samples in the same order and the same scores.
//!
//! Shared by the browser and model-backed commands. The Python names are kept: `parse_cli_query`, `find`,
//! `key_score`, `bpm_score`, `bright_filter`, `resolve_types`.

use regex::Regex;
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

mod model;
pub use model::ModelLibrary;
pub mod index;
pub mod analysis;
pub mod dsp;
pub mod decode;
pub mod names;
pub mod discover;
pub mod catalogue;

/// The sample types, in `library.py`'s order.
pub const TYPES: &[&str] = &[
    "kick", "snare", "clap", "hat_closed", "hat_open", "ride", "crash", "cymbal", "perc", "tom", "808", "sub", "bass", "growl",
    "lead", "pluck", "chord", "pad", "keys", "guitar", "strings", "brass", "choir", "vocal", "vocal_chop", "fx", "riser",
    "downlifter", "impact", "sweep", "noise", "foley", "texture", "drum_loop", "top_loop", "music_loop", "fill",
];

/// Types whose one-shots have a pitch.
const KEY_TYPES: &[&str] = &[
    "808", "sub", "bass", "growl", "lead", "pluck", "chord", "pad", "keys", "guitar", "strings", "brass", "choir", "vocal",
    "vocal_chop", "kick", "tom",
];

/// Loop types that have a key.
const KEYED_LOOP_TYPES: &[&str] = &[
    "music_loop", "bass", "lead", "chord", "pad", "keys", "choir", "pluck", "strings", "brass", "guitar", "vocal", "vocal_chop", "808",
    "sub",
];

const PC_NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

fn type_alias(t: &str) -> Option<&'static [&'static str]> {
    Some(match t {
        "hat" | "hats" | "hihat" => &["hat_closed", "hat_open"],
        "closed_hat" => &["hat_closed"],
        "open_hat" => &["hat_open"],
        "cymbals" => &["cymbal", "crash", "ride"],
        "vox" | "vocals" => &["vocal", "vocal_chop"],
        "voice" => &["vocal"],
        "drums" => &["kick", "snare", "clap", "hat_closed", "hat_open", "ride", "crash", "cymbal", "perc", "tom"],
        "808s" => &["808"],
        "kicks" => &["kick"],
        "snares" => &["snare"],
        "claps" => &["clap"],
        "risers" => &["riser"],
        "impacts" => &["impact"],
        "sweeps" => &["sweep"],
        "fills" => &["fill"],
        "pads" => &["pad"],
        "leads" => &["lead"],
        "plucks" => &["pluck"],
        "chords" => &["chord"],
        "textures" => &["texture"],
        "hits" => &["impact"],
        "drumloop" => &["drum_loop"],
        "toploop" => &["top_loop"],
        "musicloop" => &["music_loop"],
        _ => return None,
    })
}

fn kind_word(w: &str) -> Option<&'static str> {
    Some(match w {
        "loop" | "loops" => "loop",
        "oneshot" | "one_shot" | "oneshots" | "shot" => "one_shot",
        "instrument" | "instruments" => "instrument",
        _ => return None,
    })
}

// ------------------------------------------------------------------------------------ the index

/// One sample (or catalogue instrument) of the index. Only the fields the browser reads.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Record {
    /// The complete original index record, including fields the browser does not interpret.
    #[serde(skip)]
    pub raw: Option<serde_json::Value>,
    pub id: String,
    pub name: String,
    pub pack: String,
    /// `loop`, `one_shot` or `instrument`.
    pub kind: String,
    #[serde(rename = "type", default)]
    pub ty: Option<String>,
    #[serde(default)]
    pub type_source: Option<String>,
    #[serde(default)]
    pub bpm: Option<f64>,
    #[serde(default)]
    pub bars: Option<f64>,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub key_root: Option<String>,
    #[serde(default)]
    pub key_mode: Option<String>,
    #[serde(default)]
    pub key_source: Option<String>,
    #[serde(default)]
    pub root_note: Option<String>,
    #[serde(default)]
    pub root_midi: Option<f64>,
    #[serde(default)]
    pub length_s: Option<f64>,
    #[serde(default)]
    pub peak_db: Option<f64>,
    #[serde(default)]
    pub loudness: Option<f64>,
    #[serde(default)]
    pub centroid_hz: Option<f64>,
    #[serde(default)]
    pub bright_pct: Option<f64>,
    #[serde(default)]
    pub stereo: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default = "yes")]
    pub ai_ok: bool,
    /// Catalogue instruments: what they are for.
    #[serde(default, rename = "use")]
    pub use_: Option<String>,
}

fn yes() -> bool {
    true
}

impl Record {
    pub fn is_instrument(&self) -> bool {
        self.kind == "instrument"
    }
    /// The type, `""` when there is none.
    pub fn type_str(&self) -> &str {
        self.ty.as_deref().unwrap_or("")
    }
    fn has_type_in(&self, list: &[&str]) -> bool {
        self.ty.as_deref().map_or(false, |t| list.contains(&t))
    }
    /// Seconds, 0 for an instrument.
    pub fn len_s(&self) -> f64 {
        self.length_s.unwrap_or(0.0)
    }
}

fn records_only<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Record>, D::Error> {
    struct V;
    impl<'de> Visitor<'de> for V {
        type Value = Vec<Record>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a map of id to sample")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<Self::Value, A::Error> {
            let mut out = Vec::with_capacity(m.size_hint().unwrap_or(0));
            while let Some((_k, raw)) = m.next_entry::<serde::de::IgnoredAny, serde_json::Value>()? {
                let mut record: Record = serde_json::from_value(raw.clone()).map_err(serde::de::Error::custom)?;
                record.raw = Some(raw);
                out.push(record);
            }
            Ok(out)
        }
    }
    d.deserialize_map(V)
}

#[derive(Deserialize)]
struct IndexFile {
    #[serde(default)]
    version: i64,
    #[serde(default)]
    built: String,
    #[serde(deserialize_with = "records_only")]
    samples: Vec<Record>,
}

/// The index file's version this reader understands (`library.py` INDEX_VERSION).
pub const INDEX_VERSION: i64 = 1;

/// Python's `json.dumps` writes `NaN` and `Infinity`, which JSON doesn't have. Take them out
/// (as `null`), outside strings, so the file reads. Returns None when there is nothing to change.
fn without_nan(b: &[u8]) -> Option<Vec<u8>> {
    let has = |needle: &[u8]| b.windows(needle.len()).any(|w| w == needle);
    if !has(b"NaN") && !has(b"Infinity") {
        return None;
    }
    let mut out = Vec::with_capacity(b.len());
    let (mut i, mut in_str, mut esc) = (0, false, false);
    while i < b.len() {
        let c = b[i];
        if in_str {
            out.push(c);
            if esc {
                esc = false;
            } else if c == b'\\' {
                esc = true;
            } else if c == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if c == b'"' {
            in_str = true;
        } else if b[i..].starts_with(b"NaN") {
            out.extend_from_slice(b"null");
            i += 3;
            continue;
        } else if b[i..].starts_with(b"-Infinity") {
            out.extend_from_slice(b"null");
            i += 9;
            continue;
        } else if b[i..].starts_with(b"Infinity") {
            out.extend_from_slice(b"null");
            i += 8;
            continue;
        }
        out.push(c);
        i += 1;
    }
    Some(out)
}

/// The index and what it was read from.
#[derive(Debug, Default)]
pub struct Library {
    pub records: Vec<Record>,
    pub built: String,
    by_id: HashMap<String, usize>,
}

impl Library {
    /// `<tools>/cache/library_index.json`, where `library.py index` writes it.
    pub fn index_path(tools: &Path) -> PathBuf {
        tools.join("cache").join("library_index.json")
    }

    pub fn load(path: &Path) -> Result<Library, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("The sample index {} can't be read: {e}", path.display()))?;
        Library::from_bytes(&bytes).map_err(|e| format!("The sample index {} is broken: {e}", path.display()))
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Library, String> {
        let fixed = without_nan(bytes);
        let b = fixed.as_deref().unwrap_or(bytes);
        let f: IndexFile = serde_json::from_slice(b).map_err(|e| e.to_string())?;
        if f.version != INDEX_VERSION {
            return Err(format!("it is version {}, this app reads version {INDEX_VERSION}", f.version));
        }
        Ok(Library::new(f.samples, f.built))
    }

    pub fn new(records: Vec<Record>, built: String) -> Library {
        let by_id = records.iter().enumerate().map(|(i, r)| (r.id.clone(), i)).collect();
        Library { records, built, by_id }
    }

    pub fn get(&self, id: &str) -> Option<&Record> {
        self.by_id.get(id).map(|&i| &self.records[i])
    }

    /// A library id, or a unique tail of one (`sparky_808_eb`), as the `audition` command reads it.
    pub fn resolve(&self, text: &str) -> Result<Option<&Record>, String> {
        if let Some(r) = self.get(text) {
            return Ok(Some(r));
        }
        let low = text.to_lowercase();
        let tail = format!("/{low}");
        let mut hits: Vec<&Record> = self.records.iter().filter(|r| r.id.to_lowercase().ends_with(&tail)).collect();
        if hits.is_empty() {
            hits = self.records.iter().filter(|r| r.id.to_lowercase().contains(&low)).collect();
        }
        match hits.len() {
            0 => Ok(None),
            1 => Ok(Some(hits[0])),
            n => Err(format!("'{text}' matches {n} library samples; give more of the id")),
        }
    }

    pub fn samples(&self) -> impl Iterator<Item = &Record> {
        self.records.iter().filter(|r| !r.is_instrument())
    }
}

// ----------------------------------------------------------------------------------- the query

/// What `find` takes. `None` and empty mean: no filter. Field names are `library.find`'s.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    /// A type name, an alias (`hat`, `vox`, `drums`) or a comma list.
    pub ty: Option<String>,
    /// `F`, `Fm`, `F minor`.
    pub key: Option<String>,
    /// `120` or `130-150`.
    pub bpm: Option<String>,
    pub length_max: Option<f64>,
    pub length_min: Option<f64>,
    /// `loop`, `one_shot` or `instrument`.
    pub kind: Option<String>,
    pub pack: Option<String>,
    /// `bright`, `dark`, `mid`, `lo-hi` or a minimum in Hz.
    pub bright: Option<String>,
    pub words: Vec<String>,
    /// At most this many hits; None or 0: all of them. (Python's `find` stops at 20 when it
    /// isn't given a limit; callers that want that say 20.)
    pub limit: Option<usize>,
}

fn rx(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).unwrap())
}

/// Python's `float(text)` for text made of digits and dots.
fn py_float(s: &str) -> Result<f64, String> {
    s.parse::<f64>().map_err(|_| format!("could not convert string to float: '{s}'"))
}

/// `library.parse_cli_query`: `['808', 'key=F', 'length<2', 'loop', 'type=choir']` -> a query.
pub fn parse_cli_query(args: &[String]) -> Result<Query, String> {
    static LEN: OnceLock<Regex> = OnceLock::new();
    static OPT: OnceLock<Regex> = OnceLock::new();
    let len_rx = rx(&LEN, r"^(?:length|len)\s*([<>])=?\s*([\d.]+)s?$");
    let opt_rx = rx(&OPT, r"^(\w+)=(.*)$");
    let mut q = Query::default();
    let mut types: Vec<String> = vec![];
    for a in args {
        if let Some(m) = len_rx.captures(a) {
            let v = py_float(&m[2])?;
            if &m[1] == "<" {
                q.length_max = Some(v);
            } else {
                q.length_min = Some(v);
            }
            continue;
        }
        if let Some(m) = opt_rx.captures(a) {
            let k = m[1].to_lowercase();
            let v = m[2].to_string();
            match k.as_str() {
                "type" | "t" => types.push(v),
                "key" => q.key = Some(v),
                "bpm" => q.bpm = Some(v),
                "pack" => q.pack = Some(v),
                "kind" => q.kind = Some(v),
                "bright" => q.bright = Some(v),
                "limit" | "n" => {
                    let n: i64 = v.trim().parse().map_err(|_| format!("invalid literal for int() with base 10: '{v}'"))?;
                    q.limit = Some(n.max(0) as usize);
                }
                "length" | "len" => q.length_max = Some(py_float(v.trim_end_matches('s'))?),
                "words" | "word" => q.words.extend(v.replace(',', " ").split_whitespace().map(String::from)),
                _ => return Err(format!("unknown option '{k}'")),
            }
            continue;
        }
        let low = a.to_lowercase();
        if let (Some(k), None) = (kind_word(&low), &q.kind) {
            q.kind = Some(k.to_string());
        } else if TYPES.contains(&low.replace('-', "_").as_str()) || type_alias(&low).is_some() {
            types.push(low);
        } else {
            q.words.push(a.clone());
        }
    }
    if !types.is_empty() {
        q.ty = Some(types.join(","));
    }
    Ok(q)
}

/// `library.resolve_types`: a type argument as a set of type names; None if empty.
pub fn resolve_types(t: &str) -> Result<Option<Vec<String>>, String> {
    let mut out: Vec<String> = vec![];
    let mut add = |s: &str| {
        if !out.iter().any(|x| x == s) {
            out.push(s.to_string());
        }
    };
    for x in t.split(|c: char| c == ',' || c.is_whitespace()) {
        let x = x.trim().to_lowercase().replace('-', "_").replace(' ', "_");
        if x.is_empty() {
            continue;
        }
        if TYPES.contains(&x.as_str()) {
            add(&x);
        } else if let Some(list) = type_alias(&x) {
            for s in list {
                add(s);
            }
        } else {
            return Err(format!("unknown type '{x}'. Types: {}", TYPES.join(", ")));
        }
    }
    Ok(if out.is_empty() { None } else { Some(out) })
}

const NOTE_PC: [(char, i32); 7] = [('C', 0), ('D', 2), ('E', 4), ('F', 5), ('G', 7), ('A', 9), ('B', 11)];

/// `library.parse_key_query`: `F`, `Fm`, `F#min`, `F minor`, `Bb major` -> (pitch class, mode).
pub fn parse_key_query(k: &str) -> Result<(i32, Option<&'static str>), String> {
    static KEY: OnceLock<Regex> = OnceLock::new();
    let r = rx(&KEY, r"^([A-Ga-g])([#b]?)\s*(m|min(?:or)?|maj(?:or)?|M)?$");
    let s = k.trim();
    let m = r.captures(s).ok_or_else(|| format!("cannot read key '{k}' (examples: F, F#m, Bb major)"))?;
    let letter = m[1].chars().next().unwrap().to_ascii_uppercase();
    let base = NOTE_PC.iter().find(|(c, _)| *c == letter).unwrap().1;
    let acc = match &m[2] {
        "#" => 1,
        "b" => -1,
        _ => 0,
    };
    let pc = (base + acc).rem_euclid(12);
    let mode = m.get(3).map(|x| if x.as_str() == "M" || x.as_str().starts_with("maj") { "major" } else { "minor" });
    Ok((pc, mode))
}

/// `library.parse_bpm_query`: `120` -> 3 % either side, `130-150` -> that range.
pub fn parse_bpm_query(b: &str) -> Result<(f64, f64), String> {
    static RANGE: OnceLock<Regex> = OnceLock::new();
    let r = rx(&RANGE, r"^\s*([\d.]+)\s*-\s*([\d.]+)\s*$");
    if let Some(m) = r.captures(b) {
        return Ok((py_float(&m[1])?, py_float(&m[2])?));
    }
    let v = py_float(b.trim())?;
    Ok((v * 0.97, v * 1.03))
}

fn rel_root(pc: i32, mode: &str) -> i32 {
    if mode == "minor" {
        (pc + 3).rem_euclid(12)
    } else {
        (pc + 9).rem_euclid(12)
    }
}

/// How a sample fits a key: score 0..1 (0: not usable for this key), the semitones that tune a
/// one-shot to the key, and a note. `library.key_score`.
pub fn key_score(rec: &Record, qpc: i32, qmode: Option<&str>) -> (f64, Option<i32>, String) {
    if rec.is_instrument() {
        return (0.35, None, "instrument".into());
    }
    let ty_in_keyed = rec.has_type_in(KEYED_LOOP_TYPES);
    let root = match rec.key_root.as_deref() {
        Some(r) => r,
        None => {
            if rec.kind == "loop" {
                return if ty_in_keyed { (0.0, None, String::new()) } else { (0.3, None, "no key".into()) };
            }
            return if rec.has_type_in(KEY_TYPES) { (0.25, None, "key unknown".into()) } else { (0.3, None, "unpitched".into()) };
        }
    };
    let spc = PC_NAMES.iter().position(|n| *n == root).map(|p| p as i32).unwrap_or(0);
    let smode = rec.key_mode.as_deref();
    let qmodes: Vec<&str> = match qmode {
        Some(m) => vec![m],
        None => vec!["major", "minor"],
    };
    let mut best = 0.0f64;
    let mut note = String::new();
    for qm in qmodes {
        let (s, n): (f64, &str) = if spc == qpc && (smode == Some(qm) || smode.is_none()) {
            if smode.is_some() {
                (1.0, "exact")
            } else {
                (1.0, "same root")
            }
        } else if smode.is_some() && spc == qpc {
            (0.7, "same root, other mode")
        } else if spc == rel_root(qpc, qm) && (smode.is_none() || smode != Some(qm)) {
            if smode.is_some() {
                (0.95, "relative")
            } else {
                (0.8, "relative root")
            }
        } else {
            (0.0, "")
        };
        if s > best {
            best = s;
            note = n.to_string();
        }
    }
    if best > 0.0 {
        return (best, Some(0), note);
    }
    if rec.kind == "one_shot" {
        let shift = (qpc - spc + 6).rem_euclid(12) - 6;
        return ((0.5 - 0.03 * shift.abs() as f64).max(0.1), Some(shift), format!("tune {shift:+}"));
    }
    (0.0, None, String::new())
}

/// How a sample's tempo fits a range: score (0: no fit) and a note. `library.bpm_score`.
pub fn bpm_score(rec: &Record, lo: f64, hi: f64) -> (f64, &'static str) {
    let b = match rec.bpm {
        Some(b) if b != 0.0 => b,
        _ => return (0.0, ""),
    };
    let mid = (lo + hi) / 2.0;
    if lo <= b && b <= hi {
        return (1.0 - 0.1 * (b - mid).abs() / f64::max(1.0, (hi - lo) / 2.0 + 1.0), "");
    }
    if lo <= b * 2.0 && b * 2.0 <= hi {
        return (0.6, "double-time");
    }
    if lo <= b / 2.0 && b / 2.0 <= hi {
        return (0.6, "half-time");
    }
    (0.0, "")
}

/// A parsed `bright` filter, checked once for all samples.
enum Bright {
    Word(String),
    Range(f64, f64),
    Min(f64),
}

fn parse_bright(spec: &str) -> Result<Bright, String> {
    static R: OnceLock<Regex> = OnceLock::new();
    let r = rx(&R, r"^([\d.]+)\s*-\s*([\d.]+)$");
    let s = spec.trim().to_lowercase();
    if s == "bright" || s == "dark" || s == "mid" {
        return Ok(Bright::Word(s));
    }
    if let Some(m) = r.captures(&s) {
        return Ok(Bright::Range(py_float(&m[1])?, py_float(&m[2])?));
    }
    Ok(Bright::Min(py_float(&s)?))
}

/// `library.bright_filter` for a parsed spec.
fn bright_ok(rec: &Record, spec: &Bright) -> bool {
    let c = match rec.centroid_hz {
        Some(c) => c,
        None => return false,
    };
    match spec {
        Bright::Word(w) => match rec.bright_pct {
            None => w == "mid",
            Some(p) => match w.as_str() {
                "bright" => p >= 0.67,
                "dark" => p <= 0.33,
                _ => 0.33 < p && p < 0.67,
            },
        },
        Bright::Range(lo, hi) => *lo <= c && c <= *hi,
        Bright::Min(m) => c >= *m,
    }
}

/// Python's `round(v, 3)`.
fn round3(v: f64) -> f64 {
    format!("{v:.3}").parse().unwrap_or(v)
}

/// One match: the sample, its score and how it fits the asked key and tempo.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub index: usize,
    pub score: f64,
    /// Semitones that tune a one-shot to the asked key.
    pub tune: Option<i32>,
    pub note: String,
}

/// Narrowing that isn't part of `find`'s syntax.
#[derive(Clone, Debug, Default)]
pub struct Scope {
    /// Only ids that start with this (a pack, or a folder of a pack: `pack/folder/`).
    pub id_prefix: Option<String>,
    /// Include libraries marked `ai_ok = false`. `find` leaves them out so the agent doesn't pick
    /// them; the panel shows what the producer has, so its counts match its lists.
    pub restricted: bool,
}

impl Library {
    /// `library.find`: the samples that fit, best match first. Libraries marked `ai_ok = false`
    /// are left out unless `pack` names them.
    pub fn find(&self, q: &Query) -> Result<Vec<Hit>, String> {
        self.find_in(q, &Scope::default())
    }

    pub fn find_in(&self, q: &Query, scope: &Scope) -> Result<Vec<Hit>, String> {
        let types = match q.ty.as_deref() {
            Some(t) => resolve_types(t)?,
            None => None,
        };
        let kind: Option<String> = q.kind.as_ref().filter(|k| !k.is_empty()).map(|k| kind_word(&k.to_lowercase()).map(String::from).unwrap_or_else(|| k.clone()));
        let key = match q.key.as_deref() {
            Some(k) if !k.is_empty() => Some(parse_key_query(k)?),
            _ => None,
        };
        let br = match q.bpm.as_deref() {
            Some(b) if !b.is_empty() => Some(parse_bpm_query(b)?),
            _ => None,
        };
        let bright = match q.bright.as_deref() {
            Some(b) if !b.is_empty() => Some(parse_bright(b)?),
            _ => None,
        };
        let pack = q.pack.as_deref().filter(|p| !p.is_empty()).map(|p| p.to_lowercase());
        let wl: Vec<String> = q.words.iter().map(|w| w.to_lowercase()).collect();
        let mut out: Vec<Hit> = vec![];
        for (index, rec) in self.records.iter().enumerate() {
            if let Some(k) = &kind {
                if &rec.kind != k {
                    continue;
                }
            }
            if let Some(ts) = &types {
                match &rec.ty {
                    Some(t) if ts.contains(t) => {}
                    _ => continue,
                }
            }
            let pack_l = rec.pack.to_lowercase();
            if let Some(p) = &pack {
                if !pack_l.contains(p.as_str()) {
                    continue;
                }
            }
            if !rec.ai_ok && !scope.restricted && !(pack.is_some() && pack_l.contains(pack.as_deref().unwrap_or(""))) {
                continue;
            }
            if let Some(pre) = &scope.id_prefix {
                if !rec.id.starts_with(pre.as_str()) {
                    continue;
                }
            }
            if !rec.is_instrument() {
                let len = rec.len_s();
                if q.length_max.map_or(false, |m| len > m) || q.length_min.map_or(false, |m| len < m) {
                    continue;
                }
                if let Some(b) = &bright {
                    if !bright_ok(rec, b) {
                        continue;
                    }
                }
            } else if q.length_max.is_some() || q.length_min.is_some() || bright.is_some() {
                continue;
            }
            if !wl.is_empty() {
                let hay = format!("{} {} {} {}", rec.tags.join(" "), rec.name.to_lowercase(), rec.id.to_lowercase(), rec.use_.as_deref().unwrap_or("").to_lowercase());
                if !wl.iter().all(|w| hay.contains(w.as_str())) {
                    continue;
                }
            }
            let mut score = 1.0f64;
            let mut tune = None;
            let mut notes: Vec<String> = vec![];
            if rec.is_instrument() {
                score -= 0.6;
            }
            if let Some((qpc, qmode)) = key {
                let (ks, t, kn) = key_score(rec, qpc, qmode);
                if ks <= 0.0 {
                    continue;
                }
                tune = t;
                score += ks * 1.5;
                if !kn.is_empty() {
                    notes.push(kn);
                }
            }
            if let Some((lo, hi)) = br {
                let (bs, bn) = bpm_score(rec, lo, hi);
                if bs <= 0.0 {
                    continue;
                }
                score += bs * 1.5;
                if !bn.is_empty() {
                    notes.push(bn.to_string());
                }
            }
            score += match rec.type_source.as_deref() {
                Some("name") => 0.3,
                Some("folder") => 0.2,
                Some("pack") => 0.1,
                Some("catalogue") => 0.2,
                _ => 0.0,
            };
            if matches!(rec.key_source.as_deref(), Some("name") | Some("folder")) {
                score += 0.1;
            }
            if !wl.is_empty() {
                let n = wl.iter().filter(|w| rec.tags.iter().any(|t| t == *w)).count();
                score += 0.3 * n as f64 / wl.len() as f64;
            }
            if let Some(m) = q.length_max {
                if !rec.is_instrument() {
                    score += 0.2 * (1.0 - f64::min(1.0, rec.len_s() / m));
                }
            }
            out.push(Hit { index, score: round3(score), tune, note: notes.join(", ") });
        }
        out.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal).then_with(|| self.records[a.index].id.cmp(&self.records[b.index].id)));
        if let Some(n) = q.limit.filter(|n| *n > 0) {
            out.truncate(n);
        }
        Ok(out)
    }

    pub fn record(&self, h: &Hit) -> &Record {
        &self.records[h.index]
    }
}

/// What the `find` command does around `library.find` (`commands.c_find`): the song's key when
/// none is given (`key=any` for every key), and a second try without it when nothing fits.
/// Returns the hits, the key used (None: no key filter), and whether the key was dropped.
pub fn find_command(lib: &Library, args: &[String], song_key: Option<&str>, default_limit: usize) -> Result<FindResult, String> {
    find_command_in(lib, args, song_key, default_limit, &Scope::default())
}

/// `find_command` inside a scope (a pack or a folder). `default_limit` 0 means all hits.
pub fn find_command_in(lib: &Library, args: &[String], song_key: Option<&str>, default_limit: usize, scope: &Scope) -> Result<FindResult, String> {
    let mut q = parse_cli_query(args)?;
    let mut defaulted = false;
    if q.key.as_deref().map_or(true, str::is_empty) {
        if let Some(k) = song_key.filter(|k| !k.is_empty()) {
            q.key = Some(k.to_string());
            defaulted = true;
        }
    }
    if matches!(q.key.as_deref(), Some("any") | Some("none") | Some("all")) {
        q.key = None;
    }
    if q.limit.is_none() {
        q.limit = Some(default_limit);
    }
    let mut hits = lib.find_in(&q, scope)?;
    let mut dropped = false;
    if hits.is_empty() && defaulted {
        q.key = None;
        hits = lib.find_in(&q, scope)?;
        dropped = true;
    }
    Ok(FindResult { hits, key: q.key, dropped })
}

/// The result of [`find_command`].
#[derive(Debug)]
pub struct FindResult {
    pub hits: Vec<Hit>,
    /// The key the hits were searched in (None: any key).
    pub key: Option<String>,
    /// The song's key found nothing, so the hits are in other keys.
    pub dropped: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(id: &str, kind: &str, ty: &str) -> Record {
        Record { id: id.into(), name: id.rsplit('/').next().unwrap().into(), pack: id.split('/').next().unwrap().into(), kind: kind.into(), ty: Some(ty.into()), ai_ok: true, ..Default::default() }
    }

    #[test]
    fn nan_tokens_become_null_outside_strings() {
        let t = br#"{"a": NaN, "b": "NaN Infinity", "c": [-Infinity, Infinity, 1]}"#;
        let fixed = without_nan(t).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&fixed).unwrap();
        assert_eq!(v["a"], serde_json::Value::Null);
        assert_eq!(v["b"], "NaN Infinity");
        assert_eq!(v["c"], serde_json::json!([null, null, 1]));
        assert!(without_nan(b"{\"a\": 1}").is_none());
    }

    #[test]
    fn cli_query_reads_the_find_syntax() {
        let a = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let q = parse_cli_query(&a(&["808", "key=F", "length<2", "loop", "type=choir", "dirty", "n=5"])).unwrap();
        assert_eq!(q.ty.as_deref(), Some("808,choir"));
        assert_eq!(q.key.as_deref(), Some("F"));
        assert_eq!(q.length_max, Some(2.0));
        assert_eq!(q.kind.as_deref(), Some("loop"));
        assert_eq!(q.words, ["dirty"]);
        assert_eq!(q.limit, Some(5));
        // a second kind word is a plain word, as in library.py
        let q = parse_cli_query(&a(&["loop", "loops"])).unwrap();
        assert_eq!(q.kind.as_deref(), Some("loop"));
        assert_eq!(q.words, ["loops"]);
        let q = parse_cli_query(&a(&["len>=0.5s", "hats", "words=a,b c"])).unwrap();
        assert_eq!((q.length_min, q.ty.as_deref()), (Some(0.5), Some("hats")));
        assert_eq!(q.words, ["a", "b", "c"]);
        assert_eq!(parse_cli_query(&a(&["colour=red"])).unwrap_err(), "unknown option 'colour'");
        assert!(parse_cli_query(&a(&["length=x"])).is_err());
    }

    #[test]
    fn types_keys_and_tempos_read_like_python() {
        assert_eq!(resolve_types("hat, 808s").unwrap().unwrap(), ["hat_closed", "hat_open", "808"]);
        assert!(resolve_types("nope").unwrap_err().starts_with("unknown type 'nope'. Types: kick"));
        assert_eq!(parse_key_query("F#min").unwrap(), (6, Some("minor")));
        assert_eq!(parse_key_query("Bb major").unwrap(), (10, Some("major")));
        assert_eq!(parse_key_query("bm").unwrap(), (11, Some("minor")));
        assert_eq!(parse_key_query("C").unwrap(), (0, None));
        assert_eq!(parse_key_query("CM").unwrap(), (0, Some("major")));
        assert!(parse_key_query("H").is_err());
        assert_eq!(parse_bpm_query("130-150").unwrap(), (130.0, 150.0));
        let (lo, hi) = parse_bpm_query("100").unwrap();
        assert!((lo - 97.0).abs() < 1e-9 && (hi - 103.0).abs() < 1e-9);
    }

    #[test]
    fn key_scores_follow_the_rules() {
        let mut r = rec("p/x", "one_shot", "bass");
        r.key_root = Some("F".into());
        r.key_mode = Some("minor".into());
        assert_eq!(key_score(&r, 5, Some("minor")), (1.0, Some(0), "exact".into()));
        // relative major of F minor is G# major (pc 8)
        assert_eq!(key_score(&r, 8, Some("major")), (0.95, Some(0), "relative".into()));
        // another key: a one-shot is tuned
        let (s, t, n) = key_score(&r, 7, Some("minor"));
        assert_eq!((t, n.as_str()), (Some(2), "tune +2"));
        assert!((s - 0.44).abs() < 1e-9);
        // a loop in another key doesn't fit
        r.kind = "loop".into();
        assert_eq!(key_score(&r, 7, Some("minor")).0, 0.0);
    }

    #[test]
    fn find_sorts_by_score_then_id_and_leaves_out_restricted_packs() {
        let mut a = rec("p/b_kick", "one_shot", "kick");
        a.type_source = Some("name".into());
        let mut b = rec("p/a_kick", "one_shot", "kick");
        b.type_source = Some("name".into());
        let mut c = rec("q/c_kick", "one_shot", "kick");
        c.ai_ok = false;
        let lib = Library::new(vec![a, b, c], String::new());
        let hits = lib.find(&Query { ty: Some("kick".into()), ..Default::default() }).unwrap();
        let ids: Vec<&str> = hits.iter().map(|h| lib.record(h).id.as_str()).collect();
        assert_eq!(ids, ["p/a_kick", "p/b_kick"]);
        let hits = lib.find(&Query { pack: Some("q".into()), ..Default::default() }).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].score, 1.0);
        // the panel's scope shows them, so its counts match its lists
        let q = Query { ty: Some("kick".into()), ..Default::default() };
        let all = lib.find_in(&q, &Scope { restricted: true, ..Default::default() }).unwrap();
        assert_eq!(all.len(), 3);
        let only_q = lib.find_in(&q, &Scope { id_prefix: Some("q/".into()), restricted: true }).unwrap();
        assert_eq!(only_q.len(), 1);
        assert!(lib.find_in(&q, &Scope { id_prefix: Some("q/".into()), restricted: false }).unwrap().is_empty());
    }

    #[test]
    fn resolve_takes_a_unique_tail() {
        let lib = Library::new(vec![rec("p/x/one", "one_shot", "kick"), rec("p/y/two", "one_shot", "kick"), rec("q/y/two", "one_shot", "kick")], String::new());
        assert_eq!(lib.resolve("p/x/one").unwrap().unwrap().id, "p/x/one");
        assert_eq!(lib.resolve("one").unwrap().unwrap().id, "p/x/one");
        assert!(lib.resolve("two").unwrap_err().contains("matches 2"));
        assert!(lib.resolve("zzz").unwrap().is_none());
    }
}
