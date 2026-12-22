//! The `chords` command writes a row of chords as a part whose voices move smoothly, and the
//! `harmony` command reads which chords the song's tracks play together and where they clash.

use super::*;
use crate::harmony::{self, Span, Style, STYLES};
use crate::roll::{self, Key, Meter};
use std::collections::BTreeSet;

const CHORDS_USAGE: &str = "chords <track> <bars> \"<chords>\" [style=close|open|root|shell|power] [voices=4] [range=C3-C5] [rhythm=\"x . - x\"] [vel=88] [sample=<name>] [key=\"D dorian\"]";
/// Lines of chords one `harmony` reply gives.
const MAX_ROWS: usize = 64;

fn range_of(text: &str) -> CR<(i64, i64)> {
    let r = rx!(r"\A([A-G][#b]?-?\d)-([A-G][#b]?-?\d)\z");
    let both = r.captures(py::strip(text)).and_then(|m| Some((roll::parse_name(m.get(1)?.as_str())?, roll::parse_name(m.get(2)?.as_str())?)));
    match both {
        Some((lo, hi)) if hi - lo >= 12 && lo >= 0 && hi <= 127 => Ok((lo, hi)),
        Some(_) => bad(format!("range={text}: the notes need an octave or more between them")),
        None => bad(format!("range={text}: write the lowest and the highest note, like range=C3-C5")),
    }
}

/// Where the voices go when no range is given: C3 to C5, or the nearest two octaves the track's
/// instrument has.
fn own_range(s: &Session, song: &Song, track: &str) -> (i64, i64) {
    let (lo, hi) = (48, 74);
    let Some((a, b)) = song.instrument(track).and_then(|p| crate::named::keys_of(&s.env.settings, &p.id)) else { return (lo, hi) };
    let (a, b) = (a as i64, b as i64);
    let lo = lo.clamp(a, (b - 26).max(a));
    (lo, (lo + 26).min(b))
}

pub(super) fn c_chords(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let x = split_args_at(a, 1, &[], Some(&["style", "voices", "range", "rhythm", "vel", "sample", "key"]))?;
    if x.pos.len() != 3 {
        return bad(CHORDS_USAGE);
    }
    let (track, text) = (x.pos[0].clone(), x.pos[2].clone());
    let song = s.need()?;
    song.track(&track)?;
    let (first, last, beat) = parse_where(&x.pos[1], song)?;
    if beat != 1.0 {
        return bad("chords start on a bar line: give whole bars, like 9-12, and a silent start as - in the text");
    }
    let style = match x.kv.get("style") {
        None => Style::Close,
        Some(t) => match STYLES.iter().find(|(n, _)| *n == py::lower(t)) {
            Some((_, v)) => *v,
            None => return bad(format!("style={t}: use {}", STYLES.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", "))),
        },
    };
    let whole = |k: &str, own: i64, lo: i64, hi: i64| -> CR<i64> {
        match x.kv.get(k) {
            None => Ok(own),
            Some(t) => t.parse::<i64>().ok().filter(|v| (lo..=hi).contains(v)).ok_or_else(|| CmdError::Bad(format!("{k}={t}: a whole number from {lo} to {hi}"))),
        }
    };
    let voices = whole("voices", if style == Style::Power { 3 } else { 4 }, 2, 6)? as usize;
    let vel = whole("vel", 88, 1, 127)? as u8;
    let (lo, hi) = match x.kv.get("range") {
        Some(t) => range_of(t)?,
        None => own_range(s, song, &track),
    };
    let own_key = x.kv.get("key").cloned();
    let clip_key = own_key.clone().unwrap_or_else(|| song.key_at_bar(first).to_string());
    if clip_key.is_empty() {
        return bad("chords need the song key: song key=\"F minor\"");
    }
    let key = Key::parse(&clip_key).map_err(CmdError::Bad)?;
    let meter = Meter::new(first, song.sigs.iter().map(|m| (m.bar, m.num, m.den)).collect());
    let bars = last - first + 1;
    // a numeral reads in the key of its own bar
    let key_of = |bar: i64| match &own_key {
        Some(_) => Ok(key.clone()),
        None => Key::parse(song.key_at_bar(first + bar)),
    };
    let changes = harmony::read_changes(&text, &meter, bars, &key_of).map_err(CmdError::Bad)?;
    let named: Vec<&harmony::Chord> = changes.iter().filter_map(|c| c.chord.as_ref()).collect();
    if named.is_empty() {
        return bad("there is no chord in the text");
    }
    let voiced = harmony::voicing(&named, voices, style, lo, hi).map_err(CmdError::Bad)?;
    let rhythm = x.kv.get("rhythm").map(|t| harmony::read_rhythm(t, &meter, bars)).transpose().map_err(CmdError::Bad)?;
    let octave = (voiced.iter().flatten().sum::<i64>() / voiced.iter().map(|v| v.len() as i64).sum::<i64>().max(1) - key.root).div_euclid(12) - 1;
    let notes = harmony::write_part(&changes, &voiced, rhythm.as_deref(), vel, &meter, &key, octave);
    if notes.is_empty() {
        return bad("the rhythm strikes no chord: write x where the chord plays");
    }
    let notes = roll::write_on(&meter, bars, &roll::sorted(&notes, &key, octave), &[]);

    let mut clip = vec![track, format!("{first}-{last}")];
    clip.extend(x.kv.get("sample").cloned());
    clip.extend(["notes".to_string(), notes, format!("octave={octave}")]);
    clip.extend(own_key.as_ref().map(|k| format!("key={k}")));
    let flats = harmony::uses_flats(&clip_key);
    let mut rows = vec![];
    let mut at = voiced.iter();
    let mut seen: Vec<(String, &Vec<i64>)> = vec![];
    for c in &changes {
        let Some(chord) = &c.chord else { continue };
        let v = at.next().unwrap();
        if seen.iter().any(|(n, w)| *n == chord.name && *w == v) {
            continue;
        }
        seen.push((chord.name.clone(), v));
        let (bar, _) = meter.bar_at(c.start);
        let k = key_of(bar).map_err(CmdError::Bad)?;
        let label = if harmony::by_letter(&chord.name) { harmony::numeral(chord, &k) } else { harmony::letter_name(chord, flats) };
        rows.push(format!("  bar {}: {} ({label}) {}", first + bar, chord.name, v.iter().map(|m| harmony::note_name(*m, flats)).collect::<Vec<_>>().join(" ")));
    }
    let under = { let song = s.need()?; song.clips_on(&clip[0]).iter().filter(|(_, c)| !c.mute && c.is_note() && c.bars[0] <= last && c.bars[1] >= first).count() };
    let mut out = super::cmds::c_clip(s, &clip)?;
    if under > 0 {
        out.push(format!("  {} already played notes in these bars and plays both now; to replace them: undo, clip remove {} {first}-{last} cut, then this line again", clip[0], clip[0]));
    }
    if rows.len() > 16 {
        let more = rows.len() - 16;
        rows.truncate(16);
        rows.push(format!("  and {more} more"));
    }
    out.extend(rows);
    Ok(out)
}

/// `Am (i) | F (VI) G (VII)` for the spans of one bar.
fn bar_text(spans: &[&Span], key: Option<&Key>) -> String {
    spans
        .iter()
        .map(|s| match (&s.chord, s.sounds) {
            (Some(c), _) => match key {
                Some(k) => format!("{} ({})", c.name, harmony::numeral(c, k)),
                None => c.name.clone(),
            },
            (None, true) => "one note".into(),
            (None, false) => "-".into(),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn c_harmony(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    if a.len() > 1 {
        return bad("harmony [<bars>|<section>|all]");
    }
    let song = s.need()?;
    let (first, last) = parse_range(a, song)?;
    let Some(h) = harmony::read(song) else { return bad("the song's patterns don't read") };
    if h.tracks.is_empty() {
        return Ok(vec!["no track plays pitched notes; chords <track> <bars> \"<chords>\" writes some".into()]);
    }
    let spans = harmony::spans(song, &h, first, last);
    let mut rows: Vec<(i64, i64, String)> = vec![];
    for bar in first..=last {
        let on: Vec<&Span> = spans.iter().filter(|s| s.bar == bar).collect();
        let key = Key::parse(song.key_at_bar(bar)).ok();
        let text = bar_text(&on, key.as_ref());
        match rows.last_mut() {
            Some(r) if r.2 == text => r.1 = bar,
            _ => rows.push((bar, bar, text)),
        }
    }
    let mut out = vec![];
    let mut key = String::new();
    for (a, b, text) in rows.iter().take(MAX_ROWS) {
        if song.key_at_bar(*a) != key {
            key = song.key_at_bar(*a).to_string();
            out.push(format!("key {key}"));
        }
        out.push(if a == b { format!("  {a}: {text}") } else { format!("  {a}-{b}: {text}") });
    }
    if rows.len() > MAX_ROWS {
        out.push(format!("  and {} more; harmony {}-{last} shows them", rows.len() - MAX_ROWS, rows[MAX_ROWS].0));
    }
    let found = harmony::clashes(song, &h, first, last);
    let lines = harmony::clash_lines(song, &h, &found);
    if lines.is_empty() {
        out.push("no clashes between tracks".into());
    }
    out.extend(lines.into_iter().map(|l| l.1));
    let mud: BTreeSet<i64> = harmony::muddy(&h, first, last).iter().map(|m| m.0).collect();
    if !mud.is_empty() {
        out.push(format!("notes closer than a 4th are held below C3 in {}", harmony::bar_list(&mud)));
    }
    let grooves = harmony::two_grooves(&h, first, last);
    if let Some((_, x, y)) = grooves.first() {
        out.push(format!("{} swings and {} plays the same steps straight in {}", h.tracks[*x], h.tracks[*y], harmony::bar_list(&grooves.iter().map(|g| g.0).collect())));
    }
    if !h.audio.is_empty() {
        out.push(format!("not read, they play audio: {}", h.audio.join(", ")));
    }
    Ok(out)
}
