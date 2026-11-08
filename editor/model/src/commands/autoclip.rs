//! `automate clip ...`: automation clips (docs/model.md "Automation clips"). Each form is one
//! command, so one undo step.

use super::cmds::{builtin_fx, c_automate};
use super::plugins::pick_param;
use super::{bad, split_args, Args, Session, CR};
use crate::autoclip::{round_bar, AutoClip};
use crate::py;
use crate::song::{FxRef, Num, Song, INSTRUMENT_FX};

/// The word after `automate clip`.
pub(super) const WORDS: [&str; 7] = ["new", "move", "copy", "trim", "stretch", "delete", "list"];
const KEYS: [&str; 5] = ["fx", "clip", "track", "param", "to_fx"];

/// A parameter as the song file names it, and its effect: what `automate` takes (volume and pan,
/// an effect's parameter, a plugin's parameter by id or name).
fn target(s: &mut Session, track: &str, param: &str, fx_sel: Option<&str>) -> CR<(String, Option<FxRef>)> {
    s.need_mut()?.track(track)?;
    if let Some((r, _, q)) = pick_param(s, track, param, fx_sel)? {
        return Ok((q.id.to_string(), Some(r)));
    }
    let p = py::lower(param);
    if ["volume", "vol", "volume_db"].contains(&p.as_str()) {
        return Ok(("volume_db".into(), None));
    }
    if p == "pan" {
        return Ok((p, None));
    }
    let chain = s.need_mut()?.track(track)?.fx.clone();
    let j = builtin_fx(&chain, track, &p, fx_sel)?;
    Ok((p, Some(FxRef::N(j as i64 + 1))))
}

fn bar_of(t: &str) -> CR<f64> {
    match py::parse_float(t) {
        Some(b) if b.is_finite() => Ok(b),
        _ => bad(format!("bar '{t}': give a bar position like 9 or 9.5")),
    }
}

/// The clip's bars as the replies show them.
fn span(c: &AutoClip) -> String {
    format!("bars {} to {}", py::g(c.start.v), py::g(c.end()))
}

fn name(c: &AutoClip) -> String {
    format!("{} {}", c.track, c.param)
}

/// The clip a command means: `clip=<index>`, or the one that plays at the bar given.
fn find(song: &Song, x: &Args, track: &str, param: &str, fx: &Option<FxRef>, bar: f64) -> CR<usize> {
    if let Some(v) = x.kv.get("clip") {
        return match v.parse::<usize>() {
            Ok(i) if song.clip_indexes(track, param, fx).contains(&i) => Ok(i),
            _ => bad(format!("clip={v}: no such automation clip on {track} {param}")),
        };
    }
    match song.clip_at(track, param, fx, bar) {
        Some(i) => Ok(i),
        None => bad(format!("no automation clip on {track} {param} at bar {}", py::g(bar))),
    }
}

/// `automate clip new`: a clip with these points (song bars), or with none, the lane's range made
/// into a clip.
fn new(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let x = split_args(a, &[], Some(&["fx"]))?;
    if x.pos.len() < 4 {
        return bad("automate clip new <track> <param> <from> <to> [<bar:value> ...] [fx=<n>|instrument]");
    }
    let (track, want) = (x.pos[0].clone(), x.pos[1].clone());
    let (from, to) = (bar_of(&x.pos[2])?, bar_of(&x.pos[3])?);
    if to <= from {
        return bad(format!("the clip's end ({}) must be after its start ({})", py::g(to), py::g(from)));
    }
    let fx_sel = x.kv.get("fx").map(|f| f.as_str());
    let (param, fx) = target(s, &track, &want, fx_sel)?;
    let mut clip = AutoClip { track: track.clone(), param: param.clone(), fx: fx.clone(), start: Num::f(from), len: Num::f(to - from), offset: Num::f(0.0), points: vec![] };
    let pts = &x.pos[4..];
    if pts.is_empty() {
        let song = s.need_mut()?;
        let Some(lane) = song.lane_index(&track, &param, &fx) else { return bad(format!("{track} {param} has no lane to make a clip from; give points like 5:-20")) };
        if song.automation[lane].lfo.is_some() {
            return bad(format!("{track} {param} is an LFO lane, which has no points to make a clip from; give points like 5:-20"));
        }
        let (made, rest) = song.lift_clip(lane, from, to);
        clip = made;
        if rest.points.is_empty() {
            song.automation.remove(lane);
        } else {
            song.automation[lane] = rest;
        }
    } else {
        // the points as `automate` reads them, on the song's own lane, which goes back afterwards
        let mut line = vec![track.clone(), want.clone()];
        line.extend(pts.iter().cloned());
        if let Some(f) = fx_sel {
            line.push(format!("fx={f}"));
        }
        let saved = s.need_mut()?.clone();
        let done = c_automate(s, &line);
        let read = s.need_mut()?.automation.last().cloned();
        *s.need_mut()? = saved;
        done?;
        let Some(lane) = read else { return bad("no points given") };
        if lane.points.iter().any(|p| p.bar.v < from || p.bar.v > to) {
            return bad(format!("the clip's points must be between bars {} and {}", py::g(from), py::g(to)));
        }
        clip = clip.with_window(from, to, &lane.points);
    }
    let (who, shown) = (name(&clip), span(&clip));
    s.need_mut()?.add_auto_clip(clip)?;
    Ok(vec![format!("automation clip on {who}: {shown}")])
}

/// `move` and `copy`: to a new start, on the same target or (track=, param=, to_fx=) another.
fn relocate(s: &mut Session, a: &[String], copy: bool) -> CR<Vec<String>> {
    let x = split_args(a, &[], Some(&KEYS))?;
    if x.pos.len() != 5 || py::lower(&x.pos[3]) != "to" {
        return bad(format!("automate clip {} <track> <param> <bar> to <bar> [clip=<index>] [fx=<n>|instrument] [track=] [param=] [to_fx=<n>|instrument]", if copy { "copy" } else { "move" }));
    }
    let (track, want) = (x.pos[0].clone(), x.pos[1].clone());
    let (bar, to) = (bar_of(&x.pos[2])?, bar_of(&x.pos[4])?);
    let (param, fx) = target(s, &track, &want, x.kv.get("fx").map(|f| f.as_str()))?;
    let i = find(s.need_mut()?, &x, &track, &param, &fx, bar)?;
    let mut c = s.need_mut()?.automation_clips[i].clone();
    c.start = Num::f(round_bar(to));
    let (track2, param2, to_fx) = (x.kv.get("track"), x.kv.get("param"), x.kv.get("to_fx"));
    if track2.is_some() || param2.is_some() || to_fx.is_some() {
        let t2 = track2.cloned().unwrap_or_else(|| c.track.clone());
        // the new target; with only track=, the same parameter there
        let p2 = param2.cloned().unwrap_or_else(|| c.param.clone());
        let (p, f) = target(s, &t2, &p2, to_fx.map(|f| f.as_str()))?;
        c.track = t2;
        c.param = p;
        c.fx = f;
    }
    let (who, shown) = (name(&c), span(&c));
    let song = s.need_mut()?;
    if copy {
        song.add_auto_clip(c)?;
        Ok(vec![format!("copied to {who}: {shown}")])
    } else {
        song.set_auto_clip(i, c)?;
        Ok(vec![format!("moved to {who}: {shown}")])
    }
}

/// `trim` and `stretch`: `to` moves the end, `from` moves the start.
fn edge(s: &mut Session, a: &[String], stretch: bool) -> CR<Vec<String>> {
    let x = split_args(a, &[], Some(&["fx", "clip"]))?;
    let word = if stretch { "stretch" } else { "trim" };
    let side = x.pos.get(3).map(|p| py::lower(p));
    if x.pos.len() != 5 || !matches!(side.as_deref(), Some("to" | "from")) {
        return bad(format!("automate clip {word} <track> <param> <bar> to|from <bar> [clip=<index>] [fx=<n>|instrument]"));
    }
    let end = side.as_deref() == Some("to");
    let (track, want) = (x.pos[0].clone(), x.pos[1].clone());
    let (bar, at) = (bar_of(&x.pos[2])?, bar_of(&x.pos[4])?);
    let (param, fx) = target(s, &track, &want, x.kv.get("fx").map(|f| f.as_str()))?;
    let i = find(s.need_mut()?, &x, &track, &param, &fx, bar)?;
    let mut c = s.need_mut()?.automation_clips[i].clone();
    if (end && at <= c.start.v) || (!end && at >= c.end()) {
        return bad("a clip's start must stay before its end");
    }
    if stretch {
        c.stretch(end, at);
    } else {
        c.trim(end, at);
    }
    let shown = format!("{} {}", name(&c), span(&c));
    s.need_mut()?.set_auto_clip(i, c)?;
    Ok(vec![format!("{} {shown}", if stretch { "stretched" } else { "trimmed" })])
}

fn delete(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let x = split_args(a, &[], Some(&["fx", "clip"]))?;
    if x.pos.len() != 3 {
        return bad("automate clip delete <track> <param> <bar> [clip=<index>] [fx=<n>|instrument]");
    }
    let (track, want) = (x.pos[0].clone(), x.pos[1].clone());
    let bar = bar_of(&x.pos[2])?;
    let (param, fx) = target(s, &track, &want, x.kv.get("fx").map(|f| f.as_str()))?;
    let i = find(s.need_mut()?, &x, &track, &param, &fx, bar)?;
    let c = s.need_mut()?.automation_clips.remove(i);
    Ok(vec![format!("removed the {} clip at {}", name(&c), span(&c))])
}

fn list(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let x = split_args(a, &[], Some(&[]))?;
    let song = s.need_mut()?;
    let want = x.pos.first();
    let mut out = vec![];
    for (i, c) in song.automation_clips.iter().enumerate() {
        if want.map(|t| *t == c.track).unwrap_or(true) {
            let fx = match &c.fx {
                Some(FxRef::N(n)) => format!(" fx={n}"),
                Some(FxRef::Name(n)) if n == INSTRUMENT_FX => " fx=instrument".to_string(),
                Some(FxRef::Name(n)) => format!(" fx={n}"),
                None => String::new(),
            };
            out.push(format!("{i}: {}{fx}, {}", name(c), span(c)));
        }
    }
    if out.is_empty() {
        out.push("no automation clips".to_string());
    }
    Ok(out)
}

/// `automate clip <word> ...`; `a` starts at the word.
pub(super) fn c_automate_clip(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    s.need_mut()?;
    let rest = &a[1..];
    match py::lower(&a[0]).as_str() {
        "new" => new(s, rest),
        "move" => relocate(s, rest, false),
        "copy" => relocate(s, rest, true),
        "trim" => edge(s, rest, false),
        "stretch" => edge(s, rest, true),
        "delete" => delete(s, rest),
        _ => list(s, rest),
    }
}
