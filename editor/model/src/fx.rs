//! The fixed effect list as data: names, parameters, ranges, parsing and writing of effect
//! strings (port of the non-audio half of tools/music/daw/fx.py). The audio half is the engine's.

use crate::py;
use regex::Regex;
use std::sync::OnceLock;

/// One effect parameter. `lo`, `hi` and `default` are written as Python wrote them (`20` or
/// `0.7071`), so error messages print the same.
#[derive(Debug)]
pub struct P {
    pub name: &'static str,
    pub default: &'static str,
    pub lo: Option<&'static str>,
    pub hi: Option<&'static str>,
    pub unit: &'static str,
    pub auto: bool,
    pub choices: &'static [&'static str],
    /// The value is an on/off switch: 0 or 1, and the page shows a switch, not a knob. Marked in the table
    /// with `sw`; the range is 0 to 1 and `whole` still decides what `set` accepts.
    pub switch: bool,
}

impl P {
    pub fn lo_f(&self) -> Option<f64> {
        self.lo.map(num_of)
    }
    pub fn hi_f(&self) -> Option<f64> {
        self.hi.map(num_of)
    }
    /// The value takes whole numbers only (`set` refuses a fraction; the page's knob snaps to them).
    pub fn whole(&self) -> bool {
        matches!(self.name, "lookahead" | "stages" | "bands") || self.name.ends_with("_solo") || self.name.ends_with("_bypass") || self.name.ends_with("_mute") || self.name.starts_with("note_")
    }
    pub fn default_val(&self) -> Val {
        if self.unit == "choice" || self.unit == "text" || self.unit == "pattern" {
            Val::S(self.default.to_string())
        } else {
            Val::F(num_of(self.default))
        }
    }
}

fn num_of(s: &str) -> f64 {
    if let Some((a, b)) = s.split_once('/') {
        return a.parse::<f64>().unwrap() / b.parse::<f64>().unwrap();
    }
    s.parse().unwrap()
}

/// `str(x)` of a range bound as Python declared it (`1 / 16` is a float).
fn bound_str(s: &str) -> String {
    if s.contains('/') || s.contains('.') {
        py::repr_f(num_of(s))
    } else {
        s.to_string()
    }
}

const fn p(name: &'static str, default: &'static str, lo: &'static str, hi: &'static str, unit: &'static str, auto: bool) -> P {
    P { name, default, lo: Some(lo), hi: Some(hi), unit, auto, choices: &[], switch: false }
}

/// An on/off switch (0 or 1, automatable): the page shows it as a switch.
const fn sw(name: &'static str, default: &'static str) -> P {
    P { name, default, lo: Some("0"), hi: Some("1"), unit: "", auto: true, choices: &[], switch: true }
}

const fn choice(name: &'static str, default: &'static str, choices: &'static [&'static str]) -> P {
    P { name, default, lo: None, hi: None, unit: "choice", auto: false, choices, switch: false }
}

/// A text value: a name from the song, like the sample a convolution reverb takes its impulse response from.
const fn text(name: &'static str) -> P {
    P { name, default: "", lo: None, hi: None, unit: "text", auto: false, choices: &[], switch: false }
}

/// A step pattern: `x` for a step that plays and `-` for one that is off, 1 to 32 steps (the step gate's).
const fn pattern(name: &'static str, default: &'static str) -> P {
    P { name, default, lo: None, hi: None, unit: "pattern", auto: false, choices: &[], switch: false }
}

/// A step pattern is 1 to 32 of `x` and `-`.
pub fn pattern_ok(t: &str) -> bool {
    !t.is_empty() && t.len() <= 32 && t.chars().all(|c| c == 'x' || c == '-')
}

fn pattern_err(effect: &str, name: &str, t: &str) -> String {
    format!("{effect} {name} '{t}': use 1 to 32 steps, x for a step that plays and - for one that is off")
}

/// The track a comp or gate takes its key from (`key=<track>` in its string).
pub fn key_of(spec: &str) -> Option<&str> {
    spec.split_whitespace().find_map(|w| w.strip_prefix("key=")).filter(|k| *k != "none" && !k.is_empty())
}

/// An effect string with its `key=` word set to `key`, or taken out for None.
pub fn with_key(spec: &str, key: Option<&str>) -> String {
    let mut v: Vec<String> = spec.split_whitespace().filter(|w| !w.starts_with("key=")).map(|w| w.to_string()).collect();
    if let Some(k) = key {
        // before a trailing `bypass`, the slot's word
        let at = if v.last().map(|w| w == "bypass").unwrap_or(false) { v.len() - 1 } else { v.len() };
        v.insert(at, format!("key={k}"));
    }
    v.join(" ")
}

/// A text value is a name of 1 to 64 letters, digits, `_` or `-`; `none` clears it.
fn text_ok(t: &str) -> bool {
    !t.is_empty() && t.len() <= 64 && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

#[derive(Debug)]
pub struct Kind {
    pub name: &'static str,
    pub params: &'static [P],
    pub positional: &'static [&'static str],
}

const EQ_MODES: &[&str] = &["lowcut", "highcut", "bell", "lowshelf", "highshelf", "notch"];

/// The eq's bands (dsp/src/eq.rs): band 1 has the bare names, bands 2 to 8 repeat them as `b2_` to
/// `b8_`. Each is (name prefix, frequency, mode, on). Band 1 is a bell at 1 kHz and on, so a bare
/// `eq` is one flat band as it always was; the others start off.
macro_rules! eq_bands {
    ($(($pre:literal, $freq:literal, $mode:literal, $on:literal)),* $(,)?) => {
        [$(
            choice(concat!($pre, "mode"), $mode, EQ_MODES),
            p(concat!($pre, "freq"), $freq, "20", "20000", "Hz", true),
            p(concat!($pre, "gain"), "0.0", "-24", "18", "dB", true),
            p(concat!($pre, "q"), "0.7071", "0.1", "10", "", true),
            p(concat!($pre, "slope"), "24.0", "12", "48", "", false),
            sw(concat!($pre, "on"), $on),
        )*]
    };
}

/// The number of bands of the eq.
pub const EQ_BANDS: usize = 8;
/// Values per band: mode, freq, gain, q, slope, on.
pub const EQ_PER_BAND: usize = 6;

static EQ_PARAMS: [P; EQ_BANDS * EQ_PER_BAND] = eq_bands![
    ("", "1000.0", "bell", "1.0"),
    ("b2_", "80.0", "lowshelf", "0.0"),
    ("b3_", "250.0", "bell", "0.0"),
    ("b4_", "600.0", "bell", "0.0"),
    ("b5_", "1500.0", "bell", "0.0"),
    ("b6_", "3500.0", "bell", "0.0"),
    ("b7_", "8000.0", "bell", "0.0"),
    ("b8_", "12000.0", "highshelf", "0.0"),
];

pub static EFFECTS: &[Kind] = &[
    Kind { name: "eq", params: &EQ_PARAMS, positional: &["mode", "freq", "gain"] },
    Kind {
        name: "comp",
        params: &[
            p("threshold", "-18.0", "-60", "0", "dB", false),
            p("ratio", "4.0", "1", "20", "x", false),
            p("attack", "5.0", "0.1", "200", "ms", false),
            p("release", "100.0", "5", "2000", "ms", false),
            p("knee", "6.0", "0", "24", "dB", false),
            p("makeup", "0.0", "-24", "3", "dB", false),
            p("mix", "1.0", "0", "1", "frac", false),
            p("lookahead", "1.0", "0", "10", "ms", false),
            text("key"),
        ],
        positional: &[],
    },
    Kind {
        name: "clip",
        params: &[
            p("drive", "0.0", "0", "24", "dB", false),
            p("trim", "0.0", "-24", "0", "dB", false),
            p("soft", "0.0", "0", "1", "frac", false),
            p("ceiling", "-0.1", "-24", "0", "dB", false),
        ],
        positional: &["drive"],
    },
    Kind { name: "sat", params: &[p("drive", "6.0", "0", "24", "dB", false), p("mix", "1.0", "0", "1", "frac", false)], positional: &["drive"] },
    Kind { name: "drive", params: &[p("drive", "6.0", "0", "24", "dB", false), p("trim", "0.0", "-24", "0", "dB", false)], positional: &["drive"] },
    Kind {
        name: "ott",
        params: &[
            p("depth", "0.35", "0", "1", "frac", false),
            p("time", "1.0", "0.1", "4", "x", false),
            p("low", "120.0", "40", "500", "Hz", false),
            p("high", "2500.0", "1000", "10000", "Hz", false),
            p("up", "3.0", "1", "10", "x", false),
            p("down", "4.0", "1", "20", "x", false),
            p("up_threshold", "-40.0", "-70", "-10", "dB", false),
            p("down_threshold", "-24.0", "-40", "0", "dB", false),
        ],
        positional: &["depth"],
    },
    Kind {
        name: "filter",
        params: &[
            choice("mode", "lp", &["lp", "hp", "bp", "lp12", "hp12", "bp12"]),
            p("cutoff", "1000.0", "20", "20000", "Hz", true),
            p("res", "0.1", "0", "0.4", "", true),
        ],
        positional: &["mode", "cutoff"],
    },
    Kind {
        name: "chorus",
        params: &[
            p("rate", "0.8", "0.05", "5", "Hz", false),
            p("depth", "0.25", "0", "1", "frac", false),
            p("delay", "7.0", "1", "30", "ms", false),
            p("feedback", "0.0", "0", "0.5", "frac", false),
            p("mix", "0.3", "0", "0.5", "frac", true),
        ],
        positional: &[],
    },
    Kind {
        name: "width",
        params: &[p("amount", "1.0", "0", "1.5", "x", true), p("above", "200.0", "50", "2000", "Hz", false), p("mono_low", "1.0", "0", "1", "", false)],
        positional: &["amount"],
    },
    Kind {
        name: "delay",
        params: &[
            p("time", "0.5", "1/16", "8", "beats", false),
            p("feedback", "0.3", "0", "0.6", "frac", false),
            p("wet", "0.25", "0", "1", "frac", true),
            p("lowcut", "200.0", "20", "2000", "Hz", false),
            p("highcut", "8000.0", "1000", "20000", "Hz", false),
        ],
        positional: &["time"],
    },
    Kind {
        name: "reverb",
        params: &[
            p("size", "0.5", "0.05", "0.85", "frac", false),
            p("wet", "0.2", "0", "1", "frac", true),
            p("damping", "0.5", "0.2", "1", "frac", false),
            p("predelay", "10.0", "0", "200", "ms", false),
            p("lowcut", "200.0", "80", "2000", "Hz", false),
            p("highcut", "9000.0", "1000", "20000", "Hz", false),
            p("width", "1.0", "0", "1", "frac", false),
        ],
        positional: &[],
    },
    Kind {
        name: "gate",
        params: &[
            p("threshold", "-40.0", "-80", "0", "dB", false),
            p("attack", "0.5", "0.1", "50", "ms", false),
            p("hold", "10.0", "0", "500", "ms", false),
            p("release", "50.0", "1", "1000", "ms", false),
            p("floor", "-80.0", "-80", "0", "dB", false),
            p("hysteresis", "3.0", "0", "12", "dB", false),
            p("lookahead", "1.0", "0", "10", "ms", false),
            text("key"),
        ],
        positional: &["threshold"],
    },
    Kind {
        name: "crush",
        params: &[p("bits", "8.0", "2", "16", "", false), p("rate", "48000.0", "1000", "48000", "Hz", false), p("mix", "1.0", "0", "1", "frac", false)],
        positional: &["bits"],
    },
    Kind { name: "transient", params: &[p("attack", "0.0", "-12", "4", "dB", false), p("sustain", "0.0", "-12", "3", "dB", false)], positional: &["attack", "sustain"] },
    Kind { name: "gain", params: &[p("db", "0.0", "-60", "12", "dB", true)], positional: &["db"] },
    // The effects below are the engine's own: the Python twin reads and writes them and refuses to render them.
    Kind { name: "limiter", params: &[p("gain", "0.0", "0", "24", "dB", true), p("ceiling", "-1.0", "-24", "0", "dB", false)], positional: &[] },
    Kind {
        name: "flanger",
        params: &[
            p("rate", "0.25", "0.02", "5", "Hz", false),
            p("depth", "0.7", "0", "1", "frac", true),
            p("delay", "2.0", "0.1", "10", "ms", false),
            p("feedback", "0.5", "-0.9", "0.9", "frac", false),
            p("mix", "0.5", "0", "1", "frac", true),
        ],
        positional: &[],
    },
    Kind {
        name: "phaser",
        params: &[
            p("rate", "0.4", "0.05", "5", "Hz", false),
            p("depth", "0.6", "0", "1", "frac", true),
            p("center", "1000.0", "100", "8000", "Hz", true),
            p("feedback", "0.3", "-0.9", "0.9", "frac", false),
            p("stages", "4.0", "2", "12", "", false),
            p("mix", "0.5", "0", "1", "frac", true),
        ],
        positional: &[],
    },
    Kind {
        name: "pitch",
        params: &[
            p("semitones", "0.0", "-24", "24", "st", true),
            p("formant", "0.0", "-12", "12", "st", true),
            choice("formant_comp", "off", &["off", "on"]),
            p("mix", "1.0", "0", "1", "frac", true),
            p("formant_base", "150.0", "0", "1000", "Hz", false),
        ],
        positional: &["semitones"],
    },
    Kind {
        name: "plate",
        params: &[
            p("decay", "0.5", "0.05", "0.85", "frac", true),
            p("damping", "0.4", "0", "1", "frac", true),
            p("wet", "0.25", "0", "1", "frac", true),
            p("predelay", "0.0", "0", "200", "ms", false),
            p("lowcut", "100.0", "20", "2000", "Hz", false),
            p("highcut", "10000.0", "1000", "20000", "Hz", false),
            p("width", "1.0", "0", "1", "frac", true),
        ],
        positional: &[],
    },
    Kind {
        name: "convolution",
        params: &[
            choice("ir", "hall", &["room", "chamber", "hall", "cathedral", "plate"]),
            text("sample"),
            p("wet", "0.3", "0", "1", "frac", true),
            p("predelay", "0.0", "0", "200", "ms", false),
        ],
        positional: &[],
    },
    Kind {
        name: "vocoder",
        params: &[
            p("bands", "16.0", "4", "32", "", false),
            p("low", "100.0", "50", "500", "Hz", false),
            p("high", "8000.0", "2000", "16000", "Hz", false),
            p("attack", "3.0", "0.5", "50", "ms", false),
            p("release", "40.0", "5", "500", "ms", false),
            p("sibilance", "0.25", "0", "1", "frac", true),
            p("gain", "18.0", "-12", "30", "dB", true),
            p("mix", "1.0", "0", "1", "frac", true),
        ],
        positional: &[],
    },
    Kind {
        name: "tremolo",
        params: &[
            p("rate", "4.0", "0.05", "20", "Hz", true),
            choice("sync", "off", &["off", "on"]),
            p("note", "0.5", "1/16", "8", "beats", true),
            p("depth", "0.5", "0", "1", "frac", true),
            choice("shape", "sine", &["sine", "triangle", "square"]),
            p("phase", "0.0", "0", "180", "deg", true),
        ],
        positional: &[],
    },
    Kind {
        name: "autopan",
        params: &[
            p("rate", "1.0", "0.05", "20", "Hz", true),
            choice("sync", "off", &["off", "on"]),
            p("note", "1.0", "1/16", "8", "beats", true),
            p("depth", "0.5", "0", "1", "frac", true),
            choice("shape", "sine", &["sine", "triangle", "square"]),
        ],
        positional: &[],
    },
    Kind { name: "midside", params: &[p("mid", "0.0", "-60", "12", "dB", true), p("side", "0.0", "-60", "12", "dB", true), p("width", "1.0", "0", "2", "x", true)], positional: &[] },
    Kind {
        name: "stepgate",
        params: &[
            pattern("pattern", "x-x-x-x-"),
            p("note", "0.25", "1/16", "4", "beats", true),
            p("level", "-80.0", "-80", "0", "dB", true),
            p("attack", "1.0", "0.1", "50", "ms", true),
            p("release", "10.0", "0.1", "200", "ms", true),
        ],
        positional: &[],
    },
    Kind {
        name: "tape",
        params: &[
            p("drive", "6.0", "0", "24", "dB", true),
            p("wow", "0.2", "0", "1", "frac", true),
            p("flutter", "0.2", "0", "1", "frac", true),
            p("bump", "2.0", "0", "6", "dB", true),
            p("rolloff", "14000.0", "1000", "20000", "Hz", true),
            p("mix", "1.0", "0", "1", "frac", true),
        ],
        positional: &[],
    },
    // Band and pitch effects, the engine's own: multiband, splitter, pitchfix.
    Kind {
        name: "multiband",
        params: &[
            p("bands", "3.0", "2", "4", "", true),
            p("cross1", "120.0", "20", "20000", "Hz", true),
            p("cross2", "1000.0", "20", "20000", "Hz", true),
            p("cross3", "6000.0", "20", "20000", "Hz", true),
            p("b1_threshold", "-18.0", "-60", "0", "dB", true), p("b1_ratio", "4.0", "1", "20", "x", true), p("b1_attack", "5.0", "0.1", "200", "ms", true), p("b1_release", "100.0", "5", "2000", "ms", true),
            p("b1_makeup", "0.0", "-24", "24", "dB", true), sw("b1_solo", "0.0"), sw("b1_bypass", "0.0"),
            p("b2_threshold", "-18.0", "-60", "0", "dB", true), p("b2_ratio", "4.0", "1", "20", "x", true), p("b2_attack", "5.0", "0.1", "200", "ms", true), p("b2_release", "100.0", "5", "2000", "ms", true),
            p("b2_makeup", "0.0", "-24", "24", "dB", true), sw("b2_solo", "0.0"), sw("b2_bypass", "0.0"),
            p("b3_threshold", "-18.0", "-60", "0", "dB", true), p("b3_ratio", "4.0", "1", "20", "x", true), p("b3_attack", "5.0", "0.1", "200", "ms", true), p("b3_release", "100.0", "5", "2000", "ms", true),
            p("b3_makeup", "0.0", "-24", "24", "dB", true), sw("b3_solo", "0.0"), sw("b3_bypass", "0.0"),
            p("b4_threshold", "-18.0", "-60", "0", "dB", true), p("b4_ratio", "4.0", "1", "20", "x", true), p("b4_attack", "5.0", "0.1", "200", "ms", true), p("b4_release", "100.0", "5", "2000", "ms", true),
            p("b4_makeup", "0.0", "-24", "24", "dB", true), sw("b4_solo", "0.0"), sw("b4_bypass", "0.0"),
        ],
        positional: &[],
    },
    Kind {
        name: "splitter",
        params: &[
            p("bands", "2.0", "2", "3", "", true),
            p("cross1", "250.0", "20", "20000", "Hz", true),
            p("cross2", "2500.0", "20", "20000", "Hz", true),
            p("b1_level", "0.0", "-60", "12", "dB", true),
            p("b2_level", "0.0", "-60", "12", "dB", true),
            p("b3_level", "0.0", "-60", "12", "dB", true),
            sw("b1_mute", "0.0"),
            sw("b2_mute", "0.0"),
            sw("b3_mute", "0.0"),
        ],
        positional: &[],
    },
    Kind {
        name: "pitchfix",
        params: &[
            choice("root", "C", &["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"]),
            choice("scale", "chromatic", &["major", "minor", "chromatic", "custom"]),
            p("speed", "30.0", "0", "500", "ms", true),
            p("strength", "1.0", "0", "1", "frac", true),
            sw("note_c", "1.0"), sw("note_cs", "1.0"), sw("note_d", "1.0"), sw("note_ds", "1.0"), sw("note_e", "1.0"), sw("note_f", "1.0"), sw("note_fs", "1.0"), sw("note_g", "1.0"), sw("note_gs", "1.0"), sw("note_a", "1.0"), sw("note_as", "1.0"), sw("note_b", "1.0"),
        ],
        positional: &[],
    },
    Kind { name: "spectrum", params: &[p("floor", "-90.0", "-120", "-30", "dB", true), p("fall", "400.0", "50", "3000", "ms", true)], positional: &[] },
];

pub fn kind(name: &str) -> Option<&'static Kind> {
    EFFECTS.iter().find(|k| k.name == name)
}

/// A hosted VST3 or CLAP plugin in a chain: `plugin <key>`, where `<key>` names its
/// `[plugins.<key>]` table in the song (id, format, version, parameter values, state file). Its
/// parameters are the plugin's own, by id; the model knows them through the `Plugins` seam.
pub static PLUGIN: Kind = Kind { name: "plugin", params: &[], positional: &[] };

/// A plugin key: the table name in `[plugins.<key>]`, as `plugin <key>` names it.
pub fn plugin_key_ok(k: &str) -> bool {
    !k.is_empty() && k.len() <= 64 && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub fn is_effect(name: &str) -> bool {
    kind(name).is_some()
}

impl Kind {
    pub fn param(&self, name: &str) -> Result<&'static P, String> {
        // SAFETY of 'static: EFFECTS is static
        let k: &'static Kind = kind(self.name).unwrap_or(&PLUGIN);
        if self.name == "plugin" {
            return Err("a plugin's parameters are its own: name them by id or name (plugins <name> lists them)".to_string());
        }
        k.params.iter().find(|p| p.name == name).ok_or_else(|| {
            format!("{} has no parameter '{}'; it has {}", self.name, name, k.params.iter().map(|p| p.name).collect::<Vec<_>>().join(", "))
        })
    }
}

/// A parameter value: a number or a choice.
#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    F(f64),
    S(String),
}

/// fx.parse_value, for a place that has no song tempo: a time in beats can be written as a
/// number, `0.5b`, `0.5beats` or a note (`1/8`), not as `227ms`.
pub fn parse_value(text: &str, p: &P) -> Result<Val, String> {
    parse_value_at(text, p, None)
}

/// A time as beats: `227ms` or `0.227s` at `bpm`, `0.5b` or `0.5beats` as they are. None when
/// `text` is none of those (a plain number, a note, or not a time).
fn time_in_beats(text: &str, bpm: Option<f64>, name: &str) -> Result<Option<f64>, String> {
    static TIME: OnceLock<Regex> = OnceLock::new();
    let r = TIME.get_or_init(|| Regex::new(r"(?i)^([+-]?(?:\d+\.?\d*|\.\d+))\s*(ms|s|beats?|b)$").unwrap());
    let Some(m) = r.captures(py::strip(text)) else { return Ok(None) };
    let v = py::parse_float(&m[1]).unwrap();
    match m[2].to_lowercase().as_str() {
        "ms" | "s" => {
            let Some(bpm) = bpm else {
                return Err(format!("{name} '{text}': no song tempo here to turn a time into beats; write beats, like {name}=0.5"));
            };
            let secs = if m[2].eq_ignore_ascii_case("ms") { v / 1000.0 } else { v };
            Ok(Some(py::round(secs * bpm / 60.0, 6)))
        }
        _ => Ok(Some(v)),
    }
}

/// `parse_value`, with the song's tempo (beats per minute) to turn `227ms` into beats.
pub fn parse_value_at(text: &str, p: &P, bpm: Option<f64>) -> Result<Val, String> {
    static NUM: OnceLock<Regex> = OnceLock::new();
    static NOTE: OnceLock<Regex> = OnceLock::new();
    if p.unit == "choice" {
        if !p.choices.contains(&text) {
            return Err(format!("{} '{}': use one of {}", p.name, text, p.choices.join(", ")));
        }
        return Ok(Val::S(text.to_string()));
    }
    if p.unit == "pattern" {
        if !pattern_ok(text) {
            return Err(pattern_err("", p.name, text).trim_start().to_string());
        }
        return Ok(Val::S(text.to_string()));
    }
    if p.unit == "text" {
        if text == "none" {
            return Ok(Val::S(String::new()));
        }
        if !text_ok(text) {
            return Err(format!("{} '{}': use a name of letters, digits, _ and -, or none", p.name, text));
        }
        return Ok(Val::S(text.to_string()));
    }
    if p.unit == "beats" {
        let r = NOTE.get_or_init(|| Regex::new(r"^1/(\d+)([tTdD]?)$").unwrap());
        if let Some(m) = r.captures(text) {
            let d: f64 = m[1].parse::<f64>().unwrap();
            let mut b = 4.0 / d;
            b *= match m[2].to_lowercase().as_str() {
                "t" => 2.0 / 3.0,
                "d" => 1.5,
                _ => 1.0,
            };
            return Ok(Val::F(b));
        }
        if let Some(b) = time_in_beats(text, bpm, p.name)? {
            return Ok(Val::F(b));
        }
    }
    let r = NUM.get_or_init(|| Regex::new(r"(?i)^([+-]?(?:\d+\.?\d*|\.\d+))\s*(khz|hz|db|ms|s|%|x)?$").unwrap());
    let Some(m) = r.captures(py::strip(text)) else {
        let eg = if p.unit == "beats" {
            format!("{n}=0.5 (beats), {n}=1/8 or {n}=227ms", n = p.name)
        } else {
            format!("{}={}", p.name, fmt_value(&p.default_val(), p))
        };
        return Err(format!("{}: can't read '{}'; try {eg}", p.name, text));
    };
    let mut v: f64 = py::parse_float(&m[1]).unwrap();
    let u = m.get(2).map(|x| x.as_str().to_lowercase()).unwrap_or_default();
    if u == "khz" {
        v *= 1000.0;
    } else if u == "%" {
        v /= 100.0;
    } else if u == "s" && p.unit == "ms" {
        v *= 1000.0;
    }
    let want: &[&str] = match p.unit {
        "Hz" => &["hz", "khz", ""],
        "dB" => &["db", ""],
        "ms" => &["ms", "s", ""],
        "frac" => &["%", ""],
        "x" => &["x", "", "%"],
        _ => &[""],
    };
    if !want.contains(&u.as_str()) {
        return Err(format!("{} '{}': unit should be {}", p.name, text, if p.unit.is_empty() { "none" } else { p.unit }));
    }
    Ok(Val::F(v))
}

/// fx._g: whole numbers without a point, else 4 significant digits.
fn g4(v: f64) -> String {
    if v.is_finite() && v.fract() == 0.0 {
        format!("{}", v as i64)
    } else {
        py::fmt_g_prec(v, 4, false)
    }
}

/// fx.fmt_value.
pub fn fmt_value(v: &Val, p: &P) -> String {
    let x = match v {
        Val::S(s) => return s.clone(),
        Val::F(x) => *x,
    };
    if p.unit == "choice" {
        return py::repr_f(x);
    }
    match p.unit {
        "frac" => format!("{}%", g4(x * 100.0)),
        "Hz" => {
            if x >= 1000.0 && x % 100.0 == 0.0 {
                format!("{}kHz", g4(x / 1000.0))
            } else {
                format!("{}Hz", g4(x))
            }
        }
        "dB" | "ms" => format!("{}{}", g4(x), p.unit),
        _ => g4(x),
    }
}

/// One effect with its values (fx.Effect).
#[derive(Clone, Debug)]
pub struct Effect {
    pub kind: &'static Kind,
    pub v: Vec<Val>,
    /// The effect stays in the chain but the audio passes it by. Written as a trailing `bypass`
    /// word, so `eq lowcut 120Hz bypass`.
    pub bypass: bool,
    /// A plugin effect (`plugin <key>`): its key in the song's `[plugins]`. None for the built-in
    /// effects.
    pub plugin: Option<String>,
}

impl Effect {
    pub fn new(kind: &'static Kind) -> Effect {
        Effect { kind, v: kind.params.iter().map(|p| p.default_val()).collect(), bypass: false, plugin: None }
    }
    /// `plugin <key>`.
    pub fn plugin(key: &str) -> Effect {
        Effect { kind: &PLUGIN, v: vec![], bypass: false, plugin: Some(key.to_string()) }
    }
    pub fn is_plugin(&self) -> bool {
        self.plugin.is_some()
    }
    pub fn name(&self) -> &'static str {
        self.kind.name
    }
    pub fn param(&self, name: &str) -> Result<&'static P, String> {
        self.kind.param(name)
    }
    fn idx(&self, name: &str) -> usize {
        self.kind.params.iter().position(|p| p.name == name).unwrap()
    }
    pub fn get(&self, name: &str) -> &Val {
        &self.v[self.idx(name)]
    }
    /// Effect._set.
    pub fn set(&mut self, k: &str, val: Val) -> Result<(), String> {
        let p = self.param(k)?;
        let val = if p.unit == "pattern" {
            match &val {
                Val::S(t) if pattern_ok(t) => val,
                Val::S(t) => return Err(pattern_err(self.name(), k, t)),
                Val::F(f) => return Err(pattern_err(self.name(), k, &py::repr_f(*f))),
            }
        } else if p.unit == "text" {
            match &val {
                Val::S(t) if t.is_empty() || text_ok(t) => val,
                _ => {
                    let shown = match &val {
                        Val::S(s) => s.clone(),
                        Val::F(f) => py::repr_f(*f),
                    };
                    return Err(format!("{} {} '{}': use a name of letters, digits, _ and -, or none", self.name(), k, shown));
                }
            }
        } else if p.unit == "choice" {
            match &val {
                Val::S(s) if p.choices.contains(&s.as_str()) => val,
                _ => {
                    let shown = match &val {
                        Val::S(s) => s.clone(),
                        Val::F(f) => py::repr_f(*f),
                    };
                    return Err(format!("{} {} '{}': use one of {}", self.name(), k, shown, p.choices.join(", ")));
                }
            }
        } else {
            let x = match &val {
                Val::F(x) if x.is_finite() => *x,
                Val::F(x) => return Err(format!("{} {}: {} is not a number", self.name(), k, py::repr_f(*x))),
                Val::S(s) => return Err(format!("{} {}: {} is not a number", self.name(), k, py::repr_s(s))),
            };
            let lo = p.lo_f();
            let hi = p.hi_f();
            if lo.map(|l| x < l - 1e-9).unwrap_or(false) || hi.map(|h| x > h + 1e-9).unwrap_or(false) {
                return Err(format!(
                    "{} {} {} is outside {} .. {}",
                    self.name(),
                    k,
                    fmt_value(&Val::F(x), p),
                    fmt_value(&Val::F(lo.unwrap()), p),
                    fmt_value(&Val::F(hi.unwrap()), p)
                ));
            }
            // the engine delays by whole milliseconds; a fraction would be rounded behind the user's back
            if p.whole() && p.name == "lookahead" && x.fract() != 0.0 {
                return Err(format!("{} {} {}: use whole milliseconds, 0 to 10", self.name(), k, fmt_value(&Val::F(x), p)));
            }
            if p.whole() && x.fract() != 0.0 {
                return Err(format!("{} {} {}: use a whole number, {} to {}", self.name(), k, fmt_value(&Val::F(x), p), p.lo.unwrap_or("0"), p.hi.unwrap_or("0")));
            }
            Val::F(x)
        };
        let i = self.idx(k);
        self.v[i] = val;
        Ok(())
    }
    /// Effect.check_auto.
    pub fn check_auto(&self, param: &str, values: &[f64], reprs: &[String]) -> Result<(), String> {
        let p = self.param(param)?;
        if !p.auto {
            let can: Vec<&str> = self.kind.params.iter().filter(|q| q.auto).map(|q| q.name).collect();
            return Err(format!(
                "{} {} can't be automated; these can: {}",
                self.name(),
                param,
                if can.is_empty() { "none".to_string() } else { can.join(", ") }
            ));
        }
        for (val, r) in values.iter().zip(reprs) {
            let lo = p.lo_f();
            let hi = p.hi_f();
            if lo.map(|l| *val < l).unwrap_or(false) || hi.map(|h| *val > h).unwrap_or(false) {
                return Err(format!(
                    "{} {} automation value {} is outside {} .. {}",
                    self.name(),
                    param,
                    r,
                    p.lo.map(bound_str).unwrap_or("None".into()),
                    p.hi.map(bound_str).unwrap_or("None".into())
                ));
            }
        }
        Ok(())
    }
    /// Effect.spec: the string the song file holds, with `bypass` last when the effect is bypassed.
    pub fn spec(&self) -> String {
        let s = self.plain_spec();
        if self.bypass {
            format!("{s} bypass")
        } else {
            s
        }
    }

    /// Effect.spec of fx.py (with the eq and delay variants), without the bypass word.
    fn plain_spec(&self) -> String {
        if let Some(k) = &self.plugin {
            return format!("plugin {k}");
        }
        let mut parts: Vec<String> = vec![self.name().to_string()];
        for name in self.kind.positional {
            let p = self.param(name).unwrap();
            parts.push(fmt_value(self.get(name), p));
        }
        for p in self.kind.params {
            if self.kind.positional.contains(&p.name) || *self.get(p.name) == p.default_val() {
                continue;
            }
            parts.push(format!("{}={}", p.name, fmt_value(self.get(p.name), p)));
        }
        let s = parts.join(" ");
        match self.name() {
            "eq" => {
                let mode = self.get("mode");
                if matches!(mode, Val::S(m) if m == "lowcut" || m == "highcut") && *self.get("gain") == Val::F(0.0) {
                    let pat = format!(" {}", fmt_value(self.get("gain"), self.param("gain").unwrap()));
                    s.replacen(&pat, "", 1)
                } else {
                    s
                }
            }
            "delay" => {
                let mut sp: Vec<String> = s.splitn(3, ' ').map(|x| x.to_string()).collect();
                let Val::F(t) = *self.get("time") else { return s };
                for d in [1, 2, 4, 8, 16, 32, 64] {
                    for (suf, mul) in [("", 1.0), ("T", 2.0 / 3.0), ("D", 1.5)] {
                        if (4.0 / d as f64 * mul - t).abs() < 1e-9 {
                            sp[1] = format!("1/{d}{suf}");
                            return sp.join(" ");
                        }
                    }
                }
                sp.join(" ")
            }
            _ => s,
        }
    }
}

/// fx.parse: an effect string -> Effect, or FxError's text.
pub fn parse(spec: &str) -> Result<Effect, String> {
    if py::strip(spec).is_empty() {
        return Err("empty effect".into());
    }
    let mut toks = py::split(spec);
    let bypass = toks.len() > 1 && toks[toks.len() - 1] == "bypass";
    if bypass {
        toks.pop();
    }
    let name = toks[0];
    if name == "plugin" {
        return match &toks[1..] {
            [k] if plugin_key_ok(k) => {
                let mut e = Effect::plugin(k);
                e.bypass = bypass;
                Ok(e)
            }
            [] => Err("plugin: name the plugin, like: fx lead add plugin \"<plugin name>\" (plugins lists the names)".into()),
            _ => Err(format!("plugin: the song file writes a plugin effect as 'plugin <key>', got '{}'", toks[1..].join(" "))),
        };
    }
    let Some(k) = kind(name) else {
        return Err(format!("unknown effect '{}'; effects: {}", name, EFFECTS.iter().map(|k| k.name).collect::<Vec<_>>().join(", ")));
    };
    let mut vals: Vec<(&'static str, Val)> = Vec::new();
    let mut pos: Vec<&str> = k.positional.to_vec();
    for (ti, t) in toks[1..].iter().enumerate() {
        let (p, val) = if let Some((kk, v)) = t.split_once('=') {
            (k.param(kk)?, v)
        } else {
            // a second choice, like `eq lowcut 200Hz highcut 5kHz`: one effect has one of each
            if let Some(c) = k.params.iter().find(|c| c.unit == "choice" && c.choices.contains(t) && vals.iter().any(|(n, _)| *n == c.name)) {
                return Err(format!("{name}: '{t}' is a second {}; one {name} has one. Add another {name} for it: {name} {}", c.name, toks[ti + 1..].join(" ")));
            }
            if pos.is_empty() {
                return Err(format!(
                    "{}: extra value '{}'; name it like param=value ({})",
                    name,
                    t,
                    k.params.iter().map(|p| p.name).collect::<Vec<_>>().join(", ")
                ));
            }
            (k.param(pos.remove(0))?, *t)
        };
        if vals.iter().any(|(n, _)| *n == p.name) {
            return Err(format!("{}: {} given twice", name, p.name));
        }
        vals.push((p.name, parse_value(val, p)?));
    }
    let mut e = Effect::new(k);
    for (n, v) in vals {
        e.set(n, v)?;
    }
    e.bypass = bypass;
    Ok(e)
}

/// `spec` with each time in a beats setting (`delay time=227ms`, `time=0.5b`) written as a number
/// of beats, using the song tempo `bpm`: the form the song file keeps. A spec with no such time
/// comes back as it was; `parse` reports any other problem.
pub fn with_beats(spec: &str, bpm: f64) -> Result<String, String> {
    let toks = py::split(spec);
    let Some(k) = toks.first().and_then(|n| kind(n)) else { return Ok(spec.to_string()) };
    let mut pos: Vec<&str> = k.positional.to_vec();
    let mut out: Vec<String> = vec![toks[0].to_string()];
    let mut changed = false;
    for t in &toks[1..] {
        let (p, val, named) = if let Some((kk, v)) = t.split_once('=') {
            (k.param(kk).ok(), v, true)
        } else if !pos.is_empty() {
            (k.param(pos.remove(0)).ok(), *t, false)
        } else {
            (None, *t, false)
        };
        match p.filter(|p| p.unit == "beats") {
            Some(p) => match time_in_beats(val, Some(bpm), p.name)? {
                Some(b) => {
                    changed = true;
                    out.push(if named { format!("{}={}", p.name, py::g(b)) } else { py::g(b) });
                }
                None => out.push(t.to_string()),
            },
            None => out.push(t.to_string()),
        }
    }
    Ok(if changed { out.join(" ") } else { spec.to_string() })
}

/// fx.describe: one line per effect with its parameters and ranges.
pub fn describe() -> Vec<String> {
    EFFECTS
        .iter()
        .map(|k| {
            let ps: Vec<String> = k
                .params
                .iter()
                .map(|p| {
                    let rng = if p.unit == "choice" {
                        p.choices.join("|")
                    } else if p.unit == "text" {
                        "name".to_string()
                    } else if p.unit == "pattern" {
                        "x- steps".to_string()
                    } else {
                        format!("{}..{}", fmt_value(&Val::F(p.lo_f().unwrap()), p), fmt_value(&Val::F(p.hi_f().unwrap()), p))
                    };
                    format!("{} {} ({}){}", p.name, rng, fmt_value(&p.default_val(), p), if p.auto { " auto" } else { "" })
                })
                .collect();
            format!("{}: {}", k.name, ps.join(", "))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_spec() {
        assert_eq!(parse("eq lowcut 120Hz").unwrap().spec(), "eq lowcut 120Hz");
        assert_eq!(parse("eq bell 400Hz -3dB q=2").unwrap().spec(), "eq bell 400Hz -3dB q=2");
        assert_eq!(parse("ott 35%").unwrap().spec(), "ott 35%");
        assert_eq!(parse("delay 1/8 feedback=30% wet=20%").unwrap().spec(), "delay 1/8 wet=20%");
        assert_eq!(parse("clip 6dB trim=-3dB").unwrap().spec(), "clip 6dB trim=-3dB");
        assert_eq!(parse("filter lp 2kHz").unwrap().spec(), "filter lp 2kHz");
        let b = parse("eq lowcut 120Hz bypass").unwrap();
        assert!(b.bypass && b.spec() == "eq lowcut 120Hz bypass");
        assert!(!parse("eq lowcut 120Hz").unwrap().bypass);
        assert_eq!(parse("delay 1/8 wet=20% bypass").unwrap().spec(), "delay 1/8 wet=20% bypass");
        assert!(parse("bypass").unwrap_err().starts_with("unknown effect 'bypass'"));
        assert_eq!(parse("eq bell 30kHz").unwrap_err(), "eq freq 30kHz is outside 20Hz .. 20kHz");
        assert_eq!(parse("wobble").unwrap_err().split(';').next().unwrap(), "unknown effect 'wobble'");
        assert_eq!(parse("clip 3dB 4dB").unwrap_err(), "clip: extra value '4dB'; name it like param=value (drive, trim, soft, ceiling)");
        let pl = parse("plugin a1b2c3d4").unwrap();
        assert!(pl.is_plugin() && pl.spec() == "plugin a1b2c3d4" && pl.kind.params.is_empty());
        assert_eq!(parse("plugin a1b2c3d4 bypass").unwrap().spec(), "plugin a1b2c3d4 bypass");
        assert!(parse("plugin").unwrap_err().starts_with("plugin: name the plugin"));
        assert!(parse("plugin a b").is_err());
        // the engine's own effects
        assert_eq!(parse("limiter gain=6dB ceiling=-1dB").unwrap().spec(), "limiter gain=6dB");
        assert_eq!(parse("flanger feedback=-50% rate=0.25Hz").unwrap().spec(), "flanger feedback=-50%");
        assert_eq!(parse("phaser stages=8").unwrap().spec(), "phaser stages=8");
        assert_eq!(parse("pitch -5 formant_comp=on formant_base=110").unwrap().spec(), "pitch -5 formant_comp=on formant_base=110Hz");
        assert_eq!(parse("pitch").unwrap().spec(), "pitch 0");
        assert_eq!(parse("phaser stages=2.5").unwrap_err(), "phaser stages 2.5: use a whole number, 2 to 12");
        // whole-number values (the page's knob snaps to them)
        let whole: Vec<&str> = EFFECTS.iter().flat_map(|k| k.params.iter()).filter(|p| p.whole()).map(|p| p.name).collect();
        for n in ["lookahead", "stages", "bands", "b1_solo", "b2_bypass", "b3_mute", "note_fs"] {
            assert!(whole.contains(&n), "{n}");
        }
        // the new effects read and write their values
        assert_eq!(parse("multiband bands=4 b2_threshold=-30dB b2_solo=1").unwrap().spec(), "multiband bands=4 b2_threshold=-30dB b2_solo=1");
        assert_eq!(parse("splitter").unwrap().spec(), "splitter");
        assert_eq!(parse("pitchfix root=A scale=minor note_cs=0").unwrap().spec(), "pitchfix root=A scale=minor note_cs=0");
        assert_eq!(parse("multiband b1_solo=0.5").unwrap_err(), "multiband b1_solo 0.5: use a whole number, 0 to 1");
        assert_eq!(parse("vocoder bands=20.5").unwrap_err(), "vocoder bands 20.5: use a whole number, 4 to 32");
        assert_eq!(parse("spectrum").unwrap().spec(), "spectrum");
        assert_eq!(parse("convolution sample=hall_ir").unwrap().spec(), "convolution sample=hall_ir");
        assert_eq!(parse("convolution ir=plate sample=none wet=50%").unwrap().spec(), "convolution ir=plate wet=50%");
        assert_eq!(parse("pitch 30").unwrap_err(), "pitch semitones 30 is outside -24 .. 24");
        // tremolo, autopan, midside, stepgate and tape
        assert_eq!(parse("tremolo rate=6Hz sync=on note=1/4 shape=square phase=90").unwrap().spec(), "tremolo rate=6Hz sync=on note=1 shape=square phase=90");
        assert_eq!(parse("tremolo").unwrap().spec(), "tremolo");
        assert_eq!(parse("autopan depth=100% shape=triangle").unwrap().spec(), "autopan depth=100% shape=triangle");
        assert_eq!(parse("midside mid=-3dB width=1.5").unwrap().spec(), "midside mid=-3dB width=1.5");
        assert_eq!(parse("stepgate pattern=x--x-xx- note=1/4 level=-12dB").unwrap().spec(), "stepgate pattern=x--x-xx- note=1 level=-12dB");
        assert_eq!(parse("stepgate pattern=x-x-x-x-").unwrap().spec(), "stepgate");
        assert_eq!(parse("tape drive=12dB rolloff=8kHz mix=50%").unwrap().spec(), "tape drive=12dB rolloff=8kHz mix=50%");
        assert_eq!(parse("tremolo depth=1.5").unwrap_err(), "tremolo depth 150% is outside 0% .. 100%");
        assert_eq!(parse("tremolo shape=saw").unwrap_err(), "shape 'saw': use one of sine, triangle, square");
        assert_eq!(parse("tremolo phase=200").unwrap_err(), "tremolo phase 200 is outside 0 .. 180");
        assert_eq!(parse("stepgate pattern=x_x").unwrap_err(), "pattern 'x_x': use 1 to 32 steps, x for a step that plays and - for one that is off");
        assert!(parse(&format!("stepgate pattern={}", "x".repeat(33))).is_err());
        assert!(parse("stepgate pattern=").is_err());
        assert_eq!(parse("stepgate pattern=-").unwrap().get("pattern"), &Val::S("-".into()));
        assert_eq!(parse("tape hiss=1").unwrap_err().split(';').next().unwrap(), "tape has no parameter 'hiss'");
        let mut sg = parse("stepgate").unwrap();
        assert_eq!(sg.set("pattern", Val::S("xx".into())), Ok(()));
        assert_eq!(sg.set("pattern", Val::S("xz".into())).unwrap_err(), "stepgate pattern 'xz': use 1 to 32 steps, x for a step that plays and - for one that is off");
        assert!(sg.set("pattern", Val::F(1.0)).is_err());
        assert!(sg.check_auto("pattern", &[], &[]).is_err());
        assert!(sg.check_auto("level", &[-12.0], &["-12".into()]).is_ok());
        // every number of the five can be automated
        for n in ["tremolo", "autopan", "midside", "stepgate", "tape"] {
            for q in kind(n).unwrap().params.iter().filter(|q| q.lo.is_some()) {
                assert!(q.auto, "{n} {} is a number that can't be automated", q.name);
            }
        }
        let eq_line = &describe()[0];
        assert!(
            eq_line.starts_with(concat!(
                "eq: mode lowcut|highcut|bell|lowshelf|highshelf|notch (bell), freq 20Hz..20kHz (1kHz) auto, gain -24dB..18dB (0dB) auto, q 0.1..10 (0.7071) auto, ",
                "slope 12..48 (24), on 0..1 (1) auto, b2_mode lowcut|highcut|bell|lowshelf|highshelf|notch (lowshelf), b2_freq 20Hz..20kHz (80Hz) auto,"
            )),
            "{eq_line}"
        );
        assert!(eq_line.ends_with("b8_slope 12..48 (24), b8_on 0..1 (0) auto"), "{eq_line}");
    }

    #[test]
    fn eq_strings_from_before_the_bands_are_read_and_written_as_they_were() {
        for old in [
            "eq", "eq bell 1kHz 0dB", "eq lowcut 120Hz", "eq lowcut 120Hz slope=48", "eq highcut 9kHz slope=12", "eq bell 400Hz -3dB q=2",
            "eq lowshelf 200Hz 2dB", "eq highshelf 6kHz -4dB q=1", "eq lowcut 120Hz bypass", "eq lowcut 60Hz slope=36",
        ] {
            let e = parse(old).unwrap();
            // a bare eq writes its defaults as it always did
            let want = if old == "eq" { "eq bell 1kHz 0dB" } else { old };
            assert_eq!(e.spec(), want, "{old}");
            assert_eq!(e.get("on"), &Val::F(1.0), "{old}: band 1 is on");
        }
    }

    #[test]
    fn eq_bands_two_to_eight_are_read_checked_and_written_in_order() {
        let e = parse("eq lowcut 120Hz b2_on=1 b2_mode=notch b2_freq=800Hz b2_q=4 b8_on=1 b8_gain=-3dB").unwrap();
        assert_eq!(e.spec(), "eq lowcut 120Hz b2_mode=notch b2_freq=800Hz b2_q=4 b2_on=1 b8_gain=-3dB b8_on=1");
        assert_eq!(e.get("b2_mode"), &Val::S("notch".into()));
        assert_eq!(e.get("b8_mode"), &Val::S("highshelf".into()));
        // a band with its defaults and on, band 1 off
        assert_eq!(parse("eq b4_on=1 on=0").unwrap().spec(), "eq bell 1kHz 0dB on=0 b4_on=1");
        assert_eq!(parse("eq notch 1kHz q=3").unwrap().spec(), "eq notch 1kHz 0dB q=3");
        // nine bands is an error, and so is each value out of its range or kind
        assert!(parse("eq b9_on=1").unwrap_err().starts_with("eq has no parameter 'b9_on'; it has mode, freq, gain, q, slope, on, b2_mode"));
        assert_eq!(parse("eq b2_freq=10Hz").unwrap_err(), "eq b2_freq 10Hz is outside 20Hz .. 20kHz");
        assert_eq!(parse("eq b3_gain=20dB").unwrap_err(), "eq b3_gain 20dB is outside -24dB .. 18dB");
        assert_eq!(parse("eq b3_q=0.01").unwrap_err(), "eq b3_q 0.01 is outside 0.1 .. 10");
        assert_eq!(parse("eq b4_slope=60").unwrap_err(), "eq b4_slope 60 is outside 12 .. 48");
        assert_eq!(parse("eq b5_on=2").unwrap_err(), "eq b5_on 2 is outside 0 .. 1");
        assert_eq!(parse("eq b5_mode=peak").unwrap_err(), "b5_mode 'peak': use one of lowcut, highcut, bell, lowshelf, highshelf, notch");
        assert_eq!(parse("eq b5_on=1 b5_on=0").unwrap_err(), "eq: b5_on given twice");
        assert_eq!(parse("eq bell 1kHz 0dB b6_freq=abc").unwrap_err(), "b6_freq: can't read 'abc'; try b6_freq=3.5kHz");
        assert_eq!(parse("eq b6_gain=3kHz").unwrap_err(), "b6_gain '3kHz': unit should be dB");
        // a second type for band 1 still says to add another eq
        assert!(parse("eq lowcut 200Hz highcut 5kHz").unwrap_err().contains("'highcut' is a second mode"));
    }

    #[test]
    fn beats_settings_read_times_and_beats() {
        let t = kind("delay").unwrap().param("time").unwrap();
        let at = |s: &str, bpm: Option<f64>| parse_value_at(s, t, bpm);
        assert_eq!(at("0.5", None), Ok(Val::F(0.5)));
        assert_eq!(at("0.5b", None), Ok(Val::F(0.5)));
        assert_eq!(at("2 Beats", None), Ok(Val::F(2.0)));
        assert_eq!(at("1/8", None), Ok(Val::F(0.5)));
        assert_eq!(at("227ms", Some(120.0)), Ok(Val::F(0.454)));
        assert_eq!(at("0.227s", Some(120.0)), Ok(Val::F(0.454)));
        assert_eq!(at("500ms", Some(90.0)), Ok(Val::F(0.75)));
        assert!(at("227ms", None).unwrap_err().contains("no song tempo"));
        assert!(at("fast", Some(120.0)).unwrap_err().contains("time=0.5"));
        assert_eq!(with_beats("delay time=227ms feedback=20%", 120.0).unwrap(), "delay time=0.454 feedback=20%");
        assert_eq!(with_beats("delay 250ms", 120.0).unwrap(), "delay 0.5");
        assert_eq!(with_beats("delay time=0.5b bypass", 120.0).unwrap(), "delay time=0.5 bypass");
        assert_eq!(with_beats("delay time=1/4 wet=30%", 120.0).unwrap(), "delay time=1/4 wet=30%");
    }

    #[test]
    fn every_value_of_every_band_but_the_type_and_the_slope_can_be_automated() {
        let e = parse("eq").unwrap();
        for n in 1..=EQ_BANDS {
            let key = |f: &str| if n == 1 { f.to_string() } else { format!("b{n}_{f}") };
            for f in ["freq", "gain", "q", "on"] {
                assert!(e.check_auto(&key(f), &[], &[]).is_ok(), "{}", key(f));
            }
            for f in ["mode", "slope"] {
                assert!(e.check_auto(&key(f), &[], &[]).unwrap_err().contains("can't be automated; these can: freq, gain, q, on, b2_freq"), "{}", key(f));
            }
        }
        assert_eq!(e.check_auto("b4_gain", &[-30.0], &["-30".into()]).unwrap_err(), "eq b4_gain automation value -30 is outside -24 .. 18");
        assert_eq!(e.kind.params.len(), EQ_BANDS * EQ_PER_BAND);
    }
    #[test]
    fn eq_gain_goes_from_minus_24_to_plus_18_on_every_band() {
        for b in 1..=EQ_BANDS {
            let pre = if b == 1 { String::new() } else { format!("b{b}_") };
            let k = kind("eq").unwrap();
            let g = k.params.iter().find(|p| p.name == format!("{pre}gain")).unwrap();
            assert_eq!((g.lo_f(), g.hi_f()), (Some(-24.0), Some(18.0)), "band {b}");
            for (v, ok) in [("-24dB", true), ("18dB", true), ("12.5dB", true), ("-24.5dB", false), ("18.5dB", false)] {
                let r = parse(&format!("eq {pre}gain={v}"));
                assert_eq!(r.is_ok(), ok, "band {b} {v}");
            }
        }
        assert_eq!(parse("eq bell 1kHz 18dB").unwrap().spec(), "eq bell 1kHz 18dB");
        assert_eq!(parse("eq bell 1kHz 18.5dB").unwrap_err(), "eq gain 18.5dB is outside -24dB .. 18dB");
        let e = parse("eq b2_on=1 b2_gain=15dB").unwrap();
        assert!(e.check_auto("b2_gain", &[18.0], &["18".into()]).is_ok());
        assert!(e.check_auto("gain", &[18.5], &["18.5".into()]).is_err());
    }

    #[test]
    fn on_off_parameters_are_marked_as_switches() {
        let mut got: Vec<String> = Vec::new();
        for k in EFFECTS.iter() {
            for p in k.params.iter().filter(|p| p.switch) {
                assert_eq!((p.lo, p.hi, p.unit, p.auto), (Some("0"), Some("1"), "", true), "{} {}", k.name, p.name);
                got.push(format!("{} {}", k.name, p.name));
            }
        }
        let mut want: Vec<String> = Vec::new();
        for b in 1..=4 {
            want.push(format!("multiband b{b}_solo"));
            want.push(format!("multiband b{b}_bypass"));
        }
        for b in 1..=3 {
            want.push(format!("splitter b{b}_mute"));
        }
        for n in ["c", "cs", "d", "ds", "e", "f", "fs", "g", "gs", "a", "as", "b"] {
            want.push(format!("pitchfix note_{n}"));
        }
        for b in 1..=EQ_BANDS {
            want.push(format!("eq {}on", if b == 1 { String::new() } else { format!("b{b}_") }));
        }
        got.sort();
        want.sort();
        assert_eq!(got, want);
        // a knob is never a switch: the other 0..1 values (mix, depth, wet) stay knobs
        assert!(!kind("sat").unwrap().params.iter().any(|p| p.switch));
    }
}
