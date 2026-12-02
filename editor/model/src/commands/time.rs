//! The `time` command: edits of whole bars of song time, for the playlist's time selection
//! (docs/editor.md, "Time selection"). Rust only (tools/music/daw/parity/additions.py).
//!
//! A range is `<a> to <b>`: from the start of bar a to the start of bar b. Everything works on
//! whole bars, so the bars after the range keep their time signature, tempo and beat grid:
//!
//! - `delete` takes the bars out and pulls everything after them left: clips (cut at the edges),
//!   automation points, tempo changes, time signatures, markers, sections and pattern placements.
//!   The tempo and signature that bar b had are kept from bar a on. A tempo ramp keeps its start
//!   and end BPM and spans fewer bars (`tempos_after_delete`).
//! - `insert <a> bars=<n>` puts n empty bars in before bar a and pushes everything from bar a on
//!   right. The new bars take the tempo and signature that play before bar a; inside a tempo ramp
//!   the ramp keeps its start and end BPM and stretches over them.
//! - `split` cuts every clip that plays across either edge; `clear` takes out the clips in the
//!   range (cut at the edges) and leaves the time; `clips` lists the clips in the range, cut at
//!   the edges, as JSON (it changes nothing: the playlist copies a time selection with it).

use super::cmds::{clip_len, clip_split, clip_start};
use super::*;
use crate::autoclip::AutoClip;
use crate::song::{AutoPoint, Bend, Clip, Num, CLIP_FIELDS};
use crate::timing::{SigMark, TempoMark};
use indexmap::IndexMap;

const EPS: f64 = 1e-6;

fn bar_no(t: &str, what: &str) -> CR<i64> {
    match t.parse::<i64>() {
        Ok(b) if b >= 1 => Ok(b),
        _ => bad(format!("{what}: '{t}' is not a bar number (1, 2, 3 ...)")),
    }
}

/// `<a> to <b>` -> (a, b), inside the song (b at most the bar after the last).
fn range(s: &Session, a: &[String], what: &str) -> CR<(i64, i64)> {
    let [x, to, y] = a else { return bad(format!("use: time {what} <bar> to <bar>")) };
    if to != "to" {
        return bad(format!("use: time {what} <bar> to <bar>"));
    }
    let (x, y) = (bar_no(x, &format!("time {what}"))?, bar_no(y, &format!("time {what}"))?);
    let bars = s.need()?.info.bars;
    if y <= x {
        return bad(format!("time {what}: bar {y} is not after bar {x}"));
    }
    if y > bars + 1 {
        return bad(format!("time {what}: the song has {bars} bars; the range ends at bar {} at the latest", bars + 1));
    }
    Ok((x, y))
}

/// Split every clip that plays across the start of bar `bar`.
fn split_at(s: &mut Session, bar: i64) -> CR<()> {
    let song = s.need()?;
    let t = song.timing();
    let p = t.beat_at(bar as f64);
    let mut tracks: Vec<String> = vec![];
    for c in &song.clips {
        if clip_start(&t, c) < p - EPS && clip_start(&t, c) + clip_len(&t, c) > p + EPS && !tracks.contains(&c.track) {
            tracks.push(c.track.clone());
        }
    }
    for tr in tracks {
        clip_split(s, &[tr, bar.to_string()])?;
    }
    Ok(())
}

/// Clips that start at or after beat `p`.
fn starts_from(t: &crate::timing::Timing, c: &Clip, p: f64) -> bool {
    clip_start(t, c) >= p - EPS
}

/// The value of a lane's points at bar position `bar` (the engine's shapes: a curve t is x^(8^t)).
fn value_at(pts: &[AutoPoint], bar: f64) -> f64 {
    let i = pts.partition_point(|p| p.bar.v <= bar);
    if i == 0 {
        return pts[0].value.v;
    }
    if i == pts.len() {
        return pts[i - 1].value.v;
    }
    let (a, b) = (&pts[i - 1], &pts[i]);
    let len = b.bar.v - a.bar.v;
    if len <= 0.0 {
        return b.value.v;
    }
    let x = ((bar - a.bar.v) / len).clamp(0.0, 1.0);
    let k = match a.bend {
        Bend::Line => x,
        Bend::Hold => 0.0,
        Bend::Curve(t) => x.powf(8f64.powf(t.v)),
        Bend::Smooth => crate::song::smooth(x),
    };
    a.value.v + (b.value.v - a.value.v) * k
}

/// The shape for the part of the segment across bar position `bar` that is left from `bar` on.
/// A line or a hold keeps its shape. A curve cut at its start is the same curve over the shorter
/// span, so the point before the cut keeps its tension; the part after a cut starts part way up the
/// curve, so its tension is refitted: the new curve goes through the same value half way along the
/// remaining span.
fn bend_from(pts: &[AutoPoint], bar: f64) -> Bend {
    let i = pts.partition_point(|p| p.bar.v < bar);
    if i == 0 || i == pts.len() {
        return Bend::Line;
    }
    let (a, b) = (&pts[i - 1], &pts[i]);
    let len = b.bar.v - a.bar.v;
    match a.bend {
        Bend::Curve(t) if len > 0.0 && bar - a.bar.v > EPS => {
            let x0 = ((bar - a.bar.v) / len).clamp(0.0, 1.0);
            let e = 8f64.powf(t.v);
            // the original curve, rescaled to the remaining span, at its middle
            let mid = x0 + (1.0 - x0) / 2.0;
            let h = (mid.powf(e) - x0.powf(e)) / (1.0 - x0.powf(e));
            if !(h > 0.0 && h < 1.0) {
                return a.bend;
            }
            let t2 = (h.ln() / 0.5f64.ln()).ln() / 8f64.ln();
            let t2 = py::round(t2.clamp(-1.0, 1.0), 4);
            if t2 == 0.0 { Bend::Line } else { Bend::Curve(Num::f(t2)) }
        }
        other => other,
    }
}

fn pt(bar: f64, value: f64, bend: Bend) -> AutoPoint {
    AutoPoint { bar: Num::f(py::round(bar, 6)), value: Num::f(value), bend }
}

/// Shift a bar position by `k` bars, keeping an int an int.
fn shifted(n: Num, k: i64) -> Num {
    Num { v: n.v + k as f64, int: n.int }
}

/// A lane's points after bars a .. b-1 are taken out.
fn lane_delete(pts: &[AutoPoint], a: i64, b: i64) -> Vec<AutoPoint> {
    let (af, bf, k) = (a as f64, b as f64, b - a);
    let left: Vec<AutoPoint> = pts.iter().filter(|p| p.bar.v < af).copied().collect();
    let mid = pts.iter().any(|p| p.bar.v >= af && p.bar.v < bf);
    let right: Vec<AutoPoint> = pts.iter().filter(|p| p.bar.v >= bf).map(|p| AutoPoint { bar: shifted(p.bar, -k), ..*p }).collect();
    let (va, vb) = (value_at(pts, af), value_at(pts, bf));
    let mut out = left.clone();
    // the left part ends at the value it had at bar a
    if !left.is_empty() && (mid || !right.is_empty()) {
        out.push(pt(af, va, Bend::Line));
    }
    // the right part starts at the value it had at bar b, with the shape it had there
    let starts_at_a = right.first().map(|p| (p.bar.v - af).abs() < EPS).unwrap_or(false);
    if (mid || (!left.is_empty() && !right.is_empty())) && !starts_at_a {
        let bend = bend_from(pts, bf);
        match out.last_mut() {
            Some(l) if (l.bar.v - af).abs() < EPS && l.value.v == vb => l.bend = bend,
            _ => out.push(pt(af, vb, bend)),
        }
    }
    out.extend(right);
    if out.is_empty() {
        out.push(pt(af, vb, Bend::Line));
    }
    out
}

/// A lane's points after `k` bars are put in before bar a: the lane holds its value at bar a
/// through the new bars.
fn lane_insert(pts: &[AutoPoint], a: i64, k: i64) -> Vec<AutoPoint> {
    let af = a as f64;
    let left: Vec<AutoPoint> = pts.iter().filter(|p| p.bar.v < af).copied().collect();
    let right: Vec<AutoPoint> = pts.iter().filter(|p| p.bar.v >= af).map(|p| AutoPoint { bar: shifted(p.bar, k), ..*p }).collect();
    let mut out = left.clone();
    if !left.is_empty() && !right.is_empty() {
        let va = value_at(pts, af);
        out.push(pt(af, va, Bend::Line));
        if (right[0].bar.v - (af + k as f64)).abs() > EPS {
            out.push(pt(af + k as f64, va, bend_from(pts, af)));
        }
    }
    out.extend(right);
    out
}

/// A clip's points in song bars, with the window's last point straight again.
fn clip_points(c: &AutoClip) -> Vec<AutoPoint> {
    let mut w = c.window(crate::autoclip::CUT_PIECES);
    if let Some(l) = w.last_mut() {
        l.bend = Bend::Line;
    }
    w
}

/// An automation clip after bars a .. b-1 go: cut at the edges, as a lane is; None when it's all
/// in them.
fn clip_delete(c: AutoClip, a: i64, b: i64) -> Option<AutoClip> {
    let (af, bf, k) = (a as f64, b as f64, (b - a) as f64);
    let (s, e) = (c.start.v, c.end());
    if e <= af {
        return Some(c);
    }
    if s >= bf {
        return Some(AutoClip { start: Num::f(crate::autoclip::round_bar(s - k)), ..c });
    }
    let (s2, e2) = (s.min(af), if e <= bf { af } else { e - k });
    if e2 <= s2 {
        return None;
    }
    Some(c.with_window(s2, e2, &lane_delete(&clip_points(&c), a, b)))
}

/// An automation clip after `k` bars are put in before bar a: it moves, or holds through them.
fn clip_insert(c: &mut AutoClip, a: i64, k: i64) {
    let af = a as f64;
    let (s, e) = (c.start.v, c.end());
    if s >= af {
        c.start = Num::f(crate::autoclip::round_bar(s + k as f64));
    } else if e > af {
        *c = c.with_window(s, e + k as f64, &lane_insert(&clip_points(c), a, k));
    }
}

/// The tempo bar `bar` plays at, and the signature it has.
fn tempo_at(song: &Song, bar: i64) -> Num {
    song.tempos.iter().rev().find(|t| t.bar <= bar).map(|t| t.bpm).unwrap_or_else(|| song.info.bpm.unwrap_or(Num::f(song.tempo())))
}
fn sig_at(song: &Song, bar: i64) -> (i64, i64) {
    song.sigs.iter().rev().find(|t| t.bar <= bar).map(|t| (t.num, t.den)).unwrap_or((4, 4))
}

/// Bar `x` of a section edge after bars a .. b-1 go: a start in the range moves to a, an end in
/// the range to a - 1.
fn cut_bar(x: i64, a: i64, b: i64, end: bool) -> i64 {
    if x < a {
        x
    } else if x >= b {
        x - (b - a)
    } else if end {
        a - 1
    } else {
        a
    }
}

/// The tempo changes after bars a .. b-1 are taken out. The bars from bar b on keep their tempo:
/// bar a takes the tempo bar b had. A ramp keeps its start and end BPM and spans fewer bars:
///
/// - cut inside a ramp, or across its start: what is left of it ramps from its start BPM to its
///   end BPM; a ramp that started in the cut starts at bar a;
/// - cut across its end: it ends at bar a and reaches the tempo that plays after the cut (its own
///   end BPM unless another change was in the cut). When the cut runs to the end of the song, it
///   ends on the last bar at its end BPM instead (it goes when only its first bar is left);
/// - the whole ramp in the cut: it goes, and the change after it plays as before.
fn tempos_after_delete(song: &Song, a: i64, b: i64) -> Vec<TempoMark> {
    let k = b - a;
    let bars = song.info.bars;
    let tb = tempo_at(song, b);
    let song_bpm = song.info.bpm.unwrap_or(Num::f(song.tempo()));
    let mut out: Vec<TempoMark> = song.tempos.iter().filter(|m| m.bar < a).copied().collect();
    let right: Vec<TempoMark> = song.tempos.iter().filter(|m| m.bar > b).map(|m| TempoMark { bar: m.bar - k, ..*m }).collect();
    if a == 1 {
        // bar 1 plays at the song BPM (set by the caller); a ramp that started in the cut runs
        // from bar 1
        out.extend(right);
        return out;
    }
    let before = out.last().map(|m| m.bpm).unwrap_or(song_bpm);
    // a ramp that starts before the cut and ends in it (or on bar b)
    let cut_end = ramps(song).into_iter().find(|&(x, y)| x < a && y >= a && y <= b);
    if b > bars {
        // nothing after the cut: a ramp cut at its end ends on the last bar
        if let Some((x, y)) = cut_end {
            let end = song.tempos.iter().find(|m| m.bar == y).unwrap();
            if a - 1 > x {
                out.push(TempoMark { bar: a - 1, bpm: end.bpm, ramp: true });
            }
        }
        return out;
    }
    // the first change after the cut ramps from a bar in the cut (or bar b): it starts at bar a
    let starts_in_cut = right.first().map(|m| m.ramp && song.tempos.iter().rev().find(|t| t.bar < m.bar + k).map(|t| t.bar).unwrap_or(1) >= a).unwrap_or(false);
    if before != tb || starts_in_cut {
        out.push(TempoMark { bar: a, bpm: tb, ramp: cut_end.is_some() && before != tb });
    }
    out.extend(right);
    out
}

/// The tempo ramps of a song as (start bar, end bar): each runs from the previous change's bar
/// (bar 1 for the first) to its own.
fn ramps(song: &Song) -> Vec<(i64, i64)> {
    let mut out = vec![];
    let mut from = 1;
    for t in &song.tempos {
        if t.ramp {
            out.push((from, t.bar));
        }
        from = t.bar;
    }
    out
}

fn time_delete(s: &mut Session, a: i64, b: i64) -> CR<Vec<String>> {
    let k = b - a;
    let bars = s.need()?.info.bars;
    if a == 1 && b == bars + 1 {
        return bad("time delete: that is the whole song; a song keeps at least one bar");
    }
    split_at(s, a)?;
    split_at(s, b)?;
    let song = s.need_mut()?;
    let t = song.timing();
    let (pa, pb) = (t.beat_at(a as f64), t.beat_at(b as f64));
    // the tempo and signature from bar b on, kept from bar a on
    let (tb, sb) = (tempo_at(song, b), sig_at(song, b));
    let before = song.clips.len();
    song.clips.retain(|c| !(starts_from(&t, c, pa) && !starts_from(&t, c, pb)));
    let gone = before - song.clips.len();
    for c in &mut song.clips {
        if starts_from(&t, c, pb) {
            c.bars = [c.bars[0] - k, c.bars[1] - k];
        }
    }
    // pattern placements: one that overlaps the range is cut, so it is plain clips now
    for p in &mut song.patterns {
        let n = p.bars;
        p.placed = p.placed.iter().filter(|&&x| x + n <= a || x >= b).map(|&x| if x >= b { x - k } else { x }).collect();
    }
    for l in &mut song.automation {
        if l.lfo.is_none() && !l.points.is_empty() {
            l.points = lane_delete(&l.points, a, b);
        }
    }
    song.automation_clips = std::mem::take(&mut song.automation_clips).into_iter().filter_map(|c| clip_delete(c, a, b)).collect();
    // tempo changes and signatures
    let tempos = tempos_after_delete(song, a, b);
    let mut sigs: Vec<SigMark> = song.sigs.iter().filter(|m| m.bar < a || m.bar >= b).map(|m| SigMark { bar: if m.bar >= b { m.bar - k } else { m.bar }, ..*m }).collect();
    if a == 1 && song.info.bpm.is_some() && song.info.bpm != Some(tb) {
        // bar 1 plays at the song BPM: it takes bar b's tempo
        song.info.bpm = Some(tb);
    }
    let sig_before = sigs.iter().rev().find(|m| m.bar < a).map(|m| (m.num, m.den)).unwrap_or((4, 4));
    sigs.retain(|m| m.bar != a);
    if sig_before != sb && b <= bars {
        sigs.push(SigMark { bar: a, num: sb.0, den: sb.1 });
    }
    sigs.sort_by_key(|m| m.bar);
    song.tempos = tempos;
    song.sigs = sigs;
    song.markers = std::mem::take(&mut song.markers)
        .into_iter()
        .filter(|m| m.bar < a || m.bar >= b)
        .map(|mut m| {
            if m.bar >= b {
                m.bar -= k;
            }
            m
        })
        .collect();
    let mut secs = vec![];
    for sec in std::mem::take(&mut song.info.sections) {
        let (x, y) = (cut_bar(sec.bars[0], a, b, false), cut_bar(sec.bars[1], a, b, true));
        if y >= x {
            secs.push(crate::song::Section { bars: [x, y], ..sec });
        }
    }
    song.info.sections = secs;
    song.info.bars -= k;
    song.validate()?;
    Ok(vec![format!("deleted bars {a}-{} ({k} bar{}, {gone} clip{}); the song has {} bars", b - 1, pl(k), pl(gone as i64), song.info.bars)])
}

fn time_insert(s: &mut Session, a: i64, k: i64) -> CR<Vec<String>> {
    split_at(s, a)?;
    let song = s.need_mut()?;
    let t = song.timing();
    let pa = t.beat_at(a as f64);
    for c in &mut song.clips {
        if starts_from(&t, c, pa) {
            c.bars = [c.bars[0] + k, c.bars[1] + k];
        }
    }
    for p in &mut song.patterns {
        let n = p.bars;
        p.placed = p.placed.iter().filter(|&&x| x >= a || x + n <= a).map(|&x| if x >= a { x + k } else { x }).collect();
    }
    for l in &mut song.automation {
        if l.lfo.is_none() && !l.points.is_empty() {
            l.points = lane_insert(&l.points, a, k);
        }
    }
    for c in &mut song.automation_clips {
        clip_insert(c, a, k);
    }
    // a ramp with bar a inside it (after its first bar, up to its end) stretches over the new
    // bars: its end moves right and its start stays. One that runs from bar 1 keeps its start
    // when the bars go in before bar 1: bar 1 + k takes the song BPM.
    let first_ramps_from_1 = a == 1 && song.tempos.first().map(|m| m.ramp).unwrap_or(false);
    for m in &mut song.tempos {
        if m.bar >= a {
            m.bar += k;
        }
    }
    if first_ramps_from_1 {
        let bpm = song.info.bpm.unwrap_or(Num::f(song.tempo()));
        song.tempos.insert(0, TempoMark { bar: 1 + k, bpm, ramp: false });
    }
    for m in &mut song.sigs {
        if m.bar >= a {
            m.bar += k;
        }
    }
    for m in &mut song.markers {
        if m.bar >= a {
            m.bar += k;
        }
    }
    for sec in &mut song.info.sections {
        for x in &mut sec.bars {
            if *x >= a {
                *x += k;
            }
        }
    }
    song.info.bars += k;
    song.validate()?;
    Ok(vec![format!("put {k} empty bar{} in at bar {a}; the song has {} bars", pl(k), song.info.bars)])
}

/// The clips in a range (each cut at the edges) as JSON: `{"len": beats, "clips": [{"at": beats
/// from bar a, "beats": length, "clip": {...}}]}`.
fn clips_json(song: &Song, a: i64, b: i64) -> String {
    let t = song.timing();
    let (pa, pb) = (t.beat_at(a as f64), t.beat_at(b as f64));
    let mut list = vec![];
    for c in &song.clips {
        let p = clip_start(&t, c);
        if p >= pa - EPS && p < pb - EPS {
            let mut d = IndexMap::new();
            for k in CLIP_FIELDS {
                d.insert(k.to_string(), c.field(k));
            }
            if c.is_pattern() {
                d.insert("pattern".to_string(), c.field("pattern"));
                d.insert("pattern_start".to_string(), c.field("pattern_start"));
            }
            let mut one = IndexMap::new();
            one.insert("at".to_string(), py::PyVal::Float(py::round(p - pa, 6)));
            one.insert("beats".to_string(), py::PyVal::Float(py::round(clip_len(&t, c), 6)));
            one.insert("clip".to_string(), py::PyVal::Dict(d));
            list.push(py::PyVal::Dict(one));
        }
    }
    let mut top = IndexMap::new();
    top.insert("len".to_string(), py::PyVal::Float(py::round(pb - pa, 6)));
    top.insert("clips".to_string(), py::PyVal::List(list));
    py::PyVal::Dict(top).json(false)
}

pub(super) fn c_time(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    s.need()?;
    let Some(sub) = a.first().map(|w| py::lower(w)) else {
        return bad("use: time delete <bar> to <bar>, time insert <bar> bars=<n>, time split|clear|clips <bar> to <bar>");
    };
    let rest = &a[1..];
    match sub.as_str() {
        "delete" => {
            let (x, y) = range(s, rest, "delete")?;
            time_delete(s, x, y)
        }
        "insert" => {
            let x = split_args(rest, &[], Some(&["bars"]))?;
            let [at] = &x.pos[..] else { return bad("use: time insert <bar> bars=<n>") };
            let at = bar_no(at, "time insert")?;
            let Some(n) = x.kv.get("bars") else { return bad("time insert: say how many bars: bars=<n>") };
            let n = match n.parse::<i64>() {
                Ok(n) if n >= 1 => n,
                _ => return bad(format!("time insert: bars='{n}' is not a whole number of bars (1, 2, 3 ...)")),
            };
            let bars = s.need()?.info.bars;
            if at > bars + 1 {
                return bad(format!("time insert: the song has {bars} bars; insert at bar {} at the latest", bars + 1));
            }
            time_insert(s, at, n)
        }
        "split" => {
            let (x, y) = range(s, rest, "split")?;
            let n0 = s.need()?.clips.len();
            split_at(s, x)?;
            split_at(s, y)?;
            let n = s.need()?.clips.len() - n0;
            Ok(vec![format!("split {n} clip{} at bars {x} and {y}", pl(n as i64))])
        }
        "clear" => {
            let (x, y) = range(s, rest, "clear")?;
            split_at(s, x)?;
            split_at(s, y)?;
            let song = s.need_mut()?;
            let t = song.timing();
            let (pa, pb) = (t.beat_at(x as f64), t.beat_at(y as f64));
            let n0 = song.clips.len();
            song.clips.retain(|c| !(starts_from(&t, c, pa) && !starts_from(&t, c, pb)));
            let n = n0 - song.clips.len();
            for p in &mut song.patterns {
                let len = p.bars;
                p.placed.retain(|&at| at + len <= x || at >= y);
            }
            song.validate()?;
            Ok(vec![format!("took {n} clip{} out of bars {x}-{}", pl(n as i64), y - 1)])
        }
        "clips" => {
            let (x, y) = range(s, rest, "clips")?;
            // cut on a copy: the song stays as it is
            let keep = s.need()?.clone();
            let r = split_at(s, x).and_then(|_| split_at(s, y));
            let cut = s.need()?.clone();
            *s.need_mut()? = keep;
            r?;
            Ok(vec![clips_json(&cut, x, y)])
        }
        _ => bad(format!("time: no '{sub}'; use delete, insert, split, clear or clips")),
    }
}

fn pl(n: i64) -> &'static str {
    if n != 1 {
        "s"
    } else {
        ""
    }
}

/// The song as a loop of bars `first..=last` plays it, for `export ... loop`: patterns written
/// out as clips, every clip cut at both edges, and only the clips inside the bars kept. The
/// session's song stays as it is. The export command and the app's export use it.
pub fn loop_song(s: &mut Session, first: i64, last: i64) -> CR<crate::song::Song> {
    let bars = s.need()?.info.bars;
    if !(1 <= first && first <= last && last <= bars) {
        return bad(format!("bars {first}-{last}: the song has bars 1-{bars}"));
    }
    let keep = s.need()?.clone();
    let r = (|| -> CR<crate::song::Song> {
        let flat = crate::pattern::flat(s.need()?).map_err(CmdError::Bad)?.into_owned();
        *s.need_mut()? = flat;
        if first > 1 {
            split_at(s, first)?;
        }
        if last < bars {
            split_at(s, last + 1)?;
        }
        let song = s.need_mut()?;
        let t = song.timing();
        let (pa, pb) = (t.beat_at(first as f64), t.beat_at((last + 1) as f64));
        song.clips.retain(|c| starts_from(&t, c, pa) && !starts_from(&t, c, pb));
        Ok(song.clone())
    })();
    *s.need_mut()? = keep;
    r
}
