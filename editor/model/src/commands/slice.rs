//! The `slice` command: the slice points of a song sample, for the sampler's slice editor
//! (docs/instruments.md, "Slice editor"). Rust only (tools/music/daw/parity/additions.py).
//!
//! The points are stored as a `chop at <seconds> ...` edit on the sample, so they are part of the
//! sample's edit chain and Python reads and plays them too. A slice command replaces the sample's
//! last `chop` edit in its place (or adds `chop at` at the end when there is none), so the edits
//! before it shape the audio the points refer to. Slice n starts at point n; slice 0 always starts
//! at 0. Each command is one change, so one undo step.
//!
//! - `onsets [<dB>]` finds the hits (the `chop onsets` detector) and stores them as points;
//! - `equal <n>` cuts the sample into n slices of the same length;
//! - `add <time>`, `move <n> <time>`, `remove <n>` change one point;
//! - `clear` takes the chop edit out;
//! - `set <n> [pitch=<semitones>] [gain=<dB>] [reverse|forward]` sets what slice n plays with
//!   (stored beside the edits, `slices` in the sample's table; the defaults aren't written).
//!   `add` and `remove` move the settings of the slices after them with the slices; `onsets`,
//!   `equal` and `clear` cut new slices and drop the settings.
//!
//! A change that would leave a clip or an instrument playing a slice past the last one is refused.

use super::*;
use crate::edit::{parse_edit, time, Edit, Time};
use crate::seams::BuiltSample;
use crate::song::{Num, SampleDef, SLICE_GAIN, SLICE_PITCH};

/// The shortest slice a command makes, in seconds.
const MIN_GAP_S: f64 = 0.001;
/// Most slices a sample can have.
const MAX_SLICES: usize = 128;

/// A time as stored: seconds with up to 6 decimals (a frame is about 0.00002 s), no trailing zeros.
pub(crate) fn secs_text(v: f64) -> String {
    let t = format!("{v:.6}");
    let t = t.trim_end_matches('0').trim_end_matches('.');
    if t.is_empty() || t == "-" {
        "0".into()
    } else {
        t.into()
    }
}

/// The `chop at` edit for slice starts in frames (the first is 0 and left out), or None for one slice.
pub(crate) fn chop_at_text(starts: &[usize], sr: f64) -> Option<String> {
    let pts: Vec<String> = starts.iter().filter(|&&f| f > 0).map(|&f| secs_text(f as f64 / sr)).collect();
    if pts.is_empty() {
        None
    } else {
        Some(format!("chop at {}", pts.join(" ")))
    }
}

/// Starts of `count` slices of the same length over `frames`.
pub(crate) fn equal_starts(frames: usize, count: usize) -> Vec<usize> {
    (0..count).map(|k| ((k as f64) * frames as f64 / count as f64).round() as usize).collect()
}

fn last_chop(edits: &[String]) -> Option<usize> {
    edits.iter().rposition(|e| matches!(parse_edit(e), Ok(Edit::ChopBeats(_) | Edit::ChopOnsets(_) | Edit::ChopAt(_))))
}

/// The sample built with `edits` in place of its own.
pub(super) fn probe(s: &Session, name: &str, edits: Vec<String>) -> CR<BuiltSample> {
    let mut song = s.need()?.clone();
    let from = song.sample(name)?.from.clone();
    song.set_sample(name, &from, edits)?;
    s.renderer()?;
    let be = s.backends.clone();
    let mut be = be.borrow_mut();
    Ok(be.samples.build(&song, name)?)
}

fn index(t: &str, count: usize) -> CR<usize> {
    match t.parse::<usize>() {
        Ok(i) if i < count => Ok(i),
        _ => bad(format!("slice '{t}': the sample has {count} slice{} (0-{})", if count == 1 { "" } else { "s" }, count - 1)),
    }
}

fn at_frame(t: &str, bpm: f64, sr: f64, frames: usize) -> CR<usize> {
    let secs = match time(t) {
        Ok(Time::S(v)) => v,
        Ok(Time::B(v)) => v * 60.0 / bpm,
        Ok(Time::End) => return bad("slice: a slice can't start at the end"),
        Err(e) => return bad(e),
    };
    let f = (secs * sr).round();
    if f <= 0.0 || f >= frames as f64 {
        return bad(format!("slice: {t} is outside the sample (0 to {} s)", py::f(frames as f64 / sr, 3)));
    }
    Ok(f as usize)
}

/// Clips and instruments that play a slice of `name` at or past `count`.
fn users_past(song: &Song, name: &str, count: usize) -> Vec<String> {
    let past = |n: &str| -> bool {
        match n.split_once('.') {
            Some((b, i)) if b == name => i.parse::<usize>().map(|i| i >= count).unwrap_or(false),
            _ => false,
        }
    };
    let mut out: Vec<String> = song.clips.iter().filter(|c| past(&c.sample)).map(|c| c.sample.clone()).collect();
    for p in song.plugins.values() {
        out.extend(p.samples.iter().filter(|n| past(n)).cloned());
    }
    out.sort();
    out.dedup();
    out
}

fn settings_line(sd: &SampleDef, i: i64) -> String {
    let x = sd.slice_set(i);
    format!("{}.{i}: pitch {} st, gain {} dB, {}", sd.name, x.pitch.repr(), x.gain_db.repr(), if x.reverse { "reverse" } else { "forward" })
}

fn line(name: &str, starts: &[usize], sr: f64) -> String {
    if starts.len() < 2 {
        return format!("{name}: no slices");
    }
    let at: Vec<String> = starts.iter().map(|&f| py::f(f as f64 / sr, 3)).collect();
    format!("{name}: {} slices (0-{}) at {} s", starts.len(), starts.len() - 1, at.join(", "))
}

pub(crate) fn c_slice(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let Some(name) = a.first().cloned() else {
        return bad("give a sample: slice <sample> [onsets|equal|add|move|remove|clear] ...");
    };
    if name.contains('.') {
        return bad(format!("slice: give the sample ('{}'), not a slice", name.split('.').next().unwrap()));
    }
    let song = s.need()?;
    let bpm = song.tempo();
    let sd = song.sample(&name)?.clone();
    let pos = last_chop(&sd.edits);
    let prefix: Vec<String> = sd.edits[..pos.unwrap_or(sd.edits.len())].to_vec();
    let suffix: Vec<String> = pos.map(|p| sd.edits[p + 1..].to_vec()).unwrap_or_default();
    let with = |chop: Option<String>| -> Vec<String> {
        let mut e = prefix.clone();
        e.extend(chop);
        e
    };
    // what plays now: the sample's own chop at its place
    let now = probe(s, &name, with(pos.map(|p| sd.edits[p].clone())))?;
    let (sr, frames) = (now.sr as f64, now.frames);
    let mut starts: Vec<usize> = if now.slices.is_empty() { vec![0] } else { now.slices.iter().map(|x| x.0).collect() };
    if starts[0] != 0 {
        starts.insert(0, 0);
    }
    let gap = (MIN_GAP_S * sr).round() as usize;
    let mut sets = sd.slices.clone();
    let sub = a.get(1).map(|x| x.as_str()).unwrap_or("");
    let rest = &a[2.min(a.len())..];
    match (sub, rest) {
        ("", []) => return Ok(vec![line(&name, &starts, sr)]),
        ("set", r) if !r.is_empty() => {
            let i = index(&r[0], starts.len())? as i64;
            let mut cur = sd.slice_set(i);
            if r.len() == 1 {
                return bad("slice set: give pitch=<semitones>, gain=<dB>, reverse or forward");
            }
            for w in &r[1..] {
                let num = |v: &str, what: &str, lo: f64, hi: f64| -> CR<Num> {
                    match v.parse::<f64>() {
                        Ok(x) if x.is_finite() && x >= lo && x <= hi => Ok(if x.fract() == 0.0 && !v.contains('.') { Num::i(x as i64) } else { Num::f(x) }),
                        _ => bad(format!("slice set: {what} '{v}' should be a number from {lo} to {hi}")),
                    }
                };
                match w.split_once('=') {
                    Some(("pitch", v)) => cur.pitch = num(v, "pitch", SLICE_PITCH.0, SLICE_PITCH.1)?,
                    Some(("gain", v)) => cur.gain_db = num(v, "gain", SLICE_GAIN.0, SLICE_GAIN.1)?,
                    None if w == "reverse" => cur.reverse = true,
                    None if w == "forward" => cur.reverse = false,
                    _ => return bad(format!("slice set: '{w}' is not pitch=<semitones>, gain=<dB>, reverse or forward")),
                }
            }
            sets.retain(|x| x.slice != i);
            sets.push(cur);
            let name_ = name.clone();
            s.need_mut()?.set_slice_settings(&name_, sets)?;
            return Ok(vec![settings_line(s.need()?.sample(&name_)?, i)]);
        }
        ("onsets", r) if r.len() <= 1 => {
            sets.clear();
            let db = r.first().map(|x| x.as_str()).unwrap_or("9");
            let found = probe(s, &name, with(Some(format!("chop onsets {db}"))))?;
            starts = found.slices.iter().map(|x| x.0).collect();
            if starts.first() != Some(&0) {
                starts.insert(0, 0);
            }
            starts.truncate(MAX_SLICES);
        }
        ("equal", [n]) => {
            sets.clear();
            let count = match n.parse::<usize>() {
                Ok(c) if (1..=MAX_SLICES).contains(&c) => c,
                _ => return bad(format!("slice equal: '{n}' should be a number of slices from 1 to {MAX_SLICES}")),
            };
            if frames / count <= gap {
                return bad(format!("slice equal: {count} slices would be shorter than 1 ms"));
            }
            starts = equal_starts(frames, count);
        }
        ("add", [t]) => {
            let f = at_frame(t, bpm, sr, frames)?;
            if starts.len() >= MAX_SLICES {
                return bad(format!("slice add: a sample has at most {MAX_SLICES} slices"));
            }
            if starts.iter().any(|&x| x.abs_diff(f) < gap) {
                return bad(format!("slice add: {t} is within 1 ms of a slice start"));
            }
            starts.push(f);
            starts.sort_unstable();
            let at = starts.iter().position(|&x| x == f).unwrap_or(0) as i64;
            for x in sets.iter_mut().filter(|x| x.slice >= at) {
                x.slice += 1;
            }
        }
        ("move", [i, t]) => {
            let i = index(i, starts.len())?;
            if i == 0 {
                return bad("slice move: slice 0 starts the sample and can't move");
            }
            let f = at_frame(t, bpm, sr, frames)?;
            let lo = starts[i - 1] + gap;
            let hi = starts.get(i + 1).map(|&x| x.saturating_sub(gap)).unwrap_or(frames.saturating_sub(gap));
            if f < lo || f > hi {
                return bad(format!(
                    "slice move: slice {i} stays between slice {} and {} ({} to {} s)",
                    i - 1,
                    if i + 1 < starts.len() { format!("slice {}", i + 1) } else { "the end".into() },
                    py::f(lo as f64 / sr, 3),
                    py::f(hi as f64 / sr, 3)
                ));
            }
            starts[i] = f;
        }
        ("remove", [i]) => {
            let i = index(i, starts.len())?;
            if i == 0 {
                return bad("slice remove: slice 0 starts the sample and can't be removed");
            }
            starts.remove(i);
            sets.retain(|x| x.slice != i as i64);
            for x in sets.iter_mut().filter(|x| x.slice > i as i64) {
                x.slice -= 1;
            }
        }
        ("clear", []) => {
            if pos.is_none() {
                return bad(format!("slice clear: {name} has no slices"));
            }
            starts = vec![0];
            sets.clear();
        }
        _ => {
            return bad(
                "use: slice <sample>, slice <sample> onsets [<dB>], slice <sample> equal <n>, slice <sample> add <time>, slice <sample> move <n> <time>, slice <sample> remove <n>, slice <sample> clear or slice <sample> set <n> pitch=<semitones> gain=<dB> reverse",
            )
        }
    }
    let chop = chop_at_text(&starts, sr);
    let count = if chop.is_some() { starts.len() } else { 0 };
    let users = users_past(s.need()?, &name, count);
    if !users.is_empty() {
        return bad(format!(
            "slice: {} would be past the last slice ({}); change {} first",
            users.join(", "),
            if count == 0 { "no slices".to_string() } else { format!("0-{}", count - 1) },
            if users.len() == 1 { "it" } else { "them" }
        ));
    }
    let mut edits = with(chop);
    edits.extend(suffix);
    s.need_mut()?.set_sample(&name, &sd.from, edits)?;
    s.need_mut()?.set_slice_settings(&name, sets)?;
    Ok(vec![line(&name, if count == 0 { &[0] } else { &starts }, sr)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_times() {
        assert_eq!(secs_text(0.25), "0.25");
        assert_eq!(secs_text(1.0), "1");
        assert_eq!(secs_text(12000.0 / 48000.0), "0.25");
        assert_eq!(secs_text(7777.0 / 48000.0), "0.162021");
        // every frame comes back as itself
        for f in [1usize, 47, 7777, 48001, 1_234_567] {
            let t = secs_text(f as f64 / 48000.0);
            assert_eq!((t.parse::<f64>().unwrap() * 48000.0).round() as usize, f);
        }
        assert_eq!(chop_at_text(&[0], 48000.0), None);
        assert_eq!(chop_at_text(&[0, 24000, 36000], 48000.0).unwrap(), "chop at 0.5 0.75");
        assert_eq!(equal_starts(48000, 4), vec![0, 12000, 24000, 36000]);
        assert_eq!(equal_starts(10, 3), vec![0, 3, 7]);
    }
}
