//! The `roll` command: a note clip's notes one by one, for the piano roll and the agent. Every
//! form reads the clip's note text into notes (crate::roll), changes them and writes the text
//! back, so the song file keeps one format.

use super::*;
use crate::roll::{self, Key, Meter, Note, Roll, TICKS_PER_BAR, TICKS_PER_BEAT};
use crate::song::Clip;

mod tools;
pub(super) use tools::{seed_of, Rng};

const USAGE: &str = "roll <track> <bar[:beat]> [clip=<index>] [add|remove|move|copy|set|slice|quantize|chop|arp|strum|legato|humanize|transpose|flip|bars] ...";

/// Beats as ticks; the value must fall on the 1/48-beat grid.
fn ticks(text: &str, what: &str) -> CR<i64> {
    let t = py::strip(text).trim_end_matches('b');
    let v = py::parse_float(t).filter(|v| v.is_finite()).ok_or_else(|| CmdError::Bad(format!("{what} '{text}': give beats, like 0.5 or 2")))?;
    let k = v * TICKS_PER_BEAT as f64;
    if (k - k.round()).abs() > 0.05 {
        return bad(format!("{what} '{text}': notes fall on a 1/48-beat grid"));
    }
    Ok(k.round() as i64)
}

/// `bar:beat` in the clip (1:1 is its start) -> ticks from the start of the clip. Each bar of
/// the clip is as long as the song bar it lands on (`meter`).
fn clip_at(text: &str, what: &str, meter: &Meter) -> CR<i64> {
    let r = rx!(r"\A(\d+)(?::(\d+(?:\.\d+)?))?\z");
    let Some(m) = r.captures(py::strip(text)) else {
        return bad(format!("{what} '{text}': write bar:beat in the clip, like 1:1 or 2:3.5"));
    };
    let bar: i64 = m[1].parse().unwrap_or(i64::MAX / 1024);
    let beat = m.get(2).and_then(|x| py::parse_float(x.as_str())).unwrap_or(1.0);
    if bar < 1 {
        return bad(format!("{what} '{text}': bars start at 1 and beats run 1 to 4.99"));
    }
    let len = meter.len(bar - 1);
    let beats = len as f64 / TICKS_PER_BEAT as f64;
    if !(1.0..1.0 + beats).contains(&beat) {
        if len == TICKS_PER_BAR {
            return bad(format!("{what} '{text}': bars start at 1 and beats run 1 to 4.99"));
        }
        let (n, d) = meter.sig(bar - 1);
        return bad(format!("{what} '{text}': bar {bar} of the clip is {n}/{d}, so its beats run 1 to {}", py::g(py::round(beats + 0.99, 4))));
    }
    let k = meter.start(bar - 1) as f64 + (beat - 1.0) * TICKS_PER_BEAT as f64;
    if (k - k.round()).abs() > 0.05 {
        return bad(format!("{what} '{text}': notes fall on a 1/48-beat grid"));
    }
    Ok(k.round() as i64)
}


fn beats_text(t: i64) -> String {
    let b = py::g(py::round(t as f64 / TICKS_PER_BEAT as f64, 4));
    format!("{b} beat{}", if t == TICKS_PER_BEAT { "" } else { "s" })
}

/// `3`, `1,4,6`, `2-5`, `all` -> 0-based note numbers, sorted, each once.
pub(super) fn which(text: &str, n: usize) -> CR<Vec<usize>> {
    if py::strip(text) == "all" {
        return Ok((0..n).collect());
    }
    let mut out = BTreeSet::new();
    for part in py::strip(text).split(',') {
        let bad_ref = || CmdError::Bad(format!("notes '{text}': give note numbers from the list, like 3, 1,4,6, 2-5 or all"));
        let (a, b) = match part.split_once('-') {
            Some((a, b)) => (a.parse::<usize>().map_err(|_| bad_ref())?, b.parse::<usize>().map_err(|_| bad_ref())?),
            None => {
                let a = part.parse::<usize>().map_err(|_| bad_ref())?;
                (a, a)
            }
        };
        if a < 1 || b < a {
            return Err(bad_ref());
        }
        if b > n {
            return bad(format!("no note {b}; the clip has {n} note{}", if n == 1 { "" } else { "s" }));
        }
        out.extend(a - 1..b);
    }
    Ok(out.into_iter().collect())
}

/// One value per picked note: `vel=90` for all, or `vel=90,80,70` in order.
fn per_note<T: Clone>(text: &str, n: usize, what: &str, f: impl Fn(&str) -> CR<T>) -> CR<Vec<T>> {
    let parts: Vec<&str> = text.split(',').collect();
    if parts.len() == 1 {
        let v = f(parts[0])?;
        return Ok(vec![v; n]);
    }
    if parts.len() != n {
        return bad(format!("{what}= has {} values for {n} notes; give one, or one per note", parts.len()));
    }
    parts.iter().map(|p| f(p)).collect()
}

fn vel_of(t: &str) -> CR<u8> {
    match py::strip(t).parse::<u32>() {
        Ok(v) if (1..=127).contains(&v) => Ok(v as u8),
        _ => bad(format!("vel '{t}': velocity runs 1 to 127")),
    }
}

/// `pan=-50` (left) to `pan=50` (right), -100 to 100; `%` may follow.
fn pan_of(t: &str) -> CR<i8> {
    let v = py::strip(t).trim_end_matches('%');
    match v.trim_start_matches('+').parse::<i64>() {
        Ok(x) if (-roll::PAN_MAX..=roll::PAN_MAX).contains(&x) => Ok(x as i8),
        _ => bad(format!("pan '{t}': pan runs -100 (left) to 100 (right)")),
    }
}

/// `fine=25` or `fine=-25c`: cents, -100 to 100.
fn fine_of(t: &str) -> CR<i8> {
    let v = py::strip(t).trim_end_matches('c');
    match v.trim_start_matches('+').parse::<i64>() {
        Ok(x) if (-roll::FINE_MAX..=roll::FINE_MAX).contains(&x) => Ok(x as i8),
        _ => bad(format!("fine '{t}': fine pitch runs -100 to 100 cents")),
    }
}

/// `release=64`: the note-off velocity, 1 to 127; 0 is the default (no mark).
fn release_of(t: &str) -> CR<u8> {
    match py::strip(t).parse::<u32>() {
        Ok(v) if v <= 127 => Ok(v as u8),
        _ => bad(format!("release '{t}': release velocity runs 1 to 127 (0 is the default)")),
    }
}

/// A note as `D#2` or as a scale degree token (`5'`, `b3`) -> MIDI number.
fn pitch_of(t: &str, key: &Key, octave: i64) -> CR<i64> {
    if let Some(m) = roll::parse_name(t) {
        return Ok(m);
    }
    match roll::parse_token(t) {
        Ok((p, k)) if k == roll::Marks::PLAIN => Ok(key.midi(&p, octave)),
        _ => bad(format!("note '{t}': write a note name like D#2 or a scale degree like 5' or b3")),
    }
}

/// Quantize grid: a note value (1/4, 1/8, 1/16, 1/32, 1/8T, 1/16T, bar) or beats (0.5b). `bar`
/// is the clip's bar, which `bar` gives when every bar of the clip is as long.
fn grid_of(t: &str, bar: Option<i64>) -> CR<i64> {
    let s = py::lower(py::strip(t));
    if s == "bar" {
        return bar.ok_or_else(|| CmdError::Bad("grid=bar: the clip's bars change length at a time signature change; give beats instead, like 3b".into()));
    }
    if let Some(b) = s.strip_suffix('b') {
        let k = ticks(b, "grid")?;
        return if k > 0 { Ok(k) } else { bad("grid must be longer than 0") };
    }
    let r = rx!(r"\A1/(\d+)(t?)\z");
    if let Some(m) = r.captures(&s) {
        let d: i64 = m[1].parse().unwrap_or(0);
        let mut k = if d > 0 && (TICKS_PER_BAR) % d == 0 { TICKS_PER_BAR / d } else { 0 };
        if !m[2].is_empty() {
            k = if k % 3 == 0 { k * 2 / 3 } else { 0 };
        }
        if k > 0 {
            return Ok(k);
        }
    }
    bad(format!("grid '{t}': use 1/4, 1/8, 1/16, 1/32, 1/8T, 1/16T, bar or beats like 0.5b"))
}

fn pct(t: &str) -> CR<f64> {
    let v = num(t, "strength", &["%"], Some(0.0), Some(100.0))?;
    Ok(v / 100.0)
}

/// The note clip that starts at bar[:beat] on the track.
pub(super) fn find_clip(song: &Song, track: &str, where_: &str, pick: Option<&str>) -> CR<usize> {
    song.track(track)?;
    let r = rx!(r"\A(\d+)(?::(\d+(?:\.\d+)?))?\z");
    let Some(m) = r.captures(py::strip(where_)) else {
        return bad(format!("where '{where_}': write the clip's bar (25) or bar:beat (25:2.5)"));
    };
    let bar: i64 = m[1].parse().unwrap_or(-1);
    let beat = m.get(2).and_then(|x| py::parse_float(x.as_str()));
    let mut on: Vec<usize> = song
        .clips_on(track)
        .into_iter()
        .filter(|(_, c)| c.bars[0] == bar && beat.map(|b| (c.beat.v - b).abs() < 1e-6).unwrap_or(true))
        .map(|(i, _)| i)
        .collect();
    if let Some(p) = pick {
        let k = num(p, "clip", &[], None, None)? as usize;
        on.retain(|i| *i == k);
        if on.is_empty() {
            return bad(format!("clip [{k}] is not a {track} clip that starts at {where_} (clip {track} {bar} lists them)"));
        }
    }
    match on.len() {
        0 => bad(format!("no {track} clip starts at {}", if beat.is_some() { format!("bar {bar} beat {}", py::g(beat.unwrap())) } else { format!("bar {bar}") })),
        1 => {
            let c = &song.clips[on[0]];
            if !c.is_note() {
                return bad(format!("clip [{}] on {track} is an audio clip; roll is for note clips", on[0]));
            }
            Ok(on[0])
        }
        _ => bad(format!("{} {track} clips start there; give bar:beat or clip=<index>", on.len())),
    }
}

/// The pattern and part `roll <track> pattern:<name>` edits.
fn pattern_part(song: &Song, track: &str, name: &str) -> CR<(usize, usize)> {
    let Some(pi) = song.patterns.iter().position(|p| p.name == name) else { return bad(format!("no pattern '{name}'")) };
    match song.patterns[pi].notes.iter().position(|n| n.track == track) {
        Some(ni) => Ok((pi, ni)),
        None => bad(format!("pattern {name} has no notes on {track}: pattern notes {name} {track}")),
    }
}

/// A note clip as long as the pattern, holding the part's notes.
fn stand_in(p: &crate::song::Pattern, ni: usize) -> Clip {
    let n = &p.notes[ni];
    let mut c = Clip::new(&n.track, [1, 1], &n.sample);
    c.beats = Some(crate::song::Num::f(crate::pattern::length(p)));
    c.notes = Some(n.notes.clone());
    c.octave = n.octave;
    c
}

/// Clip length in ticks.
fn clip_ticks(song: &Song, c: &Clip) -> i64 {
    let beats = match c.beats {
        Some(b) => b.v,
        None => song.timing().span_beats(c.bars[0], c.bars[1]) - (c.beat.v - 1.0),
    };
    (beats * TICKS_PER_BEAT as f64).round() as i64
}

/// The text repeated to `bars` bars (cut when shorter), each pass on the bars it lands on.
fn tile(meter: &Meter, r: &Roll, bars: i64) -> Roll {
    let text = roll::write_on(meter, r.bars, &r.notes, &[]);
    let notes = roll::played(&text, meter, 0, meter.start(bars)).unwrap_or_default();
    Roll { bars, notes }
}

/// The number of bars the text needs for notes up to `end` ticks: the next multiple of its bars,
/// so the clip sounds the same where nothing was changed.
fn grow_for(meter: &Meter, bars: i64, end: i64) -> i64 {
    if end <= meter.start(bars) {
        return bars;
    }
    let need = meter.bars_for(end);
    ((need + bars - 1) / bars) * bars
}

pub(super) fn c_roll(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    // `bend` takes its own options: the third word that is not key=value
    if a.iter().filter(|t| !t.contains('=')).nth(2).map(|t| py::lower(t)) == Some("bend".into()) {
        return super::bend::c_bend(s, a);
    }
    // controller lanes: `lane <name> ...` and `lanes`
    if matches!(a.iter().filter(|t| !t.contains('=')).nth(2).map(|t| py::lower(t)).as_deref(), Some("lane") | Some("lanes")) {
        return super::lanes::c_lane(s, a);
    }
    let x = split_args_at(
        a,
        1,
        &["mute", "unmute", "slide", "noslide", "len"],
        Some(&["clip", "len", "vel", "pan", "fine", "release", "by", "pitch", "at", "note", "grid", "strength", "parts", "dir", "rate", "time", "seed", "oct"]),
    )?;
    if x.pos.len() < 2 {
        return bad(USAGE);
    }
    let song = s.need_mut()?;
    let (track, where_) = (x.pos[0].clone(), x.pos[1].clone());
    // `pattern:<name>` edits the track's notes in that pattern: the same actions on a stand-in clip
    let part = match where_.strip_prefix("pattern:") {
        Some(name) => Some(pattern_part(song, &track, name)?),
        None => None,
    };
    let idx = match part {
        Some(_) => usize::MAX,
        None => find_clip(song, &track, &where_, x.kv.get("clip").map(|s| s.as_str()))?,
    };
    if part.is_some() && x.pos.get(2).map(|s| py::lower(s)) == Some("bars".to_string()) {
        return bad("a pattern's notes are as long as the pattern: pattern set <name> bars=");
    }
    let c = match part {
        Some((pi, ni)) => stand_in(&song.patterns[pi], ni),
        None => song.clips[idx].clone(),
    };
    // a pattern's notes read against the song key; a clip's against its own key or section's
    let key_text = if part.is_some() { song.info.key.clone() } else { song.clip_key(&c).to_string() };
    let pitches_matter = crate::render_check::plays_pitches(song, &track);
    if key_text.is_empty() {
        return bad("note clips need the song key: song key=\"F minor\"");
    }
    let key = Key::parse(&key_text).map_err(CmdError::Bad)?;
    // swing and accents count the steps of each bar, so an edit keeps them
    let floors = if part.is_none() && !song.clip_feel(&c).is_plain() { c.notes.as_deref().map(roll::bar_floors).unwrap_or_default() } else { vec![] };
    let oct = c.octave;
    let text = c.notes.clone().unwrap_or_default();
    // a clip's text spans the song bars it lands on; a pattern's notes are 4/4
    let meter = if part.is_some() { Meter::common() } else { song.clip_meter(&c) };
    let at_text = |t: i64| roll::at_text_on(&meter, t);
    let r = roll::parse_on(&text, &meter, roll::Fit::Loaded).map_err(|e| CmdError::Bad(format!("notes: {e}")))?;
    let list = roll::sorted(&r.notes, &key, oct);
    let head = match part {
        Some((pi, _)) => format!("pattern {} notes on {track}", song.patterns[pi].name),
        None => format!("clip [{idx}] on {track}"),
    };
    let action = x.pos.get(2).map(|s| py::lower(s));
    let limit = clip_ticks(song, &c);
    // the clip's bar for grid=bar, when all its bars are as long
    let bar_grid = (0..meter.bars_for(limit)).all(|k| meter.len(k) == meter.len(0)).then(|| meter.len(0));
    let check_place = |n: &Note| -> CR<()> {
        if n.start < 0 {
            return bad("a note would start before the clip");
        }
        if n.start + n.len > limit {
            return bad(format!("a note would end after the clip ({} long)", beats_text(limit)));
        }
        if !(0..=127).contains(&key.midi(&n.pitch, oct)) {
            return bad("a note would go past the MIDI range (C-1 to G9)");
        }
        Ok(())
    };
    let only = |kv: &[&str], fl: &[&str]| -> CR<()> {
        for k in x.kv.keys() {
            if k != "clip" && !kv.contains(&k.as_str()) {
                return bad(format!("{} takes no {k}=", action.clone().unwrap_or_default()));
            }
        }
        for f in &x.fl {
            if !fl.contains(&f.as_str()) {
                return bad(format!("{} takes no {f}", action.clone().unwrap_or_default()));
            }
        }
        Ok(())
    };
    let Some(action) = action.clone() else {
        // the list
        only(&[], &[])?;
        let mut lines = vec![format!(
            "{head}: {} note{}, {} bar{} of note text repeated over {}, key {}, octave {oct}",
            list.len(),
            if list.len() == 1 { "" } else { "s" },
            r.bars,
            if r.bars == 1 { "" } else { "s" },
            beats_text(limit),
            key_text
        )];
        for (i, n) in list.iter().enumerate() {
            let mut bits = vec![
                format!("{:>3}", i + 1),
                format!("{:<8}", at_text(n.start)),
                format!("{:<10}", beats_text(n.len)),
                format!("{:<5}", roll::token(&Note::plain(n.start, n.len, n.pitch))),
                format!("{:<4}", roll::midi_name(key.midi(&n.pitch, oct))),
            ];
            if n.vel != 127 {
                bits.push(format!("vel {}", n.vel));
            }
            if n.pan != 0 {
                bits.push(format!("pan {}", n.pan));
            }
            if n.fine != 0 {
                bits.push(format!("fine {}{} cents", if n.fine > 0 { "+" } else { "" }, n.fine));
            }
            if n.rel != 0 {
                bits.push(format!("release {}", n.rel));
            }
            if n.mute {
                bits.push("muted".into());
            }
            if n.slide {
                bits.push("slide".into());
            }
            lines.push(format!("  {}", bits.join(" ").trim_end()));
        }
        return Ok(lines);
    };
    let pos = &x.pos[3..];
    let mut notes = list.clone();
    let mut bars = r.bars;
    let what: String;
    // the action set or moved pitches: the reply lists the notes outside the key
    let mut pitched = false;
    match action.as_str() {
        "add" => {
            only(&["len", "vel", "pan", "fine", "release"], &["mute", "slide"])?;
            if pos.len() != 2 {
                return bad("roll <track> <bar> add <bar:beat> <note>[,<note>...] [len=<beats>] [vel=] [pan=] [fine=] [release=] [mute] [slide]");
            }
            let start = clip_at(&pos[0], "at", &meter)?;
            let len = match x.kv.get("len") {
                Some(l) => ticks(l, "len")?,
                None => TICKS_PER_BEAT / 4,
            };
            if len <= 0 {
                return bad("len must be longer than 0");
            }
            let vel = x.kv.get("vel").map(|v| vel_of(v)).transpose()?.unwrap_or(127);
            let pan = x.kv.get("pan").map(|v| pan_of(v)).transpose()?.unwrap_or(0);
            let fine = x.kv.get("fine").map(|v| fine_of(v)).transpose()?.unwrap_or(0);
            let rel = x.kv.get("release").map(|v| release_of(v)).transpose()?.unwrap_or(0);
            let mut added = vec![];
            for p in pos[1].split(',') {
                let m = pitch_of(p, &key, oct)?;
                let n = Note { start, len, pitch: key.spell(m, oct), vel, pan, fine, rel, mute: x.fl.contains("mute"), slide: x.fl.contains("slide") };
                check_place(&n)?;
                added.push(n);
            }
            notes.extend(added.iter().copied());
            pitched = true;
            what = format!(
                "added {} at {} ({})",
                added.iter().map(|n| roll::midi_name(key.midi(&n.pitch, oct))).collect::<Vec<_>>().join(", "),
                at_text(start),
                beats_text(len)
            );
        }
        "remove" | "delete" => {
            only(&[], &[])?;
            if pos.len() != 1 {
                return bad("roll <track> <bar> remove <notes>");
            }
            let w = which(&pos[0], notes.len())?;
            notes = notes.into_iter().enumerate().filter(|(i, _)| !w.contains(i)).map(|(_, n)| n).collect();
            what = format!("removed {} note{}", w.len(), if w.len() == 1 { "" } else { "s" });
        }
        "move" | "copy" => {
            only(&["by", "pitch"], &[])?;
            if pos.len() != 1 || (!x.kv.contains_key("by") && !x.kv.contains_key("pitch")) {
                return bad(format!("roll <track> <bar> {action} <notes> [by=<beats>] [pitch=<semitones>]"));
            }
            let w = which(&pos[0], notes.len())?;
            let by = x.kv.get("by").map(|b| ticks(b, "by")).transpose()?.unwrap_or(0);
            let semis = x.kv.get("pitch").map(|p| num(p, "pitch", &["st"], Some(-127.0), Some(127.0))).transpose()?.unwrap_or(0.0);
            if semis.fract() != 0.0 {
                return bad("pitch= is whole semitones, like 2 or -12");
            }
            let semis = semis as i64;
            pitched = semis != 0;
            let mut moved = vec![];
            for &i in &w {
                let mut n = notes[i];
                n.start += by;
                n.pitch = key.spell(key.midi(&n.pitch, oct) + semis, oct);
                check_place(&n)?;
                moved.push(n);
            }
            if action == "move" {
                for (k, &i) in w.iter().enumerate() {
                    notes[i] = moved[k];
                }
            } else {
                notes.extend(moved);
            }
            let mut how = vec![];
            if by != 0 {
                how.push(format!("{}{}", if by > 0 { "+" } else { "-" }, beats_text(by.abs())));
            }
            if semis != 0 {
                how.push(format!("{}{} semitone{}", if semis > 0 { "+" } else { "" }, semis, if semis.abs() == 1 { "" } else { "s" }));
            }
            what = format!("{} {} note{} {}", if action == "move" { "moved" } else { "copied" }, w.len(), if w.len() == 1 { "" } else { "s" }, how.join(" and "));
        }
        "set" => {
            only(&["at", "len", "vel", "pan", "fine", "release", "note"], &["mute", "unmute", "slide", "noslide"])?;
            if pos.len() != 1 || (x.kv.keys().all(|k| k == "clip") && x.fl.is_empty()) {
                return bad("roll <track> <bar> set <notes> [at=] [len=] [vel=] [pan=] [fine=] [release=] [note=] [mute|unmute] [slide|noslide]");
            }
            let w = which(&pos[0], notes.len())?;
            let k = w.len();
            let ats = x.kv.get("at").map(|v| per_note(v, k, "at", |t| clip_at(t, "at", &meter))).transpose()?;
            let lens = x.kv.get("len").map(|v| per_note(v, k, "len", |t| ticks(t, "len"))).transpose()?;
            let vels = x.kv.get("vel").map(|v| per_note(v, k, "vel", vel_of)).transpose()?;
            let pans = x.kv.get("pan").map(|v| per_note(v, k, "pan", pan_of)).transpose()?;
            let fines = x.kv.get("fine").map(|v| per_note(v, k, "fine", fine_of)).transpose()?;
            let rels = x.kv.get("release").map(|v| per_note(v, k, "release", release_of)).transpose()?;
            let pitches = x.kv.get("note").map(|v| per_note(v, k, "note", |t| pitch_of(t, &key, oct))).transpose()?;
            pitched = pitches.is_some();
            for (j, &i) in w.iter().enumerate() {
                let n = &mut notes[i];
                if let Some(v) = &ats {
                    n.start = v[j];
                }
                if let Some(v) = &lens {
                    if v[j] <= 0 {
                        return bad("len must be longer than 0");
                    }
                    n.len = v[j];
                }
                if let Some(v) = &vels {
                    n.vel = v[j];
                }
                if let Some(v) = &pans {
                    n.pan = v[j];
                }
                if let Some(v) = &fines {
                    n.fine = v[j];
                }
                if let Some(v) = &rels {
                    n.rel = v[j];
                }
                if let Some(v) = &pitches {
                    n.pitch = key.spell(v[j], oct);
                }
                if x.fl.contains("mute") {
                    n.mute = true;
                }
                if x.fl.contains("unmute") {
                    n.mute = false;
                }
                if x.fl.contains("slide") {
                    n.slide = true;
                }
                if x.fl.contains("noslide") {
                    n.slide = false;
                }
                check_place(n)?;
            }
            let mut keys: Vec<String> = x.kv.keys().filter(|k| *k != "clip").map(|k| k.to_string()).collect();
            keys.extend(x.fl.iter().cloned());
            what = format!("set {} on {} note{}", keys.join(", "), k, if k == 1 { "" } else { "s" });
        }
        "slice" => {
            only(&[], &[])?;
            if pos.len() != 2 {
                return bad("roll <track> <bar> slice <notes> <bar:beat>");
            }
            let w = which(&pos[0], notes.len())?;
            let t = clip_at(&pos[1], "at", &meter)?;
            let mut cut = 0;
            for &i in &w {
                let n = notes[i];
                if t > n.start && t < n.start + n.len {
                    notes[i].len = t - n.start;
                    notes.push(Note { start: t, len: n.start + n.len - t, slide: false, ..n });
                    cut += 1;
                }
            }
            if cut == 0 {
                return bad(format!("no picked note plays across {}", pos[1]));
            }
            what = format!("sliced {cut} note{} at {}", if cut == 1 { "" } else { "s" }, at_text(t));
        }
        "quantize" => {
            only(&["grid", "strength"], &["len"])?;
            if pos.len() != 1 {
                return bad("roll <track> <bar> quantize <notes|all> [grid=1/16] [strength=100%] [len]");
            }
            let w = which(&pos[0], notes.len())?;
            let g = x.kv.get("grid").map(|v| grid_of(v, bar_grid)).transpose()?.unwrap_or(TICKS_PER_BEAT / 4);
            let k = x.kv.get("strength").map(|v| pct(v)).transpose()?.unwrap_or(1.0);
            let snap = |t: i64| -> i64 {
                let q = ((t as f64 / g as f64).round() as i64) * g;
                t + ((q - t) as f64 * k).round() as i64
            };
            // the start moves to the grid and the length stays, unless len quantizes the end too
            for &i in &w {
                let n = &mut notes[i];
                let end = n.start + n.len;
                n.start = snap(n.start);
                if x.fl.contains("len") {
                    n.len = (snap(end) - n.start).max(if k >= 1.0 { g } else { 1 });
                }
                n.start = n.start.max(0);
                n.len = n.len.min(limit - n.start).max(1);
            }
            what = format!(
                "quantized {} note{} to {} at {}%{}",
                w.len(),
                if w.len() == 1 { "" } else { "s" },
                beats_text(g),
                py::g(py::round(k * 100.0, 1)),
                if x.fl.contains("len") { " with lengths" } else { "" }
            );
        }
        "chop" | "arp" | "strum" | "legato" | "humanize" | "transpose" | "flip" => {
            let mid = |n: &Note| key.midi(&n.pitch, oct);
            let usage = match action.as_str() {
                "chop" => "roll <track> <bar> chop <notes|all> [parts=2] | [grid=1/16]",
                "arp" => "roll <track> <bar> arp <notes|all> [dir=up|down|updown|random] [rate=1/16] [seed=1]",
                "strum" => "roll <track> <bar> strum <notes|all> [by=0.125] [dir=up|down]",
                "legato" => "roll <track> <bar> legato <notes|all>",
                "humanize" => "roll <track> <bar> humanize <notes|all> [time=0.0625] [vel=10] [seed=1]",
                "transpose" => "roll <track> <bar> transpose <notes|all> [pitch=<semitones>] [oct=<octaves>]",
                _ => "roll <track> <bar> flip <notes|all> pitch|time",
            };
            match action.as_str() {
                "chop" => only(&["parts", "grid"], &[])?,
                "arp" => only(&["dir", "rate", "seed"], &[])?,
                "strum" => only(&["by", "dir"], &[])?,
                "humanize" => only(&["time", "vel", "seed"], &[])?,
                "transpose" => only(&["pitch", "oct"], &[])?,
                _ => only(&[], &[])?,
            }
            if pos.len() != if action == "flip" { 2 } else { 1 } {
                return bad(usage);
            }
            let w = which(&pos[0], notes.len())?;
            let whole = |t: &String, what: &str, lo: i64, hi: i64| -> CR<i64> {
                let v = num(t, what, &[], Some(lo as f64), Some(hi as f64))?;
                if v.fract() != 0.0 {
                    return bad(format!("{what}= is a whole number"));
                }
                Ok(v as i64)
            };
            let o = match action.as_str() {
                "chop" => {
                    let parts = x.kv.get("parts").map(|t| whole(t, "parts", 2, 64)).transpose()?;
                    let grid = x.kv.get("grid").map(|t| grid_of(t, bar_grid)).transpose()?;
                    tools::chop(&notes, &w, parts, grid)?
                }
                "arp" => {
                    let dir = tools::dir_of(x.kv.get("dir"), true)?;
                    let rate = x.kv.get("rate").map(|t| grid_of(t, bar_grid)).transpose()?.unwrap_or(TICKS_PER_BEAT / 4);
                    tools::arp(&notes, &w, &mid, dir, rate, tools::seed_of(x.kv.get("seed"))?)?
                }
                "strum" => {
                    let dir = tools::dir_of(x.kv.get("dir"), false)?;
                    let by = x.kv.get("by").map(|t| ticks(t, "by")).transpose()?.unwrap_or(TICKS_PER_BEAT / 8);
                    tools::strum(&notes, &w, &mid, dir, by)?
                }
                "legato" => tools::legato(&notes, &w)?,
                "humanize" => {
                    let time = x.kv.get("time").map(|t| ticks(t, "time")).transpose()?.unwrap_or(TICKS_PER_BEAT / 16);
                    let vel = x.kv.get("vel").map(|t| whole(t, "vel", 0, 126)).transpose()?.unwrap_or(10);
                    if time < 0 {
                        return bad("time must be 0 or more");
                    }
                    tools::humanize(&notes, &w, time, vel, tools::seed_of(x.kv.get("seed"))?, limit)?
                }
                "transpose" => {
                    let st = x.kv.get("pitch").map(|t| whole(t, "pitch", -127, 127)).transpose()?.unwrap_or(0);
                    let oc = x.kv.get("oct").map(|t| whole(t, "oct", -10, 10)).transpose()?.unwrap_or(0);
                    let by = st + 12 * oc;
                    if by == 0 {
                        return bad(usage);
                    }
                    pitched = true;
                    let mut out = notes.clone();
                    let mut touched = vec![];
                    for &i in &w {
                        out[i].pitch = key.spell(mid(&notes[i]) + by, oct);
                        touched.push(out[i]);
                    }
                    let k = w.len();
                    tools::Out { notes: out, touched, what: format!("transposed {k} note{} {}{by} semitones", if k == 1 { "" } else { "s" }, if by > 0 { "+" } else { "" }) }
                }
                _ => {
                    let in_time = match py::lower(&pos[1]).as_str() {
                        "pitch" => false,
                        "time" => true,
                        _ => return bad("flip takes pitch or time"),
                    };
                    pitched = !in_time;
                    tools::flip(&notes, &w, in_time, &mid, &|n: &mut Note, m: i64| n.pitch = key.spell(m, oct))?
                }
            };
            for n in &o.touched {
                check_place(n)?;
            }
            notes = o.notes;
            what = o.what;
        }
        "steps" => {
            only(&["by"], &[])?;
            let by = x.kv.get("by").and_then(|t| t.trim_start_matches('+').parse::<i64>().ok()).filter(|n| *n != 0 && n.abs() <= 60);
            let Some(by) = by.filter(|_| pos.len() == 1) else {
                return bad("roll <track> <bar> steps <notes|all> by=<scale steps>: 1 is the next note of the scale, -2 two notes down");
            };
            let w = which(&pos[0], notes.len())?;
            for &i in &w {
                notes[i].pitch = key.step(&notes[i].pitch, oct, by);
                check_place(&notes[i])?;
            }
            pitched = true;
            what = format!("moved {} note{} {}{by} scale step{}", w.len(), if w.len() == 1 { "" } else { "s" }, if by > 0 { "+" } else { "" }, if by.abs() == 1 { "" } else { "s" });
        }
        "stretch" => {
            only(&["by"], &[])?;
            let by = x.kv.get("by").and_then(|t| py::parse_float(t)).filter(|n| (0.125..=8.0).contains(n) && *n != 1.0);
            let Some(by) = by.filter(|_| pos.len() == 1) else {
                return bad("roll <track> <bar> stretch <notes|all> by=<times>: 2 is twice as long, 0.5 half as long (0.125 to 8)");
            };
            let w = which(&pos[0], notes.len())?;
            let from = w.iter().map(|i| notes[*i].start).min().unwrap_or(0);
            for &i in &w {
                let n = &mut notes[i];
                let (a, b) = ((n.start - from) as f64 * by, (n.start + n.len - from) as f64 * by);
                n.start = from + a.round() as i64;
                n.len = (from + b.round() as i64 - n.start).max(1);
                check_place(n)?;
            }
            what = format!("made {} note{} {} times as long, from {}", w.len(), if w.len() == 1 { "" } else { "s" }, py::g(by), at_text(from));
        }
        "fit" => {
            only(&[], &[])?;
            if pos.len() != 1 {
                return bad("roll <track> <bar> fit <notes|all>");
            }
            if part.is_some() {
                return bad("a pattern plays in several places, over other chords in each: fit works on a note clip");
            }
            // the text repeats over the clip and the chords may not: write the whole clip out
            let full = meter.bars_for(limit);
            if pos[0] == "all" && bars < full {
                notes = roll::sorted(&tile(&meter, &Roll { bars, notes }, full).notes, &key, oct);
                notes.retain(|n| n.start < limit);
                bars = full;
            }
            let w = which(&pos[0], notes.len())?;
            let Some(h) = crate::harmony::read(song) else { return bad("the song's patterns don't read") };
            let start = super::repeats::clip_span(&h.timing, &c).0;
            let (mut moved, mut long, mut chords) = (vec![], 0, 0);
            for &i in &w {
                let n = &mut notes[i];
                let at = start + n.start as f64 / TICKS_PER_BEAT as f64;
                // a short note or one between beats passes from one chord note to the next
                if n.mute || n.len < TICKS_PER_BEAT / 2 || (at - at.round()).abs() > 0.02 {
                    continue;
                }
                long += 1;
                let Some(chord) = crate::harmony::chord_without(song, &h, &track, at, at + n.len as f64 / TICKS_PER_BEAT as f64) else { continue };
                chords += 1;
                let (m, pcs) = (key.midi(&n.pitch, oct), chord.pcs());
                let near = (0..=6).flat_map(|d| [m - d, m + d]).find(|x| pcs.contains(&x.rem_euclid(12)));
                if let Some(to) = near.filter(|x| *x != m) {
                    n.pitch = key.spell(to, oct);
                    check_place(n)?;
                    moved.push(format!("{} at {} to {} ({})", roll::midi_name(m), at_text(n.start), roll::midi_name(to), chord.name));
                }
            }
            if chords == 0 && long > 0 {
                return bad("no other track plays a chord under these notes; write one first: chords <track> <bars> \"<chords>\"");
            }
            let more = moved.len().saturating_sub(8);
            pitched = true;
            what = match moved.len() {
                0 if long == 0 => "none of these notes starts on a beat and lasts half a beat or more, so none was moved".to_string(),
                0 => "every note on a beat is already in its chord".to_string(),
                n => format!("moved {n} note{} into the chord: {}{}", if n == 1 { "" } else { "s" }, moved[..n - more].join(", "), if more > 0 { format!(" (+{more} more)") } else { String::new() }),
            };
        }
        "bars" => {
            only(&[], &[])?;
            let n = pos.first().and_then(|p| p.parse::<i64>().ok()).filter(|n| *n >= 1);
            let Some(n) = n.filter(|_| pos.len() == 1) else {
                return bad("roll <track> <bar> bars <n>: the note text's length in bars, 1 or more");
            };
            if meter.start(n - 1) >= limit {
                return bad(format!("the clip is {} long; the note text can't be longer", beats_text(limit)));
            }
            let t = tile(&meter, &Roll { bars, notes }, n);
            notes = roll::sorted(&t.notes, &key, oct);
            bars = n;
            what = format!("note text is {n} bar{} long", if n == 1 { "" } else { "s" });
        }
        _ => return bad(format!("unknown roll action '{action}'; use add, remove, move, copy, set, slice, quantize, chop, arp, strum, legato, humanize, transpose, flip, steps, stretch, fit or bars")),
    }
    let end = notes.iter().map(|n| n.start + n.len).max().unwrap_or(0);
    let grown = grow_for(&meter, bars, end);
    if grown != bars {
        // keep the clip sounding the same where nothing changed: repeat the old text first
        let old = tile(&meter, &Roll { bars, notes: list.clone() }, grown);
        let changed_start = meter.start(bars);
        let mut extra: Vec<Note> = old.notes.into_iter().filter(|n| n.start >= changed_start).collect();
        // a repeat of an old note where the action already put the same note is left out
        extra.retain(|e| !notes.iter().any(|n| n.start == e.start && key.midi(&n.pitch, oct) == key.midi(&e.pitch, oct)));
        notes.extend(extra);
        bars = grown;
    }
    let sorted = roll::sorted(&notes, &key, oct);
    let new_text = roll::write_on(&meter, bars, &sorted, &floors);
    let count = sorted.iter().filter(|n| n.start < meter.start(bars)).count();
    let outside = if pitched && pitches_matter { roll::outside_line_on(&new_text, &meter, &key_text, oct) } else { None };
    if new_text != text {
        match part {
            Some((pi, ni)) => {
                song.patterns[pi].notes[ni].notes = new_text;
                song.validate()?;
            }
            None => song.set_clip(idx, |c| c.notes = Some(new_text))?,
        }
    }
    let mut out = vec![format!("{head}: {what}; {count} note{}", if count == 1 { "" } else { "s" })];
    out.extend(outside.map(|l| format!("  {l}")));
    Ok(out)
}
