//! What a command changed in the song, in plain words, and the log of those changes
//! (port of tools/music/daw/changes.py). `reports/daw/<song>/changes.jsonl` holds one JSON object
//! per line, written the way Python's `json.dumps` writes it.

use crate::py::{self, PyVal};
use crate::song::{Clip, Num, Song, CLIP_FIELDS};
use indexmap::IndexMap;
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub subject: String,
    pub detail: String,
    pub text: String,
    pub touched: Vec<String>,
}

fn ch(subject: impl Into<String>, detail: impl Into<String>, text: impl Into<String>, touched: Vec<String>) -> Change {
    Change { subject: subject.into(), detail: detail.into(), text: text.into(), touched }
}

/// changes._g for any clip field.
fn gv(v: &PyVal) -> String {
    match v {
        PyVal::Float(f) => py::g(*f),
        o => o.str(),
    }
}

fn bars_text(bars: &[i64]) -> String {
    let lo = *bars.iter().min().unwrap();
    let hi = *bars.iter().max().unwrap();
    if lo == hi {
        format!("bar {lo}")
    } else {
        format!("bars {lo}-{hi}")
    }
}

fn clip_pos(c: &Clip) -> f64 {
    (c.bars[0] - 1) as f64 * 4.0 + (c.beat.v - 1.0)
}

/// A clip without its place (for 'moved' checks).
fn clip_key(c: &Clip) -> Vec<(String, String)> {
    let mut d: Vec<(String, String)> = CLIP_FIELDS
        .iter()
        .filter(|k| !["bars", "beat", "beats", "track"].contains(k))
        .map(|k| (k.to_string(), c.field(k).json(false)))
        .collect();
    let len = match c.beats {
        Some(b) => b,
        None => Num::f((c.bars[1] - c.bars[0] + 1) as f64 * 4.0 - (c.beat.v - 1.0)),
    };
    d.push(("len".into(), len.json()));
    if c.stretch.v != 1.0 {
        d.push(("stretch".into(), c.stretch.json()));
    }
    if c.fade_curve != "linear" {
        d.push(("fade_curve".into(), c.field("fade_curve").json(false)));
    }
    for k in ["pan", "pitch", "transpose", "filter_hz", "filter_q", "warp", "warp_bpm", "warp_markers", "pattern", "pattern_start", "bend_loop", "controllers"] {
        if c.field(k) != Clip::default_of(k) {
            d.push((k.into(), c.field(k).json(false)));
        }
    }
    if c.take > 0 {
        d.push(("take_group".into(), c.field("take_group").json(false)));
        d.push(("take".into(), c.field("take").json(false)));
    }
    for k in ["name", "color"] {
        if c.field(k) != Clip::default_of(k) {
            d.push((k.into(), c.field(k).json(false)));
        }
    }
    d.sort();
    d
}

fn clip_full(c: &Clip) -> Vec<(String, String)> {
    let mut d: Vec<(String, String)> = CLIP_FIELDS.iter().map(|k| (k.to_string(), c.field(k).json(false))).collect();
    // not in CLIP_FIELDS (Python's clip fields): only a stretched clip has it
    if c.stretch.v != 1.0 {
        d.push(("stretch".into(), c.stretch.json()));
    }
    if c.fade_curve != "linear" {
        d.push(("fade_curve".into(), c.field("fade_curve").json(false)));
    }
    for k in ["pan", "pitch", "transpose", "filter_hz", "filter_q", "warp", "warp_bpm", "warp_markers", "pattern", "pattern_start", "bend_loop", "controllers"] {
        if c.field(k) != Clip::default_of(k) {
            d.push((k.into(), c.field(k).json(false)));
        }
    }
    if c.take > 0 {
        d.push(("take_group".into(), c.field("take_group").json(false)));
        d.push(("take".into(), c.field("take").json(false)));
    }
    for k in ["name", "color"] {
        if c.field(k) != Clip::default_of(k) {
            d.push((k.into(), c.field(k).json(false)));
        }
    }
    d.sort();
    d
}

fn counter(cs: &[&Clip]) -> HashMap<Vec<(String, String)>, i64> {
    let mut m = HashMap::new();
    for c in cs {
        *m.entry(clip_full(c)).or_insert(0) += 1;
    }
    m
}

fn clip_changes(track: &str, old: &[&Clip], new: &[&Clip]) -> Vec<Change> {
    let oc = counter(old);
    let nc = counter(new);
    let sub = |a: &HashMap<Vec<(String, String)>, i64>, b: &HashMap<Vec<(String, String)>, i64>| -> HashMap<Vec<(String, String)>, i64> {
        a.iter().filter_map(|(k, v)| {
            let d = v - b.get(k).copied().unwrap_or(0);
            if d > 0 { Some((k.clone(), d)) } else { None }
        }).collect()
    };
    let gone_k = sub(&oc, &nc);
    let came_k = sub(&nc, &oc);
    if gone_k.is_empty() && came_k.is_empty() {
        return vec![];
    }
    let take = |clips: &[&Clip], mut left: HashMap<Vec<(String, String)>, i64>| -> Vec<Clip> {
        let mut out = vec![];
        for c in clips {
            let k = clip_full(c);
            if let Some(n) = left.get_mut(&k) {
                if *n > 0 {
                    *n -= 1;
                    out.push((*c).clone());
                }
            }
        }
        out
    };
    let gone = take(old, gone_k);
    let came = take(new, came_k);
    let touched = vec![format!("track:{track}")];
    let subj = format!("{track} clips");
    let n_clips = |n: usize| format!("{} {} clip{}", n, track, if n != 1 { "s" } else { "" });
    if !gone.is_empty() && gone.len() == came.len() {
        let mut g = gone.clone();
        g.sort_by(|a, b| clip_pos(a).partial_cmp(&clip_pos(b)).unwrap());
        let mut c2 = came.clone();
        c2.sort_by(|a, b| clip_pos(a).partial_cmp(&clip_pos(b)).unwrap());
        let d = clip_pos(&c2[0]) - clip_pos(&g[0]);
        if g.iter().zip(&c2).all(|(a, b)| clip_key(a) == clip_key(b) && (clip_pos(b) - clip_pos(a) - d).abs() < 1e-6) {
            let spans: Vec<i64> = came.iter().flat_map(|c| c.bars).collect();
            let wh = bars_text(&spans);
            let one = if came.len() == 1 { "clip".to_string() } else { format!("{} clips", came.len()) };
            return vec![ch(subj, format!("moved to {wh}"), format!("{track} {one} now {wh}"), touched)];
        }
        if gone.len() == 1 {
            let (a, b) = (&gone[0], &came[0]);
            let mut bits = vec![];
            for k in [
                "swing", "accent", "key", "sample", "beats", "gain_db", "start", "loop", "fade_in_ms", "fade_out_ms", "reverse", "notes", "octave", "glide_ms",
                "velocity", "release_ms", "bars", "beat", "mute", "stretch", "fade_curve", "pan", "pitch", "transpose", "filter_hz", "filter_q", "warp", "warp_bpm", "warp_markers", "take_group", "take", "pattern", "pattern_start", "name", "color",
            ] {
                let (va, vb) = (a.field(k), b.field(k));
                if va != vb && k == "mute" {
                    bits.push(if b.mute { "muted" } else { "unmuted" }.to_string());
                } else if va != vb {
                    let name = match k {
                        "gain_db" => "gain",
                        "fade_in_ms" => "fade in",
                        "fade_out_ms" => "fade out",
                        "fade_curve" => "fade curve",
                        "filter_hz" => "filter",
                        "filter_q" => "filter q",
                        "take_group" => "take group",
                        "glide_ms" => "glide",
                        "release_ms" => "release",
                        "beats" => "length",
                        "warp_bpm" => "warp bpm",
                        "warp_markers" => "warp markers",
                        "pattern_start" => "pattern start",
                        o => o,
                    };
                    let s = |v: &PyVal| if !matches!(v, PyVal::None) { gv(v) } else if k == "beats" { "to bar end".to_string() } else { "none".to_string() };
                    bits.push(format!("{} {} -> {}", name, s(&va), s(&vb)));
                }
            }
            let wh = bars_text(&[a.bars[0]]);
            return vec![ch(format!("{track} clip in {wh}"), bits.join(", "), format!("{track} clip in {wh}: {}", bits.join(", ")), touched)];
        }
        let wh = bars_text(&came.iter().map(|c| c.bars[0]).collect::<Vec<_>>());
        return vec![ch(subj, format!("changed {} in {wh}", came.len()), format!("changed {} in {wh}", n_clips(came.len())), touched)];
    }
    let mut out = vec![];
    if !gone.is_empty() {
        let wh = bars_text(&gone.iter().map(|c| c.bars[0]).collect::<Vec<_>>());
        out.push(ch(subj.clone(), format!("removed {} in {wh}", gone.len()), format!("removed {} in {wh}", n_clips(gone.len())), touched.clone()));
    }
    if !came.is_empty() {
        let wh = bars_text(&came.iter().map(|c| c.bars[0]).collect::<Vec<_>>());
        out.push(ch(subj, format!("added {} in {wh}", came.len()), format!("added {} in {wh}", n_clips(came.len())), touched));
    }
    out
}

fn list_change(a: &[String], b: &[String]) -> String {
    if b.len() == a.len() + 1 && b[..a.len()] == *a {
        return format!("added {}", b.last().unwrap());
    }
    if a.len() == b.len() + 1 {
        for i in 0..a.len() {
            let mut x = a.to_vec();
            x.remove(i);
            if x == b {
                return format!("removed {}", a[i]);
            }
        }
    }
    if a.len() == b.len() {
        let diffs: Vec<usize> = (0..a.len()).filter(|&i| a[i] != b[i]).collect();
        if diffs.len() == 1 {
            let i = diffs[0];
            return format!("{}. {} -> {}", i + 1, a[i], b[i]);
        }
    }
    let j = |l: &[String]| if l.is_empty() { "none".to_string() } else { l.join(" | ") };
    format!("{} -> {}", j(a), j(b))
}

/// The changes from old to new, one per thing that changed.
pub fn diff(old: Option<&Song>, new: Option<&Song>) -> Vec<Change> {
    let (old, new) = match (old, new) {
        (None, None) => return vec![],
        (None, Some(n)) => {
            let i = &n.info;
            let bpm = match i.bpm {
                Some(b) if b.v != 0.0 => format!("{} BPM", py::g(b.v)),
                _ => "no BPM yet".to_string(),
            };
            let key = if i.key.is_empty() { "no key yet" } else { i.key.as_str() };
            return vec![ch("song", "started", format!("new song: {bpm}, {key}, {} bars", i.bars), vec!["song".into()])];
        }
        (Some(_), None) => return vec![ch("song", "file removed", "song file removed", vec!["song".into()])],
        (Some(o), Some(n)) => (o, n),
    };
    let mut out = vec![];
    let song = vec!["song".to_string()];
    let bpm_text = |b: &Option<Num>| b.map(|n| n.g_or_str()).unwrap_or_default();
    let fields: [(&str, String, String, &str); 5] = [
        ("bpm", bpm_text(&old.info.bpm), bpm_text(&new.info.bpm), " BPM"),
        ("key", old.info.key.clone(), new.info.key.clone(), ""),
        ("bars", old.info.bars.to_string(), new.info.bars.to_string(), " bars"),
        ("genre", old.info.genre.clone(), new.info.genre.clone(), ""),
        ("name", old.info.name.clone(), new.info.name.clone(), ""),
    ];
    for (k, a, b, unit) in fields {
        let differ = match k {
            "bpm" => old.info.bpm != new.info.bpm,
            _ => a != b,
        };
        if differ {
            // a value that is not set (no bpm, no key, no genre) reads "not set"
            let ta = if a.is_empty() { "not set".to_string() } else { format!("{a}{unit}") };
            let tb = if b.is_empty() { "not set".to_string() } else { format!("{b}{unit}") };
            out.push(ch(format!("song {k}"), format!("{ta} -> {tb}"), format!("song {k} {ta} -> {tb}"), song.clone()));
        }
    }
    for n in new.info.sections.iter() {
        if let Some(o) = old.info.sections.iter().find(|o| o.name == n.name).filter(|o| o.key != n.key) {
            let text = |k: &str| if k.is_empty() { "song key".to_string() } else { k.to_string() };
            let d = format!("key {} -> {}", text(&o.key), text(&n.key));
            out.push(ch(format!("section {}", n.name), d.clone(), format!("section {} {d}", n.name), vec![format!("section:{}", n.name)]));
        }
    }
    let osec: IndexMap<&str, [i64; 2]> = old.info.sections.iter().map(|s| (s.name.as_str(), s.bars)).collect();
    let nsec: IndexMap<&str, [i64; 2]> = new.info.sections.iter().map(|s| (s.name.as_str(), s.bars)).collect();
    for (n, b) in &nsec {
        let t = vec![format!("section:{n}")];
        match osec.get(n) {
            None => out.push(ch(format!("section {n}"), "added", format!("section {n} added, bars {}-{}", b[0], b[1]), t)),
            Some(o) if o != b => {
                let d = format!("bars {}-{} -> {}-{}", o[0], o[1], b[0], b[1]);
                out.push(ch(format!("section {n}"), d.clone(), format!("section {n} {d}"), t));
            }
            _ => {}
        }
    }
    for n in osec.keys() {
        if !nsec.contains_key(n) {
            out.push(ch(format!("section {n}"), "removed", format!("section {n} removed"), vec![format!("section:{n}")]));
        }
    }
    // tempo changes and time signatures, by bar
    let otempo: IndexMap<i64, String> = old.tempos.iter().map(|t| (t.bar, format!("{} BPM{}", t.bpm.g_or_str(), if t.ramp { " ramp" } else { "" }))).collect();
    let ntempo: IndexMap<i64, String> = new.tempos.iter().map(|t| (t.bar, format!("{} BPM{}", t.bpm.g_or_str(), if t.ramp { " ramp" } else { "" }))).collect();
    let osig: IndexMap<i64, String> = old.sigs.iter().map(|s| (s.bar, format!("{}/{}", s.num, s.den))).collect();
    let nsig: IndexMap<i64, String> = new.sigs.iter().map(|s| (s.bar, format!("{}/{}", s.num, s.den))).collect();
    let omark: IndexMap<i64, String> = old.markers.iter().map(|m| (m.bar, m.name.clone())).collect();
    let nmark: IndexMap<i64, String> = new.markers.iter().map(|m| (m.bar, m.name.clone())).collect();
    for (what, o, n) in [("tempo", &otempo, &ntempo), ("time signature", &osig, &nsig), ("marker", &omark, &nmark)] {
        for (bar, v) in n {
            match o.get(bar) {
                None => out.push(ch(format!("{what} at bar {bar}"), format!("added: {v}"), format!("{what} at bar {bar} added: {v}"), song.clone())),
                Some(w) if w != v => out.push(ch(format!("{what} at bar {bar}"), format!("{w} -> {v}"), format!("{what} at bar {bar} {w} -> {v}"), song.clone())),
                _ => {}
            }
        }
        for (bar, w) in o {
            if !n.contains_key(bar) {
                out.push(ch(format!("{what} at bar {bar}"), "removed", format!("{what} at bar {bar} removed ({w})"), song.clone()));
            }
        }
    }
    let tail = |s: &str| s.rsplit('/').next().unwrap().to_string();
    for (n, sd) in &new.samples {
        let t = vec![format!("sample:{n}")];
        let src = tail(&sd.from);
        let Some(o) = old.samples.get(n) else {
            let e = if sd.edits.is_empty() { String::new() } else { format!(" | {}", sd.edits.join(", ")) };
            out.push(ch(format!("sample {n}"), "added", format!("sample {n} added: {src}{e}"), t));
            continue;
        };
        if o.from != sd.from {
            let d = format!("{} -> {}", tail(&o.from), src);
            out.push(ch(format!("sample {n} source"), d.clone(), format!("sample {n} source {d}"), t.clone()));
        }
        if o.edits != sd.edits {
            let d = list_change(&o.edits, &sd.edits);
            out.push(ch(format!("sample {n} edits"), d.clone(), format!("sample {n} edits: {d}"), t));
        }
    }
    for n in old.samples.keys() {
        if !new.samples.contains_key(n) {
            out.push(ch(format!("sample {n}"), "removed", format!("sample {n} removed"), vec![format!("sample:{n}")]));
        }
    }
    for t in &new.tracks {
        let n = &t.name;
        let tt = vec![format!("track:{n}")];
        let Some(o) = old.tracks.iter().find(|x| x.name == *n) else {
            out.push(ch(format!("{} {n}", t.kind), "added", format!("{} {n} added", t.kind), tt));
            continue;
        };
        if o.volume_db != t.volume_db {
            let d = format!("{} dB -> {} dB", py::g(o.volume_db.v), py::g(t.volume_db.v));
            out.push(ch(format!("{n} volume"), d.clone(), format!("{n} volume {d}"), tt.clone()));
        }
        if o.pan != t.pan {
            let d = format!("{} -> {}", py::g(o.pan.v), py::g(t.pan.v));
            out.push(ch(format!("{n} pan"), d.clone(), format!("{n} pan {d}"), tt.clone()));
        }
        if o.mute != t.mute {
            let d = if t.mute { "muted" } else { "unmuted" };
            out.push(ch(n.clone(), d, format!("{n} {d}"), tt.clone()));
        }
        if o.job != t.job {
            let d = format!("{} -> {}", if o.job.is_empty() { "none" } else { &o.job }, if t.job.is_empty() { "none" } else { &t.job });
            out.push(ch(format!("{n} job"), d.clone(), format!("{n} job {d}"), tt.clone()));
        }
        if o.raw != t.raw {
            let d = if t.raw.is_empty() { "no longer raw on purpose".to_string() } else { format!("raw on purpose: {}", t.raw) };
            out.push(ch(n.clone(), d.clone(), format!("{n} {d}"), tt.clone()));
        }
        if o.swing != t.swing {
            let text = |s: Option<Num>| s.map_or("none".to_string(), |x| py::g(x.v));
            let d = format!("{} -> {}", text(o.swing), text(t.swing));
            out.push(ch(format!("{n} swing"), d.clone(), format!("{n} swing {d}"), tt.clone()));
        }
        if o.accent != t.accent {
            let text = |a: &[Num]| if a.is_empty() { "none".to_string() } else { a.iter().map(|x| py::g(x.v)).collect::<Vec<_>>().join(" ") };
            let d = format!("{} -> {}", text(&o.accent), text(&t.accent));
            out.push(ch(format!("{n} accent"), d.clone(), format!("{n} accent {d}"), tt.clone()));
        }
        if o.color != t.color {
            let c = |x: &str| if x.is_empty() { "default".to_string() } else { x.to_string() };
            let d = format!("{} -> {}", c(&o.color), c(&t.color));
            out.push(ch(format!("{n} color"), d.clone(), format!("{n} color {d}"), tt.clone()));
        }
        if o.group != t.group {
            let m = |g: &str| if g.is_empty() { "master".to_string() } else { g.to_string() };
            let d = format!("{} -> {}", m(&o.group), m(&t.group));
            out.push(ch(format!("{n} output"), d.clone(), format!("{n} output {d}"), tt.clone()));
        }
        let sends_eq = o.sends.len() == t.sends.len() && o.sends.iter().all(|(k, v)| t.sends.get(k) == Some(v) && o.pre_sends.contains(k) == t.pre_sends.contains(k));
        if !sends_eq {
            let mut keys: Vec<&String> = o.sends.keys().chain(t.sends.keys()).collect();
            keys.sort();
            keys.dedup();
            let mut parts = vec![];
            for r in keys {
                let (a, b) = (o.sends.get(r), t.sends.get(r));
                if a != b || o.pre_sends.contains(r) != t.pre_sends.contains(r) {
                    let s = |x: Option<&Num>, tr: &crate::song::Track| {
                        x.map(|v| format!("{} dB{}", py::g(v.v), if tr.pre_sends.contains(r) { " pre" } else { "" })).unwrap_or("off".into())
                    };
                    parts.push(format!("{r} {} -> {}", s(a, o), s(b, t)));
                }
            }
            let d = parts.join(", ");
            out.push(ch(format!("{n} sends"), d.clone(), format!("{n} sends: {d}"), tt.clone()));
        }
        let sc_eq = PyVal::Dict(o.sidechain.clone()) == PyVal::Dict(t.sidechain.clone());
        if !sc_eq {
            let from = |m: &IndexMap<String, PyVal>| m.get("from").map(|v| v.str()).unwrap_or("None".into());
            let mut d = if !o.sidechain.is_empty() {
                if t.sidechain.is_empty() { "off".to_string() } else { format!("ducked by {}", from(&t.sidechain)) }
            } else {
                format!("ducked by {}", from(&t.sidechain))
            };
            if !o.sidechain.is_empty() && !t.sidechain.is_empty() && o.sidechain.get("from") == t.sidechain.get("from") {
                d = "settings changed".into();
            }
            out.push(ch(format!("{n} sidechain"), d.clone(), format!("{n} sidechain {d}"), tt.clone()));
        }
        if o.fx != t.fx {
            let d = list_change(&o.fx, &t.fx);
            out.push(ch(format!("{n} effects"), d.clone(), format!("{n} effects: {d}"), tt.clone()));
        }
        if o.instrument != t.instrument {
            let name = |s: &crate::song::Song, k: &str| if k.is_empty() { "samples".to_string() } else { s.plugins.get(k).map(|p| p.name.clone()).unwrap_or_else(|| k.to_string()) };
            let d = format!("{} -> {}", name(old, &o.instrument), name(new, &t.instrument));
            out.push(ch(format!("{n} instrument"), d.clone(), format!("{n} instrument {d}"), tt.clone()));
        }
        // a plugin both songs have on this track: its values, state and version
        let keys: Vec<&str> = t.fx.iter().filter_map(|f| crate::song::plugin_key_of(f)).chain((!t.instrument.is_empty()).then_some(t.instrument.as_str())).collect();
        for k in keys {
            let (Some(a), Some(b)) = (old.plugins.get(k), new.plugins.get(k)) else { continue };
            if a == b {
                continue;
            }
            let mut parts = vec![];
            for q in &b.params {
                match a.param(q.id) {
                    Some(p) if p.value == q.value => {}
                    Some(p) => parts.push(format!("{} {} -> {}", q.name, py::g(p.value.v), py::g(q.value.v))),
                    None => parts.push(format!("{} {}", q.name, py::g(q.value.v))),
                }
            }
            for p in &a.params {
                if b.param(p.id).is_none() {
                    parts.push(format!("{} back to the state's value", p.name));
                }
            }
            if a.state != b.state {
                parts.push(if b.state.is_empty() { "state cleared".to_string() } else { "new state".to_string() });
            }
            if a.version != b.version {
                parts.push(format!("version {} -> {}", a.version, b.version));
            }
            let d = parts.join(", ");
            out.push(ch(format!("{n} {}", b.name), d.clone(), format!("{n} {}: {d}", b.name), tt.clone()));
        }
    }
    for o in &old.tracks {
        if !new.tracks.iter().any(|t| t.name == o.name) {
            out.push(ch(format!("{} {}", o.kind, o.name), "removed", format!("{} {} removed", o.kind, o.name), vec![format!("track:{}", o.name)]));
        }
    }
    // the order of the tracks both songs have (track move)
    let kept_old: Vec<&str> = old.tracks.iter().map(|t| t.name.as_str()).filter(|n| new.tracks.iter().any(|t| t.name == *n)).collect();
    let kept_new: Vec<&str> = new.tracks.iter().map(|t| t.name.as_str()).filter(|n| old.tracks.iter().any(|t| t.name == *n)).collect();
    if kept_old != kept_new {
        let moved: Vec<String> = kept_new.iter().enumerate().filter(|(i, n)| kept_old[*i] != **n).map(|(_, n)| format!("track:{n}")).collect();
        let d = kept_new.join(", ");
        out.push(ch("track order", d.clone(), format!("track order now {d}"), moved));
    }
    let mut names: Vec<&str> = vec![];
    for c in old.clips.iter().chain(new.clips.iter()) {
        if !names.contains(&c.track.as_str()) {
            names.push(&c.track);
        }
    }
    for n in names {
        let a: Vec<&Clip> = old.clips.iter().filter(|c| c.track == n).collect();
        let b: Vec<&Clip> = new.clips.iter().filter(|c| c.track == n).collect();
        // the same clips in the same order: clip_changes finds nothing. Debug holds every field,
        // with 3 and 3.0 apart as the field text clip_changes compares does.
        if a.len() == b.len() && a.iter().zip(&b).all(|(x, y)| x == y && format!("{x:?}") == format!("{y:?}")) {
            continue;
        }
        out.extend(clip_changes(n, &a, &b));
    }
    for p in &new.patterns {
        let tt: Vec<String> = std::iter::once(format!("pattern:{}", p.name)).chain(p.rows.iter().map(|r| r.track.as_str()).chain(p.notes.iter().map(|n| n.track.as_str())).map(|t| format!("track:{t}"))).collect();
        match old.patterns.iter().find(|o| o.name == p.name) {
            None => out.push(ch(format!("pattern {}", p.name), "added", format!("pattern {} added", p.name), tt)),
            Some(o) => {
                if o.rows != p.rows || o.bars != p.bars || o.step != p.step || o.sig != p.sig {
                    out.push(ch(format!("pattern {}", p.name), "steps changed", format!("pattern {} steps changed", p.name), tt.clone()));
                } else if o.notes != p.notes {
                    let mut all = tt.clone();
                    for n in o.notes.iter().filter(|n| !p.notes.iter().any(|x| x.track == n.track)) {
                        all.push(format!("track:{}", n.track));
                    }
                    out.push(ch(format!("pattern {}", p.name), "notes changed", format!("pattern {} notes changed", p.name), all));
                }
                if o.swing != p.swing {
                    let d = format!("{} -> {}", py::g(o.swing.v), py::g(p.swing.v));
                    out.push(ch(format!("pattern {} swing", p.name), d.clone(), format!("pattern {} swing {d}", p.name), tt.clone()));
                }
                if o.placed != p.placed {
                    let at = |v: &[i64]| if v.is_empty() { "nowhere".to_string() } else { v.iter().map(|b| b.to_string()).collect::<Vec<_>>().join(", ") };
                    let d = format!("bars {} -> {}", at(&o.placed), at(&p.placed));
                    out.push(ch(format!("pattern {} placement", p.name), d.clone(), format!("pattern {} placed {d}", p.name), tt));
                }
            }
        }
    }
    for o in &old.patterns {
        if !new.patterns.iter().any(|p| p.name == o.name) {
            out.push(ch(format!("pattern {}", o.name), "removed", format!("pattern {} removed", o.name), vec![format!("pattern:{}", o.name)]));
        }
    }
    type AKey = (String, String, String);
    let akey = |a: &crate::song::Automation| -> AKey {
        (a.track.clone(), a.param.clone(), a.fx.as_ref().map(|f| f.pyval()).unwrap_or(PyVal::None).json(false))
    };
    let pts = |a: &crate::song::Automation| -> PyVal {
        match &a.lfo {
            Some(l) => l.pyval(),
            None => PyVal::List(a.points.iter().map(|p| p.pyval()).collect()),
        }
    };
    let oa: IndexMap<AKey, PyVal> = old.automation.iter().map(|a| (akey(a), pts(a))).collect();
    let na: IndexMap<AKey, PyVal> = new.automation.iter().map(|a| (akey(a), pts(a))).collect();
    let mut ks: Vec<&AKey> = vec![];
    for k in oa.keys().chain(na.keys()) {
        if !ks.contains(&k) {
            ks.push(k);
        }
    }
    for k in ks {
        if oa.get(k) == na.get(k) {
            continue;
        }
        let d = if !oa.contains_key(k) { "added" } else if !na.contains_key(k) { "removed" } else { "changed" };
        let param = if k.1 == "volume_db" { "volume" } else { k.1.as_str() };
        out.push(ch(format!("{} {param} automation", k.0), d, format!("{} {param} automation {d}", k.0), vec![format!("track:{}", k.0)]));
    }
    // automation clips: what changed on each target
    let aclips = |list: &[crate::autoclip::AutoClip]| -> IndexMap<AKey, Vec<String>> {
        let mut m: IndexMap<AKey, Vec<String>> = IndexMap::new();
        for c in list {
            let k = (c.track.clone(), c.param.clone(), c.fx.as_ref().map(|f| f.pyval()).unwrap_or(PyVal::None).json(false));
            m.entry(k).or_default().push(format!("{c:?}"));
        }
        m
    };
    let (oc, nc) = (aclips(&old.automation_clips), aclips(&new.automation_clips));
    let mut ks: Vec<&AKey> = vec![];
    for k in oc.keys().chain(nc.keys()) {
        if !ks.contains(&k) {
            ks.push(k);
        }
    }
    for k in ks {
        if oc.get(k) == nc.get(k) {
            continue;
        }
        let d = if !oc.contains_key(k) { "added" } else if !nc.contains_key(k) { "removed" } else { "changed" };
        let param = if k.1 == "volume_db" { "volume" } else { k.1.as_str() };
        out.push(ch(format!("{} {param} automation clip", k.0), d, format!("{} {param} automation clip {d}", k.0), vec![format!("track:{}", k.0)]));
    }
    out
}

// ---------------------------------------------------------------- the log
/// One line of changes.jsonl.
#[derive(Clone, Debug)]
pub struct Row {
    pub n: i64,
    pub time: String,
    pub who: String,
    pub mark: Option<String>,
    pub command: String,
    pub changed: Vec<Change>,
}

pub fn now() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

/// reports/daw/<song>/changes.jsonl: every change with who made it, and the agents' marks.
pub struct ChangesLog {
    pub path: PathBuf,
}

impl ChangesLog {
    pub fn new(folder: &Path) -> ChangesLog {
        ChangesLog { path: folder.join("changes.jsonl") }
    }

    pub fn entries(&self) -> Vec<Row> {
        let Ok(text) = std::fs::read_to_string(&self.path) else { return vec![] };
        let mut out = vec![];
        for ln in py::splitlines(&text) {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(ln) else { continue };
            let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
            let changed = v
                .get("changed")
                .and_then(|c| c.as_array())
                .map(|a| {
                    a.iter()
                        .map(|c| {
                            let g = |k: &str| c.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
                            Change {
                                subject: g("subject"),
                                detail: g("detail"),
                                text: g("text"),
                                touched: c
                                    .get("touched")
                                    .and_then(|t| t.as_array())
                                    .map(|t| t.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
                                    .unwrap_or_default(),
                            }
                        })
                        .collect()
                })
                .unwrap_or_default();
            out.push(Row {
                n: v.get("n").and_then(|x| x.as_i64()).unwrap_or(0),
                time: s("time"),
                who: s("who"),
                mark: v.get("mark").map(|m| m.as_str().unwrap_or("").to_string()),
                command: s("command"),
                changed,
            });
        }
        out
    }

    /// The `n` of the last row `entries` would read (the last line that is JSON), without
    /// reading every row.
    fn last_n(&self) -> Option<i64> {
        let text = std::fs::read_to_string(&self.path).ok()?;
        let lines = py::splitlines(&text);
        let v = lines.iter().rev().find_map(|ln| serde_json::from_str::<serde_json::Value>(ln).ok())?;
        Some(v.get("n").and_then(|x| x.as_i64()).unwrap_or(0))
    }

    fn append(&self, fields: Vec<(&str, PyVal)>) {
        let mut d: IndexMap<String, PyVal> = IndexMap::new();
        d.insert("n".into(), PyVal::Int(self.last_n().map(|n| n + 1).unwrap_or(1)));
        d.insert("time".into(), PyVal::Str(now()));
        for (k, v) in fields {
            d.insert(k.into(), v);
        }
        if let Some(p) = self.path.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&self.path) {
            let _ = f.write_all((PyVal::Dict(d).json(false) + "\n").as_bytes());
        }
    }

    pub fn add(&self, who: &str, command: &str, items: &[Change]) {
        let changed = PyVal::List(
            items
                .iter()
                .map(|c| {
                    let mut m = IndexMap::new();
                    m.insert("subject".into(), PyVal::Str(c.subject.clone()));
                    m.insert("detail".into(), PyVal::Str(c.detail.clone()));
                    m.insert("text".into(), PyVal::Str(c.text.clone()));
                    m.insert("touched".into(), PyVal::List(c.touched.iter().map(|t| PyVal::Str(t.clone())).collect()));
                    PyVal::Dict(m)
                })
                .collect(),
        );
        self.append(vec![("who", PyVal::Str(who.into())), ("command", PyVal::Str(command.into())), ("changed", changed)]);
    }

    pub fn mark(&self, who: &str, mark: &str) {
        self.append(vec![("who", PyVal::Str(who.into())), ("mark", PyVal::Str(mark.into()))]);
    }

    /// Changes made by others than `who` after `who`'s last mark of that kind.
    pub fn since_mark(&self, who: &str, mark: &str, rows: Option<Vec<Row>>) -> Vec<Row> {
        let rows = rows.unwrap_or_else(|| self.entries());
        let mut last = 0;
        for r in &rows {
            if r.who == who && r.mark.as_deref() == Some(mark) {
                last = r.n;
            }
        }
        rows.into_iter().filter(|r| r.n > last && r.mark.is_none() && r.who != who).collect()
    }

    /// `who`'s own rows, marks included, after its last `done`: the rows of its turn so far.
    pub fn turn_rows(&self, who: &str) -> Vec<Row> {
        let rows = self.entries();
        let last = rows.iter().filter(|r| r.who == who && r.mark.as_deref() == Some("done")).map(|r| r.n).max().unwrap_or(0);
        rows.into_iter().filter(|r| r.n > last && r.who == who).collect()
    }
}
