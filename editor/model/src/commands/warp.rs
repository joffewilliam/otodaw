//! `clip warp <track> <bar[:beat]> ...`: an audio clip following the song's tempo and its warp
//! markers (docs/model.md "Clip warp"). Every form is one change. `clip set ... transpose=` is
//! the clip's pitch shift, length kept.

use super::cmds::{beat_pos, clip_start, point};
use super::*;
use crate::edit::{time, Time};
use crate::song::{Clip, Num, WarpMarker, CLIP_PITCH_RANGE, WARP_BPM_RANGE};
use crate::timing::Timing;
use crate::warp::WarpMap;

const USAGE: &str = "clip warp <track> <bar[:beat]> [clip=<index>] [on [bpm=<n>] | off | bpm <n> | add <time> <beat> | move <n> <beat> [sample=<time>] | remove <n> | clear | detect [<dB>] [snap=<note>]]";

/// The default rise in dB a block must make to count as a transient (`chop onsets`).
const DETECT_DB: &str = "9";

/// The audio clip that starts at bar[:beat] on the track.
fn find(song: &Song, track: &str, where_: &str, pick: Option<&str>) -> CR<usize> {
    song.track(track)?;
    let tm = song.timing();
    let (bar, beat) = point(where_, "where", &tm)?;
    let has_beat = where_.contains(':');
    let mut on: Vec<usize> = song.clips_on(track).into_iter().filter(|(_, c)| c.bars[0] == bar && (!has_beat || (c.beat.v - beat).abs() < 1e-6)).map(|(i, _)| i).collect();
    if let Some(p) = pick {
        let k = num(p, "clip", &[], None, None)? as usize;
        on.retain(|i| *i == k);
        if on.is_empty() {
            return bad(format!("clip [{k}] is not a {track} clip at {where_} (clip {track} lists them)"));
        }
    }
    match on.len() {
        0 => bad(format!("no {track} clip starts at {where_}")),
        1 if song.clips[on[0]].is_note() => bad("warp is for audio clips; this is a note clip"),
        1 => Ok(on[0]),
        n => bad(format!("{n} {track} clips start there; give bar:beat or clip=<index>")),
    }
}

/// A marker's place: beats after the sample's first frame (`12.5`), or a place in the song
/// (`9:3`) -> that beat of this clip's map.
fn beat_of(text: &str, tm: &Timing, c: &Clip) -> CR<f64> {
    if text.contains(':') {
        let (bar, beat) = point(text, "beat", tm)?;
        let first = WarpMap::of(c).beat_at(c.start.v);
        return Ok(py::round(first + beat_pos(tm, bar, beat) - clip_start(tm, c), 6));
    }
    Ok(py::round(num(text, "beat", &["b"], None, None)?, 6))
}

/// Seconds into the sample: 1.25s, 200ms, or beats at the clip's warp tempo (2b).
fn sample_of(text: &str, c: &Clip) -> CR<f64> {
    match time(text) {
        Ok(Time::S(v)) => Ok(py::round(v, 6)),
        Ok(Time::B(v)) => Ok(py::round(v * 60.0 / c.warp_bpm.v, 6)),
        Ok(Time::End) => bad("a warp marker can't sit at the end; give seconds"),
        Err(e) => bad(e),
    }
}

fn marker_text(m: &WarpMarker) -> String {
    format!("{} s on beat {}", py::g(m.sample.v), py::g(m.beat.v))
}

fn status(c: &Clip) -> String {
    let n = c.warp_markers.len();
    let what = if c.warp { format!("warp on at {} bpm", py::g(c.warp_bpm.v)) } else { "warp off".to_string() };
    format!("{what}, {n} marker{}", if n == 1 { "" } else { "s" })
}

/// A marker number from the list (1-based) -> its index.
fn index(t: &str, c: &Clip) -> CR<usize> {
    match t.parse::<usize>() {
        Ok(i) if (1..=c.warp_markers.len()).contains(&i) => Ok(i - 1),
        _ => bad(format!("marker '{t}': the clip has {} (clip warp lists them)", c.warp_markers.len())),
    }
}

/// `1/16`, `1/8T` or `0.5b` -> beats.
fn snap_of(t: &str) -> CR<f64> {
    if let Some(v) = t.strip_suffix('b') {
        return num(v, "snap", &[], Some(1e-3), None);
    }
    let (tri, body) = match t.strip_suffix('T') {
        Some(b) => (2.0 / 3.0, b),
        None => (1.0, t),
    };
    let Some(d) = body.strip_prefix("1/").and_then(|d| d.parse::<f64>().ok()).filter(|d| *d > 0.0) else {
        return bad(format!("snap '{t}': write a note value (1/16, 1/8T) or beats (0.5b)"));
    };
    Ok(4.0 / d * tri)
}

/// The sample's transients as seconds into what the clip plays (a slice counts from its start).
fn transients(s: &Session, c: &Clip, db: &str) -> CR<(Vec<f64>, f64)> {
    let (base, slice) = match c.sample.split_once('.') {
        Some((b, i)) => (b.to_string(), i.parse::<usize>().ok()),
        None => (c.sample.clone(), None),
    };
    let mut edits = s.need()?.sample(&base)?.edits.clone();
    if let Some(p) = edits.iter().rposition(|e| e.starts_with("chop")) {
        edits.remove(p);
    }
    edits.push(format!("chop onsets {db}"));
    let found = super::slice::probe(s, &base, edits)?;
    let sr = found.sr as f64;
    let mut range = (0usize, found.frames);
    if let Some(i) = slice {
        let whole = {
            let song = s.need()?;
            s.renderer()?;
            let be = s.backends.clone();
            let mut be = be.borrow_mut();
            be.samples.build(song, &base)?
        };
        match whole.slices.get(i) {
            Some(x) => range = *x,
            None => return bad(format!("{} has no slice {i}", base)),
        }
    }
    let mut at: Vec<f64> = found.slices.iter().map(|x| x.0).filter(|f| (range.0..range.1).contains(f)).map(|f| (f - range.0) as f64 / sr).collect();
    let len = (range.1 - range.0) as f64 / sr;
    if c.reverse {
        at = at.iter().rev().map(|t| len - t).collect();
    }
    Ok((at, len))
}

pub(super) fn clip_warp(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let x = split_args(a, &[], Some(&["clip", "bpm", "sample", "snap"]))?;
    let pos = &x.pos;
    if pos.len() < 2 {
        return bad(USAGE);
    }
    let (track, where_) = (pos[0].clone(), pos[1].clone());
    let song = s.need()?;
    let idx = find(song, &track, &where_, x.kv.get("clip").map(|v| v.as_str()))?;
    let c = song.clips[idx].clone();
    let tm = song.timing();
    let word = pos.get(2).map(|w| w.as_str()).unwrap_or("");
    let rest: Vec<&str> = pos[pos.len().min(3)..].iter().map(|w| w.as_str()).collect();
    let need_warp = |c: &Clip| -> CR<()> {
        if c.warp_bpm.v == 0.0 {
            return bad(format!("the clip has never been warped: clip warp {track} {where_} on"));
        }
        Ok(())
    };
    let mut n = c.clone();
    let mut lines: Vec<String> = vec![];
    match (word, rest.as_slice()) {
        ("", []) => {
            let mut out = vec![format!("clip [{idx}] on {track}: {}", status(&c))];
            out.extend(c.warp_markers.iter().enumerate().map(|(i, m)| format!("  {}: {}", i + 1, marker_text(m))));
            return Ok(out);
        }
        ("on", []) => {
            // what the clip plays now stays as it is at the tempo where it starts
            let f = 2f64.powf(c.pitch.v / 12.0);
            let here = s.need()?.clip_bpm(&tm, &c);
            if !c.warp {
                n.warp = true;
                if c.stretch.v != 1.0 || c.pitch.v != 0.0 || c.warp_bpm.v == 0.0 {
                    n.warp_bpm = Num::f(py::round(here * c.stretch.v / f, 6));
                }
                n.start = Num::f(py::round(c.start.v * f / c.stretch.v, 9));
                n.transpose = Num::f(py::round((c.transpose.v + c.pitch.v).clamp(CLIP_PITCH_RANGE.0, CLIP_PITCH_RANGE.1), 6));
                n.stretch = Num::f(1.0);
                n.pitch = Num::f(0.0);
            }
            if let Some(b) = x.kv.get("bpm") {
                n.warp_bpm = Num::f(num(b, "bpm", &[], Some(WARP_BPM_RANGE.0), Some(WARP_BPM_RANGE.1))?);
            }
        }
        ("off", []) => n.warp = false,
        ("bpm", [b]) => {
            n.warp_bpm = Num::f(num(b, "bpm", &[], Some(WARP_BPM_RANGE.0), Some(WARP_BPM_RANGE.1))?);
            if !c.warp {
                return bad(format!("warp is off: clip warp {track} {where_} on bpm={b}"));
            }
        }
        ("add", [t, b]) => {
            need_warp(&c)?;
            let m = WarpMarker { sample: Num::f(sample_of(t, &c)?), beat: Num::f(beat_of(b, &tm, &c)?) };
            if c.warp_markers.iter().any(|o| o.sample.v == m.sample.v) {
                return bad(format!("there is already a marker at {} s", py::g(m.sample.v)));
            }
            let k = n.warp_markers.partition_point(|o| o.sample.v < m.sample.v);
            n.warp_markers.insert(k, m);
            lines.push(format!("  {}: {}", k + 1, marker_text(&m)));
        }
        ("move", [i, b]) => {
            need_warp(&c)?;
            let k = index(i, &c)?;
            n.warp_markers[k].beat = Num::f(beat_of(b, &tm, &c)?);
            if let Some(t) = x.kv.get("sample") {
                n.warp_markers[k].sample = Num::f(sample_of(t, &c)?);
            }
            lines.push(format!("  {}: {}", k + 1, marker_text(&n.warp_markers[k])));
        }
        ("remove", [i]) => {
            let k = index(i, &c)?;
            n.warp_markers.remove(k);
        }
        ("clear", []) => n.warp_markers.clear(),
        ("detect", r) if r.len() <= 1 => {
            need_warp(&c)?;
            let db = r.first().copied().unwrap_or(DETECT_DB);
            num(db, "dB", &["dB"], Some(0.0), None)?;
            let snap = x.kv.get("snap").map(|v| snap_of(v)).transpose()?;
            let (at, _) = transients(s, &c, db)?;
            let map = WarpMap::of(&c);
            n.warp_markers.clear();
            for t in at.into_iter().filter(|t| *t > 1e-3) {
                let mut beat = map.beat_at(t);
                if let Some(g) = snap {
                    beat = (beat / g).round() * g;
                }
                let sample = py::round(t, 6);
                let beat = py::round(beat, 6);
                if beat <= n.warp_markers.last().map(|m| m.beat.v).unwrap_or(0.0) {
                    continue;
                }
                n.warp_markers.push(WarpMarker { sample: Num::f(sample), beat: Num::f(beat) });
            }
        }
        _ => return bad(USAGE),
    }
    s.need_mut()?.set_clip(idx, |cl| *cl = n)?;
    let mut out = vec![format!("clip [{idx}] on {track}: {}", status(&s.need()?.clips[idx]))];
    out.extend(lines);
    Ok(out)
}

/// `0.5:2,1.25:4` -> warp markers, for `warp_markers=`.
pub(super) fn markers_of(text: &str) -> CR<Vec<WarpMarker>> {
    let mut out = vec![];
    for p in text.split(',').filter(|p| !p.is_empty()) {
        let Some((a, b)) = p.split_once(':') else { return bad(format!("warp_markers '{p}': write <sample seconds>:<beat>,...")) };
        out.push(WarpMarker { sample: Num::f(num(a, "marker seconds", &["s"], None, None)?), beat: Num::f(num(b, "marker beat", &["b"], None, None)?) });
    }
    Ok(out)
}
