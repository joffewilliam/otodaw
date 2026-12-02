//! `roll <track> <bar[:beat]> lane <name> ...` and `lanes`: a note clip's controller lanes, for
//! the piano roll's controller lane, MIDI recording and the agent (`docs/model.md` "Controller
//! lanes"). Points are beats from the clip start and values 0 to 127, with the shapes of bend
//! points (line, curve -1..1, hold). Every form is one change.

use super::bend::{at_of, at_text, curve_of, insert, shape_of, shape_text};
use super::roll::{find_clip, which};
use super::*;
use crate::song::{Bend, BendPoint, CtlLane, CtlTarget, Num, CTL_MAX};

const USAGE: &str = "roll <track> <bar[:beat]> [clip=<index>] lane <name> [add|set|remove|clear|points] ... (lanes lists them; names: cc0-cc127, pressure, pressure:<key>, expression:<key>, brightness:<key>, vibrato:<key>)";

fn value_of(t: &str) -> CR<f64> {
    let v = num(t, "value", &[], Some(0.0), Some(CTL_MAX))?;
    Ok(py::round(v, 2))
}

/// `points <beat>,<value>[,<curve>|line|hold] ...`: beats from the clip start, in order.
fn points_of(pos: &[String]) -> CR<Vec<BendPoint>> {
    let mut out: Vec<BendPoint> = vec![];
    for p in pos {
        let bits: Vec<&str> = p.split(',').collect();
        let use_ = || CmdError::Bad(format!("point '{p}': write <beat>,<value> or <beat>,<value>,<curve|hold>, beats from the clip start"));
        if bits.len() != 2 && bits.len() != 3 {
            return Err(use_());
        }
        let beat = py::parse_float(py::strip(bits[0])).filter(|v| v.is_finite() && *v >= 0.0).ok_or_else(use_)?;
        let value = value_of(bits[1])?;
        let shape = match bits.get(2).map(|t| py::strip(t)) {
            None | Some("line") => Bend::Line,
            Some("hold") => Bend::Hold,
            Some(t) => curve_of(t)?,
        };
        let beat = py::round(beat, 6);
        if out.last().map(|l| l.beat.v > beat).unwrap_or(false) {
            return bad("points go in beat order");
        }
        out.push(BendPoint { beat: Num::f(beat), semis: Num::f(value), shape });
    }
    Ok(out)
}

fn plural(n: usize) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}

pub(super) fn c_lane(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let x = split_args_at(a, 1, &["hold", "line"], Some(&["clip", "curve", "at", "to"]))?;
    if x.pos.len() < 3 {
        return bad(USAGE);
    }
    let song = s.need_mut()?;
    let (track, where_) = (x.pos[0].clone(), x.pos[1].clone());
    let idx = find_clip(song, &track, &where_, x.kv.get("clip").map(|s| s.as_str()))?;
    let c = song.clips[idx].clone();
    let meter = song.clip_meter(&c);
    if !c.is_note() {
        return bad("controller lanes are for note clips");
    }
    let head = format!("clip [{idx}] on {track}");
    let verb = py::lower(&x.pos[2]);
    if verb == "lanes" {
        if x.pos.len() > 3 {
            return bad(USAGE);
        }
        let mut lines = vec![format!("{head}: {} controller lane{}", c.controllers.len(), plural(c.controllers.len()))];
        for l in &c.controllers {
            lines.push(format!("  {:<14} {} point{}", l.lane, l.points.len(), plural(l.points.len())));
        }
        return Ok(lines);
    }
    let Some(name) = x.pos.get(3).map(|s| py::lower(s)) else {
        return bad(USAGE);
    };
    if CtlTarget::parse(&name).is_none() {
        return bad(format!("lane '{name}': use cc0-cc127, pressure, or pressure:<key>, expression:<key>, brightness:<key>, vibrato:<key> (key: a MIDI note 0-127)"));
    }
    let k0 = c.controllers.iter().position(|l| l.lane == name);
    let sub = x.pos.get(4).map(|s| py::lower(s));
    let pos: &[String] = if x.pos.len() > 5 { &x.pos[5..] } else { &[] };
    let only = |kv: &[&str], fl: &[&str], what: &str| -> CR<()> {
        for k in x.kv.keys() {
            if k != "clip" && !kv.contains(&k.as_str()) {
                return bad(format!("lane {what} takes no {k}="));
            }
        }
        for f in &x.fl {
            if !fl.contains(&f.as_str()) {
                return bad(format!("lane {what} takes no {f}"));
            }
        }
        Ok(())
    };
    let mut pts = k0.map(|k| c.controllers[k].points.clone()).unwrap_or_default();
    let what: String;
    match sub.as_deref() {
        None => {
            only(&[], &[], "")?;
            let mut lines = vec![format!("{head}: {name}, {} point{}", pts.len(), plural(pts.len()))];
            for (i, p) in pts.iter().enumerate() {
                lines.push(format!("  {:>3} {:<8} {}{}", i + 1, at_text(p.beat.v, &meter), py::g(p.semis.v), shape_text(p.shape)));
            }
            return Ok(lines);
        }
        Some("add") => {
            only(&["curve"], &["hold", "line"], "add")?;
            if pos.len() != 2 {
                return bad("roll <track> <bar> lane <name> add <bar:beat> <value> [curve=-1..1|hold]");
            }
            let beat = at_of(&pos[0], &meter)?;
            let value = value_of(&pos[1])?;
            let shape = shape_of(&x)?.unwrap_or(Bend::Line);
            insert(&mut pts, BendPoint { beat: Num::f(beat), semis: Num::f(value), shape });
            what = format!("{name} point at {} ({}{})", at_text(beat, &meter), py::g(value), shape_text(shape));
        }
        Some("set") => {
            only(&["curve", "at", "to"], &["hold", "line"], "set")?;
            if pos.len() != 1 {
                return bad("roll <track> <bar> lane <name> set <point> [at=<bar:beat>] [to=<value>] [curve=-1..1|line|hold]");
            }
            let n = match pos[0].parse::<usize>() {
                Ok(n) if n >= 1 && n <= pts.len() => n - 1,
                _ => return bad(format!("point '{}': give a point number from the list, 1 to {}", pos[0], pts.len())),
            };
            let shape = shape_of(&x)?;
            if !x.kv.contains_key("at") && !x.kv.contains_key("to") && shape.is_none() {
                return bad("lane set: give at=, to=, curve=, line or hold");
            }
            let mut p = pts.remove(n);
            if let Some(t) = x.kv.get("at") {
                p.beat = Num::f(at_of(t, &meter)?);
            }
            if let Some(v) = x.kv.get("to") {
                p.semis = Num::f(value_of(v)?);
            }
            if let Some(b) = shape {
                p.shape = b;
            }
            insert(&mut pts, p);
            what = format!("{name} point at {} ({}{})", at_text(p.beat.v, &meter), py::g(p.semis.v), shape_text(p.shape));
        }
        Some("remove") => {
            only(&[], &[], "remove")?;
            if pos.len() != 1 {
                return bad("roll <track> <bar> lane <name> remove <points>");
            }
            if pts.is_empty() {
                return bad(format!("{head} has no {name} points"));
            }
            let w = which(&pos[0], pts.len()).map_err(|_| CmdError::Bad(format!("points '{}': give point numbers from the list (1 to {}), like 3, 1,4,6, 2-5 or all", pos[0], pts.len())))?;
            let mut k = 0;
            pts.retain(|_| {
                k += 1;
                !w.contains(&(k - 1))
            });
            what = format!("removed {} {name} point{}", w.len(), plural(w.len()));
        }
        Some("clear") => {
            only(&[], &[], "clear")?;
            if !pos.is_empty() {
                return bad("roll <track> <bar> lane <name> clear");
            }
            pts.clear();
            what = format!("{name} cleared");
        }
        Some("points") => {
            only(&[], &[], "points")?;
            if pos.is_empty() {
                return bad("roll <track> <bar> lane <name> points <beat>,<value>[,<curve>|hold] ... (beats from the clip start; lane <name> clear takes them all out)");
            }
            pts = points_of(pos)?;
            what = format!("{name} points set");
        }
        Some(o) => return bad(format!("unknown lane action '{o}'; use add, set, remove, clear or points")),
    }
    let before = k0.map(|k| c.controllers[k].points.clone()).unwrap_or_default();
    if pts != before {
        let mut lanes = c.controllers.clone();
        match k0 {
            Some(k) if pts.is_empty() => {
                lanes.remove(k);
            }
            Some(k) => lanes[k].points = pts.clone(),
            None => lanes.push(CtlLane { lane: name.clone(), points: pts.clone() }),
        }
        song.set_clip(idx, |c| c.controllers = lanes.clone())?;
    }
    Ok(vec![format!("{head}: {what}; {} point{}", pts.len(), plural(pts.len()))])
}
