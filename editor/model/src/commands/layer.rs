//! `track layer` and `track arp`: layer and split tracks, and the channel arpeggiator
//! (docs/model.md, "Layer tracks" and "Arpeggiator"). Each command is one undo step; the song
//! checks the result (`layer::check_layer`) and the command leaves it as it was when it fails.

use super::{bad, split_args, Session, CR};
use crate::layer::{self, arp_dict, Link, ARP_DEFAULTS};
use crate::song::Song;
use engine::arp::Mode;

pub(super) const WORDS: [&str; 2] = ["layer", "arp"];

pub(super) fn run(s: &mut Session, sub: &str, a: &[String]) -> CR<Vec<String>> {
    if a.len() < 2 {
        return bad(format!("track {sub} needs a track name: track {sub} <track>"));
    }
    let name = a[1].clone();
    s.need()?.track(&name)?;
    if sub == "layer" {
        layer_cmd(s, &name, &a[2..])
    } else {
        arp_cmd(s, &name, &a[2..])
    }
}

/// `lo-hi` as two numbers or note names; `all` is the whole range.
fn range(text: &str, what: &str, all: (u8, u8), parse: impl Fn(&str) -> Result<u8, String>) -> CR<(u8, u8)> {
    if text == "all" {
        return Ok(all);
    }
    let (lo, hi) = match text.split_once('-') {
        // a note name like C#-1 has a dash; split after the first character that isn't a note letter
        Some((l, h)) if !l.is_empty() => (l, h),
        _ => return bad(format!("{what}={text}: use <low>-<high>, or all")),
    };
    let (l, h) = (parse(lo)?, parse(hi)?);
    if l > h {
        return bad(format!("{what}={text}: low is above high"));
    }
    Ok((l, h))
}

fn vel(s: &str) -> Result<u8, String> {
    match s.parse::<u8>() {
        Ok(n) if (0..=127).contains(&n) => Ok(n),
        _ => Err(format!("velocity '{s}': use a whole number from 0 to 127")),
    }
}

fn show_link(l: &Link) -> String {
    let mut bits = vec![];
    if l.db != 0.0 {
        bits.push(format!("{} dB", crate::py::g(l.db)));
    }
    if (l.low, l.high) != (0, 127) {
        bits.push(format!("keys {}-{}", l.low, l.high));
    }
    if (l.vel_low, l.vel_high) != (1, 127) {
        bits.push(format!("vel {}-{}", l.vel_low, l.vel_high));
    }
    if bits.is_empty() {
        l.track.clone()
    } else {
        format!("{} ({})", l.track, bits.join(", "))
    }
}

/// A layer track's note clips have no sample: without the layer they would play nothing.
fn no_orphans(song: &Song, track: &str) -> CR<()> {
    if song.clips.iter().any(|c| c.track == track && c.is_note()) {
        return bad(format!("{track} has note clips that play only through the layer; remove them first (clip remove {track}) or keep a child in the layer"));
    }
    Ok(())
}

pub fn layer_line(song: &Song, track: &str) -> CR<String> {
    let t = song.track(track)?;
    let ls = layer::links(t)?;
    Ok(if ls.is_empty() { format!("{track}: no layer") } else { format!("{track} layer: {}", ls.iter().map(show_link).collect::<Vec<_>>().join(", ")) })
}

fn layer_cmd(s: &mut Session, track: &str, a: &[String]) -> CR<Vec<String>> {
    if a.is_empty() {
        return Ok(vec![layer_line(s.need()?, track)?]);
    }
    let verb = a[0].as_str();
    let rest = &a[1..];
    if verb == "off" {
        if !rest.is_empty() {
            return bad("track layer <track> off takes nothing more");
        }
        let song = s.need_mut()?;
        no_orphans(song, track)?;
        song.set_track(track, |t| t.layer.clear())?;
        return Ok(vec![format!("{track} is not a layer")]);
    }
    if !["add", "set", "remove"].contains(&verb) {
        return bad(format!("track layer {track}: use add, set, remove or off (got '{verb}')"));
    }
    let x = split_args(rest, &[], Some(&["db", "keys", "vel"]))?;
    let Some(child) = x.pos.first().cloned() else { return bad(format!("track layer {track} {verb} needs a track")) };
    if x.pos.len() > 1 {
        return bad(format!("unexpected '{}'", x.pos[1]));
    }
    let song = s.need_mut()?;
    song.track(&child)?;
    let mut links = layer::links(song.track(track)?)?;
    let at = links.iter().position(|l| l.track == child);
    if verb == "remove" {
        if !x.kv.is_empty() {
            return bad("track layer <track> remove <child> takes no options");
        }
        let Some(i) = at else { return bad(format!("{child} is not in the layer of {track}")) };
        links.remove(i);
        if links.is_empty() {
            no_orphans(song, track)?;
        }
    } else {
        let mut l = match (verb, at) {
            ("add", Some(_)) => return bad(format!("{child} is already in the layer of {track}; change it with: track layer {track} set {child} ...")),
            ("add", None) => Link::new(&child),
            ("set", Some(i)) => links[i].clone(),
            _ => return bad(format!("{child} is not in the layer of {track}; add it with: track layer {track} add {child}")),
        };
        if let Some(v) = x.kv.get("db") {
            let t = v.trim_end_matches("dB").trim_end_matches("db");
            l.db = match crate::py::parse_float(t) {
                Some(f) if f.is_finite() => f,
                _ => return bad(format!("db={v}: use a number of dB, like -3")),
            };
        }
        if let Some(v) = x.kv.get("keys") {
            let (lo, hi) = range(v, "keys", (0, 127), layer::parse_key)?;
            l.low = lo;
            l.high = hi;
        }
        if let Some(v) = x.kv.get("vel") {
            let (lo, hi) = range(v, "vel", (1, 127), vel)?;
            l.vel_low = lo;
            l.vel_high = hi;
        }
        match at {
            Some(i) => links[i] = l,
            None => links.push(l),
        }
    }
    let dicts: Vec<_> = links.iter().map(|l| l.to_dict()).collect();
    // the note clips of a layer track play through the layer, not a sample
    let mut moved = 0;
    for c in song.clips.iter_mut().filter(|c| c.track == track && c.is_note() && !c.sample.is_empty()) {
        c.sample.clear();
        moved += 1;
    }
    song.set_track(track, |t| t.layer = dicts)?;
    let mut out = vec![layer_line(song, track)?];
    if moved > 0 {
        out.push(format!("{moved} note clip{} now play{} through the layer", if moved == 1 { "" } else { "s" }, if moved == 1 { "s" } else { "" }));
    }
    Ok(out)
}

pub fn arp_line(song: &Song, track: &str) -> CR<String> {
    let t = song.track(track)?;
    Ok(match layer::arp_of(t)? {
        None => format!("{track}: arpeggiator off"),
        Some(a) => {
            let rate = t.arp.get("rate").and_then(|v| v.as_str()).unwrap_or(ARP_DEFAULTS.1);
            let mut bits = vec![a.mode.name().to_string(), rate.to_string(), format!("gate {}", crate::py::g(a.gate)), format!("{} octave{}", a.octaves, if a.octaves == 1 { "" } else { "s" })];
            if a.mode == Mode::Random {
                bits.push(format!("seed {}", a.seed));
            }
            format!("{track}: arpeggiator {}", bits.join(", "))
        }
    })
}

fn arp_cmd(s: &mut Session, track: &str, a: &[String]) -> CR<Vec<String>> {
    if a.is_empty() {
        return Ok(vec![arp_line(s.need()?, track)?]);
    }
    if a.len() == 1 && a[0] == "off" {
        s.need_mut()?.set_track(track, |t| t.arp.clear())?;
        return Ok(vec![arp_line(s.need()?, track)?]);
    }
    let x = split_args(a, &[], Some(&["rate", "gate", "octaves", "seed"]))?;
    let song = s.need_mut()?;
    let old = layer::arp_of(song.track(track)?)?;
    let old_rate = song.track(track)?.arp.get("rate").and_then(|v| v.as_str()).map(|r| r.to_string());
    let mut mode = old.map(|o| o.mode.name().to_string()).unwrap_or_else(|| ARP_DEFAULTS.0.to_string());
    if let Some(m) = x.pos.first() {
        if Mode::parse(m).is_none() {
            return bad(format!("arpeggiator mode '{m}': use {}, or off", Mode::NAMES.join(", ")));
        }
        mode = m.clone();
    }
    if x.pos.len() > 1 {
        return bad(format!("unexpected '{}'", x.pos[1]));
    }
    let rate = x.kv.get("rate").cloned().or(old_rate).unwrap_or_else(|| ARP_DEFAULTS.1.to_string());
    let num = |k: &str, d: f64| -> CR<f64> {
        match x.kv.get(k) {
            None => Ok(d),
            Some(v) => crate::py::parse_float(v.trim_end_matches('%')).map(|f| if v.ends_with('%') { f / 100.0 } else { f }).ok_or_else(|| super::CmdError::Bad(format!("{k}={v}: use a number"))),
        }
    };
    let gate = num("gate", old.map(|o| o.gate).unwrap_or(ARP_DEFAULTS.2))?;
    let octaves = num("octaves", old.map(|o| o.octaves as f64).unwrap_or(ARP_DEFAULTS.3 as f64))?;
    let seed = num("seed", old.map(|o| o.seed as f64).unwrap_or(0.0))?;
    if octaves.fract() != 0.0 || seed.fract() != 0.0 {
        return bad("octaves and seed are whole numbers");
    }
    if !(0.0..=u32::MAX as f64).contains(&seed) {
        return bad("seed is a whole number from 0 to 4294967295");
    }
    let d = arp_dict(&mode, &rate, gate, octaves as i64, seed as i64);
    song.set_track(track, |t| t.arp = d)?;
    Ok(vec![arp_line(song, track)?])
}
