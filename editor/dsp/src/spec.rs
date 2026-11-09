//! Build an effect from the text the agent writes in a track's `fx` list (the grammar of
//! `tools/music/daw/fx.py`):
//!
//! ```text
//! <effect> [positional values] [param=value ...]
//! "eq bell 400Hz -3dB q=2"   "comp threshold=-20dB ratio=4"   "delay 1/8 feedback=30% wet=20%"
//! ```
//!
//! Values take units: Hz, kHz, dB, ms, s, % (a fraction: 35% = 0.35); delay time also takes a note
//! value (1/8, 1/16T, 1/4D) in beats. A value outside the range is an error, not clamped, as in
//! the Python parser. The parameter names, units and ranges of the devices are those of
//! `fx.py`, so every spec the Python side accepts for an effect built here gives the same
//! settings. Every name the Python side has is built here.

use crate::catalog;
use crate::convolution::{ConvolutionFx, Ir};
use engine::device::{Device, ParamInfo};

struct Entry {
    /// The name in the spec.
    name: &'static str,
    /// The catalog name of the device.
    device: &'static str,
    positional: &'static [&'static str],
    /// Settings that make the device behave like this spec name.
    preset: &'static [(&'static str, f64)],
    /// Names for the values of choice parameters.
    choices: &'static [(&'static str, &'static [&'static str])],
}

/// The names of the eq band types, in the order of the `mode` values.
const EQ_MODES: &[&str] = &["lowcut", "highcut", "bell", "lowshelf", "highshelf", "notch"];

const ENTRIES: &[Entry] = &[
    Entry {
        name: "eq",
        device: "eq",
        positional: &["mode", "freq", "gain"],
        preset: &[],
        choices: &[
            ("mode", EQ_MODES),
            ("b2_mode", EQ_MODES),
            ("b3_mode", EQ_MODES),
            ("b4_mode", EQ_MODES),
            ("b5_mode", EQ_MODES),
            ("b6_mode", EQ_MODES),
            ("b7_mode", EQ_MODES),
            ("b8_mode", EQ_MODES),
        ],
    },
    Entry { name: "comp", device: "comp", positional: &[], preset: &[], choices: &[("detect", &["peak", "rms"])] },
    Entry { name: "clip", device: "clip", positional: &["drive"], preset: &[], choices: &[] },
    Entry { name: "sat", device: "sat", positional: &["drive"], preset: &[], choices: &[("curve", &["tanh", "tape", "tube"])] },
    Entry { name: "drive", device: "sat", positional: &["drive"], preset: &[("level_match", 0.0)], choices: &[("curve", &["tanh", "tape", "tube"])] },
    Entry { name: "ott", device: "ott", positional: &["depth"], preset: &[], choices: &[] },
    Entry {
        name: "filter",
        device: "filter",
        positional: &["mode", "cutoff"],
        preset: &[],
        choices: &[("mode", &["lp", "hp", "bp", "lp12", "hp12", "bp12", "notch12", "notch24"]), ("type", &["ladder", "svf"])],
    },
    Entry { name: "chorus", device: "chorus", positional: &[], preset: &[], choices: &[] },
    Entry { name: "flanger", device: "flanger", positional: &[], preset: &[], choices: &[] },
    Entry { name: "phaser", device: "phaser", positional: &[], preset: &[], choices: &[] },
    Entry { name: "width", device: "width", positional: &["amount"], preset: &[], choices: &[] },
    Entry { name: "delay", device: "delay", positional: &["time"], preset: &[], choices: &[] },
    Entry { name: "reverb", device: "reverb", positional: &[], preset: &[], choices: &[] },
    Entry { name: "plate", device: "plate", positional: &[], preset: &[], choices: &[] },
    Entry { name: "convolution", device: "convolution", positional: &[], preset: &[], choices: &[("ir", &["room", "chamber", "hall", "cathedral", "plate"])] },
    Entry { name: "vocoder", device: "vocoder", positional: &[], preset: &[], choices: &[] },
    Entry { name: "spectrum", device: "spectrum", positional: &[], preset: &[], choices: &[] },
    Entry { name: "gate", device: "gate", positional: &["threshold"], preset: &[], choices: &[] },
    Entry { name: "crush", device: "crush", positional: &["bits"], preset: &[], choices: &[] },
    Entry { name: "gain", device: "gain", positional: &["db"], preset: &[], choices: &[] },
    Entry { name: "transient", device: "transient", positional: &["attack", "sustain"], preset: &[], choices: &[] },
    Entry {
        name: "tremolo",
        device: "tremolo",
        positional: &[],
        preset: &[],
        choices: &[("sync", &["off", "on"]), ("shape", &["sine", "triangle", "square"])],
    },
    Entry {
        name: "autopan",
        device: "autopan",
        positional: &[],
        preset: &[],
        choices: &[("sync", &["off", "on"]), ("shape", &["sine", "triangle", "square"])],
    },
    Entry { name: "midside", device: "midside", positional: &[], preset: &[], choices: &[] },
    Entry { name: "stepgate", device: "stepgate", positional: &[], preset: &[], choices: &[] },
    Entry { name: "tape", device: "tape", positional: &[], preset: &[], choices: &[] },
    Entry { name: "limiter", device: "limiter", positional: &[], preset: &[], choices: &[] },
    Entry { name: "pitch", device: "pitch", positional: &["semitones"], preset: &[], choices: &[("formant_comp", &["off", "on"])] },
    Entry { name: "multiband", device: "multiband", positional: &[], preset: &[], choices: &[] },
    Entry { name: "splitter", device: "splitter", positional: &[], preset: &[], choices: &[] },
    Entry {
        name: "pitchfix",
        device: "pitchfix",
        positional: &[],
        preset: &[],
        choices: &[("root", &["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"]), ("scale", &["major", "minor", "chromatic", "custom"])],
    },
];

fn parse_value(text: &str, p: &ParamInfo, choices: Option<&[&str]>, effect: &str) -> Result<f64, String> {
    if let Some(names) = choices {
        return names.iter().position(|n| *n == text).map(|k| k as f64).ok_or_else(|| format!("{} '{text}': use one of {}", p.name, names.join(", ")));
    }
    if p.unit == "beats" {
        if let Some(rest) = text.strip_prefix("1/") {
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            let suffix = &rest[digits.len()..];
            if let Ok(d) = digits.parse::<u32>() {
                let mul = match suffix.to_ascii_lowercase().as_str() {
                    "" => Some(1.0),
                    "t" => Some(2.0 / 3.0),
                    "d" => Some(1.5),
                    _ => None,
                };
                if let (Some(m), true) = (mul, d > 0) {
                    return check(4.0 / d as f64 * m, p, effect);
                }
            }
        }
    }
    // number, then an optional unit
    let t = text.trim();
    let end = t.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '+' || c == '-')).unwrap_or(t.len());
    let (num, unit) = t.split_at(end);
    let mut v: f64 = num.parse().map_err(|_| format!("{}: can't read '{text}'", p.name))?;
    let unit = unit.trim().to_ascii_lowercase();
    let ok: &[&str] = match p.unit {
        "Hz" => &["hz", "khz", ""],
        "dB" => &["db", ""],
        "ms" => &["ms", "s", ""],
        "frac" => &["%", ""],
        "x" => &["x", "", "%"],
        "st" => &["st", ""],
        "beats" => &["", "b", "beat", "beats"],
        _ => &[""],
    };
    if !ok.contains(&unit.as_str()) {
        return Err(format!("{} '{text}': unit should be {}", p.name, if p.unit.is_empty() { "none" } else { p.unit }));
    }
    match unit.as_str() {
        "khz" => v *= 1000.0,
        "%" => v /= 100.0,
        "s" if p.unit == "ms" => v *= 1000.0,
        _ => {}
    }
    check(v, p, effect)
}

fn check(v: f64, p: &ParamInfo, effect: &str) -> Result<f64, String> {
    if !v.is_finite() || v < p.min - 1e-9 || v > p.max + 1e-9 {
        return Err(format!("{effect} {} {v} is outside {} .. {}", p.name, p.min, p.max));
    }
    Ok(v)
}

/// What the song gives the `convolution` effect for `sample=<name>`: the built audio of that song sample.
pub type IrLoader<'a> = &'a mut dyn FnMut(&str) -> Result<Ir, String>;

/// Parse a spec such as `"comp threshold=-20dB ratio=4"` and build the device. A `convolution` spec with
/// `sample=<name>` is an error here: the sample is the song's (use `parse_with`).
pub fn parse(spec: &str) -> Result<Box<dyn Device>, String> {
    parse_with(spec, &mut |n| Err(format!("convolution sample={n}: a sample is the song's; there is no song here")))
}

/// `parse`, with `load` giving the audio of a song sample for the `convolution` effect's `sample=`.
pub fn parse_with(spec: &str, load: IrLoader) -> Result<Box<dyn Device>, String> {
    let mut toks: Vec<&str> = spec.split_whitespace().collect();
    // `sample=<name>` is text, not a number: the song's sample is the impulse response
    let mut sample: Option<&str> = None;
    if toks.first() == Some(&"convolution") {
        toks.retain(|t| match t.strip_prefix("sample=") {
            Some(n) => {
                sample = Some(n);
                false
            }
            None => true,
        });
    }
    // `pattern=<steps>` is text, not a number: the step gate's pattern
    let mut pattern: Option<&str> = None;
    if toks.first() == Some(&"stepgate") {
        toks.retain(|t| match t.strip_prefix("pattern=") {
            Some(p) => {
                pattern = Some(p);
                false
            }
            None => true,
        });
    }
    let Some(name) = toks.first() else { return Err("empty effect".into()) };
    let entry = ENTRIES.iter().find(|e| e.name == *name).ok_or_else(|| {
        let known: Vec<&str> = ENTRIES.iter().map(|e| e.name).collect();
        format!("unknown effect '{name}'; effects: {}", known.join(", "))
    })?;
    let (_, ctor) = catalog().into_iter().find(|(n, _)| *n == entry.device).expect("catalog entry");
    let mut dev: Box<dyn Device> = match sample {
        Some(n) => {
            let ir = load(n)?;
            let mut c = ConvolutionFx::new();
            c.core_mut().set_ir(ir);
            Box::new(c)
        }
        None if pattern.is_some() => {
            let mut g = crate::stepgate::StepGateFx::new();
            g.core_mut().set_pattern(pattern.unwrap_or_default())?;
            Box::new(g)
        }
        None => ctor(),
    };
    let params = dev.params();
    for (k, v) in entry.preset {
        let p = params.iter().find(|p| p.name == *k).expect("preset parameter");
        dev.set_param(p.id, *v);
    }
    let mut pos = entry.positional.iter();
    let mut seen: Vec<&str> = vec![];
    for t in &toks[1..] {
        let (key, val) = match t.split_once('=') {
            Some((k, v)) => (k, v),
            None => {
                let k = pos.next().ok_or_else(|| format!("{name}: extra value '{t}'; name it like param=value"))?;
                (*k, *t)
            }
        };
        let p = params
            .iter()
            .find(|p| p.name == key)
            .ok_or_else(|| format!("{name} has no parameter '{key}'; it has {}", params.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")))?;
        if seen.contains(&key) {
            return Err(format!("{name}: {key} given twice"));
        }
        seen.push(key);
        let choices = entry.choices.iter().find(|(n, _)| *n == key).map(|(_, c)| *c);
        let v = parse_value(val, p, choices, name)?;
        dev.set_param(p.id, p.clamp(v));
    }
    Ok(dev)
}

/// One line per effect with its parameters, ranges and defaults.
pub fn describe() -> String {
    let mut out = String::new();
    for e in ENTRIES {
        let (_, ctor) = catalog().into_iter().find(|(n, _)| *n == e.device).unwrap();
        let d = ctor();
        let ps: Vec<String> = d.params().iter().map(|p| format!("{} {}..{} {} ({})", p.name, p.min, p.max, p.unit, p.default)).collect();
        out.push_str(&format!("{}: {}\n", e.name, ps.join(", ")));
    }
    out
}
