//! `pattern new|set|row|rename|clone|place|unplace|remove`: named step patterns, the channel
//! rack's data (src/pattern.rs). `pattern <track> <bars> <sample> "<steps>"` stays the one-shot
//! placement in cmds.rs.

use super::*;
use crate::pattern::{self as pat, DEFAULT_STEP, MAX_BARS, SWING_MAX};
use crate::song::{name_ok, Clip, Num, Pattern, PatternNotes, PatternRow, Song};
use super::cmds::{beat_pos, clip_ids, clip_len, clip_start, pick_ids, place, set_place};

pub(super) const WORDS: [&str; 13] = ["list", "new", "clone", "rename", "set", "row", "notes", "clip", "trim", "unique", "place", "unplace", "remove"];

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

pub(super) fn parse_swing(text: &str) -> CR<Num> {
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
    let notes = if p.notes.is_empty() { String::new() } else { format!(", notes on {}", p.notes.iter().map(|n| n.track.as_str()).collect::<Vec<_>>().join(", ")) };
    let clips = song.clips.iter().filter(|c| c.pattern == p.name).count();
    let clips = if clips == 0 { String::new() } else { format!(", {clips} clip{}", pl(clips)) };
    format!(
        "pattern {}: {} bar{}{}, step {}, swing {}, {} row{}, {} hit{}{notes}, {placed}{clips}",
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
    // a shorter pattern: a clip's left edge past its end goes back to the start
    let len = pat::length(&new);
    for c in song.clips.iter_mut().filter(|c| c.pattern == new.name && c.pattern_start.v >= len) {
        c.pattern_start = Num::f(0.0);
    }
    song.patterns[i] = new;
    song.validate()?;
    let mut extra = String::new();
    if dropped > 0 {
        extra = format!("; {dropped} placement{} had no clips left and {} dropped", pl(dropped), if dropped == 1 { "was" } else { "were" });
    }
    let _ = kept;
    Ok(format!("{line}{extra}"))
}

/// A number of beats, 0 or more, from an option.
fn opt_beats(v: Option<&String>, what: &str) -> CR<Option<f64>> {
    match opt_beats_signed(v, what)? {
        Some(x) if x < 0.0 => bad(format!("{what} is 0 or more beats")),
        o => Ok(o),
    }
}

fn opt_beats_signed(v: Option<&String>, what: &str) -> CR<Option<f64>> {
    let Some(v) = v else { return Ok(None) };
    match py::parse_float(v.trim_end_matches('b')) {
        Some(x) if x.is_finite() => Ok(Some(x)),
        _ => bad(format!("{what} is a number of beats, got '{v}'")),
    }
}

/// The pattern clip the first two words name: the one that starts at `<bar[:beat]>` on the track,
/// or clip=<index> when several start there.
fn pick(song: &Song, x: &Args) -> CR<usize> {
    let (track, where_) = (x.pos[0].clone(), x.pos[1].clone());
    song.track(&track)?;
    let tm = song.timing();
    let (first, last, beat) = super::parse_where(&where_, song)?;
    let has_beat = where_.contains(':');
    let origin = beat_pos(&tm, first, beat);
    let sel: Vec<usize> = song
        .clips_on(&track)
        .into_iter()
        .filter(|(_, c)| c.is_pattern() && first <= c.bars[0] && c.bars[0] <= last && (!has_beat || (clip_start(&tm, c) - origin).abs() < 1e-6))
        .map(|(i, _)| i)
        .collect();
    if sel.is_empty() {
        return bad(format!("no pattern clip on {track} starts at {where_}"));
    }
    let ids = x.kv.get("clip").map(|v| clip_ids(v)).transpose()?;
    let sel = pick_ids(sel, ids.as_ref(), &track, &where_)?;
    if sel.len() > 1 {
        return bad(format!("{} pattern clips on {track} start at {where_}; say which with clip=<index>", sel.len()));
    }
    Ok(sel[0])
}

pub(super) fn run(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let env = s.env.clone();
    let song = s.need_mut()?;
    let word = a.first().map(|w| w.as_str()).unwrap_or("list");
    // the names after the word (a pattern, a track) are names even when they read as a flag
    let lead = match word {
        "row" | "notes" | "clip" | "clone" | "rename" => 2,
        "list" => 0,
        _ => 1,
    };
    let x = split_args_at(&a[a.len().min(1)..], lead, &["clips", "remove", "loop", "mute"], Some(&["bars", "step", "swing", "sig", "from", "times", "sample", "octave", "start", "beats", "left", "name", "loop", "clip"]))?;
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
                    let own = r.swing.map(|s| format!(", swing {}", s.g_or_str())).unwrap_or_default();
                    out.push(format!("  {} ({}{own}): {}", r.track, r.sample, r.steps));
                }
                for n in &p.notes {
                    out.push(format!("  {} notes{}: {}", n.track, if n.sample.is_empty() { String::new() } else { format!(" ({})", n.sample) }, n.notes));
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
                None => Pattern { name: name.clone(), bars: 1, step: DEFAULT_STEP.into(), swing: Num::i(50), sig: vec![], placed: vec![], rows: vec![], notes: vec![] },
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
            let (rests, shape) = (pat::empty_notes(&p), p.clone());
            for n in p.notes.iter_mut() {
                n.notes = if from.is_none() { rests.clone() } else { pat::fit_notes(&n.notes, &shape).map_err(CmdError::Bad)? };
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
            for c in song.clips.iter_mut().filter(|c| c.pattern == x.pos[0]) {
                c.pattern = new.clone();
            }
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
                    let shape = p.clone();
                    for n in p.notes.iter_mut() {
                        n.notes = pat::fit_notes(&n.notes, &shape).map_err(CmdError::Bad)?;
                    }
                }
                if let Some(v) = x.kv.get("swing") {
                    p.swing = parse_swing(v)?;
                }
                Ok(())
            })?;
            Ok(vec![line])
        }
        "row" => {
            need(2, "pattern row <name> <track> [\"<steps>\"] [sample=<sample>] [swing=<50-80>|swing=none] [remove]")?;
            let i = find(song, &x.pos[0])?;
            let track = x.pos[1].clone();
            let steps_text = if x.pos.len() > 2 { Some(crate::repeat::expand(&x.pos[2..].join(" ")).map_err(CmdError::Bad)?.into_owned()) } else { None };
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
                let swing = match x.kv.get("swing").map(|v| v.as_str()) {
                    Some("none") => None,
                    Some(v) => Some(parse_swing(v)?),
                    None => at.and_then(|k| p.rows[k].swing),
                };
                let row = PatternRow { track: track.clone(), sample, steps, swing };
                match at {
                    Some(k) => p.rows[k] = row,
                    None => p.rows.push(row),
                }
                Ok(())
            })?;
            Ok(vec![line])
        }
        "notes" => {
            need(2, "pattern notes <name> <track> [\"<notes>\"] [sample=<sample>] [octave=1] [remove]")?;
            let i = find(song, &x.pos[0])?;
            let track = x.pos[1].clone();
            let text = if x.pos.len() > 2 { Some(crate::repeat::expand(&x.pos[2..].join(" ")).map_err(|e| CmdError::Bad(format!("notes: {e}")))?.into_owned()) } else { None };
            let line = edit(song, i, |song, p| {
                let at = p.notes.iter().position(|n| n.track == track);
                if x.fl.contains("remove") {
                    let Some(at) = at else { return bad(format!("pattern {} has no notes on {track}", p.name)) };
                    p.notes.remove(at);
                    return Ok(());
                }
                let t = song.track(&track)?;
                if t.kind != "track" {
                    return bad(format!("'{track}' is a {} track; notes go on plain tracks", t.kind));
                }
                let plugin = !t.instrument.is_empty() || !t.layer.is_empty();
                let sample = match (x.kv.get("sample"), at) {
                    (_, _) if plugin => String::new(),
                    (Some(sm), _) => sm.clone(),
                    (None, Some(k)) => p.notes[k].sample.clone(),
                    (None, None) => return bad(format!("notes on a track with no instrument need sample=<sample> (song samples: {})", song.samples.keys().cloned().collect::<Vec<_>>().join(", "))),
                };
                let notes = match text {
                    Some(t) => t,
                    None => at.map(|k| p.notes[k].notes.clone()).unwrap_or_else(|| pat::empty_notes(p)),
                };
                let octave = match (x.kv.get("octave"), at) {
                    (Some(v), _) => v.parse::<i64>().map_err(|_| CmdError::Bad(format!("octave= is a whole number, got '{v}'")))?,
                    (None, Some(k)) => p.notes[k].octave,
                    // new notes on an instrument that comes with the editor: the octave inside its range
                    (None, None) => song.instrument(&track).and_then(|i| crate::named::default_octave(&env.settings, &i.id, &song.info.key)).unwrap_or(1),
                };
                let part = PatternNotes { track: track.clone(), sample, notes, octave };
                match at {
                    Some(k) => p.notes[k] = part,
                    None => p.notes.push(part),
                }
                Ok(())
            })?;
            // a pattern's notes read against the song key: say which are outside it
            let mut out = vec![line];
            if let Some(n) = song.patterns[i].notes.iter().find(|n| n.track == track).filter(|n| crate::render_check::plays_pitches(song, &n.track)) {
                out.extend(crate::roll::outside_line(&n.notes, &song.info.key, n.octave).map(|l| format!("  {l}")));
            }
            Ok(out)
        }
        "clip" => {
            need(3, "pattern clip <name> <track> <bar[-bar]> [loop] [mute] [start=<beats>] [beats=<beats>]")?;
            let i = find(song, &x.pos[0])?;
            let (name, track, where_) = (x.pos[0].clone(), x.pos[1].clone(), x.pos[2].clone());
            let t = song.track(&track)?;
            if t.kind != "track" {
                return bad(format!("'{track}' is a {} track; clips go on plain tracks", t.kind));
            }
            let (first, last, beat) = super::parse_where(&where_, song)?;
            let len = pat::length(&song.patterns[i]);
            let start = opt_beats(x.kv.get("start"), "start=")?.unwrap_or(0.0);
            let looped = x.fl.contains("loop");
            // a bar alone: one pass; a range of bars: fills them
            let beats = match opt_beats(x.kv.get("beats"), "beats=")? {
                Some(b) => Some(b),
                None if where_.contains('-') => None,
                None => Some(len - start),
            };
            let tm = song.timing();
            let mut c = Clip::new(&track, place(&tm, first, last, beat, beats), "");
            c.pattern = name.clone();
            c.pattern_start = Num::f(start);
            c.beat = Num::f(beat);
            c.beats = beats.map(Num::f);
            c.r#loop = looped;
            c.mute = x.fl.contains("mute");
            let idx = song.add_clip(c.clone())?;
            Ok(vec![format!("clip [{idx}] on {track}: pattern {name}, bars {}-{}{}", c.bars[0], c.bars[1], if looped { ", loop" } else { "" })])
        }
        "trim" => {
            need(2, "pattern trim <track> <bar[:beat]> [clip=<index>] [left=<beats>] [beats=<beats>] [start=<beats>] [loop=on|off]")?;
            let k = pick(song, &x)?;
            if x.kv.keys().all(|k| k == "clip") {
                return bad("pattern trim needs left=, beats=, start= or loop=");
            }
            let tm = song.timing();
            let mut c = song.clips[k].clone();
            let len = pat::length(&song.patterns[find(song, &c.pattern)?]);
            if let Some(v) = x.kv.get("loop") {
                c.r#loop = match v.as_str() {
                    "on" => true,
                    "off" => false,
                    _ => return bad(format!("loop= is on or off, got '{v}'")),
                };
            }
            if let Some(v) = opt_beats(x.kv.get("start"), "start=")? {
                c.pattern_start = Num::f(v);
            }
            if let Some(left) = opt_beats_signed(x.kv.get("left"), "left=")? {
                let (st, ln) = (clip_start(&tm, &c), clip_len(&tm, &c));
                if left >= ln {
                    return bad(format!("left= is {} beats; the clip is {} long", py::g(left), py::g(ln)));
                }
                let moved = c.pattern_start.v + left;
                if !c.r#loop && !(0.0..len).contains(&moved) {
                    return bad("the clip does not loop: its left edge stays inside the pattern");
                }
                c.pattern_start = Num::f(py::round(moved.rem_euclid(len), 6));
                set_place(&tm, &mut c, st + left, ln - left, false)?;
            }
            if let Some(v) = opt_beats(x.kv.get("beats"), "beats=")? {
                let st = clip_start(&tm, &c);
                set_place(&tm, &mut c, st, v, false)?;
            }
            let line = format!("clip [{k}] on {}: pattern {}, starts {} beats in{}", c.track, c.pattern, py::g(c.pattern_start.v), if c.r#loop { ", loop" } else { "" });
            song.set_clip(k, |o| *o = c)?;
            Ok(vec![line])
        }
        "unique" => {
            need(2, "pattern unique <track> <bar[:beat]> [clip=<index>] [name=<new name>]")?;
            let k = pick(song, &x)?;
            let from = song.clips[k].pattern.clone();
            let i = find(song, &from)?;
            let name = match x.kv.get("name") {
                Some(n) => n.clone(),
                None => (2..).map(|n| format!("{from}_{n}")).find(|n| !song.patterns.iter().any(|p| p.name == *n)).unwrap(),
            };
            if !name_ok(&name) {
                return bad(format!("pattern name '{name}': use letters, digits, '_' and '-' only"));
            }
            if song.patterns.iter().any(|p| p.name == name) {
                return bad(format!("pattern {name} already exists"));
            }
            let mut p = song.patterns[i].clone();
            p.name = name.clone();
            p.placed.clear();
            song.patterns.push(p);
            song.clips[k].pattern = name.clone();
            song.validate()?;
            Ok(vec![format!("clip [{k}] now plays its own pattern {name}")])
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
            let blocks = song.clips.iter().filter(|c| c.pattern == p.name).count();
            if blocks > 0 && !x.fl.contains("clips") {
                return bad(format!("pattern {} has {blocks} clip{} on the playlist; delete them too with: pattern remove {} clips", p.name, pl(blocks), p.name));
            }
            song.clips.retain(|c| c.pattern != p.name);
            n += blocks;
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
