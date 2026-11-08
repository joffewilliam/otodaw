//! `resample track|group <name> <first>-<last>`: the track's or group's effects output (after its
//! effects, before its sidechain duck and fader), bars first..last, rendered by the Rust engine
//! (render.py's `Renderer._resample_track`).
//!
//! Only what feeds the target is mapped: the target, everything inside it, and the key tracks of
//! their sidechains. The target plays at unity with no duck, so its post-fader output from the
//! engine is its effects output. The render window is render.py's (4 bars of pre-roll, the tail
//! after the song's last bar); output starts at bar `first`.

use crate::mapping::{map_song, Ids, MapOptions};
use crate::render::{history_start, window};
use crate::samples::SampleSource;
use engine::render::{render, RenderOptions};
use music_model::song::{Num, Song};
use std::collections::HashSet;

/// The song with only `name` and what feeds it, `name` at unity, unducked, on the master.
pub fn feeding_song(song: &Song, name: &str) -> Result<Song, String> {
    let mut keep: HashSet<String> = HashSet::new();
    let mut todo = vec![name.to_string()];
    while let Some(n) = todo.pop() {
        if !keep.insert(n.clone()) {
            continue;
        }
        let t = song.track(&n)?;
        for c in song.children(&n) {
            todo.push(c.name.clone());
        }
        // what an effect or plugin on it keys on, and the plugin a strip plays (Rust routes only)
        for f in &t.fx {
            if let Some(k) = music_model::fx::key_of(f) {
                todo.push(k.to_string());
            }
        }
        for u in song.plugin_uses().into_iter().filter(|u| u.1 == n) {
            if let Some(p) = song.plugins.get(&u.0).filter(|p| !p.key_from.is_empty()) {
                todo.push(p.key_from.clone());
            }
        }
        if let Some(src) = t.output_source().and_then(|(p, _)| song.plugin_track(&p)) {
            todo.push(src);
        }
        // the target's own duck is not part of its effects output; a vocoder on it still hears its key
        if n == name && t.fx.iter().any(|f| crate::mapping::is_vocoder(f)) {
            if let Some(from) = t.sc_from() {
                if !t.sidechain.is_empty() {
                    todo.push(from);
                }
            }
        }
        if n != name {
            if let Some(from) = t.sc_from() {
                if !t.sidechain.is_empty() {
                    todo.push(from);
                }
            }
        }
    }
    let mut s = song.clone();
    s.tracks.retain(|t| keep.contains(&t.name));
    for t in s.tracks.iter_mut() {
        t.sends.clear();
        t.pre_sends.clear();
        if !keep.contains(&t.group) {
            t.group = String::new();
        }
        if t.name == name {
            t.volume_db = Num::f(0.0);
            t.pan = Num::f(0.0);
            t.mute = false;
            if t.fx.iter().any(|f| crate::mapping::is_vocoder(f)) && !t.sidechain.is_empty() {
                // the key stays for the vocoder, without a duck
                t.sidechain.insert("depth_db".to_string(), music_model::py::PyVal::Float(0.0));
            } else {
                t.sidechain.clear();
            }
            t.group = String::new();
        }
    }
    s.clips = music_model::pattern::flat(&s)?.clips.clone();
    s.clips.retain(|c| keep.contains(&c.track));
    s.automation.retain(|a| keep.contains(&a.track) && !(a.track == name && a.fx.is_none()));
    Ok(s)
}

/// The effects output of `name` over bars first..=last (planar stereo, from bar `first`).
pub fn render_chain_out(song: &Song, samples: &mut dyn SampleSource, name: &str, first: i64, last: i64, threads: usize) -> Result<[Vec<f32>; 2], String> {
    let s = feeding_song(song, name)?;
    let (a0, aout, a1) = window(&s, first, last);
    let mut ids = Ids::new();
    let opts = MapOptions { origin: a0, ..MapOptions::default() };
    let mapped = map_song(&s, &mut ids, samples, &opts, &|_| false)?;
    let node = *mapped.nodes.get(name).ok_or_else(|| format!("resample: no track '{name}'"))?;
    let ro = RenderOptions { start: aout, end: a1, preroll: (aout - history_start(&s, a0)) as u64, tail: 0, stems: vec![node], threads };
    let r = render(mapped.spec, &ro).map_err(|e| format!("render: {e}"))?;
    let st = r.stems.into_iter().next().ok_or("render: no stem")?;
    Ok(st.audio)
}
