//! `roll <track> <bar[:beat]> bend ...`: a note clip's pitch bend curve, for the piano roll's
//! bend lane, MIDI recording and the agent. Points are beats from the clip start and semitones,
//! with the shapes of automation points (line, curve -1..1, hold). Every form is one change.

use super::roll::{find_clip, which};
use super::*;
use crate::roll::{Meter, TICKS_PER_BEAT};
use crate::song::{Bend, BendPoint, Num, BEND_RANGE_MAX};

const USAGE: &str = "roll <track> <bar[:beat]> [clip=<index>] bend [add|set|remove|clear|points] ... [range=<semitones>]";

/// `bar:beat` in the clip (1:1 is its start) -> beats from the clip start, any fraction. Each bar
/// of the clip is as long as the song bar it lands on (`meter`), as for the notes.
pub(super) fn at_of(text: &str, meter: &Meter) -> CR<f64> {
    let r = rx!(r"\A(\d+)(?::(\d+(?:\.\d+)?))?\z");
    let Some(m) = r.captures(py::strip(text)) else {
        return bad(format!("at '{text}': write bar:beat in the clip, like 1:1 or 2:3.5"));
    };
    let bar: i64 = m[1].parse().unwrap_or(i64::MAX / 1024);
    let beat = m.get(2).and_then(|x| py::parse_float(x.as_str())).unwrap_or(1.0);
    if bar < 1 {
        return bad(format!("at '{text}': bars start at 1 and beats run 1 to 4.99"));
    }
    let tpb = TICKS_PER_BEAT as f64;
    let beats = meter.len(bar - 1) as f64 / tpb;
    if !(1.0..1.0 + beats).contains(&beat) {
        if beats == 4.0 {
            return bad(format!("at '{text}': bars start at 1 and beats run 1 to 4.99"));
        }
        let (n, d) = meter.sig(bar - 1);
        return bad(format!("at '{text}': bar {bar} of the clip is {n}/{d}, so its beats run 1 to {}", py::g(py::round(beats + 0.99, 4))));
    }
    Ok(py::round(meter.start(bar - 1) as f64 / tpb + beat - 1.0, 6))
}

/// Beats from the clip start -> `bar:beat` on the clip's bars.
pub(super) fn at_text(b: f64, meter: &Meter) -> String {
    let tpb = TICKS_PER_BEAT as f64;
    let (k, _) = meter.bar_at((b.max(0.0) * tpb).floor() as i64);
    let start = meter.start(k) as f64 / tpb;
    format!("{}:{}", k + 1, py::g(py::round(b - start + 1.0, 4)))
}

/// Semitones within the clip's bend range; `st` may follow.
fn semis_of(t: &str, range: i64) -> CR<f64> {
    let v = num(t, "semitones", &["st"], None, None)?;
    if v.abs() > range as f64 + 1e-9 {
        return bad(format!("bend '{t}': the clip bends {range} semitones at most each way (set range= up to {BEND_RANGE_MAX})"));
    }
    Ok(py::round(v, 4))
}

pub(super) fn curve_of(t: &str) -> CR<Bend> {
    let v = num(t, "curve", &[], Some(-1.0), Some(1.0))?;
    Ok(if v == 0.0 { Bend::Line } else { Bend::Curve(Num::f(py::round(v, 4))) })
}

/// `curve=<-1..1>`, `line` or `hold` -> the segment shape, None when none is given.
pub(super) fn shape_of(x: &Args) -> CR<Option<Bend>> {
    let n = x.kv.contains_key("curve") as usize + x.fl.contains("line") as usize + x.fl.contains("hold") as usize;
    if n > 1 {
        return bad("give one of curve=, line or hold");
    }
    if let Some(c) = x.kv.get("curve") {
        return curve_of(c).map(Some);
    }
    Ok(if x.fl.contains("hold") {
        Some(Bend::Hold)
    } else if x.fl.contains("line") {
        Some(Bend::Line)
    } else {
        None
    })
}

fn semis_text(v: f64) -> String {
    format!("{}{} semitone{}", if v > 0.0 { "+" } else { "" }, py::g(v), if v.abs() == 1.0 { "" } else { "s" })
}

pub(super) fn shape_text(b: Bend) -> String {
    match b {
        Bend::Line => String::new(),
        Bend::Hold => ", hold".into(),
        Bend::Curve(t) => format!(", curve {}", py::g(t.v)),
        Bend::Smooth => ", smooth".into(),
    }
}

/// `points <beat>,<semitones>[,<curve>|line|hold] ...`: beats from the clip start, in order.
fn points_of(pos: &[String], range: i64) -> CR<Vec<BendPoint>> {
    let mut out: Vec<BendPoint> = vec![];
    for p in pos {
        let bits: Vec<&str> = p.split(',').collect();
        let use_ = || CmdError::Bad(format!("point '{p}': write <beat>,<semitones> or <beat>,<semitones>,<curve|hold>, beats from the clip start"));
        if bits.len() != 2 && bits.len() != 3 {
            return Err(use_());
        }
        let beat = py::parse_float(py::strip(bits[0])).filter(|v| v.is_finite() && *v >= 0.0).ok_or_else(use_)?;
        let semis = semis_of(bits[1], range)?;
        let shape = match bits.get(2).map(|t| py::strip(t)) {
            None | Some("line") => Bend::Line,
            Some("hold") => Bend::Hold,
            Some(t) => curve_of(t)?,
        };
        let beat = py::round(beat, 6);
        if out.last().map(|l| l.beat.v > beat).unwrap_or(false) {
            return bad("bend points go in beat order");
        }
        out.push(BendPoint { beat: Num::f(beat), semis: Num::f(semis), shape });
    }
    Ok(out)
}

/// Put `p` in beat order, replacing a point at the same beat.
pub(super) fn insert(pts: &mut Vec<BendPoint>, p: BendPoint) {
    pts.retain(|q| (q.beat.v - p.beat.v).abs() > 1e-9);
    let k = pts.partition_point(|q| q.beat.v <= p.beat.v);
    pts.insert(k, p);
}

pub(super) fn c_bend(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let x = split_args_at(a, 1, &["hold", "line"], Some(&["clip", "curve", "at", "to", "range"]))?;
    if x.pos.len() < 3 {
        return bad(USAGE);
    }
    let song = s.need_mut()?;
    let (track, where_) = (x.pos[0].clone(), x.pos[1].clone());
    let idx = find_clip(song, &track, &where_, x.kv.get("clip").map(|s| s.as_str()))?;
    let c = song.clips[idx].clone();
    let meter = song.clip_meter(&c);
    let head = format!("clip [{idx}] on {track}");
    let sub = x.pos.get(3).map(|s| py::lower(s));
    let pos: &[String] = if x.pos.len() > 4 { &x.pos[4..] } else { &[] };
    let range = match x.kv.get("range") {
        Some(r) => {
            let v = num(r, "range", &["st"], Some(1.0), Some(BEND_RANGE_MAX as f64))?;
            if v.fract() != 0.0 {
                return bad(format!("range '{r}': whole semitones, 1 to {BEND_RANGE_MAX}"));
            }
            v as i64
        }
        None => c.bend_range,
    };
    let only = |kv: &[&str], fl: &[&str], what: &str| -> CR<()> {
        for k in x.kv.keys() {
            if !["clip", "range"].contains(&k.as_str()) && !kv.contains(&k.as_str()) {
                return bad(format!("bend {what} takes no {k}="));
            }
        }
        for f in &x.fl {
            if !fl.contains(&f.as_str()) {
                return bad(format!("bend {what} takes no {f}"));
            }
        }
        Ok(())
    };
    let mut pts = c.bend.clone();
    let what: String;
    match sub.as_deref() {
        None => {
            only(&[], &[], "")?;
            if !x.kv.contains_key("range") {
                let mut lines = vec![format!(
                    "{head}: pitch bend, {} point{}, range {} semitones each way",
                    pts.len(),
                    if pts.len() == 1 { "" } else { "s" },
                    c.bend_range
                )];
                for (i, p) in pts.iter().enumerate() {
                    lines.push(format!("  {:>3} {:<8} {}{}", i + 1, at_text(p.beat.v, &meter), semis_text(p.semis.v), shape_text(p.shape)));
                }
                return Ok(lines);
            }
            what = format!("bend range {range} semitones");
        }
        Some("add") => {
            only(&["curve"], &["hold", "line"], "add")?;
            if pos.len() != 2 {
                return bad("roll <track> <bar> bend add <bar:beat> <semitones> [curve=-1..1|hold]");
            }
            let beat = at_of(&pos[0], &meter)?;
            let semis = semis_of(&pos[1], range)?;
            let shape = shape_of(&x)?.unwrap_or(Bend::Line);
            insert(&mut pts, BendPoint { beat: Num::f(beat), semis: Num::f(semis), shape });
            what = format!("bend point at {} ({})", at_text(beat, &meter), semis_text(semis));
        }
        Some("set") => {
            only(&["curve", "at", "to"], &["hold", "line"], "set")?;
            if pos.len() != 1 {
                return bad("roll <track> <bar> bend set <point> [at=<bar:beat>] [to=<semitones>] [curve=-1..1|line|hold]");
            }
            let n = match pos[0].parse::<usize>() {
                Ok(n) if n >= 1 && n <= pts.len() => n - 1,
                _ => return bad(format!("point '{}': give a point number from the list, 1 to {}", pos[0], pts.len())),
            };
            let shape = shape_of(&x)?;
            if !x.kv.contains_key("at") && !x.kv.contains_key("to") && shape.is_none() {
                return bad("bend set: give at=, to=, curve=, line or hold");
            }
            let mut p = pts.remove(n);
            if let Some(t) = x.kv.get("at") {
                p.beat = Num::f(at_of(t, &meter)?);
            }
            if let Some(v) = x.kv.get("to") {
                p.semis = Num::f(semis_of(v, range)?);
            }
            if let Some(b) = shape {
                p.shape = b;
            }
            insert(&mut pts, p);
            what = format!("bend point at {} ({}{})", at_text(p.beat.v, &meter), semis_text(p.semis.v), shape_text(p.shape));
        }
        Some("remove") => {
            only(&[], &[], "remove")?;
            if pos.len() != 1 {
                return bad("roll <track> <bar> bend remove <points>");
            }
            if pts.is_empty() {
                return bad(format!("{head} has no bend points"));
            }
            let w = which(&pos[0], pts.len())
                .map_err(|_| CmdError::Bad(format!("points '{}': give point numbers from the list (1 to {}), like 3, 1,4,6, 2-5 or all", pos[0], pts.len())))?;
            let mut k = 0;
            pts.retain(|_| {
                k += 1;
                !w.contains(&(k - 1))
            });
            what = format!("removed {} bend point{}", w.len(), if w.len() == 1 { "" } else { "s" });
        }
        Some("clear") => {
            only(&[], &[], "clear")?;
            if !pos.is_empty() {
                return bad("roll <track> <bar> bend clear");
            }
            pts.clear();
            what = "bend cleared".into();
        }
        Some("points") => {
            only(&[], &[], "points")?;
            if pos.is_empty() {
                return bad("roll <track> <bar> bend points <beat>,<semitones>[,<curve>|hold] ... (beats from the clip start; bend clear takes them all out)");
            }
            pts = points_of(pos, range)?;
            what = "bend points set".into();
        }
        Some(o) => return bad(format!("unknown bend action '{o}'; use add, set, remove, clear or points")),
    }
    for (i, p) in pts.iter().enumerate() {
        if p.semis.v.abs() > range as f64 + 1e-9 {
            return bad(format!("bend point {} bends {}; range={range} is too small for it", i + 1, semis_text(p.semis.v)));
        }
    }
    if pts != c.bend || range != c.bend_range {
        // a curve that starts now repeats with the note text; one from before the key keeps its way
        let bend_loop = c.bend_loop || (c.bend.is_empty() && !pts.is_empty());
        song.set_clip(idx, |c| {
            c.bend = pts.clone();
            c.bend_range = range;
            c.bend_loop = bend_loop && !pts.is_empty();
        })?;
    }
    Ok(vec![format!("{head}: {what}; {} bend point{}", pts.len(), if pts.len() == 1 { "" } else { "s" })])
}
