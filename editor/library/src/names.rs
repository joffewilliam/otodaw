//! Name, type, kind, key, BPM and tag rules: a port of everything in `tools/music/daw/library.py`
//! that turns a file path plus the stored audio measurements into an index record.
//!
//! The port follows the Python line by line so the same file gives the same record: the same keys in
//! the same order, the same JSON number kinds (`bars` is an integer when whole, `bpm_conf` is the integer
//! `0` when the BPM is unknown) and the same rounding (`round_ties_even`, and decimal rounding that
//! matches Python's `round(x, n)`). Regexes without look-around use the `regex` crate; the ones with
//! look-around use `fancy-regex`. Python's `\s` also matches the control characters 0x1C to 0x1F, so those
//! patterns spell that out.
//!
//! What is not here: `build_index`, `discover` and `instrument_records` (the caller adds `path`, `m`,
//! `ai_ok` and the other build fields itself).

use fancy_regex::Regex as FancyRegex;
use indexmap::IndexMap;
use regex::Regex;
use serde_json::{Map, Value};
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;
use unicode_normalization::UnicodeNormalization;

/// One index record: a JSON object whose key order equals Python's dict insertion order.
pub type Record = Map<String, Value>;

/// The sample types, in `library.py`'s order.
pub const TYPES: &[&str] = &[
    "kick", "snare", "clap", "hat_closed", "hat_open", "ride", "crash", "cymbal", "perc", "tom", "808", "sub", "bass", "growl",
    "lead", "pluck", "chord", "pad", "keys", "guitar", "strings", "brass", "choir", "vocal", "vocal_chop", "fx", "riser",
    "downlifter", "impact", "sweep", "noise", "foley", "texture", "drum_loop", "top_loop", "music_loop", "fill",
];

/// Libraries in the libs folder with no `.sfz` file that are not samples for songs: (library, reason).
pub const EXCLUDED_LIBS: &[(&str, &str)] = &[
    ("akir", "impulse responses (reverb), not samples"),
    ("sonic_palimpsest_ir", "impulse responses (reverb), not samples"),
    ("voxengo_ir", "impulse responses (reverb), not samples"),
    ("akwf_free", "48,007 single-cycle waveforms (wavetable material), not one-shots"),
    ("iowa_mis", "instrument note library waiting for an SFZ map, not one-shots"),
    ("philharmonia", "instrument note library waiting for an SFZ map, not one-shots"),
];

/// The only top-level folders of a library that are indexed (Python `ONLY_DIRS`), or `None` for all of them.
pub fn only_dirs(lib: &str) -> Option<&'static [&'static str]> {
    match lib {
        "mck_drum_machines" => Some(&["TR8", "RD6"]),
        _ => None,
    }
}

/// A type for a whole library, used when neither the file name nor a folder name says anything.
pub const PACK_HINT: &[(&str, &str)] = &[
    ("sampleradar_female_vocal", "vocal"),
    ("sampleradar_vocal_adlib", "vocal"),
    ("sampleradar_noise_hiss_crackle", "noise"),
    ("sampleradar_transition_tools", "fx"),
    ("tinrs_vocalpack", "vocal"),
    ("vocalset", "vocal"),
];

/// Libraries whose folder and file names are not about sound types: (pack, forced type, name types that may still win).
pub const PACK_FORCE: &[(&str, &str, &[&str])] = &[
    ("vocalset", "vocal", &[]),
    ("sampleradar_female_vocal", "vocal", &["choir", "vocal_chop"]),
    (
        "sampleradar_noise_hiss_crackle",
        "noise",
        &["riser", "sweep", "impact", "downlifter", "perc", "fx", "texture"],
    ),
];

/// Packs where the folder says more than the file name.
pub const FOLDER_FIRST: &[&str] = &["tinrs_vocalpack"];

/// Pitch class of each natural note name.
pub const NOTE_PC: &[(&str, i64)] = &[("C", 0), ("D", 2), ("E", 4), ("F", 5), ("G", 7), ("A", 9), ("B", 11)];

/// Note names by pitch class (sharps only).
pub const PC_NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

/// Type rules, first match wins. Applied to the normalised file name, then to each folder name from the nearest outwards.
pub const TYPE_RULES: &[(&str, &str)] = &[
    ("downlifter", r"\b(down ?lifters?|down ?sweeps?|down ?shifters?|reverse down)\b"),
    ("riser", r"\b(risers?|up ?lifters?|uplift|build ?ups?|rises?|rising|swells?)\b"),
    ("impact", r"\b(impacts?|booms?|slams?|down ?hits?|sub drops?|explosions?)\b"),
    ("sweep", r"\b(sweeps?|whooshe?s?|swooshe?s?|swishe?s?)\b"),
    ("fill", r"\bfills?\b"),
    ("vocal_chop", r"\b(vox|vocals?|voice)\b.*\bchops?\b|\bchops?\b.*\b(vox|vocals?)\b"),
    ("kick", r"\b(kicks?|kck|bass ?drums?)\b"),
    ("snare", r"\b(snares?|rim ?shots?|side ?sticks?)\b"),
    ("clap", r"\b(claps?|snaps?)\b"),
    ("tom", r"\btoms?\b"),
    ("ride", r"\brides?\b"),
    ("crash", r"\bcrash(es)?\b|\bsplash\b|\bchina\b"),
    ("cymbal", r"\bcymbals?\b"),
    ("hat_open", r"\b(open ?(hi ?)?hats?|open hh|hats? open|hi ?hats? open|hh open)\b"),
    ("hat_closed", r"\b(hi ?hats?|hats?|hh|closed hats?)\b"),
    (
        "perc",
        r"\b(perc|percs|percussion|congas?|bongos?|cowbells?|shakers?|tambs?|tambourines?|claves?|wood ?blocks?|triangles?|maracas|cajon|guiro|djembe)\b",
    ),
    ("808", r"\b808s?\b"),
    ("sub", r"\bsub\b"),
    ("growl", r"\b(growls?|screech|yoy|neuro|wobbles?)\b"),
    ("bass", r"\b(bass(es)?|bassline|reese)\b"),
    ("choir", r"\b(choir|choral|oohs?|aahs?|ahhs?)\b"),
    (
        "vocal",
        r"\b(vocals?|vox|voice|voices|singing|sung|vowels?|ad ?libs?|words|lyrics|quotes|spoken)\b",
    ),
    ("strings", r"\b(strings?|violins?|cellos?|violas?|orchestra|orchestral)\b"),
    ("brass", r"\b(brass|trumpets?|trombones?|horns?|tuba)\b"),
    ("guitar", r"\b(guitars?|gtr|ukulele|uke|banjo)\b"),
    ("keys", r"\b(keys|piano|rhodes|organ|wurli(tzer)?|e ?pianos?|clav|harpsichord|casio|accordion)\b"),
    ("chord", r"\b(chords?|stabs?)\b"),
    ("pluck", r"\b(plucks?|pizz|arps?|arpeggios?|marimba|kalimba|harp|mallets?)\b"),
    ("pad", r"\b(pads?|drones?)\b"),
    ("lead", r"\b(leads?|melody|melodies|solo|topline|synths?|bells?|flutes?|sax)\b"),
    ("noise", r"\b(noises?|hiss|crackles?|static|vinyl|tape)\b"),
    (
        "texture",
        r"\b(textures?|ambiance|ambience|ambient|atmos|atmosphere|background|scapes?)\b",
    ),
    (
        "fx",
        r"\b(fx|sfx|effects?|glitch(es)?|lasers?|zaps?|rewinds?|reverse[ds]?|stutters?|transitions?)\b",
    ),
    ("foley", r"\b(foley|footsteps?|knocks?|stick drop)\b"),
];

/// Drum machine short forms ("909 AttackSD 1"). They count only in a short name, one with at most
/// `SHORT_NAME_WORDS` words besides numbers: in a long name SD and BD stand for other things ("EFX SD
/// Wind Soft Whistling Gusts 04" is sound design). Tried at the place of the type's own rule.
pub const SHORT_NAME_RULES: &[(&str, &str)] = &[("kick", r"\bbd\b"), ("snare", r"\bsd\b")];
/// The most words besides numbers a name may have for `SHORT_NAME_RULES` to count.
pub const SHORT_NAME_WORDS: usize = 3;

/// Folder names that only mean something in the folder pass.
pub const FOLDER_RULES: &[(&str, &str)] = &[
    ("kick", r"^(bd)$"),
    ("snare", r"^(sd)$"),
    ("hat_closed", r"^hats$"),
    ("tom", r"^toms$"),
    ("clap", r"^clap$"),
    ("perc", r"^(perc|percussion)$"),
    ("vocal", r"^(boom|exclamations|effects)$"),
    ("vocal_chop", r"^rhythmics\b"),
    ("fx", r"^(skipped stuff|misc fx)$"),
];

/// Folder names (normalised) that say nothing about the sound (Python `_GENERIC_DIRS`).
pub const GENERIC_DIRS: &[&str] = &[
    "samples",
    "sample",
    "one shots",
    "one shot",
    "oneshots",
    "main guide samples presets",
    "other samples presets",
    "project file",
    "my samples",
    "imported",
    "processed",
    "drums",
    "drum kit",
    "synths",
    "presets",
    "construction kits",
    "loops",
];

/// Loop types that become `drum_loop`.
pub const LOOP_AS_DRUM: &[&str] = &["kick", "snare", "clap", "tom"];
/// Loop types that become `top_loop`.
pub const LOOP_AS_TOP: &[&str] = &["hat_closed", "hat_open", "ride", "crash", "cymbal", "perc"];
/// Types that a BPM or a loop folder never turns into a loop.
pub const NO_LOOP_TYPES: &[&str] = &["fill", "riser", "downlifter", "impact", "sweep", "crash"];
/// Types whose phrases may be loops by their measured beat. The Python set also holds `None` (no type at all).
pub const LOOP_GUESS_TYPES: &[&str] = &["bass", "lead", "chord", "keys", "pluck", "guitar", "strings", "brass"];
/// Types whose one-shots have a key.
pub const KEY_TYPES: &[&str] = &[
    "808", "sub", "bass", "growl", "lead", "pluck", "chord", "pad", "keys", "guitar", "strings", "brass", "choir", "vocal",
    "vocal_chop", "kick", "tom",
];
/// Loop types that have no key.
pub const NO_KEY_LOOPS: &[&str] = &["drum_loop", "top_loop", "noise", "fx", "texture", "foley"];
/// Words never used as tags.
pub const STOP_TAGS: &[&str] = &[
    "the", "and", "for", "with", "sample", "samples", "loop", "loops", "one", "shot", "shots", "pack", "kit", "kits",
    "construction", "musicradar", "layer", "copy", "new", "old", "bpm", "min", "maj", "minor", "major",
];
/// Descriptor words (kept for parity with `library.py`; the index build does not use them in the record).
pub const DESCRIPTORS: &[&str] = &[
    "dirty", "punchy", "dark", "bright", "wide", "clean", "soft", "hard", "heavy", "thick", "fat", "tight", "deep", "warm",
    "lofi", "lo", "fi", "vinyl", "analog", "digital", "gritty", "distorted", "dist", "saturated", "airy", "glitchy",
    "metallic", "wet", "dry", "short", "long", "high", "low", "mid", "reverse", "reversed", "filtered", "layered",
];

/// Python's `\s` for text that may hold the control characters 0x1C to 0x1F.
const PY_S: &str = r"[\s\x1c-\x1f]";

/// A key found in a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameKey {
    /// Pitch class, 0 to 11 (C = 0).
    pub pc: u8,
    /// `"major"`, `"minor"` or `None` when the name gives no mode.
    pub mode: Option<&'static str>,
    /// The octave digit that follows the key, if any.
    pub octave: Option<u8>,
    /// Character index (not byte index) where the key starts in the text.
    pub at: usize,
    /// A bare capital letter that only ends the name: "Clean 808 F" is in F, but "Ring Out 02 A" is
    /// take A. `make_record` takes a weak key only for a sound that has a pitch. After a BPM figure
    /// ("4 - 150 - B") the letter is a key and not weak.
    pub weak: bool,
}

struct Rx {
    key: FancyRegex,
    key_rest_ok: Regex,
    key_rest_bpm: Regex,
    key_after_bpm: FancyRegex,
    bpm: [FancyRegex; 2],
    bpm_num_key: FancyRegex,
    bpm_key_num: FancyRegex,
    bpm_paren: Regex,
    bpm_lead: FancyRegex,
    bars: FancyRegex,
    type_rules: Vec<(&'static str, Regex)>,
    short_name_rules: Vec<(&'static str, Regex)>,
    folder_rules: Vec<(&'static str, Regex)>,
    loop_rx: Regex,
    wrapper_dir: Regex,
    demo: Regex,
    drum_word: Regex,
    tag_key: Regex,
    tag_num: Regex,
    nd: Regex,
}

fn py(pattern: &str) -> String {
    pattern.replace(r"\s", PY_S)
}

fn rx() -> &'static Rx {
    static RX: OnceLock<Rx> = OnceLock::new();
    RX.get_or_init(|| {
        let keytok = r"[A-G][#b]?(?:m|[ _-]?[Mm]in(?:or)?|[ _-]?[Mm]aj(?:or)?)?(?![A-Za-z#])";
        let key_num = keytok.replace("(?![A-Za-z#])", "");
        let f = |p: &str| FancyRegex::new(&py(p)).expect("valid pattern");
        Rx {
            key: f(r"(?<![A-Za-z0-9#])([A-G])([#b]?)(?:(m)|[ _-]?([Mm]in(?:or)?|[Mm]aj(?:or)?))?(?![A-Za-z])(?:(\d)(?!\d))?"),
            key_rest_ok: Regex::new(&py(r"(?i)^\s*[)\]]?\s*(?:[-_ ]*dry)?\s*$")).unwrap(),
            key_rest_bpm: Regex::new(&py(r"(?i)^\d{2,3}\s*bpm")).unwrap(),
            key_after_bpm: f(r"(?<![\d.])(\d{2,3})[ _-]+$"),
            bpm: [
                f(r"(?i)(?<![\d.])(\d{2,3}(?:\.\d+)?)\s*[-_ ]?bpm"),
                f(r"(?i)bpm\s*[-_:=]?\s*(\d{2,3}(?:\.\d+)?)"),
            ],
            bpm_num_key: f(&format!(r"(?<![\d.])(\d{{2,3}})(?![\d.])[ _-]+{keytok}")),
            bpm_key_num: f(&format!(r"{key_num}\s*[-_ ]+(\d{{2,3}})(?![\d.A-Za-z])")),
            bpm_paren: Regex::new(r"\((\d{2,3})\)").unwrap(),
            bpm_lead: f(r"^(\d{2,3})[ _-]+(?=[A-Za-z])"),
            bars: f(r"(?i)(?<![\d.])(\d{1,2})[ _-]?bars?\b"),
            type_rules: TYPE_RULES.iter().map(|(t, r)| (*t, Regex::new(r).unwrap())).collect(),
            short_name_rules: SHORT_NAME_RULES.iter().map(|(t, r)| (*t, Regex::new(r).unwrap())).collect(),
            folder_rules: FOLDER_RULES.iter().map(|(t, r)| (*t, Regex::new(r).unwrap())).collect(),
            loop_rx: Regex::new(r"\b(loops?|drum ?loops?|construction kits?)\b").unwrap(),
            wrapper_dir: Regex::new(r"^(musicradar|sonniss|mck ?sample ?packs|edmprod)").unwrap(),
            demo: Regex::new(r"\bdemo\b").unwrap(),
            drum_word: Regex::new(r"\b(drums?|beats?|breaks?|drum ?loops?)\b").unwrap(),
            tag_key: Regex::new(r"^[a-g][#b]?m?\d*$").unwrap(),
            tag_num: Regex::new(r"^\d+(bpm|hz|db|k)?$").unwrap(),
            nd: Regex::new(r"^\p{Nd}$").unwrap(),
        }
    })
}

// ---------------------------------------------------------------------------------- Python helpers

/// Python's `str.isspace` for one character.
fn is_py_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

/// Python's `str.rstrip()` with no argument.
fn py_rstrip(s: &str) -> &str {
    s.trim_end_matches(is_py_space)
}

/// Value of a Unicode decimal digit (Python's `int` accepts them all).
fn digit_value(c: char) -> u32 {
    if c.is_ascii_digit() {
        return c as u32 - '0' as u32;
    }
    let is_nd = |ch: char| {
        let mut buf = [0u8; 4];
        rx().nd.is_match(ch.encode_utf8(&mut buf))
    };
    let mut zero = c as u32;
    while let Some(prev) = char::from_u32(zero.wrapping_sub(1)) {
        if is_nd(prev) {
            zero -= 1;
        } else {
            break;
        }
    }
    (c as u32 - zero) % 10
}

/// Python's `float("12.5")` for text that matched `\d+(\.\d+)?` (Unicode digits allowed).
fn py_float(s: &str) -> f64 {
    let ascii: String = s.chars().map(|c| if c == '.' { '.' } else { char::from_digit(digit_value(c), 10).unwrap() }).collect();
    ascii.parse().unwrap_or(f64::NAN)
}

/// Python's `int("12")` for text that matched `\d+`.
fn py_int(s: &str) -> i64 {
    s.chars().fold(0i64, |acc, c| acc * 10 + digit_value(c) as i64)
}

/// Python's `round(x, ndigits)` for a float: the exact decimal value rounded half to even.
fn py_round(x: f64, ndigits: i32) -> f64 {
    if !x.is_finite() {
        return x;
    }
    let scale = 10f64.powi(ndigits);
    let y = (x * (scale * 2.0)).round();
    // An exact tie: x * scale is k + 0.5 exactly (the fused multiply-add sees the exact product).
    if y.rem_euclid(2.0) == 1.0 && x.mul_add(scale * 2.0, -y) == 0.0 {
        let lo = (y - 1.0) / 2.0;
        let hi = (y + 1.0) / 2.0;
        let k = if lo.rem_euclid(2.0) == 0.0 { lo } else { hi };
        return k / scale;
    }
    format!("{:.*}", ndigits as usize, x).parse().unwrap_or(x)
}

/// Python's `round(v, ndigits)` on a JSON number: integers stay integers, floats are rounded.
fn round_value(v: &Value, ndigits: i32) -> Value {
    match v {
        Value::Number(n) if n.is_i64() || n.is_u64() => v.clone(),
        Value::Number(n) => Value::from(py_round(n.as_f64().unwrap_or(0.0), ndigits)),
        _ => v.clone(),
    }
}

/// Python truthiness of a JSON value.
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map_or(true, |f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// `m.get(key)` with `null` the same as missing.
fn mget<'a>(m: &'a Value, key: &str) -> Option<&'a Value> {
    m.get(key).filter(|v| !v.is_null())
}

/// `m.get(key, default)` as a float (`null` counts as the default, which equals `... or default` for 0).
fn mnum(m: &Value, key: &str, default: f64) -> f64 {
    mget(m, key).and_then(Value::as_f64).unwrap_or(default)
}

/// `m.get(key, 0) or 0` as a JSON value (the integer 0 when missing, null or zero).
fn mval_or0(m: &Value, key: &str) -> Value {
    match mget(m, key) {
        Some(v) if truthy(v) => v.clone(),
        _ => Value::from(0),
    }
}

fn opt_str(s: Option<&str>) -> Value {
    s.map_or(Value::Null, |s| Value::String(s.to_string()))
}

// ---------------------------------------------------------------------------------- name parsing

/// `PC_NAMES[pc % 12]`.
pub fn pc_name(pc: i64) -> &'static str {
    PC_NAMES[pc.rem_euclid(12) as usize]
}

/// Key in a name, or `None`.
///
/// Understands F#m, Fmin, F_minor, F minor, C Major, Bb, A#2 and a bare capital letter when it ends the
/// name, sits in parentheses or is followed by an octave digit or a BPM figure.
pub fn parse_key(text: &str) -> Option<NameKey> {
    let r = rx();
    let mut found: Vec<NameKey> = Vec::new();
    for caps in r.key.captures_iter(text) {
        let Ok(caps) = caps else { break };
        let whole = caps.get(0).unwrap();
        let letter = caps.get(1).unwrap().as_str();
        let acc = caps.get(2).map_or("", |m| m.as_str());
        let small_m = caps.get(3).is_some();
        let word = caps.get(4).map(|m| m.as_str());
        let octave = caps.get(5).map(|m| m.as_str());
        let mode: Option<&'static str> = if small_m || word.is_some_and(|w| w.to_lowercase().starts_with("min")) {
            Some("minor")
        } else if word.is_some_and(|w| w.to_lowercase().starts_with("maj")) {
            Some("major")
        } else {
            None
        };
        let rest = &text[whole.end()..];
        let before = py_rstrip(&text[..whole.start()]);
        let mut weak = false;
        if mode.is_none() && acc.is_empty() {
            let tempo = r.key_after_bpm.captures(&text[..whole.start()]).ok().flatten().map(|c| py_int(c.get(1).unwrap().as_str()));
            let sure = octave.is_some() || before.ends_with('(') || r.key_rest_bpm.is_match(rest) || tempo.is_some_and(|t| (40..=220).contains(&t));
            if !(sure || r.key_rest_ok.is_match(rest)) {
                continue;
            }
            weak = !sure;
        }
        let base = NOTE_PC.iter().find(|(l, _)| *l == letter).map(|(_, p)| *p).unwrap();
        let shift = match acc {
            "#" => 1,
            "b" => -1,
            _ => 0,
        };
        found.push(NameKey {
            pc: (base + shift).rem_euclid(12) as u8,
            mode,
            octave: octave.map(|o| py_int(o) as u8),
            at: text[..whole.start()].chars().count(),
            weak,
        });
    }
    if found.is_empty() {
        return None;
    }
    if let Some(i) = found.iter().position(|f| f.mode.is_some()) {
        return Some(found.swap_remove(i));
    }
    // a key that is sure counts before a letter that only ends the name ("F# Bass 01 A" is in F#)
    if let Some(i) = found.iter().rposition(|f| !f.weak) {
        return Some(found.swap_remove(i));
    }
    found.pop()
}

/// BPM in a name or `None`. `loose` also takes a leading number ("150 Tom Fill").
pub fn parse_bpm(text: &str, loose: bool) -> Option<f64> {
    let r = rx();
    let mut cands: Vec<f64> = Vec::new();
    for re in &r.bpm {
        for c in re.captures_iter(text).flatten() {
            cands.push(py_float(c.get(1).unwrap().as_str()));
        }
    }
    if cands.is_empty() {
        for re in [&r.bpm_num_key, &r.bpm_key_num] {
            for c in re.captures_iter(text).flatten() {
                cands.push(py_float(c.get(1).unwrap().as_str()));
            }
        }
        for c in r.bpm_paren.captures_iter(text) {
            cands.push(py_float(c.get(1).unwrap().as_str()));
        }
    }
    if cands.is_empty() && loose {
        if let Ok(Some(c)) = r.bpm_lead.captures(text) {
            cands.push(py_float(c.get(1).unwrap().as_str()));
        }
    }
    cands.into_iter().find(|c| (40.0..=220.0).contains(c))
}

/// ASCII-only text after Unicode NFKD (Python `unicodedata.normalize("NFKD", s).encode("ascii", "ignore")`).
fn ascii_nfkd(s: &str) -> String {
    s.nfkd().filter(char::is_ascii).collect()
}

/// Lower-case words: camel case split, separators to spaces.
pub fn norm(s: &str) -> String {
    let ascii = ascii_nfkd(s);
    let mut split = String::with_capacity(ascii.len() + 4);
    let mut prev = '\0';
    for c in ascii.chars() {
        if prev.is_ascii_lowercase() && c.is_ascii_uppercase() {
            split.push(' ');
        }
        split.push(c);
        prev = c;
    }
    let mut out = String::with_capacity(split.len());
    let mut pending_space = false;
    for c in split.to_ascii_lowercase().chars() {
        let sep = matches!(c, '_' | '-' | '.' | '+' | '(' | ')' | '[' | ']' | ',' | '&' | '/' | '\\' | ':' | ';');
        if sep || is_py_space(c) {
            pending_space = true;
        } else {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            out.push(c);
        }
    }
    out
}

/// Id-safe lower-case text: ASCII only, `&` is "and", `#` is "sharp", `+` is "plus", other runs become `_`; `"x"` when empty.
pub fn slug(s: &str) -> String {
    let lower = ascii_nfkd(s).to_ascii_lowercase();
    // re.sub(r"^\d+\s*[.)]\s*", "", s)
    let digits = lower.chars().take_while(char::is_ascii_digit).count();
    let mut text: &str = &lower;
    if digits > 0 {
        let after = lower[digits..].trim_start_matches(is_py_space);
        if let Some(rest) = after.strip_prefix(['.', ')']) {
            text = rest.trim_start_matches(is_py_space);
        }
    }
    let text = text.replace('&', " and ").replace('#', "sharp").replace('+', "plus");
    let mut out = String::with_capacity(text.len());
    let mut pending = false;
    for c in text.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if pending && !out.is_empty() {
                out.push('_');
            }
            pending = false;
            out.push(c);
        } else {
            pending = true;
        }
    }
    if out.is_empty() {
        "x".to_string()
    } else {
        out
    }
}

/// `re.search(r"\bdemo\b", norm(stem))`: files whose name says demo are not samples.
pub fn is_demo(stem: &str) -> bool {
    rx().demo.is_match(&norm(stem))
}

/// First matching type rule for a file or folder name.
pub fn type_from_text(text: &str) -> Option<&'static str> {
    let n = norm(text);
    let r = rx();
    // `norm` gives ASCII words with one space between them
    let short = n.split(' ').filter(|w| !w.is_empty() && !w.bytes().all(|b| b.is_ascii_digit())).count() <= SHORT_NAME_WORDS;
    r.type_rules
        .iter()
        .find(|(t, re)| (short && r.short_name_rules.iter().any(|(st, sre)| st == t && sre.is_match(&n))) || re.is_match(&n))
        .map(|(t, _)| *t)
}

/// Type from the folder names, nearest folder first.
pub fn type_from_dirs<S: AsRef<str>>(dirs: &[S], path_has_foley: bool) -> Option<&'static str> {
    let r = rx();
    for d in dirs.iter().rev() {
        let d = d.as_ref();
        let n = norm(d);
        if GENERIC_DIRS.contains(&n.as_str()) || r.wrapper_dir.is_match(&n) {
            continue;
        }
        if let Some((t, _)) = r.folder_rules.iter().find(|(_, re)| re.is_match(&n)) {
            return Some(t);
        }
        if let Some(t) = type_from_text(d) {
            return Some(t);
        }
        if path_has_foley && matches!(n.as_str(), "hits" | "lofi foley" | "indoors" | "outdoors") {
            return Some("foley");
        }
    }
    None
}

/// A rough type from the measurements, used only when no name or folder helps.
pub fn guess_type(m: &Value, kind: &str) -> &'static str {
    let c = mnum(m, "centroid_hz", 0.0);
    let ln = mnum(m, "length_s", 0.0);
    let low = mnum(m, "low_frac", 0.0);
    let hi = mnum(m, "hi_frac", 0.0);
    let flat = mnum(m, "flatness", 0.0);
    let f0c = mnum(m, "f0_conf", 0.0);
    let f0 = mget(m, "f0_midi").and_then(Value::as_f64);
    let tail = mnum(m, "tail_s", 0.0);
    let tonal = mnum(m, "chroma_conf", 0.0) >= 0.6;
    if kind == "loop" {
        if tonal && flat < 0.2 {
            return "music_loop";
        }
        return if c > 4000.0 && low < 0.2 { "top_loop" } else { "drum_loop" };
    }
    let pitched = f0c >= 0.6 && f0.is_some();
    if mnum(m, "rise", 1.0) > 6.0 && ln > 1.5 {
        return "riser";
    }
    if ln < 0.6 && !pitched {
        if hi > 0.35 || c > 5500.0 {
            return if tail < 0.25 { "hat_closed" } else { "hat_open" };
        }
        if low > 0.5 {
            return "kick";
        }
        return if c < 6000.0 { "snare" } else { "clap" };
    }
    if pitched && f0.unwrap() < 52.0 && low > 0.4 && ln <= 4.0 {
        return if tail > 0.4 { "808" } else { "kick" };
    }
    if pitched && f0.unwrap() < 60.0 && low > 0.25 && ln <= 4.0 {
        return "bass";
    }
    if ln > 4.0 {
        if flat > 0.3 {
            return "texture";
        }
        return if mnum(m, "bpm_conf", 0.0) >= 0.25 { "lead" } else { "pad" };
    }
    if pitched {
        return if ln > 2.0 {
            "pad"
        } else if tail < 0.8 {
            "pluck"
        } else {
            "lead"
        };
    }
    if tonal {
        return "chord";
    }
    "fx"
}

// ------------------------------------------------------------------------------------ the record

/// File stem the way Python's `Path.stem` gives it.
fn py_stem(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 && i + 1 < name.len() => &name[..i],
        _ => name,
    }
}

/// Combine the file's name and folders with its measurements into an index record.
///
/// `pack` is the pack name, `root` the pack's root folder, `path` the file and `m` the measurements object
/// (or `{"error": "..."}` for an unreadable file). The record has the same keys, in the same order, as
/// `library.make_record`; the caller adds `path`, `m`, `ai_ok` and the other build fields.
pub fn make_record(pack: &str, root: &Path, path: &Path, m: &Value) -> Record {
    let r = rx();
    let rel = path.strip_prefix(root).unwrap_or(path);
    let mut parts: Vec<String> = rel
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    let file_name = parts.pop().unwrap_or_default();
    let stem: String = py_stem(&file_name).to_string();
    let dirs: Vec<String> = parts;
    let pack_l = pack.to_lowercase();
    let foley_ctx = pack_l.contains("foley") || dirs.iter().any(|d| d.to_lowercase().contains("foley"));
    let mut rec = Record::new();
    rec.insert("pack".into(), Value::String(pack.to_string()));
    rec.insert("name".into(), Value::String(stem.clone()));
    let id_parts: Vec<String> = dirs.iter().map(|p| slug(p)).chain(std::iter::once(slug(&stem))).collect();
    rec.insert("id".into(), Value::String(format!("{pack}/{}", id_parts.join("/"))));

    // kind
    let loop_stem = r.loop_rx.is_match(&norm(&stem));
    let loop_dir = dirs.iter().any(|d| r.loop_rx.is_match(&norm(d)));
    let in_oneshot_dir = dirs.iter().any(|d| matches!(norm(d).as_str(), "one shots" | "one shot" | "oneshots"));
    let texts: Vec<&str> = std::iter::once(stem.as_str()).chain(dirs.iter().rev().map(String::as_str)).collect();
    let mut name_bpm: Option<f64> = None;
    let mut bpm_from = "";
    for (i, t) in texts.iter().enumerate() {
        let loose = i == 0
            && (loop_stem || loop_dir || matches!(type_from_text(t), Some("fill" | "lead" | "chord" | "pluck" | "pad")));
        if let Some(b) = parse_bpm(t, loose) {
            name_bpm = Some(b);
            bpm_from = if i == 0 { "name" } else { "folder" };
            break;
        }
    }
    let bars_name: Option<i64> = r
        .bars
        .captures(&stem)
        .ok()
        .flatten()
        .map(|c| py_int(c.get(1).unwrap().as_str()));

    // type
    let mut ty: Option<&'static str>;
    let mut ty_src: &str;
    if let Some((_, forced, name_types)) = PACK_FORCE.iter().find(|(p, _, _)| *p == pack) {
        let t0 = type_from_text(&stem);
        if t0.is_some_and(|t| name_types.contains(&t)) {
            ty = t0;
            ty_src = "name";
        } else {
            ty = Some(forced);
            ty_src = "pack";
        }
    } else if FOLDER_FIRST.contains(&pack) {
        ty = type_from_dirs(&dirs, foley_ctx);
        ty_src = "folder";
        if ty.is_none() {
            ty = type_from_text(&stem);
            ty_src = "name";
        }
    } else {
        ty = type_from_text(&stem);
        ty_src = "name";
        if ty.is_none() {
            ty = type_from_dirs(&dirs, foley_ctx);
            ty_src = "folder";
        }
    }
    if ty.is_none() {
        if let Some((_, hint)) = PACK_HINT.iter().find(|(p, _)| *p == pack) {
            ty = Some(hint);
            ty_src = "pack";
        }
    }
    if ty.is_none() && foley_ctx {
        ty = Some("foley");
        ty_src = "folder";
    }

    let no_loop = |t: Option<&str>| t.is_some_and(|t| NO_LOOP_TYPES.contains(&t));
    let (kind, kind_src): (&str, &str) = if in_oneshot_dir {
        ("one_shot", "folder")
    } else if loop_stem || (loop_dir && !no_loop(ty)) {
        ("loop", "name")
    } else if name_bpm.is_some() && !no_loop(ty) {
        ("loop", bpm_from)
    } else {
        // nothing in the names says loop: a phrase with a clear beat, cut to whole bars, is one
        let guess_ok = match ty {
            None => true,
            Some(t) => LOOP_GUESS_TYPES.contains(&t),
        };
        if guess_ok
            && !PACK_FORCE.iter().any(|(p, _, _)| *p == pack)
            && name_bpm.is_none()
            && !m.get("error").is_some_and(truthy)
            && mnum(m, "bpm_conf", 0.0) >= 0.35
            && mnum(m, "length_s", 0.0) >= 2.5
            && m.get("bpm_how").and_then(Value::as_str) == Some("bars+onset")
        {
            ("loop", "measured")
        } else {
            ("one_shot", "default")
        }
    };
    if let Some(err) = m.get("error").filter(|e| truthy(e)) {
        rec.insert("kind".into(), kind.into());
        rec.insert("type".into(), opt_str(ty));
        rec.insert("error".into(), err.clone());
        return rec;
    }
    if ty.is_none() && kind == "loop" {
        for t in &texts {
            if r.drum_word.is_match(&norm(t)) {
                ty = Some("drum_loop");
                ty_src = "name";
                break;
            }
        }
    }
    if ty.is_none() {
        ty = Some(guess_type(m, kind));
        ty_src = "measured";
    }
    if kind == "loop" {
        match ty {
            Some(t) if LOOP_AS_DRUM.contains(&t) => ty = Some("drum_loop"),
            Some(t) if LOOP_AS_TOP.contains(&t) => ty = Some("top_loop"),
            None => ty = Some("music_loop"),
            _ => {}
        }
    }
    rec.insert("kind".into(), kind.into());
    rec.insert("kind_source".into(), kind_src.into());
    rec.insert("type".into(), opt_str(ty));
    rec.insert("type_source".into(), ty_src.into());

    // bpm
    let length_v = m.get("length_s").cloned().unwrap_or(Value::Null);
    let length = length_v.as_f64().unwrap_or(0.0);
    // (raw value, float value, source, confidence)
    let mut bpm: Option<(Value, f64, &str, Value)> = None;
    let mut bars: Option<Value> = None;
    if let Some(nb) = name_bpm {
        bpm = Some((Value::from(nb), nb, bpm_from, Value::from(1.0)));
    } else if bars_name.is_some_and(|b| b != 0) && length > 0.5 {
        let v = py_round(240.0 * bars_name.unwrap() as f64 / length, 2);
        bpm = Some((Value::from(v), v, "name_bars", Value::from(0.9)));
    } else if kind == "loop" && mget(m, "bpm").is_some_and(truthy) {
        let raw = m.get("bpm").unwrap().clone();
        let f = raw.as_f64().unwrap_or(0.0);
        bpm = Some((raw, f, "measured", mval_or0(m, "bpm_conf")));
        bars = mget(m, "bpm_bars").cloned();
    }
    if let Some((raw, bpm_f, src, conf)) = bpm {
        let bars = bars.unwrap_or_else(|| {
            let b = length * bpm_f / 240.0;
            let rounded = b.round_ties_even();
            let v = if (b - rounded).abs() > 0.03 * b.max(1.0) { (b * 4.0).round_ties_even() / 4.0 } else { rounded };
            if v.fract() == 0.0 {
                Value::from(v as i64)
            } else {
                Value::from(v)
            }
        });
        rec.insert("bpm".into(), round_value(&raw, 2));
        rec.insert("bpm_source".into(), src.into());
        rec.insert("bpm_conf".into(), round_value(&if truthy(&conf) { conf } else { Value::from(0) }, 2));
        rec.insert("bars".into(), bars);
    } else {
        rec.insert("bpm".into(), Value::Null);
        rec.insert("bpm_source".into(), Value::Null);
        rec.insert("bpm_conf".into(), Value::from(0));
        rec.insert("bars".into(), Value::Null);
    }

    // key and root note
    let mut nk: Option<NameKey> = None;
    let mut nk_from = "";
    let f0 = mget(m, "f0_midi").and_then(Value::as_f64);
    let f0c_v = mval_or0(m, "f0_conf");
    let f0c = f0c_v.as_f64().unwrap_or(0.0);
    let chroma_ok = mget(m, "chroma_root").is_some() && mnum(m, "chroma_conf", 0.0) >= 0.55;
    let has_pitch = if kind == "one_shot" { ty.is_some_and(|t| KEY_TYPES.contains(&t)) } else { !ty.is_some_and(|t| NO_KEY_LOOPS.contains(&t)) };
    // a lone letter at the end of a name is a take as often as a key: it counts only for a sound
    // that has a pitch, or when the measured pitch is the same note
    let heard = |k: &NameKey| {
        let pc = k.pc as f64;
        f0.is_some_and(|f| f0c >= 0.5 && (f.round_ties_even() as i64).rem_euclid(12) as f64 == pc)
            || (chroma_ok && m.get("chroma_root").and_then(Value::as_f64) == Some(pc))
    };
    for (i, t) in texts.iter().enumerate() {
        if let Some(k) = parse_key(t).filter(|k| !k.weak || has_pitch || heard(k)) {
            nk = Some(k);
            nk_from = if i == 0 { "name" } else { "folder" };
            break;
        }
    }
    let mut key_pc: Option<i64> = None;
    let mut key_mode = Value::Null;
    let mut key_src: Option<&str> = None;
    let mut key_conf = Value::from(0.0);
    let chroma = |m: &Value| (m.get("chroma_root").and_then(Value::as_i64), m.get("chroma_mode").cloned().unwrap_or(Value::Null));
    if let Some(k) = &nk {
        key_pc = Some(k.pc as i64);
        key_mode = opt_str(k.mode);
        key_src = Some(nk_from);
        key_conf = Value::from(1.0);
    } else if kind == "one_shot" && ty.is_some_and(|t| KEY_TYPES.contains(&t)) && f0.is_some() && f0c >= 0.6 {
        key_pc = Some((f0.unwrap().round_ties_even() as i64).rem_euclid(12));
        key_src = Some("measured:yin");
        key_conf = round_value(&f0c_v, 2);
    } else if kind == "one_shot"
        && ty.is_some_and(|t| KEY_TYPES.contains(&t))
        && chroma_ok
        && ty.is_some_and(|t| matches!(t, "chord" | "pad" | "keys" | "strings" | "brass" | "choir" | "lead" | "guitar"))
    {
        (key_pc, key_mode) = chroma(m);
        key_src = Some("measured:chroma");
        key_conf = round_value(m.get("chroma_conf").unwrap_or(&Value::Null), 2);
    } else if kind == "loop"
        && chroma_ok
        && !ty.is_some_and(|t| NO_KEY_LOOPS.contains(&t))
    {
        (key_pc, key_mode) = chroma(m);
        key_src = Some("measured:chroma");
        key_conf = round_value(m.get("chroma_conf").unwrap_or(&Value::Null), 2);
    }
    let mut root_midi: Option<i64> = None;
    let mut root_src: Option<&str> = None;
    if kind == "one_shot" && key_pc.is_some() && f0.is_some() && f0c >= 0.5 {
        let kp = key_pc.unwrap();
        let f0 = f0.unwrap();
        root_midi = Some(kp + 12 * ((f0 - kp as f64) / 12.0).round_ties_even() as i64);
        root_src = Some(if nk.is_some() { "name+yin" } else { "measured:yin" });
    } else if let (true, Some(k)) = (kind == "one_shot", &nk) {
        if let Some(o) = k.octave {
            root_midi = Some(12 * (o as i64 + 1) + k.pc as i64);
            root_src = Some("name");
        }
    }
    let mode_suffix = match key_mode.as_str() {
        Some("minor") => "m",
        _ => "",
    };
    rec.insert("key".into(), key_pc.map_or(Value::Null, |p| Value::String(format!("{}{mode_suffix}", pc_name(p)))));
    rec.insert("key_root".into(), key_pc.map_or(Value::Null, |p| pc_name(p).into()));
    rec.insert("key_mode".into(), key_mode);
    rec.insert("key_source".into(), opt_str(key_src));
    rec.insert("key_conf".into(), key_conf);
    rec.insert(
        "root_note".into(),
        root_midi.map_or(Value::Null, |p| Value::String(format!("{}{}", pc_name(p), p.div_euclid(12) - 1))),
    );
    rec.insert("root_midi".into(), root_midi.map_or(Value::Null, Value::from));
    rec.insert("root_source".into(), opt_str(root_src));

    // numbers
    let get = |k: &str| m.get(k).cloned().unwrap_or(Value::Null);
    rec.insert("length_s".into(), round_value(&length_v, 3));
    rec.insert("peak_db".into(), get("peak_db"));
    rec.insert("loudness".into(), get("loudness"));
    rec.insert("rms_db".into(), get("rms_db"));
    rec.insert("centroid_hz".into(), get("centroid_hz"));
    rec.insert("tail_s".into(), get("tail_s"));
    rec.insert("stereo".into(), get("stereo"));
    rec.insert("width".into(), get("width"));

    // tags: words from the name and the two nearest folders
    let mut used: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut toks: Vec<String> = Vec::new();
    for t in std::iter::once(stem.as_str()).chain(dirs.iter().rev().take(2).map(String::as_str)) {
        for w in norm(t).split(' ').filter(|w| !w.is_empty()) {
            if used.insert(w.to_string()) {
                toks.push(w.to_string());
            }
        }
    }
    let mut tags: Vec<Value> = Vec::new();
    for w in &toks {
        let numeric = !w.is_empty() && w.chars().all(|c| c.is_ascii_digit());
        if (w.chars().count() < 3 && w != "lo" && w != "hi") || numeric || STOP_TAGS.contains(&w.as_str()) || r.tag_key.is_match(w) {
            continue;
        }
        if r.tag_num.is_match(w) || GENERIC_DIRS.contains(&w.as_str()) || Some(w.as_str()) == ty {
            continue;
        }
        tags.push(Value::String(w.clone()));
    }
    tags.truncate(12);
    rec.insert("tags".into(), Value::Array(tags));
    rec
}

/// Add measured words (bright, dark, wide, mono, short, long) and `bright_pct` once every record is known.
///
/// `records` holds `Value::Object` records keyed by id in index order. Records of kind `instrument` are
/// skipped; a (type, kind) group needs 12 records with a `centroid_hz` before it gets brightness words.
pub fn finish_tags(records: &mut IndexMap<String, Value>) {
    type Group = (Option<String>, String);
    let group_of = |r: &Value| -> Group {
        (
            r.get("type").and_then(Value::as_str).map(str::to_string),
            r.get("kind").and_then(Value::as_str).unwrap_or("").to_string(),
        )
    };
    let mut by_type: HashMap<Group, Vec<f64>> = HashMap::new();
    for r in records.values() {
        let kind = r.get("kind").and_then(Value::as_str);
        if let Some(c) = mget(r, "centroid_hz").and_then(Value::as_f64) {
            if kind != Some("instrument") {
                by_type.entry(group_of(r)).or_default().push(c);
            }
        }
    }
    let mut cuts: HashMap<Group, (f64, f64, Vec<f64>)> = HashMap::new();
    for (k, mut v) in by_type {
        if v.len() >= 12 {
            v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            cuts.insert(k, (v[v.len() / 4], v[(3 * v.len()) / 4], v));
        }
    }
    for rv in records.values_mut() {
        let Some(obj) = rv.as_object_mut() else { continue };
        if obj.get("kind").and_then(Value::as_str) == Some("instrument") {
            continue;
        }
        let key = (
            obj.get("type").and_then(Value::as_str).map(str::to_string),
            obj.get("kind").and_then(Value::as_str).unwrap_or("").to_string(),
        );
        let centroid = obj.get("centroid_hz").filter(|v| !v.is_null()).and_then(Value::as_f64);
        let mut extra: Vec<&str> = Vec::new();
        if let (Some(c), Some(cent)) = (cuts.get(&key), centroid) {
            let s = &c.2;
            let below = s.iter().filter(|x| **x <= cent).count();
            obj.insert("bright_pct".into(), Value::from(py_round(below as f64 / s.len() as f64, 2)));
            if cent >= c.1 {
                extra.push("bright");
            } else if cent <= c.0 {
                extra.push("dark");
            }
        }
        let stereo = obj.get("stereo").and_then(Value::as_str);
        if stereo == Some("stereo") && mnum_obj(obj, "width") >= 0.3 {
            extra.push("wide");
        } else if stereo == Some("mono") {
            extra.push("mono");
        }
        if obj.get("kind").and_then(Value::as_str) == Some("one_shot") {
            if let Some(len) = obj.get("length_s").and_then(Value::as_f64) {
                if len < 0.3 {
                    extra.push("short");
                } else if len > 4.0 {
                    extra.push("long");
                }
            }
        }
        if let Some(Value::Array(tags)) = obj.get_mut("tags") {
            for e in extra {
                if !tags.iter().any(|t| t.as_str() == Some(e)) {
                    tags.push(Value::String(e.to_string()));
                }
            }
        }
    }
}

/// `(r.get(key) or 0)` as a float.
fn mnum_obj(obj: &Record, key: &str) -> f64 {
    obj.get(key).and_then(Value::as_f64).unwrap_or(0.0)
}

/// Id for a file whose readable id is shared with another file: `id + "_" + sha1(path)[:4]` (hex of the UTF-8 path as written in the index, e.g. `D:/libs/a.wav`).
pub fn id_with_collision(id: &str, path: &str) -> String {
    let digest = Sha1::digest(path.as_bytes());
    format!("{id}_{:02x}{:02x}", digest[0], digest[1])
}
