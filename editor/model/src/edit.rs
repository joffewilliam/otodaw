//! Sample edit strings as data (port of the parsing half of tools/music/daw/edit.py). The audio
//! work of an edit (tune, stretch, resample ...) is the engine's, behind `seams::SampleBuilder`.

use crate::py;
use indexmap::IndexMap;
use regex::Regex;
use std::sync::OnceLock;

pub const OPS: [&str; 14] = ["tune", "pitch", "stretch", "trim", "fade", "reverse", "chop", "layer", "drive", "normalize", "resample", "gain", "silence", "part"];

/// The edits only the Rust engine builds (`daw.py` reads and writes them and refuses to render them).
pub const RUST_ONLY_OPS: [&str; 3] = ["gain", "silence", "part"];

/// `gain` range in dB.
pub const GAIN_RANGE: (f64, f64) = (-96.0, 24.0);

pub fn is_op(t: &str) -> bool {
    OPS.contains(&t)
}

/// A time in an edit: seconds, beats or the end of the sample.
#[derive(Clone, Debug, PartialEq)]
pub enum Time {
    S(f64),
    B(f64),
    End,
}

/// One parsed edit.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    Tune(i64),
    Pitch(f64),
    Stretch(Vec<f64>),
    Trim(Time, Time),
    Fade(String, Time),
    Reverse,
    ChopBeats(f64),
    ChopOnsets(f64),
    /// Slices that start at these times (and at 0), in the order given.
    ChopAt(Vec<Time>),
    Layer(String, f64, f64),
    Drive(f64),
    Normalize(f64),
    ResampleSynth(String, IndexMap<String, String>),
    ResampleTrack(String, String, i64, i64),
    /// Every frame louder or quieter by these dB.
    Gain(f64),
    /// The frames from the first time up to the second set to silence.
    Silence(Time, Time),
    /// One edit on the frames from the first time up to the second only.
    Part(Time, Time, PartOp),
}

/// What `part <from> <to>` does to its frames.
#[derive(Clone, Debug, PartialEq)]
pub enum PartOp {
    Reverse,
    Gain(f64),
    Normalize(f64),
    FadeIn,
    FadeOut,
}

fn db(t: &str) -> Result<f64, String> {
    static R: OnceLock<Regex> = OnceLock::new();
    let r = R.get_or_init(|| Regex::new(r"(?i)^([+-]?\d+\.?\d*)(db)?$").unwrap());
    match r.captures(t) {
        Some(m) => Ok(m[1].parse().unwrap()),
        None => Err(format!("'{t}' is not a dB value")),
    }
}

fn num(t: &str, what: &str) -> Result<f64, String> {
    py::parse_float(t).ok_or_else(|| format!("{what}: '{t}' is not a number"))
}

pub fn time(t: &str) -> Result<Time, String> {
    static R: OnceLock<Regex> = OnceLock::new();
    if t == "end" {
        return Ok(Time::End);
    }
    let r = R.get_or_init(|| Regex::new(r"^([+-]?\d+\.?\d*|\.\d+)(ms|s|b)?$").unwrap());
    let Some(m) = r.captures(t) else {
        return Err(format!("'{t}' is not a time (use 0.5s, 200ms, 2b or end)"));
    };
    let v: f64 = py::parse_float(&m[1]).unwrap();
    Ok(match m.get(2).map(|x| x.as_str()).unwrap_or("s") {
        "b" => Time::B(v),
        "ms" => Time::S(v / 1000.0),
        _ => Time::S(v),
    })
}

/// edit.note_number: 'F1' -> 29.
pub fn note_number(name: &str) -> Result<i64, String> {
    static R: OnceLock<Regex> = OnceLock::new();
    let r = R.get_or_init(|| Regex::new(r"^([A-G])([#b]?)(-?\d)$").unwrap());
    let Some(m) = r.captures(name) else {
        return Err(format!("'{name}' is not a note name like F1 or D#2"));
    };
    let pc = match &m[1] {
        "C" => 0, "D" => 2, "E" => 4, "F" => 5, "G" => 7, "A" => 9, _ => 11,
    } + match &m[2] {
        "#" => 1,
        "b" => -1,
        _ => 0,
    };
    Ok(12 * (m[3].parse::<i64>().unwrap() + 1) + pc)
}

/// edit.parse_edit: an edit string -> Edit, or EditError's text.
pub fn parse_edit(text: &str) -> Result<Edit, String> {
    let t = py::split(text);
    if t.is_empty() {
        return Err("empty edit".into());
    }
    let (op, a) = (t[0], &t[1..]);
    if !is_op(op) {
        return Err(format!("unknown edit '{}'; edits: {}", op, OPS.join(", ")));
    }
    let need = |k: usize| -> Result<(), String> {
        if a.len() < k {
            Err(format!("'{}': {} needs {} value{}", text, op, k, if k > 1 { "s" } else { "" }))
        } else {
            Ok(())
        }
    };
    Ok(match op {
        "tune" => {
            need(1)?;
            Edit::Tune(note_number(a[0])?)
        }
        "pitch" => {
            need(1)?;
            let v = num(a[0], "pitch")?;
            if v.abs() > 36.0 {
                return Err("pitch is limited to +-36 semitones".into());
            }
            Edit::Pitch(v)
        }
        "stretch" => {
            need(1)?;
            let mut v = Vec::new();
            for x in a.iter().take(2) {
                v.push(num(x, "stretch bpm")?);
            }
            if v.iter().any(|b| !(20.0..=400.0).contains(b)) {
                return Err("stretch bpm must be 20..400".into());
            }
            Edit::Stretch(v)
        }
        "trim" => {
            need(2)?;
            Edit::Trim(time(a[0])?, time(a[1])?)
        }
        "fade" => {
            need(2)?;
            if a[0] != "in" && a[0] != "out" {
                return Err("fade in <time> or fade out <time>".into());
            }
            let tt = time(a[1])?;
            if tt == Time::End {
                return Err("fade length can't be 'end'".into());
            }
            Edit::Fade(a[0].to_string(), tt)
        }
        "reverse" => Edit::Reverse,
        "chop" => {
            need(1)?;
            if a[0] == "beats" {
                need(2)?;
                let n = num(a[1], "chop beats")?;
                if !(1.0 / 32.0..=64.0).contains(&n) {
                    return Err("chop beats: 1/32 .. 64".into());
                }
                Edit::ChopBeats(n)
            } else if a[0] == "onsets" {
                Edit::ChopOnsets(if a.len() > 1 { db(a[1])? } else { 9.0 })
            } else if a[0] == "at" {
                need(2)?;
                let mut v = Vec::new();
                for x in &a[1..] {
                    let t = time(x)?;
                    match t {
                        Time::S(u) | Time::B(u) if u > 0.0 => v.push(t),
                        _ => return Err(format!("chop at: '{x}' should be a time after 0")),
                    }
                }
                Edit::ChopAt(v)
            } else {
                return Err("chop beats <n>, chop onsets [<dB>] or chop at <time> ...".into());
            }
        }
        "layer" => {
            need(1)?;
            let g1 = if a.len() > 1 { db(a[1])? } else { 0.0 };
            let g2 = if a.len() > 2 { db(a[2])? } else { 0.0 };
            Edit::Layer(a[0].to_string(), g1, g2)
        }
        "drive" => {
            need(1)?;
            let v = db(a[0])?;
            if !(0.0..=36.0).contains(&v) {
                return Err("drive is 0..36 dB".into());
            }
            Edit::Drive(v)
        }
        "normalize" => {
            let v = if a.is_empty() { -1.0 } else { db(a[0])? };
            if v > 0.0 {
                return Err("normalize peak must be <= 0 dB".into());
            }
            Edit::Normalize(v)
        }
        "gain" => {
            need(1)?;
            let v = db(a[0])?;
            if !(GAIN_RANGE.0..=GAIN_RANGE.1).contains(&v) {
                return Err(format!("gain is {}..{} dB", GAIN_RANGE.0, GAIN_RANGE.1));
            }
            Edit::Gain(v)
        }
        "silence" => {
            need(2)?;
            Edit::Silence(time(a[0])?, time(a[1])?)
        }
        "part" => {
            need(3)?;
            let (from, to) = (time(a[0])?, time(a[1])?);
            let rest = &a[2..];
            let op = match rest[0] {
                "reverse" => PartOp::Reverse,
                "gain" => {
                    if rest.len() < 2 {
                        return Err(format!("'{text}': part gain needs a dB value"));
                    }
                    let v = db(rest[1])?;
                    if !(GAIN_RANGE.0..=GAIN_RANGE.1).contains(&v) {
                        return Err(format!("gain is {}..{} dB", GAIN_RANGE.0, GAIN_RANGE.1));
                    }
                    PartOp::Gain(v)
                }
                "normalize" => {
                    let v = if rest.len() > 1 { db(rest[1])? } else { -1.0 };
                    if v > 0.0 {
                        return Err("normalize peak must be <= 0 dB".into());
                    }
                    PartOp::Normalize(v)
                }
                "fade" => match rest.get(1).copied() {
                    Some("in") => PartOp::FadeIn,
                    Some("out") => PartOp::FadeOut,
                    _ => return Err("part <from> <to> fade in|out".into()),
                },
                _ => return Err("part <from> <to> reverse | gain <dB> | normalize [<dB>] | fade in|out".into()),
            };
            Edit::Part(from, to, op)
        }
        _ => {
            need(2)?;
            let kind = a[0];
            if kind == "synth" {
                let mut kw = IndexMap::new();
                for kv in &a[2..] {
                    let Some((k, v)) = kv.split_once('=') else {
                        return Err(format!("resample synth: '{kv}' should be key=value"));
                    };
                    if !["recipe", "note", "beats", "seed", "words"].contains(&k) {
                        return Err(format!("resample synth: unknown key {k}"));
                    }
                    if k == "note" {
                        note_number(v)?;
                    }
                    kw.insert(k.to_string(), v.to_string());
                }
                Edit::ResampleSynth(a[1].to_string(), kw)
            } else if kind == "track" || kind == "group" {
                need(3)?;
                static R: OnceLock<Regex> = OnceLock::new();
                let r = R.get_or_init(|| Regex::new(r"^(\d+)-(\d+)$").unwrap());
                let Some(m) = r.captures(a[2]) else {
                    return Err("resample track <name> <first>-<last>".into());
                };
                Edit::ResampleTrack(kind.to_string(), a[1].to_string(), m[1].parse().unwrap(), m[2].parse().unwrap())
            } else {
                return Err("resample synth|track|group ...".into());
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits() {
        assert_eq!(parse_edit("tune F1").unwrap(), Edit::Tune(29));
        assert_eq!(parse_edit("trim 0 1.8s").unwrap(), Edit::Trim(Time::S(0.0), Time::S(1.8)));
        assert_eq!(parse_edit("fade out 40ms").unwrap(), Edit::Fade("out".into(), Time::S(0.04)));
        assert_eq!(parse_edit("pitch 40").unwrap_err(), "pitch is limited to +-36 semitones");
        assert_eq!(parse_edit("tune").unwrap_err(), "'tune': tune needs 1 value");
        assert_eq!(parse_edit("trim 0").unwrap_err(), "'trim 0': trim needs 2 values");
        assert_eq!(parse_edit("wobble").unwrap_err().split(';').next().unwrap(), "unknown edit 'wobble'");
        assert!(parse_edit("resample track bass 9-16").is_ok());
        assert_eq!(parse_edit("resample synth growl note=X").unwrap_err(), "'X' is not a note name like F1 or D#2");
        assert_eq!(parse_edit("chop at 0.5 250ms 2b").unwrap(), Edit::ChopAt(vec![Time::S(0.5), Time::S(0.25), Time::B(2.0)]));
        assert_eq!(parse_edit("chop at").unwrap_err(), "'chop at': chop needs 2 values");
        assert_eq!(parse_edit("chop at 0").unwrap_err(), "chop at: '0' should be a time after 0");
        assert_eq!(parse_edit("chop at end").unwrap_err(), "chop at: 'end' should be a time after 0");
        assert_eq!(parse_edit("chop at x").unwrap_err(), "'x' is not a time (use 0.5s, 200ms, 2b or end)");
        assert_eq!(parse_edit("gain -3dB").unwrap(), Edit::Gain(-3.0));
        assert_eq!(parse_edit("gain 30").unwrap_err(), "gain is -96..24 dB");
        assert_eq!(parse_edit("silence 0.5 1s").unwrap(), Edit::Silence(Time::S(0.5), Time::S(1.0)));
        assert_eq!(parse_edit("silence 0.5").unwrap_err(), "'silence 0.5': silence needs 2 values");
        assert_eq!(parse_edit("part 1b end fade out").unwrap(), Edit::Part(Time::B(1.0), Time::End, PartOp::FadeOut));
        assert_eq!(parse_edit("part 0 2 gain -6").unwrap(), Edit::Part(Time::S(0.0), Time::S(2.0), PartOp::Gain(-6.0)));
        assert_eq!(parse_edit("part 0 2 normalize").unwrap(), Edit::Part(Time::S(0.0), Time::S(2.0), PartOp::Normalize(-1.0)));
        assert_eq!(parse_edit("part 0 2 wobble").unwrap_err(), "part <from> <to> reverse | gain <dB> | normalize [<dB>] | fade in|out");
        assert_eq!(parse_edit("chop x").unwrap_err(), "chop beats <n>, chop onsets [<dB>] or chop at <time> ...");
    }
}
