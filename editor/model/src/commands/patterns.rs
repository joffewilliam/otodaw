//! `pattern new|set|row|rename|clone|place|unplace|remove`: named step patterns, the channel
//! rack's data (src/pattern.rs). `pattern <track> <bars> <sample> "<steps>"` stays the one-shot
//! placement in cmds.rs.

use super::*;
use crate::pattern::{self as pat, DEFAULT_STEP, MAX_BARS, SWING_MAX};
use crate::song::{name_ok, Num, Pattern, PatternRow, Song};

pub(super) const WORDS: [&str; 9] = ["list", "new", "clone", "rename", "set", "row", "place", "unplace", "remove"];

fn pl(n: usize) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}

fn find(song: &Song, name: &str) -> CR<usize> {
    song.patterns.iter().position(|p| p.name == name).ok_or_else(|| {
        let names: Vec<&str> = song.patterns.iter().map(|p| p.name.as_str()).collect();
        CmdError::Bad(format!("no pattern '{name}'; patterns: {}", if names.is_empty() { "none".into() } else { names.join(", ") }))
    })
}

fn parse_swing(text: &str) -> CR<Num> {
    let t = text.trim_end_matches('%');
    match py::parse_float(t) {
        Some(v) if (50.0..=SWING_MAX).contains(&v) => Ok(if v == v.trunc() && !t.contains('.') { Num::i(v as i64) } else { Num::f(v) }),
        _ => bad(format!("swing= is a percent from 50 (straight) to {} (like 58 or 66.7), got '{text}'", py::g(SWING_MAX))),
    }
}

/// `sig=` -> the pattern's signatures; nothing when every bar is 4/4.
fn parse_sig(text: &str, bars: i64) -> CR<Vec<(i64, i64)>> {
    let v = pat::parse_sigs(text, bars).map_err(CmdError::Bad)?;
    Ok(if v.iter().all(|s| *s == (4, 4)) { vec![] } else { v })
}

fn parse_bars(text: &str) -> CR<i64> {
    match text.parse::<i64>() {
        Ok(n) if (1..=MAX_BARS).contains(&n) => Ok(n),
        _ => bad(format!("bars= is a whole number from 1 to {MAX_BARS}, got '{text}'")),
    }
}

fn describe(song: &Song, p: &Pattern) -> String {
    let placed = if p.placed.is_empty() {
        "not placed".to_string()
    } else {
        format!("placed at bar{} {}", pl(p.placed.len()), p.placed.iter().map(|b| b.to_string()).collect::<Vec<_>>().join(", "))
    };
    let hits = pat::hits(p).map(|h| h.len()).unwrap_or(0);
    let _ = song;
    format!(
        "pattern {}: {} bar{}{}, step {}, swing {}, {} row{}, {} hit{}, {placed}",
        p.name,
        p.bars,
        pl(p.bars as usize),
        if pat::sig_text(p).is_empty() { String::new() } else { format!(" in {}", pat::sig_text(p)) },
        p.step,
        p.swing.g_or_str(),
        p.rows.len(),
        pl(p.rows.len()),
        hits,
        pl(hits)
    )
}

/// Change pattern `i` with `f`, then make its placed clips again.
fn edit(song: &mut Song, i: usize, f: impl FnOnce(&mut Song, &mut Pattern) -> CR<()>) -> CR<String> {
    let old = song.patterns[i].clone();
    let mut new = old.clone();
    f(song, &mut new)?;
    let (kept, dropped) = pat::restamp(song, &old, &mut new)?;
    let line = describe(song, &new);
    song.patterns[i] = new;
    song.validate()?;
    let mut extra = String::new();
    if dropped > 0 {
        extra = format!("; {dropped} placement{} had no clips left and {} dropped", pl(dropped), if dropped == 1 { "was" } else { "were" });
    }
    let _ = kept;
    Ok(format!("{line}{extra}"))
}

pub(super) fn run(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let song = s.need_mut()?;
    let word = a.first().map(|w| w.as_str()).unwrap_or("list");
    let x = split_args(&a[a.len().min(1)..], &["clips", "remove"], Some(&["bars", "step", "swing", "sig", "from", "times", "sample"]))?;
    let need = |n: usize, usage: &str| -> CR<()> {
        if x.pos.len() < n {
            return bad(usage);
        }
        Ok(())
    };
    match word {
        "list" => {
            if song.patterns.is_empty() {
                return Ok(vec!["no patterns yet: pattern new <name>".into()]);
            }
            let mut out = vec![];
            for p in &song.patterns {
                out.push(describe(song, p));
                for r in &p.rows {
                    out.push(format!("  {} ({}): {}", r.track, r.sample, r.steps));
                }
            }
            Ok(out)
        }
        "new" | "clone" => {
            let (name, from) = if word == "clone" {
                need(2, "pattern clone <name> <new name>")?;
                (x.pos[1].clone(), Some(x.pos[0].clone()))
            } else {
                need(1, "pattern new <name> [bars=1] [step=1/16] [swing=50] [sig=4/4] [from=<pattern>]")?;
                (x.pos[0].clone(), x.kv.get("from").cloned())
            };
            if !name_ok(&name) {
                return bad(format!("pattern name '{name}': use letters, digits, '_' and '-' only"));
            }
            if song.patterns.iter().any(|p| p.name == name) {
                return bad(format!("pattern {name} already exists"));
            }
            let mut p = match &from {
                Some(f) => {
                    if word == "new" && ["bars", "step", "swing", "sig"].iter().any(|k| x.kv.contains_key(*k)) {
                        return bad("from= copies the pattern as it is; leave out bars=, step=, swing= and sig=");
                    }
                    let mut p = song.patterns[find(song, f)?].clone();
                    p.placed.clear();
                    p
                }
                None => Pattern { name: name.clone(), bars: 1, step: DEFAULT_STEP.into(), swing: Num::i(50), sig: vec![], placed: vec![], rows: vec![] },
            };
            p.name = name;
            if let Some(v) = x.kv.get("bars") {
                p.bars = parse_bars(v)?;
            }
            if let Some(v) = x.kv.get("step") {
                if pat::steps_per_bar(v).is_none() {
                    return bad(format!("step= is one of {}", pat::GRIDS.iter().map(|g| g.0).collect::<Vec<_>>().join(", ")));
                }
                p.step = v.clone();
            }
            if let Some(v) = x.kv.get("swing") {
                p.swing = parse_swing(v)?;
            }
            if let Some(v) = x.kv.get("sig") {
                p.sig = parse_sig(v, p.bars)?;
            }
            let blank = pat::empty_line(&p);
            for r in p.rows.iter_mut() {
                if from.is_none() {
                    r.steps = blank.clone();
                }
            }
            let line = describe(song, &p);
            song.patterns.push(p);
            song.validate()?;
            Ok(vec![line])
        }
        "rename" => {
            need(2, "pattern rename <old> <new>")?;
            let i = find(song, &x.pos[0])?;
            let new = &x.pos[1];
            if !name_ok(new) {
                return bad(format!("pattern name '{new}': use letters, digits, '_' and '-' only"));
            }
            if song.patterns.iter().any(|p| p.name == *new) {
                return bad(format!("pattern {new} already exists"));
            }
            song.patterns[i].name = new.clone();
            Ok(vec![format!("pattern {} is now {new}", x.pos[0])])
        }
        "set" => {
            need(1, "pattern set <name> [bars=] [step=] [swing=] [sig=]")?;
            let i = find(song, &x.pos[0])?;
            if x.kv.is_empty() {
                return bad("pattern set needs bars=, step=, swing= or sig=");
            }
            let line = edit(song, i, |_, p| {
                let bars = match x.kv.get("bars") {
                    Some(v) => parse_bars(v)?,
                    None => p.bars,
                };
                let step = x.kv.get("step").cloned().unwrap_or_else(|| p.step.clone());
                // sig=: one signature for all bars or one per bar; else the bars keep theirs (new
                // bars repeat the last)
                let sig = match x.kv.get("sig") {
                    Some(v) => parse_sig(v, bars)?,
                    None if p.sig.is_empty() => vec![],
                    None => (0..bars as usize).map(|k| pat::bar_sig(p, k)).collect(),
                };
                if bars != p.bars || step != p.step || sig != p.sig {
                    for (track, steps) in pat::convert(p, &step, bars, &sig).map_err(CmdError::Bad)? {
                        p.rows.iter_mut().find(|r| r.track == track).unwrap().steps = steps;
                    }
                    p.bars = bars;
                    p.step = step;
                    p.sig = sig;
                }
                if let Some(v) = x.kv.get("swing") {
                    p.swing = parse_swing(v)?;
                }
                Ok(())
            })?;
            Ok(vec![line])
        }
        "row" => {
            need(2, "pattern row <name> <track> [\"<steps>\"] [sample=<sample>] [remove]")?;
            let i = find(song, &x.pos[0])?;
            let track = x.pos[1].clone();
            let steps_text = if x.pos.len() > 2 { Some(x.pos[2..].join(" ")) } else { None };
            let line = edit(song, i, |song, p| {
                let at = p.rows.iter().position(|r| r.track == track);
                if x.fl.contains("remove") {
                    let Some(at) = at else { return bad(format!("pattern {} has no row on {track}", p.name)) };
                    p.rows.remove(at);
                    return Ok(());
                }
                let t = song.track(&track)?;
                if t.kind != "track" {
                    return bad(format!("'{track}' is a {} track; rows go on plain tracks", t.kind));
                }
                let sample = match (x.kv.get("sample"), at) {
                    (Some(sm), _) => sm.clone(),
                    (None, Some(k)) => p.rows[k].sample.clone(),
                    (None, None) => return bad(format!("a new row needs sample=<sample> (song samples: {})", song.samples.keys().cloned().collect::<Vec<_>>().join(", "))),
                };
                song.sample(&sample)?;
                let steps = match steps_text {
                    Some(t) => {
                        let v = pat::parse_steps(&t, pat::step_count(p))?;
                        pat::fmt_bars(&v, &pat::layout(p))
                    }
                    None => match at {
                        Some(k) => p.rows[k].steps.clone(),
                        None => pat::empty_line(p),
                    },
                };
                let row = PatternRow { track: track.clone(), sample, steps };
                match at {
                    Some(k) => p.rows[k] = row,
                    None => p.rows.push(row),
                }
                Ok(())
            })?;
            Ok(vec![line])
        }
        "place" => {
            need(2, "pattern place <name> <bar> [times=1]")?;
            let i = find(song, &x.pos[0])?;
            let bar: i64 = x.pos[1].parse().map_err(|_| CmdError::Bad(format!("'{}' is not a bar number", x.pos[1])))?;
            let times: i64 = match x.kv.get("times") {
                Some(t) => t.parse().ok().filter(|n| *n >= 1).ok_or_else(|| CmdError::Bad(format!("times= is a whole number from 1, got '{t}'")))?,
                None => 1,
            };
            let p = song.patterns[i].clone();
            let mut added = 0;
            let mut placed = p.placed.clone();
            for k in 0..times {
                let at = bar + k * p.bars;
                if at < 1 || at + p.bars - 1 > song.info.bars {
                    return bad(format!("pattern {} at bar {at} would run to bar {}; the song has {} bars", p.name, at + p.bars - 1, song.info.bars));
                }
                if let Some(o) = placed.iter().find(|&&o| at < o + p.bars && o < at + p.bars) {
                    return bad(format!("pattern {} is already placed at bar {o}", p.name));
                }
                pat::fits(song, &p, at).map_err(CmdError::Bad)?;
                let clips = pat::clips_at(&p, at)?;
                added += clips.len();
                song.clips.extend(clips);
                placed.push(at);
            }
            placed.sort();
            song.patterns[i].placed = placed;
            song.validate()?;
            Ok(vec![format!(
                "placed pattern {} at bar {bar}{}: {added} clip{}",
                p.name,
                if times > 1 { format!(" {times} times (to bar {})", bar + times * p.bars - 1) } else { String::new() },
                pl(added)
            )])
        }
        "unplace" => {
            need(2, "pattern unplace <name> <bar>")?;
            let i = find(song, &x.pos[0])?;
            let bar: i64 = x.pos[1].parse().map_err(|_| CmdError::Bad(format!("'{}' is not a bar number", x.pos[1])))?;
            let p = song.patterns[i].clone();
            if !p.placed.contains(&bar) {
                return bad(format!("pattern {} is not placed at bar {bar}; it is placed at: {}", p.name, if p.placed.is_empty() { "nowhere".into() } else { p.placed.iter().map(|b| b.to_string()).collect::<Vec<_>>().join(", ") }));
            }
            let n = pat::take_placed(song, &p, bar)?;
            song.patterns[i].placed.retain(|b| *b != bar);
            Ok(vec![format!("pattern {} no longer placed at bar {bar}: {n} clip{} removed", p.name, pl(n))])
        }
        "remove" => {
            need(1, "pattern remove <name> [clips]")?;
            let i = find(song, &x.pos[0])?;
            let p = song.patterns[i].clone();
            let mut n = 0;
            if x.fl.contains("clips") {
                for &at in &p.placed {
                    n += pat::take_placed(song, &p, at)?;
                }
            }
            song.patterns.remove(i);
            Ok(vec![format!(
                "removed pattern {}{}",
                p.name,
                if x.fl.contains("clips") { format!(" and {n} clip{}", pl(n)) } else if p.placed.is_empty() { String::new() } else { "; its clips stay on the playlist as plain clips".into() }
            )])
        }
        _ => unreachable!(),
    }
}
