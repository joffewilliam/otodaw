//! The commands for hosted VST3 and CLAP plugins (docs/guide/sounds.md and docs/guide/effects.md):
//! a plugin effect in a chain, a plugin instrument on a track, plugin values and presets, plugin
//! automation, and the plugin list. The installed plugins come from the `Plugins` seam.

use super::*;
use crate::seams::{PluginDesc, PluginParamDesc, SoundFacts};
use crate::song::{plugin_key_of, AutoPoint, FxRef, Num, PluginInst, INSTRUMENT_FX};
use super::cmds::LfoText;

fn lower(s: &str) -> String {
    s.to_lowercase()
}

/// A plugin by id, or by name (any case). With both formats installed and no `format`, VST3.
pub(super) fn resolve(s: &Session, what: &str, format: Option<&str>) -> CR<PluginDesc> {
    if let Some(f) = format {
        if !crate::song::HOSTED_FORMATS.contains(&f) {
            return bad(format!("format={f}: use vst3 or clap"));
        }
    }
    let list = s.plugins.borrow_mut().list()?;
    let fits = |d: &PluginDesc| format.map(|f| d.format == f).unwrap_or(true);
    if let Some(d) = list.iter().find(|d| d.id == what) {
        return Ok(d.clone());
    }
    let named: Vec<&PluginDesc> = list.iter().filter(|d| lower(&d.name) == lower(what) && fits(d)).collect();
    match named.len() {
        0 => {}
        1 => return Ok(named[0].clone()),
        _ => {
            if let Some(d) = named.iter().find(|d| d.format == "vst3") {
                return Ok((*d).clone());
            }
            return Ok(named[0].clone());
        }
    }
    // a plugin the user blocked is refused with the reason, not reported missing
    if let Ok(blocked) = s.plugins.borrow_mut().blocked() {
        if blocked.iter().any(|d| (d.id == what || lower(&d.name) == lower(what)) && fits(d)) {
            return bad(format!("plugin '{what}' is blocked; the user can unblock it in Settings > Plugins"));
        }
    }
    let words: Vec<String> = what.split_whitespace().map(lower).collect();
    let near: Vec<&PluginDesc> = list
        .iter()
        .filter(|d| fits(d) && words.iter().any(|w| lower(&format!("{} {}", d.name, d.vendor)).contains(w.as_str())))
        .collect();
    let hint = if near.is_empty() {
        "plugins lists the installed ones".to_string()
    } else {
        let mut names: Vec<String> = near.iter().map(|d| format!("\"{}\" ({})", d.name, d.format)).collect();
        names.dedup();
        format!("near: {}", names.into_iter().take(8).collect::<Vec<_>>().join(", "))
    };
    bad(format!("no plugin '{what}'{} installed; {hint}", format.map(|f| format!(" ({f})")).unwrap_or_default()))
}

pub(super) fn params_of(s: &Session, id: &str) -> CR<Vec<PluginParamDesc>> {
    if let Some(k) = crate::builtin::kind_of(id) {
        return Ok(crate::builtin::params(k));
    }
    Ok(s.plugins.borrow_mut().params(id)?)
}

/// A parameter by id, or by name: any case, `_` for a space, and with `part` (the built-in
/// instruments) a part of the name only one parameter has. `list` is the command that lists
/// them, for the error.
pub(super) fn find_param<'a>(ps: &'a [PluginParamDesc], what: &str, plugin: &str, list: &str, part: bool) -> CR<&'a PluginParamDesc> {
    if py::is_digits(what) {
        if let Ok(id) = what.parse::<u32>() {
            if let Some(p) = ps.iter().find(|p| p.id == id) {
                return Ok(p);
            }
        }
    }
    let spaced = |x: &str| lower(x).replace('_', " ");
    let mut hits: Vec<&PluginParamDesc> = ps.iter().filter(|p| lower(&p.name) == lower(what)).collect();
    if hits.is_empty() {
        hits = ps.iter().filter(|p| spaced(&p.name) == spaced(what)).collect();
    }
    if part && hits.is_empty() && !py::strip(what).is_empty() {
        let one: Vec<&PluginParamDesc> = ps.iter().filter(|p| spaced(&p.name).contains(&spaced(what))).collect();
        if one.len() == 1 {
            hits = one;
        }
    }
    match hits.len() {
        1 => Ok(hits[0]),
        0 => {
            let names: Vec<&str> = ps.iter().map(|p| p.name.as_str()).collect();
            let near: Vec<String> = super::controls::closest(&names, what, 6).into_iter().filter_map(|n| ps.iter().find(|p| p.name == n)).map(|p| format!("{} \"{}\"", p.id, p.name)).collect();
            bad(format!("{plugin} has no parameter '{what}'; {}{list} lists them all", if near.is_empty() { String::new() } else { format!("near: {}; ", near.join(", ")) }))
        }
        _ => bad(format!("{plugin} has {} parameters named '{what}'; use its id: {}", hits.len(), hits.iter().map(|p| p.id.to_string()).collect::<Vec<_>>().join(", "))),
    }
}

/// A number with a unit after it (`400Hz`, `1.2kHz`, `250ms`, `-6dB`) in the control's own unit.
/// None when the text is not a number with a unit; an error when the unit is not the control's.
fn with_unit(p: &PluginParamDesc, t: &str, plugin: &str) -> CR<Option<f64>> {
    let r = rx!(r"\A([+-]?(?:\d+\.?\d*|\.\d+))\s*([a-zA-Z]+)\z");
    let Some(c) = r.captures(t) else { return Ok(None) };
    let Some(v) = py::parse_float(c.get(1).unwrap().as_str()) else { return Ok(None) };
    let given = c.get(2).unwrap().as_str().to_ascii_lowercase();
    let unit = p.unit.trim().to_ascii_lowercase();
    let scale = match (unit.as_str(), given.as_str()) {
        (u, g) if !u.is_empty() && u == g => Some(1.0),
        ("hz", "khz") => Some(1000.0),
        ("khz", "hz") => Some(0.001),
        ("ms", "s") => Some(1000.0),
        ("s", "ms") => Some(0.001),
        _ => None,
    };
    match scale {
        Some(s) => Ok(Some(v * s)),
        None if unit.is_empty() || unit.contains(", ") => bad(format!("{plugin} {} '{t}': the control has no unit; give a plain number", p.name)),
        None => bad(format!("{plugin} {} '{t}': the control's unit is {}", p.name, p.unit.trim())),
    }
}

/// A plain value for a parameter: a number in its range, `n%` of the range, the name of a choice
/// (`saw`, `"LFO 1"`) or `on`/`off` for a switch. Stepped parameters take whole steps.
pub(super) fn param_value(p: &PluginParamDesc, text: &str, plugin: &str) -> CR<f64> {
    let t = py::strip(text);
    let v = if let Some(v) = super::controls::named_value(p, t) {
        v
    } else if let Some(pc) = t.strip_suffix('%') {
        let f = num(pc, &p.name, &[], None, None)?;
        p.min + f / 100.0 * (p.max - p.min)
    } else if let Some(v) = with_unit(p, t, plugin)? {
        v
    } else {
        match (num(t, &p.name, &[], None, None), super::controls::named_hint(p)) {
            (Ok(v), _) => v,
            (Err(_), Some(hint)) => return bad(format!("{plugin} {} '{t}': {hint}", p.name)),
            (Err(e), None) => return Err(e),
        }
    };
    if v < p.min - 1e-9 || v > p.max + 1e-9 {
        // the range with its unit, and the two ways to write a value
        let unit = if p.unit.trim().is_empty() { String::new() } else { format!(" {}", p.unit.trim()) };
        let name = if p.name.contains(' ') { format!("\"{}\"", p.name) } else { p.name.clone() };
        let mid = p.min + (p.max - p.min) / 2.0;
        return bad(format!(
            "{plugin} {} {}: outside {} .. {}{unit}. Give the value itself ({name}={}), or a share of the range with % ({name}=50% is halfway)",
            p.name,
            py::g(v),
            py::g(p.min),
            py::g(p.max),
            py::g(mid)
        ));
    }
    if p.read_only {
        return bad(format!("{plugin} {}: read-only (the plugin sets it)", p.name));
    }
    if p.steps > 0 {
        let step = (p.max - p.min) / p.steps as f64;
        let k = ((v - p.min) / step).round();
        return Ok(p.min + k * step);
    }
    Ok(v)
}

fn kind_word(d: &PluginDesc) -> &str {
    d.kind.as_str()
}

/// `name version (format)`; a built-in instrument: `Synth (built-in)`, with its preset.
pub(super) fn desc_text(p: &PluginInst) -> String {
    if p.is_builtin() {
        if let Some(path) = crate::sfz::path_of(&p.id) {
            return if std::path::Path::new(path).is_file() { format!("{} (SFZ file)", p.name) } else { format!("{} (SFZ file not found: {path})", p.name) };
        }
        // an instrument loaded by name that this computer doesn't have
        if crate::builtin::kind_of(&p.id) == Some(crate::builtin::INSTRUMENT) && crate::named::list().of_plugin(&p.id).is_none() {
            return format!("{} (built-in, not installed: it plays silence)", p.name);
        }
        return format!("{} (built-in{})", p.name, if p.preset.is_empty() { String::new() } else { format!(", preset {}", p.preset) });
    }
    let v = if p.version.is_empty() { String::new() } else { format!(" {}", p.version) };
    format!("{}{v} ({})", p.name, p.format)
}

/// A set value as the replies show it: a built-in instrument's choice by its name and its switch
/// as `on` or `off`, any other value as the number.
fn set_text(p: &PluginInst, id: u32, v: f64) -> String {
    let named = crate::builtin::kind_of(&p.id).and_then(|k| crate::builtin::params(k).into_iter().find(|q| q.id == id));
    match named {
        Some(q) => super::controls::value_word(&q, v, true),
        None => py::g(v),
    }
}

/// One line about a plugin in the song.
pub(super) fn inst_line(p: &PluginInst) -> String {
    let mut bits = vec![format!("plugin {}: {}", p.key, desc_text(p))];
    if p.is_builtin() {
        match crate::builtin::kind_of(&p.id) {
            Some("sampler") => bits.push(format!("sample {}", p.samples.first().filter(|x| !x.is_empty()).map(|x| x.as_str()).unwrap_or("none"))),
            Some("drums") => {
                let pads: Vec<String> = p.samples.iter().enumerate().filter(|(_, n)| !n.is_empty()).map(|(i, n)| format!("pad{}={n}", i + 1)).collect();
                bits.push(if pads.is_empty() { "no pads".to_string() } else { pads.join(" ") });
            }
            // an instrument that loads by name: an instrument file or a generated instrument
            _ => {
                if let Some(path) = crate::sfz::path_of(&p.id) {
                    bits.push(format!("file {path}"));
                } else if let Some(n) = crate::named::list().of_plugin(&p.id) {
                    bits.push(format!("{} {}", if n.kit { "keys" } else { "plays" }, n.keys));
                }
            }
        }
    } else {
        bits.push(if p.state.is_empty() { "default state".to_string() } else { format!("state {}", p.state) });
    }
    if !p.params.is_empty() {
        bits.push(format!(
            "set: {}",
            p.params.iter().map(|q| format!("{} {}={}", q.id, if q.name.is_empty() { "?" } else { &q.name }, set_text(p, q.id, q.value.v))).collect::<Vec<_>>().join(", ")
        ));
    }
    bits.join(", ")
}

/// A chain entry as `fx <track>` lists it: the spec, with the plugin's name after a plugin.
pub(super) fn chain_entry(song: &Song, spec: &str) -> String {
    match plugin_key_of(spec).and_then(|k| song.plugins.get(k)) {
        Some(p) => format!("{spec} ({})", p.name),
        None => spec.to_string(),
    }
}

fn new_inst(song: &Song, d: &PluginDesc) -> PluginInst {
    PluginInst {
        key: song.new_plugin_key(),
        name: d.name.clone(),
        id: d.id.clone(),
        format: d.format.clone(),
        vendor: d.vendor.clone(),
        version: d.version.clone(),
        state: String::new(),
        preset: String::new(),
        samples: vec![],
        params: vec![],
        key_from: String::new(),
        multi_out: false,
    }
}

/// A bus name as the part of a track name: every run of characters a track name can't hold
/// becomes one '_', and none are left at the ends. A bus with no usable character is `out<n>`.
fn bus_word(bus: &str, n: usize) -> String {
    let mut out = String::new();
    for c in bus.chars() {
        if c.is_ascii_alphanumeric() || c == '-' {
            out.push(c);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let w = out.trim_matches('_');
    if w.is_empty() { format!("out{n}") } else { w.to_string() }
}

/// `outputs <track> [<n|effect|instrument>] on|off`, `outputs <track>`: the plugin's extra output
/// buses, one mixer strip each.
pub(super) fn c_outputs(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    const USAGE: &str = "outputs <track> [<n|effect|instrument>] on|off";
    if a.is_empty() || a.len() > 3 {
        return bad(USAGE);
    }
    let track = a[0].clone();
    let song = s.need()?;
    let t = song.track(&track)?.clone();
    let uses: Vec<(String, Option<usize>)> = song.plugin_uses().into_iter().filter(|u| u.1 == track).map(|u| (u.0, u.2)).collect();
    if uses.is_empty() {
        return bad(format!("{track} has no plugin"));
    }
    let word = a.last().map(|w| w.as_str()).filter(|w| *w == "on" || *w == "off");
    let which = if a.len() == 3 || (a.len() == 2 && word.is_none()) { Some(a[1].as_str()) } else { None };
    let key = match which {
        Some(w) if w == crate::song::INSTRUMENT_FX => match uses.iter().find(|u| u.1.is_none()) {
            Some(u) => u.0.clone(),
            None => return bad(format!("{track} has no plugin instrument")),
        },
        Some(w) => {
            let i = super::cmds::cmd_fx_index_pub(&t.fx, w)?;
            match uses.iter().find(|u| u.1 == Some(i)) {
                Some(u) => u.0.clone(),
                None => return bad(format!("{track} effect {} is not a plugin", i + 1)),
            }
        }
        None => match uses.as_slice() {
            [u] => u.0.clone(),
            _ => return bad(format!("{track} has {} plugins; say which: {USAGE}", uses.len())),
        },
    };
    let p = song.plugins[&key].clone();
    let strips: Vec<String> = song.tracks.iter().filter(|x| x.output_source().is_some_and(|o| o.0 == key)).map(|x| x.name.clone()).collect();
    match word {
        None => Ok(vec![if p.multi_out { format!("{track} {}: outputs on: {}", p.name, strips.join(", ")) } else { format!("{track} {}: outputs off", p.name) }]),
        Some("off") => {
            if !p.multi_out {
                return Ok(vec![format!("{track} {}: outputs off", p.name)]);
            }
            let song = s.need_mut()?;
            for n in &strips {
                song.remove_track(n, false)?;
            }
            song.plugins.get_mut(&key).unwrap().multi_out = false;
            song.validate()?;
            Ok(vec![format!("{track} {}: outputs off", p.name)])
        }
        Some(_) => {
            if p.is_builtin() {
                return bad(format!("{} has no extra outputs", p.name));
            }
            if p.multi_out {
                return Ok(vec![format!("{track} {}: outputs on: {}", p.name, strips.join(", "))]);
            }
            let buses = s.plugins.borrow_mut().output_buses(&p.id)?;
            if buses.is_empty() {
                return bad(format!("{} has no extra outputs", p.name));
            }
            let song = s.need_mut()?;
            song.plugins.get_mut(&key).unwrap().multi_out = true;
            let mut made = vec![];
            for (i, b) in buses.iter().enumerate() {
                let base = format!("{track}_{}", bus_word(b, i + 1));
                let mut name = base.clone();
                let mut k = 2;
                while song.has_track(&name) {
                    name = format!("{base}_{k}");
                    k += 1;
                }
                let mut nt = crate::song::Track::new(&name);
                nt.output_of = indexmap::IndexMap::from([("plugin".to_string(), crate::py::PyVal::Str(key.clone())), ("bus".to_string(), crate::py::PyVal::Int(i as i64 + 1))]);
                song.tracks.push(nt);
                made.push(name);
            }
            song.validate()?;
            Ok(vec![format!("{track} {}: outputs on: {}", p.name, made.join(", "))])
        }
    }
}

/// `fx <track> key <n|effect|instrument> <key track|off>`: where a comp, a gate or a plugin's aux
/// input takes its key from.
pub(super) fn fx_key(s: &mut Session, track: &str, rest: &[String]) -> CR<Vec<String>> {
    const USAGE: &str = "fx <track> key <n|effect|instrument> <key track|off>";
    if rest.len() != 2 {
        return bad(USAGE);
    }
    let key = if rest[1] == "off" { None } else { Some(rest[1].clone()) };
    let song = s.need_mut()?;
    let t = song.track(track)?.clone();
    let plugin: Option<String> = if rest[0] == crate::song::INSTRUMENT_FX {
        if t.instrument.is_empty() {
            return bad(format!("{track} has no plugin instrument"));
        }
        Some(t.instrument.clone())
    } else {
        let i = super::cmds::cmd_fx_index_pub(&t.fx, &rest[0])?;
        if let Some(k) = plugin_key_of(&t.fx[i]) {
            Some(k.to_string())
        } else {
            let eff = crate::fx::parse(&t.fx[i]).or_else(|e| bad(e))?;
            if !["comp", "gate"].contains(&eff.kind.name) {
                return bad(format!("{} takes no key; use comp, gate or a plugin", eff.kind.name));
            }
            let spec = crate::fx::with_key(&t.fx[i], key.as_deref());
            song.set_track(track, |x| x.fx[i] = spec)?;
            None
        }
    };
    if let Some(p) = plugin {
        song.plugins.get_mut(&p).unwrap().key_from = key.clone().unwrap_or_default();
        song.validate()?;
    }
    Ok(vec![match key {
        Some(k) => format!("{track} {}: key from {k}", rest[0]),
        None => format!("{track} {}: no key", rest[0]),
    }])
}

/// `fx <track> add plugin <name or id> [format=vst3|clap] [at=<n>]`. `rest` starts after `plugin`.
pub(super) fn fx_add(s: &mut Session, track: &str, rest: &[String]) -> CR<Vec<String>> {
    let x = split_args(rest, &[], Some(&["format", "at"]))?;
    if x.pos.is_empty() {
        return bad(format!("name the plugin, like: fx {track} add plugin \"<plugin name>\" [format=vst3|clap] [at=<n>] (plugins lists them)"));
    }
    let what = x.pos.join(" ");
    let at = match x.kv.get("at") {
        Some(v) => Some(num(v, "at", &[], None, None)? as i64),
        None => None,
    };
    let d = resolve(s, &what, x.kv.get("format").map(|f| f.as_str()))?;
    if d.kind == "instrument" {
        return bad(format!("{} is an instrument; put it on a track with: track set {track} instrument=plugin:\"{}\"", d.name, d.name));
    }
    let song = s.need_mut()?;
    song.track(track)?;
    let inst = new_inst(song, &d);
    let key = inst.key.clone();
    let line = inst_line(&inst);
    song.plugins.insert(key.clone(), inst);
    if let Err(e) = song.add_fx(track, &format!("plugin {key}"), at) {
        song.plugins.shift_remove(&key);
        return Err(CmdError::Bad(e));
    }
    let mut out = super::cmds::fx_lines(song, track)?;
    out.push(format!("  {line}"));
    Ok(out)
}

/// Write `bytes`, the factory preset `preset`, as the plugin's new state; its values set by
/// commands go (the state holds them).
fn set_state(song: &mut Song, path: &Path, dry: bool, key: &str, bytes: &[u8], preset: &str) -> CR<String> {
    let name = if dry { crate::song::state_file_name(key, bytes) } else { crate::song::write_state(path, key, bytes)? };
    let p = song.plugins.get_mut(key).unwrap();
    p.state = name.clone();
    p.preset = preset.to_string();
    p.params.clear();
    Ok(name)
}

/// After a preset is loaded on `track`'s instrument: a line for each of its note clips with notes
/// the preset doesn't play.
fn clips_outside_preset(s: &Session, track: &str) -> Vec<String> {
    let keys = super::cmds::plugin_keys(s);
    let Ok(song) = s.need() else { return vec![] };
    let settings = &s.env.settings;
    song.clips
        .iter()
        .enumerate()
        .filter(|(_, c)| c.track == track && c.is_note())
        .filter_map(|(i, c)| super::cmds::outside_keys_line(song, settings, &keys, i).map(|l| format!("  clip [{i}] of bars {}-{}: {}", c.bars[0], c.bars[1], l.trim_start())))
        .collect()
}

/// `fx <track> set <n|plugin> <param>=<value> ... | preset=<name> | state=<file> | <param>=default`
/// on the plugin at chain place `i`, or on the track's instrument (`i` = None).
pub(super) fn plugin_set(s: &mut Session, track: &str, i: Option<usize>, vals: &[String]) -> CR<Vec<String>> {
    let song = s.need()?;
    let key = match i {
        Some(i) => plugin_key_of(&song.track(track)?.fx[i]).unwrap().to_string(),
        None => song.track(track)?.instrument.clone(),
    };
    let p = song.plugins[&key].clone();
    if p.is_builtin() {
        return builtin_set(s, track, &key, vals);
    }
    let mut sets: Vec<(String, String)> = vec![];
    for v in vals {
        // a preset or state name may hold '=': the first one splits those
        let split = if v.starts_with("preset=") || v.starts_with("state=") { v.split_once('=') } else { v.rsplit_once('=') };
        let Some((k, val)) = split else {
            return bad(format!("'{v}': name it like <parameter>=<value> (the parameter's id or name; quote names with spaces: \"Global Volume\"=0.5)"));
        };
        sets.push((k.to_string(), val.to_string()));
    }
    let mut notes = vec![];
    // presets and state files first: they replace the whole state, values set after them stay
    let mut rest = vec![];
    for (k, val) in sets {
        match k.as_str() {
            "preset" => {
                let listed = listed_preset(s, &p.id, &val);
                let bytes = s.plugins.borrow_mut().preset_state(&p.id, &listed)?;
                let (path, dry) = (s.path.clone(), s.dry);
                let song = s.need_mut()?;
                let f = set_state(song, &path, dry, &key, &bytes, &listed)?;
                notes.push(format!("  preset \"{val}\" loaded ({} bytes, {f})", bytes.len()));
                if i.is_none() {
                    notes.extend(silent_note(s, &p.id, &p.name, &val));
                    notes.extend(clips_outside_preset(s, track));
                }
            }
            "state" => {
                if !crate::song::state_name_ok(&val) && !val.is_empty() {
                    return bad(format!("state={val}: a state file in the song's .plugins folder, like {key}.0123abcd.state"));
                }
                if !val.is_empty() && !s.dry {
                    let f = crate::song::plugins_dir(&s.path).join(&val);
                    if !f.is_file() {
                        return bad(format!("state={val}: no file {}", f.display()));
                    }
                }
                let song = s.need_mut()?;
                let inst = song.plugins.get_mut(&key).unwrap();
                inst.state = val.clone();
                // a state of its own is no longer the factory preset
                inst.preset.clear();
                notes.push(format!("  state {}", if val.is_empty() { "cleared (the plugin's defaults)".to_string() } else { val }));
            }
            _ => rest.push((k, val)),
        }
    }
    if !rest.is_empty() {
        let ps = params_of(s, &p.id)?;
        let mut changes = vec![];
        for (k, val) in rest {
            let list = format!("fx {track} show {}", i.map(|i| (i + 1).to_string()).unwrap_or_else(|| INSTRUMENT_FX.to_string()));
            let q = find_param(&ps, &k, &p.name, &list, false)?;
            if val == "default" {
                changes.push((q.id, q.name.clone(), None));
                continue;
            }
            changes.push((q.id, q.name.clone(), Some(param_value(q, &val, &p.name)?)));
        }
        let song = s.need_mut()?;
        let inst = song.plugins.get_mut(&key).unwrap();
        for (id, name, v) in changes {
            match v {
                Some(v) => inst.set_param(id, &name, v),
                None => inst.params.retain(|q| q.id != id),
            }
        }
    }
    let song = s.need_mut()?;
    song.validate()?;
    let mut out = match i {
        Some(_) => super::cmds::fx_lines(song, track)?,
        None => vec![format!("{track} instrument: {}", desc_text(&song.plugins[&key]))],
    };
    out.extend(notes);
    out.push(format!("  {}", inst_line(&song.plugins[&key])));
    Ok(out)
}

/// `track set <t> instrument=plugin:"<name or id>" [format=]` / `instrument=none`. Note clips of
/// the track lose their samples when it gets an instrument (they play the plugin).
pub(super) fn set_instrument(s: &mut Session, track: &str, value: &str, format: Option<&str>, extra: &[String]) -> CR<Vec<String>> {
    let v = py::strip(value);
    if let Some((_, id, name)) = crate::builtin::by_word(v) {
        if format.is_some() {
            return bad("format= goes with instrument=plugin:\"<name>\"");
        }
        return set_builtin(s, track, id, name, extra);
    }
    // an SFZ file by its full path
    if let Some(path) = v.strip_prefix("sfz:") {
        if format.is_some() {
            return bad("format= goes with instrument=plugin:\"<name>\"");
        }
        return set_sfz(s, track, py::strip(path), extra);
    }
    // an instrument by its name: "Grand piano", or a start only one name has
    if !v.starts_with("plugin:") && !["", "none", "samples"].contains(&v) {
        if format.is_some() {
            return bad("format= goes with instrument=plugin:\"<name>\"");
        }
        let list = crate::named::list_in(&s.env.settings);
        return match list.find(v) {
            // a synth preset: the synth with that preset, then what the command sets
            Ok(n) if !n.preset.is_empty() => {
                let name = crate::builtin::KINDS.iter().find(|k| k.1 == n.plugin_id).map(|k| k.2).unwrap_or(&n.name);
                let mut sets = vec![format!("preset={}", n.preset)];
                sets.extend(extra.iter().cloned());
                set_builtin(s, track, &n.plugin_id, name, &sets)
            }
            Ok(n) => set_builtin(s, track, &n.plugin_id, &n.name, extra),
            Err(e) => {
                // an installed plugin's name without plugin: -> the way to write it
                let plugs = s.plugins.borrow_mut().list().unwrap_or_default();
                if let Some(d) = plugs.iter().find(|d| d.kind == "instrument" && lower(&d.name).starts_with(&lower(v))) {
                    return bad(format!("instrument={v}: a plugin is loaded with instrument=plugin:\"{}\"", d.name));
                }
                bad(format!("instrument={v}: {e} (other kinds: instrument=synth, drums, sampler, plugin:\"<name or id>\", sfz:\"<path>\", none)"))
            }
        };
    }
    let preset = match extra {
        [one] if v.starts_with("plugin:") && lower(one).starts_with("preset=") => Some(py::strip(&one["preset=".len()..]).to_string()),
        _ => None,
    };
    if let (None, Some(x)) = (&preset, extra.first()) {
        return bad(format!("'{x}' goes with instrument=synth, drums or sampler"));
    }
    if ["", "none", "samples"].contains(&v) {
        let song = s.need_mut()?;
        let t = song.track(track)?;
        if t.instrument.is_empty() {
            return bad(format!("{track} has no plugin instrument"));
        }
        let bare: Vec<usize> = song.clips.iter().enumerate().filter(|(_, c)| c.track == track && c.is_note() && c.sample.is_empty()).map(|(i, _)| i).collect();
        if !bare.is_empty() {
            return bad(format!(
                "note clips [{}] on {track} play the plugin and have no sample; give them one (clip set ... sample=) or remove them first",
                bare.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(", ")
            ));
        }
        song.automation.retain(|a| !(a.track == track && a.fx == Some(FxRef::Name(INSTRUMENT_FX.into()))));
        song.automation_clips.retain(|c| !(c.track == track && c.fx == Some(FxRef::Name(INSTRUMENT_FX.into()))));
        song.set_track(track, |t| t.instrument.clear())?;
        return Ok(vec![format!("{track}: note clips play their samples")]);
    }
    let Some(what) = v.strip_prefix("plugin:") else {
        return bad(format!("instrument={v}: use instrument=\"<instrument name>\", instrument=plugin:\"<name or id>\", instrument=sfz:\"<path>\", instrument=synth, drums or sampler, or instrument=none"));
    };
    let d = match resolve(s, what, format) {
        Ok(d) => d,
        Err(e) => {
            // a built-in instrument's name after plugin: -> the command that loads it
            let what = py::strip(what.trim_start_matches("instrument/"));
            return match crate::named::list_in(&s.env.settings).find(what) {
                Ok(n) => bad(format!("'{}' is a built-in instrument, not a plugin; load it with: {}", n.name, n.load_command(track))),
                Err(_) => Err(e),
            };
        }
    };
    if d.kind != "instrument" {
        return bad(format!("{} is an effect, not an instrument; add it with: fx {track} add plugin \"{}\"", d.name, d.name));
    }
    let listed = preset.as_ref().map(|p| listed_preset(s, &d.id, p)).unwrap_or_default();
    let bytes = match &preset {
        Some(_) => Some(s.plugins.borrow_mut().preset_state(&d.id, &listed)?),
        None => None,
    };
    let (path, dry) = (s.path.clone(), s.dry);
    let song = s.need_mut()?;
    let t = song.track(track)?;
    if t.kind != "track" {
        return bad(format!("'{track}' is a {} track; instruments go on plain tracks", t.kind));
    }
    let old = t.instrument.clone();
    let inst = new_inst(song, &d);
    let key = inst.key.clone();
    let line = inst_line(&inst);
    song.plugins.insert(key.clone(), inst);
    let mut cleared = 0;
    let backup = song.clone();
    for c in song.clips.iter_mut().filter(|c| c.track == track && c.is_note()) {
        if !c.sample.is_empty() {
            c.sample.clear();
            cleared += 1;
        }
    }
    if !old.is_empty() {
        song.automation.retain(|a| !(a.track == track && a.fx == Some(FxRef::Name(INSTRUMENT_FX.into()))));
        song.automation_clips.retain(|c| !(c.track == track && c.fx == Some(FxRef::Name(INSTRUMENT_FX.into()))));
    }
    if let Err(e) = song.set_track(track, |t| t.instrument = key.clone()) {
        *song = backup;
        song.plugins.shift_remove(&key);
        return Err(CmdError::Bad(e));
    }
    let mut loaded = None;
    if let Some(b) = &bytes {
        match set_state(song, &path, dry, &key, b, &listed) {
            Ok(_) => loaded = preset.as_ref().map(|p| format!("  preset \"{p}\" loaded")),
            Err(e) => {
                *song = backup;
                song.plugins.shift_remove(&key);
                return Err(e);
            }
        }
    }
    let mut out = vec![format!("{track} instrument: {}", desc_text(&song.plugins[&key])), format!("  {line}")];
    if let (Some(line), Some(p)) = (loaded, &preset) {
        out.push(line);
        out.extend(silent_note(s, &d.id, &d.name, p));
        out.extend(clips_outside_preset(s, track));
    }
    if cleared > 0 {
        out.push(format!("  {cleared} note clip{} now play it (their samples are off)", if cleared == 1 { "" } else { "s" }));
    }
    Ok(out)
}

/// The plugins on a track a lane can target: (fx ref, chain place or None, plugin).
fn track_plugins(song: &Song, track: &str) -> CR<Vec<(FxRef, PluginInst)>> {
    let t = song.track(track)?;
    let mut out = vec![];
    for (j, f) in t.fx.iter().enumerate() {
        if let Some(k) = plugin_key_of(f) {
            out.push((FxRef::N(j as i64 + 1), song.plugins[k].clone()));
        }
    }
    if !t.instrument.is_empty() {
        out.push((FxRef::Name(INSTRUMENT_FX.into()), song.plugins[&t.instrument].clone()));
    }
    Ok(out)
}

/// One parameter an automation lane can move on a plugin of a track (the playlist's lane picker).
#[derive(Clone, Debug, PartialEq)]
pub struct LaneParam {
    /// The plugin's place in the chain (`FxRef::N`, 1-based) or `instrument`: the lane's `fx`.
    pub fx: FxRef,
    pub plugin: String,
    pub param: PluginParamDesc,
}

/// The parameters `automate` takes on the track's plugins: its insert plugins in chain order, then
/// its instrument (a hosted plugin or a built-in one), read-only ones left out. A plugin whose
/// parameters can't be read (not installed, no plugin host) is left out and its error is in the
/// second list.
pub fn lane_params(song: &Song, plugins: &mut dyn crate::seams::Plugins, track: &str) -> Result<(Vec<LaneParam>, Vec<String>), String> {
    let mut out = vec![];
    let mut errors = vec![];
    for (r, p) in track_plugins(song, track).map_err(|e| match e {
        CmdError::Bad(m) | CmdError::Internal(m) => m,
    })? {
        let ps = match crate::builtin::kind_of(&p.id) {
            Some(k) => crate::builtin::params(k),
            None => match plugins.params(&p.id) {
                Ok(ps) => ps,
                Err(crate::seams::SeamError::User(m) | crate::seams::SeamError::Internal(m)) => {
                    errors.push(format!("{}: {m}", p.name));
                    continue;
                }
            },
        };
        for q in ps.into_iter().filter(|q| !q.read_only) {
            out.push(LaneParam { fx: r.clone(), plugin: p.name.clone(), param: q });
        }
    }
    Ok((out, errors))
}

/// `automate` on a plugin parameter, or None when the lane is not a plugin's (the built-in path
/// handles it). `param` is the parameter's id or name; `fx=<n>` or `fx=instrument` picks the plugin.
pub(super) fn automate(s: &mut Session, track: &str, param: &str, fx_sel: Option<&str>, off: bool, pts: &[String], lfo: Option<&LfoText>) -> CR<Option<Vec<String>>> {
    let Some((r, p, q)) = pick_param(s, track, param, fx_sel)? else { return Ok(None) };
    automate_on(s, track, r, p, q, off, pts, lfo)
}

/// The plugin parameter `param` means on the track, or None when it isn't a plugin's.
pub(super) fn pick_param(s: &mut Session, track: &str, param: &str, fx_sel: Option<&str>) -> CR<Option<(FxRef, PluginInst, PluginParamDesc)>> {
    let pl = param.to_lowercase();
    if ["volume", "vol", "volume_db", "pan", "polarity", "stereo", "stereo_sep"].contains(&pl.as_str()) || pl.starts_with(crate::song::SEND_PARAM) {
        return Ok(None);
    }
    let song = s.need()?;
    let plugs = track_plugins(song, track)?;
    if plugs.is_empty() {
        return Ok(None);
    }
    let chain = song.track(track)?.fx.clone();
    let pick: Vec<(FxRef, PluginInst)> = match fx_sel {
        Some(f) if f == INSTRUMENT_FX => {
            let v: Vec<_> = plugs.into_iter().filter(|(r, _)| *r == FxRef::Name(INSTRUMENT_FX.into())).collect();
            if v.is_empty() {
                return bad(format!("fx=instrument: {track} has no plugin instrument"));
            }
            v
        }
        Some(f) => {
            let j = super::cmds::cmd_fx_index_pub(&chain, f)?;
            if plugin_key_of(&chain[j]).is_none() {
                return Ok(None);
            }
            plugs.into_iter().filter(|(r, _)| *r == FxRef::N(j as i64 + 1)).collect()
        }
        None => {
            // a built-in effect with this parameter: the built-in path
            for sp in &chain {
                if let Ok(e) = crate::fx::parse(sp) {
                    if e.kind.params.iter().any(|q| q.name == pl) {
                        return Ok(None);
                    }
                }
            }
            plugs
        }
    };
    let mut hits = vec![];
    for (r, p) in pick.iter() {
        let ps = params_of(s, &p.id)?;
        let list = format!("fx {track} show {}", match r {
            FxRef::N(n) => n.to_string(),
            _ => INSTRUMENT_FX.to_string(),
        });
        if let Ok(q) = find_param(&ps, param, &p.name, &list, p.is_builtin()) {
            hits.push((r.clone(), p.clone(), q.clone()));
        } else if pick.len() == 1 {
            find_param(&ps, param, &p.name, &list, p.is_builtin())?;
        }
    }
    if hits.is_empty() {
        return Ok(None);
    }
    if hits.len() > 1 {
        return bad(format!(
            "{} plugins on {track} have '{param}'; add fx=<n> or fx=instrument",
            hits.len()
        ));
    }
    Ok(Some(hits.remove(0)))
}

/// `automate` on a plugin's parameter, once it's found.
#[allow(clippy::too_many_arguments)]
fn automate_on(s: &mut Session, track: &str, r: FxRef, p: PluginInst, q: PluginParamDesc, off: bool, pts: &[String], lfo: Option<&LfoText>) -> CR<Option<Vec<String>>> {
    let id = q.id.to_string();
    let where_ = match &r {
        FxRef::N(n) => format!("effect {n}: {}", p.name),
        _ => format!("instrument: {}", p.name),
    };
    let song = s.need_mut()?;
    if off {
        song.remove_automation(track, &id, Some(r))?;
        return Ok(Some(vec![format!("removed {track} {} automation ({where_})", q.name)]));
    }
    if let Some(lt) = lfo {
        if q.read_only {
            return bad(format!("{} {}: read-only (the plugin sets it)", p.name, q.name));
        }
        let now = p.param(q.id).map(|v| v.value.v).unwrap_or(q.default);
        let parse = |v: &str| param_value(&q, v, &p.name);
        let l = super::cmds::make_lfo(lt, &parse, Some(q.max - q.min), now)?;
        let shown = super::cmds::lfo_reply(&l, &|v| py::g(v));
        song.set_lfo(track, &id, l, Some(r))?;
        return Ok(Some(vec![format!("automated {track} {} \"{}\" ({where_}): {shown}", q.id, q.name)]));
    }
    if pts.is_empty() {
        return bad("give points like 9:0.5 (bar 9, value 0.5)");
    }
    let rx = rx!(r"\A(\d+(?:\.\d+)?)[:@](.+)\z");
    let mut points = vec![];
    for t in pts {
        let (pt, bend) = super::cmds::split_bend(t)?;
        let Some(m) = rx.captures(pt) else { return bad(format!("point '{t}': write bar:value, like 9:0.5 or 9:50%")) };
        let bar = py::parse_float(&m[1]).unwrap_or(0.0);
        let v = if q.read_only { return bad(format!("{} {}: read-only (the plugin sets it)", p.name, q.name)) } else { param_value(&q, &m[2], &p.name)? };
        points.push(AutoPoint { bar: Num::f(bar), value: Num::f(v), bend });
    }
    let shown = points.iter().map(|a| format!("{}:{}{}", py::g(a.bar.v), py::g(a.value.v), super::cmds::bend_text(a.bend))).collect::<Vec<_>>().join(", ");
    song.set_automation(track, &id, points, Some(r))?;
    Ok(Some(vec![format!("automated {track} {} \"{}\" ({where_}): {shown}", q.id, q.name)]))
}

fn desc_line(d: &PluginDesc) -> String {
    let v = if d.version.is_empty() { String::new() } else { format!(" {}", d.version) };
    format!("{}{v} | {} | {} {} | {}", d.name, d.vendor, d.format, kind_word(d), d.id)
}

fn param_line(p: &PluginParamDesc) -> String {
    let mut s = format!("  {} \"{}\" {}..{} (default {})", p.id, p.name, py::g(p.min), py::g(p.max), py::g(p.default));
    if p.steps > 0 {
        s.push_str(&format!(" {} steps", p.steps + 1));
    }
    if !p.unit.is_empty() {
        s.push_str(&format!(" {}", p.unit));
    }
    if !p.group.is_empty() {
        s.push_str(&format!(" [{}]", p.group));
    }
    if p.read_only {
        s.push_str(" read-only");
    }
    s
}

/// The plugin list, or the ones whose name, vendor, format, kind or category has every word.
pub(super) fn list_lines(s: &Session, words: &[String]) -> CR<Vec<String>> {
    let list = s.plugins.borrow_mut().list()?;
    let ws: Vec<String> = words.iter().map(|w| lower(w)).collect();
    let rows: Vec<String> = list
        .iter()
        .filter(|d| {
            let hay = lower(&format!("{} {} {} {} {}", d.name, d.vendor, d.format, d.kind, d.category));
            ws.iter().all(|w| hay.contains(w.as_str()))
        })
        .map(desc_line)
        .collect();
    if rows.is_empty() {
        return Ok(vec![if ws.is_empty() { "no plugins installed".to_string() } else { format!("no plugin has {}", words.join(" ")) }]);
    }
    let mut out = vec![format!("{} plugin{}: name version | vendor | format kind | id", rows.len(), if rows.len() == 1 { "" } else { "s" })];
    out.extend(rows);
    Ok(out)
}

/// The preset's name as the plugin lists it. `name` may be in another case or the last part of
/// a listed name, as `preset=` takes it; a name that fits none or several comes back as given.
fn listed_preset(s: &Session, id: &str, name: &str) -> String {
    let mut all = s.plugins.borrow_mut().presets(id).unwrap_or_default();
    all.extend(s.plugins.borrow_mut().sampled().unwrap_or_default().into_iter().filter(|d| d.plugin_id == id).map(|d| d.name));
    if all.iter().any(|n| n == name) {
        return name.to_string();
    }
    let lo = lower(name);
    let fits: Vec<&String> = all.iter().filter(|n| lower(n) == lo || n.rsplit('/').next().map(|b| lower(b) == lo).unwrap_or(false)).collect();
    match fits.as_slice() {
        [one] => (*one).clone(),
        _ => name.to_string(),
    }
}

/// What the sound test found about the pitch, or nothing when it left that open.
fn pitch_text(f: &SoundFacts) -> Option<String> {
    Some(match f.pitch.as_str() {
        "follows" => {
            // the words the instruments search uses for the same fact
            let way = if f.off_semis > 0 { "higher" } else { "lower" };
            let mut t = match (f.off_semis.abs(), f.off_semis % 12 == 0) {
                (0, _) => "sounds the note written".to_string(),
                (12, _) => format!("sounds an octave {way} than written"),
                (n, true) => format!("sounds {} octaves {way} than written", n / 12),
                (1, _) => format!("sounds 1 semitone {way} than written"),
                (n, false) => format!("sounds {n} semitones {way} than written"),
            };
            if f.off_cents.abs() >= 10.0 {
                t.push_str(&format!(", {} cents {}", f.off_cents.abs().round(), if f.off_cents > 0.0 { "sharp" } else { "flat" }));
            }
            t
        }
        "fixed" => "the same pitch on every key".to_string(),
        "many" => "more than one pitch on a key".to_string(),
        "none" => "no clear pitch".to_string(),
        _ => return None,
    })
}

/// What the sound test found, in the words `instruments` uses.
fn sound_text(f: &SoundFacts) -> String {
    if !f.sounds {
        return "no sound".to_string();
    }
    let mut t = format!("{}, {}, attack {} ms, plays notes {}-{}", f.tone, if f.sustains { "sustains" } else { "fades" }, f.attack_ms, f.low, f.high);
    if let Some(p) = pitch_text(f) {
        t.push_str(&format!(", {p}"));
    }
    t
}

/// The line under a loaded preset when the kept sound test found it silent.
fn silent_note(s: &Session, d_id: &str, plugin: &str, preset: &str) -> Option<String> {
    let name = listed_preset(s, d_id, preset);
    let f = s.plugins.borrow_mut().kept_sound(d_id, Some(&name))?;
    (!f.sounds).then(|| format!("  this preset made no sound in the sound test (plugins \"{plugin}\" test \"{name}\" tests it again)"))
}

/// `plugins <name or id> test "<preset>" ...`: test those sounds now, whatever is kept.
/// `plugins <name or id> test`: drop the plugin's kept results, so its sounds are tested again.
fn test_sounds(s: &mut Session, d: &PluginDesc, presets: &[String]) -> CR<Vec<String>> {
    if d.kind != "instrument" {
        return bad(format!("{} is an effect; the sound test is for instruments", d.name));
    }
    if s.dry {
        return Ok(vec![format!("{}: the sound test runs when this command does", d.name)]);
    }
    if presets.is_empty() {
        let n = s.plugins.borrow_mut().forget_sounds(&d.id)?;
        return Ok(vec![format!("{}: {n} kept test result{} dropped; its sounds are tested again in the background while the editor is open", d.name, if n == 1 { "" } else { "s" })]);
    }
    let mut out = vec![];
    for p in presets {
        let name = listed_preset(s, &d.id, p);
        let Some(f) = s.plugins.borrow_mut().test_sound(&d.id, Some(&name))? else {
            return bad("this program can't test sounds");
        };
        out.push(format!("{} preset \"{name}\": {}", d.name, sound_text(&f)));
    }
    Ok(out)
}

/// `plugins`, `plugins <words>`, `plugins <name or id> [format=] [<words>]` (its parameters),
/// `plugins <name or id> presets`, `plugins <name or id> test ["<preset>" ...]`.
pub(super) fn c_plugins(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let x = split_args(a, &[], Some(&["format"]))?;
    let fmt = x.kv.get("format").map(|f| f.as_str());
    if x.pos.is_empty() {
        return list_lines(s, &[]);
    }
    let d = match resolve(s, &x.pos[0], fmt) {
        Ok(d) => d,
        Err(_) if fmt.is_none() => return list_lines(s, &x.pos),
        Err(e) => return Err(e),
    };
    let rest = &x.pos[1..];
    if rest.first().map(|w| w == "presets").unwrap_or(false) {
        let ps = s.plugins.borrow_mut().presets(&d.id)?;
        let mut out = vec![format!("{}: {} factory preset{}", desc_line(&d), ps.len(), if ps.len() == 1 { "" } else { "s" })];
        out.extend(ps.iter().map(|p| format!("  {p}")));
        return Ok(out);
    }
    if rest.first().map(|w| w == "test").unwrap_or(false) {
        return test_sounds(s, &d, &rest[1..]);
    }
    let ps = params_of(s, &d.id)?;
    let ws: Vec<String> = rest.iter().map(|w| lower(w)).collect();
    let shown: Vec<&PluginParamDesc> = ps.iter().filter(|p| ws.iter().all(|w| lower(&format!("{} {}", p.name, p.group)).contains(w.as_str()))).collect();
    let mut out = vec![desc_line(&d)];
    out.push(if ws.is_empty() {
        format!("{} parameters: id \"name\" min..max (default)", ps.len())
    } else {
        format!("{} of {} parameters have {}: id \"name\" min..max (default)", shown.len(), ps.len(), rest.join(" "))
    });
    out.extend(shown.into_iter().map(param_line));
    Ok(out)
}

// ---------------------------------------------------------------- built-in instruments

/// Apply built-in options (`preset=`, `sample=`, `pads=`, `pad<n>=`, `<param>=<value>|default`)
/// to `p`, in the order given; a preset goes first and clears the values set before it.
fn builtin_apply(song: &Song, track: &str, p: &mut PluginInst, sets: &[(String, String)], notes: &mut Vec<String>) -> CR<()> {
    let list = format!("fx {track} show {INSTRUMENT_FX}");
    let kind = crate::builtin::kind_of(&p.id).unwrap_or("synth");
    let ps = crate::builtin::params(kind);
    let sample_ok = |n: &str| -> CR<String> {
        let n = py::strip(n).to_string();
        if ["", "none"].contains(&n.as_str()) {
            return Ok(String::new());
        }
        let base = n.split('.').next().unwrap_or("");
        if !song.samples.contains_key(base) {
            return bad(format!("no sample '{base}'; add it with: sample {base} <library id | file>"));
        }
        Ok(n)
    };
    let what = p.name.to_lowercase();
    for (_, v) in sets.iter().filter(|(k, _)| k.eq_ignore_ascii_case("preset")) {
        if kind != "synth" {
            return bad(format!("preset=: the {what} has no presets"));
        }
        let v = py::strip(v);
        if ["", "none", "default"].contains(&v) {
            p.preset.clear();
        } else {
            let Some(n) = crate::builtin::preset_name(kind, v) else {
                return bad(format!("preset={v}: use one of {}", crate::builtin::presets(kind).join(", ")));
            };
            p.preset = n.to_string();
        }
        p.params.clear();
        notes.push(format!("  preset {}", if p.preset.is_empty() { "cleared (the synth's defaults)" } else { &p.preset }));
    }
    for (k, v) in sets.iter().filter(|(k, _)| !k.eq_ignore_ascii_case("preset")) {
        let lk = k.to_lowercase();
        if lk == "sample" {
            if kind != "sampler" {
                return bad(format!("sample=: the {what} has no single sample{}", if kind == "drums" { "; set its pads with pad1=<sample> ..." } else { "" }));
            }
            let n = sample_ok(v)?;
            p.samples = if n.is_empty() { vec![] } else { vec![n] };
            continue;
        }
        if lk == "pads" {
            if kind != "drums" {
                return bad("pads=: only the drum sampler has pads");
            }
            let mut out = vec![];
            for n in v.split(',') {
                out.push(sample_ok(n)?);
            }
            if out.len() > crate::builtin::PADS {
                return bad(format!("pads=: the drum sampler has {} pads, got {}", crate::builtin::PADS, out.len()));
            }
            while out.last().map(|x| x.is_empty()).unwrap_or(false) {
                out.pop();
            }
            p.samples = out;
            continue;
        }
        if let Some(n) = lk.strip_prefix("pad").filter(|n| !n.is_empty() && py::is_digits(n)) {
            if kind != "drums" {
                return bad(format!("{k}=: only the drum sampler has pads"));
            }
            let i: usize = n.parse().unwrap_or(0);
            if !(1..=crate::builtin::PADS).contains(&i) {
                return bad(format!("{k}=: the pads are pad1 to pad{}", crate::builtin::PADS));
            }
            let n = sample_ok(v)?;
            if p.samples.len() < i {
                p.samples.resize(i, String::new());
            }
            p.samples[i - 1] = n;
            while p.samples.last().map(|x| x.is_empty()).unwrap_or(false) {
                p.samples.pop();
            }
            continue;
        }
        // an instrument loaded by name: its six parameters, by any of their usual words
        let k: &str = match (kind, lk.replace('_', " ").as_str()) {
            (crate::builtin::INSTRUMENT, "gain" | "level") => "Volume",
            (crate::builtin::INSTRUMENT, "filter cutoff" | "filter" | "brightness") => "Cutoff",
            (crate::builtin::INSTRUMENT, "tuning" | "pitch") => "Tune",
            (crate::builtin::INSTRUMENT, "velocity" | "vel" | "velocity sens") => "Velocity sensitivity",
            _ => k,
        };
        // a small instrument with no name like it: every name it has
        let spaced = lk.replace('_', " ");
        let small = kind == crate::builtin::INSTRUMENT || crate::builtin::generated_kind(kind).is_some();
        if small && !py::is_digits(k) && !ps.iter().any(|q| lower(&q.name).contains(&spaced) || lower(&q.name).contains(&lower(k))) {
            return bad(format!("{} has no parameter '{k}'; it has {} ({list} shows their values and ranges)", p.name, ps.iter().map(|q| lower(&q.name)).collect::<Vec<_>>().join(", ")));
        }
        let q = find_param(&ps, k, &p.name, &list, true)?;
        if v == "default" {
            p.params.retain(|x| x.id != q.id);
            continue;
        }
        let val = param_value(q, v, &p.name)?;
        p.set_param(q.id, &q.name, val);
    }
    // values equal to the preset's are left out, so the file says only what differs
    let base = crate::builtin::base_values(p);
    p.params.retain(|x| base.get(x.id as usize).map(|b| *b != x.value.v).unwrap_or(true));
    p.params.sort_by_key(|x| x.id);
    Ok(())
}

fn pairs(vals: &[String]) -> CR<Vec<(String, String)>> {
    let mut out = vec![];
    for v in vals {
        let Some((k, val)) = v.rsplit_once('=') else {
            return bad(format!("'{v}': name it like <parameter>=<value> (quote names with spaces: \"Filter 1 cutoff\"=800)"));
        };
        out.push((py::strip(k).to_string(), val.to_string()));
    }
    Ok(out)
}

/// `track set <t> instrument=sfz:"<full path>" [<param>=]`: the track plays the SFZ file
/// (docs/sfz.md). The song keeps the path and reads the file again when it opens.
fn set_sfz(s: &mut Session, track: &str, path: &str, extra: &[String]) -> CR<Vec<String>> {
    let path = path.trim().replace('\\', "/");
    let p = std::path::Path::new(&path);
    if !p.is_absolute() || !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("sfz")) {
        return bad(format!("instrument=sfz:\"{path}\": give the .sfz file's full path, like sfz:\"D:/Samples/Piano/piano.sfz\""));
    }
    let sfz = crate::sfz::load(p).map_err(CmdError::Bad)?;
    if sfz.regions.is_empty() {
        return bad(format!("{} has no regions this player can play", sfz.name));
    }
    let mut out = set_builtin(s, track, &crate::sfz::plugin_id(p), &sfz.name, extra)?;
    out.extend(sfz.notes().into_iter().map(|n| format!("  {n}")));
    Ok(out)
}

/// The key of a new built-in instrument: `<kind>_<track>` (`synth_keys`), with `_2`, `_3`, ...
/// when that is taken. The same commands give the same file.
fn builtin_key(song: &Song, id: &str, track: &str) -> String {
    // `synth_keys`; an instrument loaded by name: its own id, `grand_piano_keys`; an SFZ file:
    // `sfz_keys`
    let kind = if crate::sfz::path_of(id).is_some() { "sfz" } else { id.rsplit(':').next().filter(|w| !w.is_empty()).unwrap_or("inst") };
    let base = format!("{kind}_{track}");
    let mut k = base.clone();
    let mut n = 2;
    while song.plugins.contains_key(&k) {
        k = format!("{base}_{n}");
        n += 1;
    }
    k
}

/// `track set <t> instrument=synth|drums|sampler [preset=] [sample=] [pads=] [pad<n>=] [<param>=]`,
/// and `instrument="<instrument name>" [<param>=]` (`named.rs`).
/// The same kind again keeps its sound and applies the options on top.
fn set_builtin(s: &mut Session, track: &str, id: &str, name: &str, extra: &[String]) -> CR<Vec<String>> {
    let sets = pairs(extra)?;
    let song = s.need()?;
    let t = song.track(track)?;
    if t.kind != "track" {
        return bad(format!("'{track}' is a {} track; instruments go on plain tracks", t.kind));
    }
    let old = t.instrument.clone();
    let same = song.instrument(track).map(|o| o.id == id).unwrap_or(false);
    let mut inst = match song.instrument(track).filter(|_| same) {
        Some(o) => o.clone(),
        None => PluginInst {
            key: builtin_key(song, id, track),
            name: name.to_string(),
            id: id.to_string(),
            format: "builtin".into(),
            vendor: String::new(),
            version: String::new(),
            state: String::new(),
            preset: String::new(),
            samples: vec![],
            params: vec![],
            key_from: String::new(),
            multi_out: false,
        },
    };
    let mut notes = vec![];
    builtin_apply(song, track, &mut inst, &sets, &mut notes)?;
    let song = s.need_mut()?;
    let key = inst.key.clone();
    let backup = song.clone();
    song.plugins.insert(key.clone(), inst);
    let mut cleared = 0;
    for c in song.clips.iter_mut().filter(|c| c.track == track && c.is_note()) {
        if !c.sample.is_empty() {
            c.sample.clear();
            cleared += 1;
        }
    }
    if !old.is_empty() && !same {
        song.automation.retain(|a| !(a.track == track && a.fx == Some(FxRef::Name(INSTRUMENT_FX.into()))));
        song.automation_clips.retain(|c| !(c.track == track && c.fx == Some(FxRef::Name(INSTRUMENT_FX.into()))));
    }
    if let Err(e) = song.set_track(track, |t| t.instrument = key.clone()).and_then(|_| song.validate()) {
        *song = backup;
        return Err(CmdError::Bad(e));
    }
    let mut out = vec![format!("{track} instrument: {}", desc_text(&song.plugins[&key]))];
    out.extend(notes);
    out.push(format!("  {}", inst_line(&song.plugins[&key])));
    if cleared > 0 {
        out.push(format!("  {cleared} note clip{} now play it (their samples are off)", if cleared == 1 { "" } else { "s" }));
    }
    Ok(out)
}

/// `fx <t> set instrument ...` on a built-in instrument.
fn builtin_set(s: &mut Session, track: &str, key: &str, vals: &[String]) -> CR<Vec<String>> {
    let sets = pairs(vals)?;
    let song = s.need()?;
    let mut p = song.plugins[key].clone();
    let mut notes = vec![];
    builtin_apply(song, track, &mut p, &sets, &mut notes)?;
    let song = s.need_mut()?;
    song.plugins.insert(key.to_string(), p);
    song.validate()?;
    let mut out = vec![format!("{track} instrument: {}", desc_text(&song.plugins[key]))];
    out.extend(notes);
    out.push(format!("  {}", inst_line(&song.plugins[key])));
    Ok(out)
}
