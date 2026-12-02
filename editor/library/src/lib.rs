//! The sample library index and its search: the part of `tools/music/daw/library.py` the browser
//! needs. It reads the index file `library.py` writes (`<tools>/cache/library_index.json`) and
//! answers the `find` query syntax with the same samples in the same order and the same scores.
//!
//! Shared by the browser and model-backed commands. The Python names are kept: `parse_cli_query`, `find`,
//! `key_score`, `bpm_score`, `bright_filter`, `resolve_types`, `search`, `read_words`,
//! `describe_level`, `term_level`.

use music_model::spread;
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
    /// Seconds the sound takes to fade after its loudest point.
    #[serde(default)]
    pub tail_s: Option<f64>,
    /// The measurements `find` reads that aren't fields of their own: the attack and the noise.
    #[serde(default, skip_serializing, deserialize_with = "measures")]
    pub m: Measures,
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

/// What `find` reads of a record's `m` (everything `sample_analysis.py` measured).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Measures {
    /// Seconds from the start of the sound to its loudest point.
    pub attack_s: Option<f64>,
    /// 0 for a pure tone, 1 for noise.
    pub flatness: Option<f64>,
}

/// `m` of a record. Anything that isn't a number there counts as not measured, as in
/// `library.measured`.
fn measures<'de, D: Deserializer<'de>>(d: D) -> Result<Measures, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    let num = |k: &str| v.get(k).filter(|x| x.is_number()).and_then(serde_json::Value::as_f64).filter(|x| !x.is_nan());
    Ok(Measures { attack_s: num("attack_s"), flatness: num("flatness") })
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
    /// Words looked for in the tags, name and id. A describing word (`bright`, `punchy`, `long
    /// tail`) is compared with the measurements instead.
    pub words: Vec<String>,
    /// Rows of a page; None or 0: all of them. (Python's `find` stops at 20 when it
    /// isn't given a limit; callers that want that say 20.)
    pub limit: Option<usize>,
    /// Seconds from the start of the sound to its loudest point.
    pub attack_max: Option<f64>,
    pub attack_min: Option<f64>,
    /// Seconds the sound takes to fade.
    pub tail_max: Option<f64>,
    pub tail_min: Option<f64>,
    /// The page, from 1. None: the first.
    pub page: Option<usize>,
}

fn rx(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).unwrap())
}

/// Python's `float(text)` for text made of digits and dots.
fn py_float(s: &str) -> Result<f64, String> {
    s.parse::<f64>().map_err(|_| format!("could not convert string to float: '{s}'"))
}

/// The filter of a query that `length<`, `attack>` and the like set: `most` for the most seconds
/// (`<`), else the least.
fn seconds_filter<'a>(q: &'a mut Query, what: &str, most: bool) -> &'a mut Option<f64> {
    match (what, most) {
        ("attack", true) => &mut q.attack_max,
        ("attack", false) => &mut q.attack_min,
        ("tail", true) => &mut q.tail_max,
        ("tail", false) => &mut q.tail_min,
        (_, true) => &mut q.length_max,
        (_, false) => &mut q.length_min,
    }
}

/// `library.parse_cli_query`: `['808', 'key=F', 'length<2', 'attack<0.02', 'tail>1', 'loop',
/// 'type=choir', 'page=2']` -> a query.
pub fn parse_cli_query(args: &[String]) -> Result<Query, String> {
    static LEN: OnceLock<Regex> = OnceLock::new();
    static OPT: OnceLock<Regex> = OnceLock::new();
    let len_rx = rx(&LEN, r"^(length|len|attack|tail)\s*([<>])=?\s*([\d.]+)s?$");
    let opt_rx = rx(&OPT, r"^(\w+)=(.*)$");
    let mut q = Query::default();
    let mut types: Vec<String> = vec![];
    for a in args {
        if let Some(m) = len_rx.captures(a) {
            let v = py_float(&m[3])?;
            *seconds_filter(&mut q, &m[1], &m[2] == "<") = Some(v);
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
                "page" => {
                    let ok = !v.is_empty() && v.len() <= 9 && v.bytes().all(|b| b.is_ascii_digit());
                    match v.parse::<usize>() {
                        Ok(n) if ok && n >= 1 => q.page = Some(n),
                        _ => return Err(format!("page={v}: use a number from 1")),
                    }
                }
                "length" | "len" | "attack" | "tail" => *seconds_filter(&mut q, &k, true) = Some(py_float(v.trim_end_matches('s'))?),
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

/// `library.parse_key_query`: `F`, `Fm`, `F#min`, `F minor`, `Bb major`, `D dorian` -> (pitch
/// class, mode). Samples are tagged major or minor, so a church mode searches as the one of the
/// two with the same third on the same root: dorian, phrygian, aeolian and locrian as minor,
/// ionian, lydian and mixolydian as major.
pub fn parse_key_query(k: &str) -> Result<(i32, Option<&'static str>), String> {
    static KEY: OnceLock<Regex> = OnceLock::new();
    let r = rx(
        &KEY,
        r"(?i)^([A-G])([#b]?)\s*(m|min(?:or)?|maj(?:or)?|dorian|phrygian|aeolian|locrian|ionian|lydian|mixolydian)?$",
    );
    let s = k.trim();
    let m = r.captures(s).ok_or_else(|| format!("cannot read key '{k}' (examples: F, F#m, Bb major, D dorian)"))?;
    let letter = m[1].chars().next().unwrap().to_ascii_uppercase();
    let base = NOTE_PC.iter().find(|(c, _)| *c == letter).unwrap().1;
    let acc = match &m[2] {
        "#" => 1,
        "b" => -1,
        _ => 0,
    };
    let pc = (base + acc).rem_euclid(12);
    let mode = m.get(3).map(|x| {
        let w = x.as_str();
        let lower = w.to_ascii_lowercase();
        if w == "M" || lower.starts_with("maj") || matches!(lower.as_str(), "ionian" | "lydian" | "mixolydian") {
            "major"
        } else {
            "minor"
        }
    });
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
    /// Leave out the catalogue instruments (`instrument/<name>`). `find` does: `sample` can't
    /// load one, and instruments are found with `instruments <words>`.
    pub no_instruments: bool,
}

/// What a search found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    /// One page of the samples that fit.
    pub hits: Vec<Hit>,
    /// How many fit, on all pages.
    pub total: usize,
    /// The words that fit no sample and were left out.
    pub unused: Vec<String>,
}

// Words that describe a sound, and what each asks of a sample's measurements. Small on purpose:
// only words that say one clear thing about brightness, length, attack, tail or noise.
// `library.py` has the same lists (DESCRIBING, ASK_RULES and the rest).
pub const DESCRIBING: &[(&str, &str)] = &[
    ("bright", "bright"),
    ("brilliant", "bright"),
    ("crisp", "bright"),
    ("dark", "dark"),
    ("dull", "dark"),
    ("muffled", "dark"),
    ("warm", "warm"),
    ("mellow", "warm"),
    ("round", "warm"),
    ("short", "short"),
    ("staccato", "short"),
    ("long", "long"),
    ("punchy", "punchy"),
    ("snappy", "punchy"),
    ("sharp", "punchy"),
    ("hard", "punchy"),
    ("soft", "soft"),
    ("gentle", "soft"),
    ("tight", "tight"),
    ("noisy", "noisy"),
    ("airy", "noisy"),
    ("breathy", "noisy"),
    ("clean", "clean"),
    ("pure", "clean"),
];
/// Two words that describe together: "slow attack", "long tail", "short release".
pub const SLOW_WORDS: &[&str] = &["slow", "long", "soft", "gentle"];
pub const FAST_WORDS: &[&str] = &["fast", "quick", "short", "sharp", "hard"];
pub const TAIL_WORDS: &[&str] = &["tail", "decay", "release", "fade"];
/// What each asks: the measurement, whether it is a least (`true`) or a most, the value from
/// which a sample fits and the value from which it partly fits. `bright_pct` is the place of the
/// sample's brightness among the samples of its type (0 darkest, 1 brightest); the rest are
/// seconds but `flatness` (0 a pure tone, 1 noise).
pub const ASK_RULES: &[(&str, &str, bool, f64, f64)] = &[
    ("bright", "bright_pct", true, 0.67, 0.5),
    ("dark", "bright_pct", false, 0.33, 0.5),
    ("warm", "bright_pct", false, 0.5, 0.67),
    ("short", "length_s", false, 0.3, 0.8),
    ("long", "length_s", true, 4.0, 2.0),
    ("punchy", "attack_s", false, 0.03, 0.08),
    ("soft", "attack_s", true, 0.3, 0.1),
    ("tight", "tail_s", false, 0.15, 0.3),
    ("long_tail", "tail_s", true, 2.0, 1.0),
    ("noisy", "flatness", true, 0.3, 0.1),
    ("clean", "flatness", false, 0.01, 0.05),
];
/// A type read from the file name is a little surer than one from a folder, the pack or a guess.
pub const TYPE_SOURCE_BONUS: &[(&str, f64)] = &[("name", 0.03), ("folder", 0.02), ("pack", 0.01), ("catalogue", 0.02)];
/// When a key is asked: a key written in the name is surer than a measured one.
pub const KEY_FROM_NAME_BONUS: f64 = 0.02;
/// When a type is asked and nothing in the search is about length: a sample far longer than is
/// usual for its type fits less. Over `LONG_TIMES` the middle length of the samples of its type
/// and kind it loses `LONG_LESS`, over `FAR_TIMES` it loses `FAR_LESS`. A type and kind with fewer
/// than `USUAL_LENGTH_MIN` samples is not judged.
pub const LONG_TIMES: f64 = 6.0;
pub const FAR_TIMES: f64 = 12.0;
pub const LONG_LESS: f64 = 0.15;
pub const FAR_LESS: f64 = 0.45;
pub const USUAL_LENGTH_MIN: usize = 5;

/// `library.singular`: `claps` -> `clap`, `808s` -> `808`, `basses` -> `bass`; `bass` and short
/// words stay.
fn singular(w: &str) -> &str {
    let n = w.chars().count();
    if n > 4 && ["sses", "shes", "ches", "xes"].iter().any(|e| w.ends_with(e)) {
        return &w[..w.len() - 2];
    }
    if n > 3 && w.ends_with('s') && !w.ends_with("ss") {
        return &w[..w.len() - 1];
    }
    w
}

/// `library.typed_types`: the words of a type argument as they were typed, each without its
/// plural ending: `claps, open-hat` -> clap, open, hat.
fn typed_types(t: &str) -> Vec<String> {
    t.to_lowercase().split(|c: char| c == ',' || c == '_' || c == '-' || c.is_whitespace()).filter(|p| !p.is_empty()).map(|p| singular(p).to_string()).collect()
}

/// `library.named_for_type`: the sample's own id or name says the type that was asked: one of its
/// words is a type word of the search, or a word of the sample's own type. A clap that is only
/// called `snap` got its type from another word, so it doesn't. Words are runs of letters or of
/// digits (`Kick01` is `kick` and `01`), each without its plural ending.
fn named_for_type(rec: &Record, typed: &[String]) -> bool {
    let text = format!("{} {}", rec.id.to_lowercase(), rec.name.to_lowercase());
    let mut words: Vec<&str> = vec![];
    let mut start = 0;
    let mut run = 0u8; // 0 none, 1 letters, 2 digits
    for (i, c) in text.char_indices() {
        let now = if c.is_ascii_lowercase() {
            1
        } else if c.is_ascii_digit() {
            2
        } else {
            0
        };
        if now != run {
            if run != 0 {
                words.push(singular(&text[start..i]));
            }
            start = i;
            run = now;
        }
    }
    if run != 0 {
        words.push(singular(&text[start..]));
    }
    typed.iter().any(|w| words.contains(&w.as_str())) || rec.type_str().split('_').any(|p| !p.is_empty() && words.contains(&singular(p)))
}

/// `library.length_level`: 0 a usual length for its type, 1 long, 2 far too long. `usual` is the
/// middle length of the samples of each type and kind.
fn length_level(rec: &Record, usual: &HashMap<(&str, &str), f64>) -> u8 {
    match usual.get(&(rec.type_str(), rec.kind.as_str())) {
        Some(&med) if med > 0.0 => {
            let len = rec.len_s();
            if len > FAR_TIMES * med {
                2
            } else if len > LONG_TIMES * med {
                1
            } else {
                0
            }
        }
        _ => 0,
    }
}

/// One search word, or two that describe together.
#[derive(Clone, Debug, PartialEq)]
enum Term {
    /// Looked for in names and tags.
    Name(String),
    /// Compared with the measurements. `word` is the describing word itself, None for two words
    /// that describe together.
    Ask { text: String, ask: &'static str, word: Option<String> },
}

impl Term {
    fn text(&self) -> &str {
        match self {
            Term::Name(w) => w,
            Term::Ask { text, .. } => text,
        }
    }
}

/// `library.read_words`: the search words, in order, as terms.
fn read_words(words: &[String]) -> Vec<Term> {
    let mut terms = vec![];
    let mut i = 0;
    while i < words.len() {
        let w = words[i].as_str();
        let next = words.get(i + 1).map(String::as_str);
        let slow = SLOW_WORDS.contains(&w);
        let fast = FAST_WORDS.contains(&w);
        let pair = match next {
            Some("attack") if slow => Some("soft"),
            Some("attack") if fast => Some("punchy"),
            Some(n) if TAIL_WORDS.contains(&n) && slow => Some("long_tail"),
            Some(n) if TAIL_WORDS.contains(&n) && fast => Some("tight"),
            _ => None,
        };
        if let (Some(ask), Some(n)) = (pair, next) {
            terms.push(Term::Ask { text: format!("{w} {n}"), ask, word: None });
            i += 2;
            continue;
        }
        terms.push(match DESCRIBING.iter().find(|(d, _)| *d == w) {
            Some((_, ask)) => Term::Ask { text: w.to_string(), ask, word: Some(w.to_string()) },
            None => Term::Name(w.to_string()),
        });
        i += 1;
    }
    terms
}

/// `library.measured`: one measurement of a record, None when it has none.
fn measured(rec: &Record, field: &str) -> Option<f64> {
    match field {
        "attack_s" => rec.m.attack_s,
        "flatness" => rec.m.flatness,
        "bright_pct" => rec.bright_pct,
        "length_s" => rec.length_s,
        "tail_s" => rec.tail_s,
        "centroid_hz" => rec.centroid_hz,
        _ => None,
    }
}

/// `library.describe_level`: how a sample's measurements fit what a describing word asks: 1 they
/// do, 0.5 partly, 0 they don't. None when the sample has no such measurement.
fn describe_level(rec: &Record, ask: &str) -> Option<f64> {
    let &(_, field, least, full, part) = ASK_RULES.iter().find(|r| r.0 == ask)?;
    let v = measured(rec, field)?;
    Some(if least {
        if v >= full {
            1.0
        } else if v >= part {
            0.5
        } else {
            0.0
        }
    } else if v <= full {
        1.0
    } else if v <= part {
        0.5
    } else {
        0.0
    })
}

/// A measurement is inside the asked range. A sample with no measurement is outside any.
fn in_range(v: Option<f64>, lo: Option<f64>, hi: Option<f64>) -> bool {
    if lo.is_none() && hi.is_none() {
        return true;
    }
    v.map_or(false, |v| lo.map_or(true, |lo| v >= lo) && hi.map_or(true, |hi| v <= hi))
}

/// `library.term_level`: how a record fits one search term, 0 to 1. A name word is in the names
/// or it isn't. A describing word is read from the measurement; the word in the sample's own tags
/// counts for half when the measurement says no, and fully when there is no measurement.
fn term_level(rec: &Record, hay: &str, term: &Term) -> f64 {
    match term {
        Term::Name(w) => {
            if hay.contains(w.as_str()) {
                1.0
            } else {
                0.0
            }
        }
        Term::Ask { ask, word, .. } => {
            let named = word.as_ref().map_or(false, |w| rec.tags.iter().any(|t| t == w));
            match describe_level(rec, ask) {
                None if named => 1.0,
                None => 0.0,
                Some(lv) if lv == 0.0 && named => 0.5,
                Some(lv) => lv,
            }
        }
    }
}

impl Library {
    /// `library.find`: one page of the samples that fit, best fit first. Libraries marked
    /// `ai_ok = false` are left out unless `pack` names them.
    pub fn find(&self, q: &Query) -> Result<Vec<Hit>, String> {
        self.find_in(q, &Scope::default())
    }

    pub fn find_in(&self, q: &Query, scope: &Scope) -> Result<Vec<Hit>, String> {
        Ok(self.search_in(q, scope)?.hits)
    }

    /// `library.search`: one page of the samples that fit, how many fit, and the words left out.
    pub fn search(&self, q: &Query) -> Result<Found, String> {
        self.search_in(q, &Scope::default())
    }

    /// Hits with the same score, in the order to show them: the packs take turns, and so do dark
    /// and bright, short and long samples (`library.spread_rows`).
    fn spread(&self, run: &[Hit]) -> Vec<Hit> {
        if run.len() < 3 {
            return run.to_vec();
        }
        let of = |field: &str| spread::thirds(&run.iter().map(|h| measured(&self.records[h.index], field)).collect::<Vec<_>>());
        let (hz, ln) = (of("centroid_hz"), of("length_s"));
        let items: Vec<spread::Item> = run
            .iter()
            .enumerate()
            .map(|(i, h)| {
                let r = &self.records[h.index];
                spread::Item { group: r.pack.clone(), place: spread::place_of(hz[i], ln[i]), id: r.id.clone() }
            })
            .collect();
        spread::order(&items, 9).into_iter().map(|i| run[i].clone()).collect()
    }

    /// The order: the best fit first (key, tempo, the described sound, words that are tags). When
    /// a type is asked, a sample whose own name says the type fits better than one that got the
    /// type from another word, and a sample far longer than is usual for its type fits less (not
    /// when the search has a length filter or a length word). Hits that fit equally are spread, so
    /// the first rows show the range of what fits. The same search always gives the same order.
    pub fn search_in(&self, q: &Query, scope: &Scope) -> Result<Found, String> {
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
        let terms = read_words(&wl);
        let measured_filter = q.length_max.is_some() || q.length_min.is_some() || bright.is_some() || q.attack_max.is_some() || q.attack_min.is_some() || q.tail_max.is_some() || q.tail_min.is_some();
        // the type words as typed, and the usual length of each asked type and kind
        let typed: Vec<String> = if types.is_some() { typed_types(q.ty.as_deref().unwrap_or("")) } else { vec![] };
        let about_length = q.length_max.is_some()
            || q.length_min.is_some()
            || terms.iter().any(|t| matches!(t, Term::Ask { ask, .. } if ASK_RULES.iter().any(|r| r.0 == *ask && r.1 == "length_s")));
        let mut usual: HashMap<(&str, &str), f64> = HashMap::new();
        if let (Some(ts), false) = (&types, about_length) {
            let mut by: HashMap<(&str, &str), Vec<f64>> = HashMap::new();
            for rec in &self.records {
                if !rec.is_instrument() && rec.ty.as_ref().map_or(false, |t| ts.contains(t)) {
                    by.entry((rec.type_str(), rec.kind.as_str())).or_default().push(rec.len_s());
                }
            }
            for (k, mut v) in by {
                let n = v.len();
                if n >= USUAL_LENGTH_MIN {
                    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                    usual.insert(k, if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 });
                }
            }
        }
        // the records the filters leave, each with the text its name words are looked for in
        let mut base: Vec<(usize, String)> = vec![];
        for (index, rec) in self.records.iter().enumerate() {
            if scope.no_instruments && rec.is_instrument() {
                continue;
            }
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
                if !(in_range(rec.m.attack_s, q.attack_min, q.attack_max) && in_range(rec.tail_s, q.tail_min, q.tail_max)) {
                    continue;
                }
            } else if measured_filter {
                continue;
            }
            let hay = if terms.is_empty() {
                String::new()
            } else {
                format!("{} {} {} {}", rec.tags.join(" "), rec.name.to_lowercase(), rec.id.to_lowercase(), rec.use_.as_deref().unwrap_or("").to_lowercase())
            };
            base.push((index, hay));
        }
        // a word that fits no sample is left out and reported
        let fits_any: Vec<bool> = terms.iter().map(|t| base.iter().any(|(i, hay)| term_level(&self.records[*i], hay, t) > 0.0)).collect();
        let used: Vec<&Term> = terms.iter().zip(&fits_any).filter(|(_, f)| **f).map(|(t, _)| t).collect();
        let unused: Vec<String> = terms.iter().zip(&fits_any).filter(|(_, f)| !**f).map(|(t, _)| t.text().to_string()).collect();
        if !unused.is_empty() && used.is_empty() && types.is_none() {
            return Ok(Found { hits: vec![], total: 0, unused });
        }
        let names: Vec<&str> = used.iter().filter(|t| matches!(t, Term::Name(_))).map(|t| t.text()).collect();
        let mut out: Vec<Hit> = vec![];
        for (index, hay) in &base {
            let (index, rec) = (*index, &self.records[*index]);
            // how well it fits each describing word; every word must fit at least partly
            let mut levels: Vec<f64> = vec![];
            let mut fits = true;
            for t in &used {
                let lv = term_level(rec, hay, t);
                if lv <= 0.0 {
                    fits = false;
                    break;
                }
                if matches!(t, Term::Ask { .. }) {
                    levels.push(lv);
                }
            }
            if !fits {
                continue;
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
            score += rec.type_source.as_deref().and_then(|s| TYPE_SOURCE_BONUS.iter().find(|b| b.0 == s)).map_or(0.0, |b| b.1);
            if key.is_some() && matches!(rec.key_source.as_deref(), Some("name") | Some("folder")) {
                score += KEY_FROM_NAME_BONUS;
            }
            // the words that are its tags, and the asked type when its own name says it
            let n_named = names.len() + usize::from(types.is_some());
            if n_named > 0 {
                let mut n = names.iter().filter(|w| rec.tags.iter().any(|t| t == *w)).count();
                if types.is_some() && named_for_type(rec, &typed) {
                    n += 1;
                }
                score += 0.3 * n as f64 / n_named as f64;
            }
            if !levels.is_empty() {
                score += 0.3 * levels.iter().sum::<f64>() / levels.len() as f64;
            }
            match length_level(rec, &usual) {
                2 => score -= FAR_LESS,
                1 => score -= LONG_LESS,
                _ => {}
            }
            out.push(Hit { index, score: round3(score), tune, note: notes.join(", ") });
        }
        out.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal).then_with(|| self.records[a.index].id.cmp(&self.records[b.index].id)));
        // hits that fit equally are spread
        let mut hits: Vec<Hit> = Vec::with_capacity(out.len());
        let mut i = 0;
        while i < out.len() {
            let mut j = i;
            while j < out.len() && out[j].score == out[i].score {
                j += 1;
            }
            hits.extend(self.spread(&out[i..j]));
            i = j;
        }
        let total = hits.len();
        if let Some(n) = q.limit.filter(|n| *n > 0) {
            let page = q.page.unwrap_or(1).max(1);
            let start = (page - 1).saturating_mul(n).min(total);
            let end = page.saturating_mul(n).min(total);
            hits = hits[start..end].to_vec();
        }
        Ok(Found { hits, total, unused })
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
    let mut found = lib.search_in(&q, scope)?;
    let mut dropped = false;
    if found.total == 0 && defaulted {
        q.key = None;
        found = lib.search_in(&q, scope)?;
        dropped = true;
    }
    Ok(FindResult { hits: found.hits, key: q.key, dropped, total: found.total, unused: found.unused })
}

/// The result of [`find_command`].
#[derive(Debug)]
pub struct FindResult {
    /// One page of the samples that fit.
    pub hits: Vec<Hit>,
    /// The key the hits were searched in (None: any key).
    pub key: Option<String>,
    /// The song's key found nothing, so the hits are in other keys.
    pub dropped: bool,
    /// How many samples fit, on all pages.
    pub total: usize,
    /// The words that fit no sample and were left out.
    pub unused: Vec<String>,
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
        // attack and tail read like length; page is a number from 1
        let q = parse_cli_query(&a(&["attack<0.02", "tail>=1.5s", "page=3"])).unwrap();
        assert_eq!((q.attack_max, q.attack_min, q.tail_min, q.tail_max, q.page), (Some(0.02), None, Some(1.5), None, Some(3)));
        let q = parse_cli_query(&a(&["attack>0.1", "tail=0.3", "attack=0.5s"])).unwrap();
        assert_eq!((q.attack_min, q.attack_max, q.tail_max, q.length_max), (Some(0.1), Some(0.5), Some(0.3), None));
        for bad in ["page=0", "page=two", "page=-1", "page=", "page=1.5"] {
            assert_eq!(parse_cli_query(&a(&[bad])).unwrap_err(), format!("{bad}: use a number from 1"));
        }
    }

    /// A one-shot with measurements: the brightness in Hz and as its place among its type, the
    /// length, the attack and the tail in seconds.
    fn shot(id: &str, ty: &str, hz: f64, bright_pct: f64, length: f64, attack: f64, tail: f64) -> Record {
        let mut r = rec(id, "one_shot", ty);
        r.type_source = Some("name".into());
        r.centroid_hz = Some(hz);
        r.bright_pct = Some(bright_pct);
        r.length_s = Some(length);
        r.tail_s = Some(tail);
        r.m = Measures { attack_s: Some(attack), flatness: Some(0.2) };
        r
    }

    fn args(text: &str) -> Vec<String> {
        text.split_whitespace().map(String::from).collect()
    }

    fn ids_of(lib: &Library, text: &str) -> Vec<String> {
        let q = parse_cli_query(&args(text)).unwrap();
        lib.find(&q).unwrap().iter().map(|h| lib.record(h).id.clone()).collect()
    }

    /// Thirty claps that fit `clap` equally: twenty in `a_pack`, eight in `b_pack`, two in
    /// `c_pack`. In each pack they run from dark and short to bright and long.
    fn claps() -> Library {
        let mut recs = vec![];
        for (pack, n) in [("a_pack", 20usize), ("b_pack", 8), ("c_pack", 2)] {
            for i in 0..n {
                let part = i as f64 / n as f64;
                recs.push(shot(&format!("{pack}/clap_{i:02}"), "clap", 1000.0 + 8000.0 * part, part, 0.1 + part, 0.01, 0.1));
            }
        }
        Library::new(recs, String::new())
    }

    #[test]
    fn samples_that_fit_equally_come_from_every_pack_and_sound_different() {
        let lib = claps();
        let got = ids_of(&lib, "clap n=9");
        // the packs take turns, the biggest first, until the small ones run out
        let packs: Vec<&str> = got.iter().map(|id| id.split('/').next().unwrap()).collect();
        assert_eq!(packs, ["a_pack", "b_pack", "c_pack", "a_pack", "b_pack", "c_pack", "a_pack", "b_pack", "a_pack"]);
        // not the first names of the alphabet: the four of a_pack go from dark to bright
        let a: Vec<&str> = got.iter().filter(|id| id.starts_with("a_pack")).map(String::as_str).collect();
        assert_eq!(a, ["a_pack/clap_00", "a_pack/clap_06", "a_pack/clap_13", "a_pack/clap_01"]);
        // the same search gives the same order, whatever order the index lists the samples in
        assert_eq!(ids_of(&lib, "clap n=9"), got);
        let mut backwards = lib.records.clone();
        backwards.reverse();
        assert_eq!(ids_of(&Library::new(backwards, String::new()), "clap n=9"), got);
    }

    #[test]
    fn a_search_says_how_many_fit_and_gives_the_next_rows() {
        let lib = claps();
        let q = |text: &str| lib.search(&parse_cli_query(&args(text)).unwrap()).unwrap();
        let all: Vec<usize> = q("clap n=0").hits.iter().map(|h| h.index).collect();
        assert_eq!(all.len(), 30);
        let page = |text: &str| q(text).hits.iter().map(|h| h.index).collect::<Vec<_>>();
        assert_eq!((q("clap n=10").total, page("clap n=10")), (30, all[..10].to_vec()));
        assert_eq!((q("clap n=10 page=2").total, page("clap n=10 page=2")), (30, all[10..20].to_vec()));
        assert_eq!(page("clap n=7 page=5"), all[28..].to_vec());
        // a page after the last has no rows and still says how many fit
        let past = q("clap n=10 page=4");
        assert_eq!((past.total, past.hits.len()), (30, 0));
        // with every row asked for, there is one page
        assert_eq!(page("clap n=0 page=3"), all);
    }

    #[test]
    fn a_describing_word_is_read_from_the_measurements() {
        let mut dark_named_bright = shot("p/bright_clap", "clap", 900.0, 0.05, 0.4, 0.01, 0.1);
        dark_named_bright.tags = vec!["bright".into()];
        let mut unmeasured_named_bright = rec("p/old_bright_clap", "one_shot", "clap");
        unmeasured_named_bright.type_source = Some("name".into());
        unmeasured_named_bright.tags = vec!["bright".into()];
        let lib = Library::new(
            vec![
                dark_named_bright,
                unmeasured_named_bright,
                shot("p/clap_dark", "clap", 800.0, 0.1, 0.4, 0.01, 0.1),
                shot("p/clap_mid", "clap", 4000.0, 0.55, 0.4, 0.01, 0.1),
                shot("q/clap_top", "clap", 9000.0, 0.9, 0.4, 0.2, 2.5),
            ],
            String::new(),
        );
        // the sample that measures bright leads; the dark one called "bright" comes after the
        // samples that measure bright or have only the name; the dark one without the name is out
        let q = parse_cli_query(&args("bright clap")).unwrap();
        let hits = lib.find(&q).unwrap();
        let got: Vec<(&str, f64)> = hits.iter().map(|h| (lib.record(h).id.as_str(), h.score)).collect();
        assert_eq!(got, [("p/old_bright_clap", 1.63), ("q/clap_top", 1.63), ("p/bright_clap", 1.48), ("p/clap_mid", 1.48)]);
        // the same samples, described another way, come in another order
        assert_eq!(ids_of(&lib, "dark clap")[..2], ["p/bright_clap", "p/clap_dark"]);
        assert_eq!(ids_of(&lib, "punchy clap").len(), 3);
        assert_eq!(ids_of(&lib, "soft clap"), ["q/clap_top"]);
        assert_eq!(ids_of(&lib, "slow attack clap"), ["q/clap_top"]);
        assert_eq!(ids_of(&lib, "clap long tail"), ["q/clap_top"]);
        assert_eq!(ids_of(&lib, "short decay clap").len(), 3);
        // a sample with no measurement doesn't fit a describing word it isn't called
        assert!(!ids_of(&lib, "tight clap").contains(&"p/old_bright_clap".to_string()));
    }

    /// `find` (the command model's library, `model.rs`) leaves the catalogue instruments out:
    /// `sample` can't load one. The sample browser's search still has them.
    #[test]
    fn find_leaves_the_catalogue_instruments_out() {
        use music_model::py::PyVal;
        use music_model::seams::Library as _;
        let lib = Library::new(
            vec![shot("p/fast", "kick", 500.0, 0.5, 0.3, 0.005, 0.1), Record { kind: "instrument".into(), ..rec("instrument/kick", "instrument", "kick") }, Record { kind: "instrument".into(), ..rec("instrument/organ", "instrument", "keys") }],
            String::new(),
        );
        assert_eq!(ids_of(&lib, "kick"), ["p/fast", "instrument/kick"]);
        let mut model = crate::model::ModelLibrary(lib);
        let ids = |m: &mut crate::model::ModelLibrary, words: &str| -> (Vec<String>, usize) {
            let q = m.parse_query(&args(words)).unwrap();
            let f = m.search(&q).unwrap();
            (f.rows.iter().map(|r| r.get("id").map(PyVal::str).unwrap_or_default()).collect(), f.total)
        };
        assert_eq!(ids(&mut model, "kick"), (vec!["p/fast".to_string()], 1));
        assert_eq!(ids(&mut model, "organ"), (vec![], 0));
    }

    #[test]
    fn attack_and_tail_filter_and_a_sample_without_the_measurement_is_left_out() {
        let lib = Library::new(
            vec![
                shot("p/fast", "kick", 500.0, 0.5, 0.3, 0.005, 0.1),
                shot("p/slow", "kick", 500.0, 0.5, 0.3, 0.2, 1.5),
                rec("p/unmeasured", "one_shot", "kick"),
                Record { kind: "instrument".into(), ..rec("instrument/kick", "instrument", "kick") },
            ],
            String::new(),
        );
        assert_eq!(ids_of(&lib, "kick").len(), 4);
        assert_eq!(ids_of(&lib, "kick attack<0.02"), ["p/fast"]);
        assert_eq!(ids_of(&lib, "kick attack>0.1"), ["p/slow"]);
        assert_eq!(ids_of(&lib, "kick tail>1"), ["p/slow"]);
        assert_eq!(ids_of(&lib, "kick tail<0.5 attack<0.1"), ["p/fast"]);
        assert!(ids_of(&lib, "kick tail>1 attack<0.1").is_empty());
    }

    #[test]
    fn a_word_that_fits_no_sample_is_left_out_and_named() {
        let lib = claps();
        let q = |text: &str| lib.search(&parse_cli_query(&args(text)).unwrap()).unwrap();
        let found = q("glassy clap");
        assert_eq!((found.total, found.unused), (30, vec!["glassy".to_string()]));
        // two words that describe together are named together
        assert_eq!(q("clap slow attack").unused, ["slow attack"]);
        // words that fit are used: only the word that fits nothing is named
        let found = q("clap_03 wibble");
        assert_eq!((found.total, found.unused), (2, vec!["wibble".to_string()]));
        // with nothing else to go on, nothing is found
        let found = q("wibble");
        assert_eq!((found.total, found.hits.len(), found.unused), (0, 0, vec!["wibble".to_string()]));
        // the find command gives both to its caller
        let r = find_command(&lib, &args("glassy clap"), None, 10).unwrap();
        assert_eq!((r.hits.len(), r.total, r.unused), (10, 30, vec!["glassy".to_string()]));
    }

    #[test]
    fn how_the_type_and_the_key_were_read_count_for_little() {
        // a type read from the pack name, against one read from the file name: 0.02 apart
        let mut by_pack = shot("p/a", "clap", 4000.0, 0.5, 0.4, 0.01, 0.1);
        by_pack.type_source = Some("pack".into());
        let by_name = shot("p/b", "clap", 4000.0, 0.5, 0.4, 0.01, 0.1);
        // a key from the name counts only when a key is asked for
        let mut keyed = shot("p/c", "clap", 4000.0, 0.5, 0.4, 0.01, 0.1);
        keyed.key_source = Some("name".into());
        keyed.key_root = Some("F".into());
        let lib = Library::new(vec![by_pack, by_name, keyed], String::new());
        let scores = |text: &str| -> Vec<f64> {
            let q = parse_cli_query(&args(text)).unwrap();
            let mut s: Vec<(String, f64)> = lib.find(&q).unwrap().iter().map(|h| (lib.record(h).id.clone(), h.score)).collect();
            s.sort_by(|a, b| a.0.cmp(&b.0));
            s.into_iter().map(|x| x.1).collect()
        };
        assert_eq!(scores("clap"), [1.01, 1.03, 1.03]);
        assert_eq!(scores("clap key=F"), [1.46, 1.48, 2.55]);
        // a describing word outweighs how the type was read
        let mut bright_by_pack = shot("p/d", "clap", 9000.0, 0.9, 0.4, 0.01, 0.1);
        bright_by_pack.type_source = Some("pack".into());
        let lib = Library::new(vec![bright_by_pack, shot("p/e", "clap", 4000.0, 0.55, 0.4, 0.01, 0.1)], String::new());
        assert_eq!(ids_of(&lib, "bright clap"), ["p/d", "p/e"]);
    }

    /// A one-shot of a length, its type read from the name.
    fn of_length(id: &str, ty: &str, length: f64) -> Record {
        shot(id, ty, 4000.0, 0.5, length, 0.01, 0.1)
    }

    fn scores_of(lib: &Library, text: &str) -> Vec<(String, f64)> {
        let mut q = parse_cli_query(&args(text)).unwrap();
        q.limit = Some(0);
        let mut s: Vec<(String, f64)> = lib.find(&q).unwrap().iter().map(|h| (lib.record(h).id.clone(), h.score)).collect();
        s.sort_by(|a, b| a.0.cmp(&b.0));
        s
    }

    fn pairs(want: &[(&str, f64)]) -> Vec<(String, f64)> {
        let mut s: Vec<(String, f64)> = want.iter().map(|(id, score)| (id.to_string(), *score)).collect();
        s.sort_by(|a, b| a.0.cmp(&b.0));
        s
    }

    #[test]
    fn a_sample_named_for_the_asked_type_fits_better() {
        let lib = Library::new(
            vec![
                of_length("kit/clap_a", "clap", 0.5),
                of_length("kit/Claps03", "clap", 0.5),
                of_length("kit/snap_a", "clap", 0.5),
                of_length("foley/umbrella_fold_snap", "clap", 0.5),
                of_length("kit/hat01", "hat_closed", 0.5),
                of_length("kit/hh_tight", "hat_closed", 0.5),
                of_length("kit/kick_1", "kick", 0.5),
                of_length("kit/bd_1", "kick", 0.5),
                of_length("ui/keypad_press", "pad", 0.5),
                of_length("synth/warm_pad", "pad", 0.5),
                of_length("basses/reese", "bass", 0.5),
            ],
            String::new(),
        );
        // the clap called clap comes before the clap that is only called snap
        let claps = [("kit/clap_a", 1.33), ("kit/Claps03", 1.33), ("kit/snap_a", 1.03), ("foley/umbrella_fold_snap", 1.03)];
        assert_eq!(scores_of(&lib, "clap"), pairs(&claps));
        assert_eq!(ids_of(&lib, "clap")[2..], ["foley/umbrella_fold_snap", "kit/snap_a"]);
        assert_eq!(scores_of(&lib, "claps"), pairs(&claps));
        // an alias: the word that was typed counts, and so does a word of the sample's own type
        let hats = [("kit/hat01", 1.33), ("kit/hh_tight", 1.03)];
        assert_eq!(scores_of(&lib, "hats"), pairs(&hats));
        let drums: Vec<(&str, f64)> = claps.iter().chain(&hats).chain(&[("kit/kick_1", 1.33), ("kit/bd_1", 1.03)]).copied().collect();
        assert_eq!(scores_of(&lib, "drums"), pairs(&drums));
        // a whole word, not a part of one; a folder name counts
        assert_eq!(scores_of(&lib, "pad"), pairs(&[("synth/warm_pad", 1.33), ("ui/keypad_press", 1.03)]));
        assert_eq!(scores_of(&lib, "bass"), pairs(&[("basses/reese", 1.33)]));
        // with a name word, the type is one of two things to be named for
        let tagged = |id: &str| Record { tags: vec!["dirty".into()], ..of_length(id, "clap", 0.5) };
        let lib = Library::new(vec![tagged("kit/clap_a"), tagged("kit/snap_dirty"), of_length("kit/clap_dirty_b", "clap", 0.5)], String::new());
        assert_eq!(scores_of(&lib, "clap dirty"), pairs(&[("kit/clap_a", 1.33), ("kit/snap_dirty", 1.18), ("kit/clap_dirty_b", 1.18)]));
        // no type asked: nothing changes
        assert_eq!(scores_of(&lib, "dirty"), pairs(&[("kit/clap_a", 1.33), ("kit/snap_dirty", 1.33), ("kit/clap_dirty_b", 1.03)]));
        assert_eq!(typed_types("Claps, open-hat 808s"), ["clap", "open", "hat", "808"]);
        assert_eq!(["basses", "bass", "crashes", "fx", "keys", "hats"].map(singular), ["bass", "bass", "crash", "fx", "key", "hat"]);
    }

    #[test]
    fn a_sample_far_longer_than_usual_for_its_type_fits_less() {
        let claps: Vec<Record> = [0.4, 0.5, 0.5, 0.6, 0.7].iter().enumerate().map(|(i, n)| of_length(&format!("kit/clap_{i}"), "clap", *n)).collect();
        let long_clap = of_length("foley/clap_of_hands", "clap", 4.0);
        let far_clap = of_length("field/thunder_clap", "clap", 30.0);
        let lib = Library::new(claps.iter().cloned().chain([long_clap, far_clap.clone()]).collect(), String::new());
        let score = |lib: &Library, text: &str, id: &str| scores_of(lib, text).into_iter().find(|s| s.0 == id).map(|s| s.1);
        // the middle length is 0.6 s: over 6 times it a sample loses a little, over 12 times a lot
        assert_eq!(score(&lib, "clap", "foley/clap_of_hands"), Some(1.18));
        assert_eq!(score(&lib, "clap", "field/thunder_clap"), Some(0.88));
        // the samples of a usual length still fit equally
        assert!(scores_of(&lib, "clap").iter().filter(|s| s.0.starts_with("kit/")).all(|s| s.1 == 1.33));
        assert_eq!(ids_of(&lib, "clap")[5..], ["foley/clap_of_hands", "field/thunder_clap"]);
        // a search that says something about length is taken at its word
        assert_eq!(scores_of(&lib, "clap length>1"), pairs(&[("foley/clap_of_hands", 1.33), ("field/thunder_clap", 1.33)]));
        assert_eq!(score(&lib, "clap length<60", "field/thunder_clap"), Some(1.33));
        assert_eq!(scores_of(&lib, "long clap"), pairs(&[("foley/clap_of_hands", 1.63), ("field/thunder_clap", 1.63)]));
        let short = scores_of(&lib, "short clap");
        assert!(short.len() == 5 && short.iter().all(|s| s.0.starts_with("kit/") && s.1 == 1.48), "{short:?}");
        // another describing word leaves the rule on
        assert_eq!(score(&lib, "punchy clap", "field/thunder_clap"), Some(1.18));
        // no type asked: length isn't judged
        assert_eq!(score(&lib, "words=clap", "field/thunder_clap"), Some(1.03));
        // too few samples of a type to say what is usual
        let few = Library::new(claps[..3].iter().cloned().chain([far_clap]).collect(), String::new());
        assert_eq!(score(&few, "clap", "field/thunder_clap"), Some(1.33));
        // a type that is long by nature is judged by its own lengths, and a loop by the loops
        let pads = Library::new([20.0, 30.0, 40.0, 50.0, 100.0, 230.0].iter().enumerate().map(|(i, n)| of_length(&format!("synth/pad_{i}"), "pad", *n)).collect(), String::new());
        assert!(scores_of(&pads, "pad").iter().all(|s| s.1 == 1.33));
        let mut subs: Vec<Record> = (0..5).map(|i| of_length(&format!("kit/808_{i}"), "808", 1.0)).collect();
        subs.extend((0..5).map(|i| Record { kind: "loop".into(), ..of_length(&format!("kit/808_loop_{i}"), "808", 14.0) }));
        let subs = Library::new(subs, String::new());
        let got = scores_of(&subs, "808");
        assert!(got.len() == 10 && got.iter().all(|s| s.1 == 1.33), "{got:?}");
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
        assert_eq!(parse_key_query("D dorian").unwrap(), (2, Some("minor")));
        assert_eq!(parse_key_query("B Phrygian").unwrap(), (11, Some("minor")));
        assert_eq!(parse_key_query("G mixolydian").unwrap(), (7, Some("major")));
        assert_eq!(parse_key_query("F lydian").unwrap(), (5, Some("major")));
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
    fn find_leaves_out_restricted_packs_unless_the_pack_is_named_or_the_scope_shows_them() {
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
        let only_q = lib.find_in(&q, &Scope { id_prefix: Some("q/".into()), restricted: true, ..Default::default() }).unwrap();
        assert_eq!(only_q.len(), 1);
        assert!(lib.find_in(&q, &Scope { id_prefix: Some("q/".into()), restricted: false, ..Default::default() }).unwrap().is_empty());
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
