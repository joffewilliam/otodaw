//! `resample synth`: a sound of the song's genre for one part, made with the app's own synth and
//! instruments and kept as a sample. The genre's sounds are in `tools/music/sound_recipes/<genre
//! id>.toml` (its comments describe the format):
//!
//! - a synth part (growl, sub, lead, pad, fx): a recipe is picked (or named with `recipe=`), its
//!   ranges are drawn with the seed, and the values go on a fresh synth;
//! - `drums.<piece>`: one of the piece's choices, a synth preset or an instrument file on a note;
//! - another part (piano, strings, ...): one of the part's instrument files.
//!
//! The level is set so the test note (or chord) peaks at `TARGET_PEAK_DB`, then one held note is
//! rendered. Nothing is random but the seed's draws, so a seed always makes the same sound.

use crate::edits::pyrandom::PyRandom;
use crate::edits::BuildError;
use engine::{Device, Event, ParamInfo, ProcessCtx, Transport};
use instruments::Synth;
use music_model::instfile::Def;
use regex::Regex;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use toml::{Table, Value};

/// Where the test note of every sound peaks.
pub const TARGET_PEAK_DB: f64 = -12.0;
/// The notes are played at MIDI velocity 100.
const VELOCITY: f32 = 100.0 / 127.0;
const SR: f64 = crate::samples::SR as f64;
const BLOCK: usize = 512;
/// Raise when what a recipe makes changes for the same file, so kept samples are built again.
pub const VERSION: i64 = 1;

const SYNTH_PARTS: [&str; 5] = ["growl", "sub", "lead", "pad", "fx"];
const OSCS: [&str; 3] = ["A", "B", "C"];
const RECIPE_KEYS: [&str; 7] = ["words", "weight", "test_note", "test_chord", "set", "draw", "mod"];
const MOD_SLOTS: usize = 8;

/// The part names the plans use for the synth parts.
fn alias(part: &str) -> &str {
    match part {
        "bass" | "mid_bass" => "growl",
        "riser" | "impact" => "fx",
        "melody" | "hook" => "lead",
        p => p,
    }
}

/// One genre's sounds.
pub struct Recipes {
    path: PathBuf,
    text: String,
    doc: Table,
}

/// What makes a chosen sound.
enum Source {
    /// Values set on a fresh synth, in order.
    Synth(Vec<(u32, f64)>),
    /// A synth preset.
    Preset(String),
    /// An instrument file.
    Instrument(Arc<Def>),
}

/// A sound picked for a part.
pub struct Sound {
    /// What it is, for messages: `growl fm_gun_metal`, `drums.kick Synth kick`.
    pub name: String,
    source: Source,
    /// The keys played together for the level.
    test_keys: Vec<u8>,
    /// The note a drum piece plays.
    pub note: Option<i64>,
}

impl Recipes {
    /// The sounds of genre `genre_id` in `dir`.
    pub fn load(dir: &Path, genre_id: &str) -> Result<Recipes, String> {
        let path = dir.join(format!("{genre_id}.toml"));
        if !path.is_file() {
            return Err(format!("no synth sounds for the genre '{genre_id}' yet"));
        }
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let doc: Table = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Recipes { path, text, doc })
    }

    fn err(&self, what: &str, text: impl std::fmt::Display) -> String {
        let file = self.path.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
        format!("{file} {what}: {text}")
    }

    /// The parts `resample synth` takes for this genre: the synth parts, `drums.<piece>`, the
    /// instrument parts.
    pub fn parts(&self) -> Vec<String> {
        let mut out = vec![];
        for (k, v) in &self.doc {
            match (k.as_str(), v) {
                ("drums", Value::Table(t)) => out.extend(t.keys().map(|p| format!("drums.{p}"))),
                ("instruments", Value::Table(t)) => out.extend(t.keys().cloned()),
                (_, Value::Table(_)) => out.push(k.clone()),
                _ => {}
            }
        }
        out
    }

    /// The synth recipes of each synth part, in file order.
    pub fn synth_recipes(&self) -> Vec<(String, Vec<String>)> {
        self.doc
            .iter()
            .filter(|(k, v)| k.as_str() != "drums" && k.as_str() != "instruments" && v.is_table())
            .map(|(k, v)| (k.clone(), v.as_table().map(|t| t.keys().cloned().collect()).unwrap_or_default()))
            .collect()
    }

    fn unknown_part(&self, part: &str) -> String {
        format!("no sound for the part '{part}'; parts: {}", self.parts().join(", "))
    }

    /// Picks the sound for `part`. `recipe`: a synth part's recipe by name; else `words` weigh
    /// the recipes. The seed's draws come from `rng`.
    pub fn choose(&self, part: &str, words: &str, recipe: Option<&str>, rng: &mut PyRandom, bpm: f64) -> Result<Sound, String> {
        if let Some(piece) = part.strip_prefix("drums.") {
            no_recipe(recipe, part)?;
            let pieces = self.doc.get("drums").and_then(|d| d.as_table()).ok_or_else(|| self.unknown_part(part))?;
            let choices = pieces.get(piece).ok_or_else(|| self.unknown_part(part))?;
            let what = format!("drums.{piece}");
            let list = choices.get("choices").and_then(|c| c.as_array()).filter(|a| !a.is_empty()).ok_or_else(|| self.err(&what, "needs a list of choices"))?;
            let c = &list[rng.choice(list.len())?];
            let note = c.get("note").and_then(|n| n.as_integer()).filter(|n| (0..=127).contains(n)).ok_or_else(|| self.err(&what, "each choice needs a note from 0 to 127"))?;
            let source = match (c.get("synth").and_then(|s| s.as_str()), c.get("instrument").and_then(|s| s.as_str())) {
                (Some(p), None) => preset(p).map_err(|e| self.err(&what, e))?,
                (None, Some(id)) => Source::Instrument(instrument(id)?),
                _ => return Err(self.err(&what, "each choice needs a synth preset or an instrument")),
            };
            let name = format!("{what} {}", source_name(&source));
            return Ok(Sound { name, source, test_keys: vec![note as u8], note: Some(note) });
        }
        let pk = alias(part);
        if pk == "drums" {
            let pieces: Vec<String> = self.parts().into_iter().filter(|p| p.starts_with("drums.")).collect();
            return Err(format!("drums are several sounds; use one piece: {}", pieces.join(", ")));
        }
        if let Some(list) = self.doc.get("instruments").and_then(|i| i.get(pk)) {
            no_recipe(recipe, part)?;
            let what = format!("instruments.{pk}");
            let ids = list.as_array().filter(|a| !a.is_empty() && a.iter().all(|x| x.is_str())).ok_or_else(|| self.err(&what, "needs a list of instrument names"))?;
            let def = instrument(ids[rng.choice(ids.len())?].as_str().unwrap_or_default())?;
            // the level is set on the middle of what it plays
            let mid = ((def.range.0 as u16 + def.range.1 as u16) / 2) as u8;
            let name = format!("{pk} {}", def.name);
            return Ok(Sound { name, source: Source::Instrument(def), test_keys: vec![mid], note: None });
        }
        if !SYNTH_PARTS.contains(&pk) && !self.doc.get(pk).is_some_and(|t| t.is_table()) {
            return Err(self.unknown_part(part));
        }
        let table = self.doc.get(pk).and_then(|t| t.as_table()).filter(|t| !t.is_empty()).ok_or_else(|| self.unknown_part(part))?;
        let name = match recipe {
            Some(r) => r.to_string(),
            None => pick_recipe(table, words, rng)?,
        };
        let r = table.get(&name).and_then(|r| r.as_table()).ok_or_else(|| format!("no {pk} recipe '{name}'; recipes: {}", table.keys().cloned().collect::<Vec<_>>().join(", ")))?;
        let what = format!("{pk}.{name}");
        let (values, test_keys) = synth_values(r, rng, bpm).map_err(|e| self.err(&what, e))?;
        Ok(Sound { name: format!("{pk} {name}"), source: Source::Synth(values), test_keys, note: None })
    }

    /// What a sound of `part` is made from, for the sample's cache key: the file, and the
    /// instrument files the part can pick (changed or installed ones make a new key).
    pub fn key(&self, part: &str) -> String {
        let mut h = Sha256::new();
        h.update(VERSION.to_le_bytes());
        h.update(self.text.as_bytes());
        let mut ids: Vec<&str> = vec![];
        if let Some(piece) = part.strip_prefix("drums.") {
            let list = self.doc.get("drums").and_then(|d| d.get(piece)).and_then(|p| p.get("choices")).and_then(|c| c.as_array());
            ids.extend(list.into_iter().flatten().filter_map(|c| c.get("instrument").and_then(|i| i.as_str())));
        } else if let Some(list) = self.doc.get("instruments").and_then(|i| i.get(alias(part))).and_then(|l| l.as_array()) {
            ids.extend(list.iter().filter_map(|i| i.as_str()));
        }
        if !ids.is_empty() {
            let lib = music_model::instfile::library();
            for id in ids {
                h.update(id.as_bytes());
                h.update(lib.get(id).map(|d| d.stamp.as_str()).unwrap_or("missing").as_bytes());
            }
        }
        h.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }
}

fn no_recipe(recipe: Option<&str>, part: &str) -> Result<(), String> {
    match recipe {
        Some(_) => Err(format!("recipe= is for the synth parts ({}), not {part}", SYNTH_PARTS.join(", "))),
        None => Ok(()),
    }
}

fn preset(name: &str) -> Result<Source, String> {
    let info = instruments::synth::presets::info(name).ok_or_else(|| format!("no synth preset '{name}'"))?;
    Ok(Source::Preset(info.name.to_string()))
}

fn instrument(id: &str) -> Result<Arc<Def>, String> {
    music_model::instfile::library().get(id).cloned().ok_or_else(|| format!("the instrument '{id}' isn't installed"))
}

fn source_name(s: &Source) -> String {
    match s {
        Source::Synth(_) => "synth".into(),
        Source::Preset(p) => p.clone(),
        Source::Instrument(d) => d.name.clone(),
    }
}

/// A weighted choice; each recipe word found in `words` multiplies its weight by 4.
pub fn pick_recipe(table: &Table, words: &str, rng: &mut PyRandom) -> Result<String, String> {
    let ws: std::collections::HashSet<String> = Regex::new("[a-z]+").unwrap().find_iter(&words.to_lowercase()).map(|m| m.as_str().to_string()).collect();
    let mut names: Vec<&String> = table.keys().collect();
    names.sort();
    let weights: Vec<f64> = names
        .iter()
        .map(|n| {
            let r = &table[n.as_str()];
            let hits = r.get("words").and_then(|w| w.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).filter(|w| ws.contains(*w)).count()).unwrap_or(0);
            let w = r.get("weight").and_then(|w| w.as_float().or_else(|| w.as_integer().map(|i| i as f64))).unwrap_or(1.0);
            w * 4f64.powi(hits as i32)
        })
        .collect();
    Ok(names[rng.choices_weighted(&weights)?].clone())
}

/// A recipe value: [lo, hi] numbers drawn evenly (whole numbers if both ends are), a list of
/// names picks one, anything else as it is.
fn draw(v: &Value, rng: &mut PyRandom, key: &str) -> Result<Value, String> {
    let Value::Array(a) = v else { return Ok(v.clone()) };
    let num = |x: &Value| x.as_float().or_else(|| x.as_integer().map(|i| i as f64));
    if a.len() == 2 && a.iter().all(|x| num(x).is_some()) {
        return Ok(match (&a[0], &a[1]) {
            (Value::Integer(lo), Value::Integer(hi)) => Value::Integer(rng.randint(*lo, *hi)?),
            (lo, hi) => Value::Float(music_model::py::round(rng.uniform(num(lo).unwrap(), num(hi).unwrap()), 4)),
        });
    }
    if !a.is_empty() && a.iter().all(|x| x.is_str()) {
        return Ok(a[rng.choice(a.len())?].clone());
    }
    Err(format!("'{key}': a range is two numbers or a list of names"))
}

/// The synth's controls by name.
struct Controls(Vec<ParamInfo>);

impl Controls {
    fn get(&self, name: &str) -> Result<&ParamInfo, String> {
        self.0.iter().find(|p| p.name.eq_ignore_ascii_case(name)).ok_or_else(|| format!("the synth has no control '{name}'"))
    }
}

/// The names a choice control takes, or none for a number or a switch.
fn choice_names(p: &ParamInfo) -> Option<Vec<&'static str>> {
    (p.steps.is_some() && p.unit.contains(", ")).then(|| p.unit.split(", ").collect())
}

fn is_switch(p: &ParamInfo) -> bool {
    p.steps == Some(2) && p.unit.is_empty() && p.min == 0.0 && p.max == 1.0
}

/// A note value ("1/8", "4/1", "1/8T", "1/4D") in milliseconds at `bpm`.
fn note_value_ms(value: &str, bpm: f64) -> Option<f64> {
    let c = Regex::new(r"^(\d+)/(\d+)([TD]?)$").unwrap().captures(value.trim())?;
    let (a, b): (f64, f64) = (c[1].parse().ok()?, c[2].parse().ok()?);
    if b == 0.0 {
        return None;
    }
    let beats = 4.0 * a / b * if &c[3] == "T" { 2.0 / 3.0 } else if &c[3] == "D" { 1.5 } else { 1.0 };
    Some(beats * 60000.0 / bpm)
}

/// The control's plain value for recipe value `v`.
fn control_value(p: &ParamInfo, v: &Value, bpm: f64) -> Result<f64, String> {
    let name = &p.name;
    if let Some(names) = choice_names(p) {
        let s = v.as_str().ok_or_else(|| format!("'{name}' is one of: {}", names.join(", ")))?;
        let i = names.iter().position(|n| n.eq_ignore_ascii_case(s)).ok_or_else(|| format!("'{name}' is one of: {}, not '{s}'", names.join(", ")))?;
        return Ok(p.min + i as f64);
    }
    if is_switch(p) {
        return match v {
            Value::Boolean(b) => Ok(*b as u8 as f64),
            Value::String(s) if s == "on" => Ok(1.0),
            Value::String(s) if s == "off" => Ok(0.0),
            _ => Err(format!("'{name}' is on or off")),
        };
    }
    let x = match v {
        Value::Integer(i) => *i as f64,
        Value::Float(f) => *f,
        // a time as a note value; longer than the control goes is its longest
        Value::String(s) if p.unit == "ms" => return note_value_ms(s, bpm).map(|ms| ms.min(p.max)).ok_or_else(|| format!("'{name}': '{s}' is not a time in ms or a note value like 1/8 or 4/1")),
        _ => return Err(format!("'{name}' is a number")),
    };
    if !x.is_finite() || x < p.min || x > p.max {
        return Err(format!("'{name}' = {x} is outside {} to {}", p.min, p.max));
    }
    if p.steps.is_some() && x.fract() != 0.0 {
        return Err(format!("'{name}' is a whole number"));
    }
    Ok(x)
}

/// A recipe's values on a fresh synth (in the order to set them) and its test keys.
fn synth_values(r: &Table, rng: &mut PyRandom, bpm: f64) -> Result<(Vec<(u32, f64)>, Vec<u8>), String> {
    if let Some(k) = r.keys().find(|k| !RECIPE_KEYS.contains(&k.as_str())) {
        return Err(format!("unknown key '{k}'"));
    }
    let controls = Controls(Synth::new().params());
    let mut values: Vec<(u32, f64)> = vec![];
    // repeatable: oscillators start at their set phase
    for o in OSCS {
        values.push((controls.get(&format!("{o} random phase"))?.id, 0.0));
    }
    // "<osc> ratio" and "<osc> offset" per oscillator
    let mut tuning: [(Option<f64>, f64); 3] = [(None, 0.0); 3];
    let mut put = |k: &str, v: &Value, values: &mut Vec<(u32, f64)>| -> Result<(), String> {
        if let Some((o, what)) = k.split_once(' ').filter(|(_, w)| *w == "ratio" || *w == "offset") {
            let i = OSCS.iter().position(|x| *x == o).ok_or_else(|| format!("'{k}': no oscillator '{o}'"))?;
            let x = v.as_float().or_else(|| v.as_integer().map(|i| i as f64)).ok_or_else(|| format!("'{k}' is a number"))?;
            if what == "ratio" {
                if !(x > 0.0 && x.is_finite()) {
                    return Err(format!("'{k}' is a number above 0"));
                }
                tuning[i].0 = Some(x);
            } else {
                tuning[i].1 = x;
            }
            return Ok(());
        }
        let p = controls.get(k)?;
        values.push((p.id, control_value(p, v, bpm)?));
        Ok(())
    };
    let table = |k: &str| -> Result<Option<&Table>, String> {
        match r.get(k) {
            None => Ok(None),
            Some(Value::Table(t)) => Ok(Some(t)),
            Some(_) => Err(format!("'{k}' is a table of controls")),
        }
    };
    for (k, v) in table("set")?.into_iter().flatten() {
        put(k, v, &mut values)?;
    }
    for (k, v) in table("draw")?.into_iter().flatten() {
        let x = draw(v, rng, k)?;
        put(k, &x, &mut values)?;
    }
    for (i, (ratio, offset)) in tuning.iter().enumerate() {
        if ratio.is_none() && *offset == 0.0 {
            continue;
        }
        let cents = 1200.0 * ratio.unwrap_or(1.0).log2() + offset;
        let semis = cents / 100.0;
        let oct = (semis / 12.0).trunc().clamp(-4.0, 4.0);
        let rest = semis - 12.0 * oct;
        let st = rest.round();
        if st.abs() > 24.0 {
            return Err(format!("'{} ratio' is out of the oscillator's range", OSCS[i]));
        }
        let o = OSCS[i];
        values.push((controls.get(&format!("{o} octave"))?.id, oct));
        values.push((controls.get(&format!("{o} semitones"))?.id, st));
        values.push((controls.get(&format!("{o} fine"))?.id, (rest - st) * 100.0));
    }
    let mods = match r.get("mod") {
        None => vec![],
        Some(Value::Array(a)) => a.clone(),
        Some(_) => return Err("'mod' is a list of mod slots".into()),
    };
    if mods.len() > MOD_SLOTS {
        return Err(format!("the synth has {MOD_SLOTS} mod slots, the recipe uses {}", mods.len()));
    }
    for (i, m) in mods.iter().enumerate() {
        let n = i + 1;
        for (field, control) in [("source", "source"), ("target", "target"), ("amount", "amount")] {
            let v = m.get(field).ok_or_else(|| format!("mod slot {n} needs a {field}"))?;
            let x = draw(v, rng, &format!("mod {n} {field}"))?;
            let p = controls.get(&format!("Mod {n} {control}"))?;
            values.push((p.id, control_value(p, &x, bpm)?));
        }
    }
    let note = r.get("test_note").and_then(|n| n.as_integer()).filter(|n| (0..=127).contains(n)).ok_or("needs a test_note from 0 to 127")?;
    let chord: Vec<i64> = match r.get("test_chord") {
        None => vec![0],
        Some(c) => c.as_array().filter(|a| !a.is_empty()).map(|a| a.iter().map(|x| x.as_integer()).collect::<Option<Vec<_>>>()).flatten().ok_or("test_chord is a list of whole numbers")?,
    };
    let keys = chord.iter().map(|i| u8::try_from(note + i).map_err(|_| "test_chord goes past the notes".to_string())).collect::<Result<Vec<u8>, String>>()?;
    Ok((values, keys))
}

impl Sound {
    /// The device that plays it, ready to load `keys`, and its release in seconds.
    fn device(&self, keys: &[u8]) -> Result<(Box<dyn Device>, f64), String> {
        let synth_release = |s: &Synth| s.param_id("Amp release").map(|id| s.param(id) / 1000.0).unwrap_or(0.0);
        Ok(match &self.source {
            Source::Synth(values) => {
                let mut s = Synth::new();
                for (id, v) in values {
                    s.set_param(*id, *v);
                }
                let rel = synth_release(&s);
                (Box::new(s), rel)
            }
            Source::Preset(name) => {
                let s = Synth::preset(name).ok_or_else(|| format!("no synth preset '{name}'"))?;
                let rel = synth_release(&s);
                (Box::new(s), rel)
            }
            Source::Instrument(def) => {
                let notes: Vec<(u8, f32)> = keys.iter().map(|k| (*k, VELOCITY)).collect();
                if let Some(e) = crate::instfile::outside(def, &notes).into_iter().next() {
                    return Err(e);
                }
                let (s, _zones, problems) = crate::instfile::device(def, crate::instfile::Load::Now(&notes));
                if let Some(e) = problems.into_iter().next() {
                    return Err(e);
                }
                (Box::new(s), def.envelope.release_ms / 1000.0)
            }
        })
    }

    /// One note held `hold` seconds, at the level the test note sets.
    pub fn render(&self, note: i64, hold: f64, bpm: f64) -> Result<[Vec<f32>; 2], BuildError> {
        if !hold.is_finite() || hold <= 0.0 {
            return Err(BuildError::User("beats= must be above 0".into()));
        }
        let key = u8::try_from(note).ok().filter(|k| *k <= 127).ok_or_else(|| BuildError::User(format!("note {note} is outside the MIDI notes 0 to 127")))?;
        // the level: the test keys held past the attack
        let (mut dev, release) = self.device(&self.test_keys).map_err(BuildError::User)?;
        let attack = match &self.source {
            Source::Synth(_) | Source::Preset(_) => dev.params().iter().find(|p| p.name == "Amp attack").map(|p| dev.param(p.id) / 1000.0).unwrap_or(0.0),
            Source::Instrument(def) => def.envelope.attack_ms / 1000.0,
        };
        let test_hold = f64::max(1.0, attack + 0.5);
        let tail = f64::max(1.0, release + 0.25);
        let [l, r] = play(dev.as_mut(), &self.test_keys, test_hold, test_hold + tail, bpm);
        let peak = crate::analysis::peak([&l, &r]) as f64;
        if !(peak >= 1e-5) {
            return Err(BuildError::Internal(format!("{}: the test note is silent", self.name)));
        }
        let gain = crate::edits::ops::db2a(music_model::py::round(TARGET_PEAK_DB - 20.0 * peak.log10(), 1)) as f32;
        let (mut dev, _) = self.device(&[key]).map_err(BuildError::User)?;
        let [mut l, mut r] = play(dev.as_mut(), &[key], hold, hold + tail, bpm);
        l.iter_mut().chain(r.iter_mut()).for_each(|v| *v *= gain);
        Ok([l, r])
    }
}

/// `keys` played together on `dev` from the start, released at `hold` seconds; `len` seconds
/// of it, with the device's latency taken off the front.
fn play(dev: &mut dyn Device, keys: &[u8], hold: f64, len: f64, bpm: f64) -> [Vec<f32>; 2] {
    dev.prepare(SR, BLOCK);
    dev.reset();
    let lat = dev.latency() as usize;
    let n = (len * SR) as usize;
    let total = n + lat;
    let off_at = ((hold * SR) as usize).min(n.saturating_sub(1));
    let zero = vec![0f32; BLOCK];
    let (mut l, mut r) = (vec![0f32; BLOCK], vec![0f32; BLOCK]);
    let mut out = [Vec::with_capacity(total), Vec::with_capacity(total)];
    let mut done = 0;
    let mut events = Vec::with_capacity(keys.len());
    while done < total {
        let m = BLOCK.min(total - done);
        events.clear();
        for (i, k) in keys.iter().enumerate() {
            let id = i as u32 + 1;
            if done == 0 {
                events.push(Event::NoteOn { offset: 0, key: *k, velocity: VELOCITY, channel: 0, id });
            }
            if (done..done + m).contains(&off_at) {
                events.push(Event::NoteOff { offset: (off_at - done) as u32, key: *k, channel: 0, id, velocity: 0.0 });
            }
        }
        let beat = done as f64 / SR * bpm / 60.0;
        let bar = (beat / 4.0).floor();
        let t = Transport { playing: true, frame: done as i64, sample_rate: SR, bpm, beat, bar: bar as i64, bar_start_beat: bar * 4.0, sig_num: 4, sig_den: 4, loop_range: None, pieces: Default::default() };
        dev.process(ProcessCtx { frames: m, input: [&zero[..m], &zero[..m]], output: [&mut l[..m], &mut r[..m]], sidechain: None, events: &events, automation: &[], transport: &t });
        out[0].extend_from_slice(&l[..m]);
        out[1].extend_from_slice(&r[..m]);
        done += m;
    }
    for c in &mut out {
        c.drain(..lat.min(c.len()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recipes(text: &str) -> Recipes {
        Recipes { path: PathBuf::from("t.toml"), text: text.into(), doc: toml::from_str(text).unwrap() }
    }

    #[test]
    fn note_values() {
        assert_eq!(note_value_ms("1/4", 120.0), Some(500.0));
        assert_eq!(note_value_ms("4/1", 120.0), Some(8000.0));
        assert!((note_value_ms("1/8T", 120.0).unwrap() - 500.0 / 3.0).abs() < 1e-9);
        assert_eq!(note_value_ms("1/4D", 120.0), Some(750.0));
        assert_eq!(note_value_ms("1/0", 120.0), None);
        assert_eq!(note_value_ms("eighth", 120.0), None);
    }

    #[test]
    fn values_by_kind() {
        let c = Controls(Synth::new().params());
        let v = |name: &str, x: Value| control_value(c.get(name).unwrap(), &x, 120.0);
        assert_eq!(v("Filter 1 type", Value::String("band 12".into())), Ok(2.0));
        assert_eq!(v("LFO 1 sync", Value::String("1/8T".into())), Ok(12.0));
        assert_eq!(v("Mono", Value::String("on".into())), Ok(1.0));
        assert_eq!(v("Mono", Value::Boolean(false)), Ok(0.0));
        assert_eq!(v("B octave", Value::Integer(-1)), Ok(-1.0));
        assert_eq!(v("Amp decay", Value::String("1/4".into())), Ok(500.0));
        // a note value longer than the control goes is its longest
        assert_eq!(v("Envelope 2 attack", Value::String("16/1".into())), Ok(20000.0));
        assert!(v("Filter 1 type", Value::String("wobble".into())).unwrap_err().contains("is one of: off, low 12"));
        assert!(v("Filter 1 cutoff", Value::Float(30000.0)).unwrap_err().contains("outside"));
        assert!(v("B octave", Value::Float(0.5)).unwrap_err().contains("whole number"));
        assert!(c.get("Comb filter").unwrap_err().contains("no control 'Comb filter'"));
    }

    #[test]
    fn ratio_sets_the_tuning() {
        let t = "test_note = 60\n[set]\n\"B ratio\" = 7\n\"B offset\" = 3.0\n";
        let (values, keys) = synth_values(&toml::from_str(t).unwrap(), &mut PyRandom::new(1), 120.0).unwrap();
        assert_eq!(keys, vec![60]);
        let s = Synth::new();
        let get = |n: &str| values.iter().rev().find(|(id, _)| *id == s.param_id(n).unwrap()).map(|x| x.1).unwrap();
        // 7 times the frequency: 33.69 semitones, plus 3 cents
        let cents = 1200.0 * get("B octave") + 100.0 * get("B semitones") + get("B fine");
        assert!((cents - (1200.0 * 7f64.log2() + 3.0)).abs() < 1e-9, "{cents}");
        assert_eq!(get("A random phase"), 0.0);
    }

    #[test]
    fn recipe_mistakes_are_named() {
        let bad = |t: &str| synth_values(&toml::from_str(t).unwrap(), &mut PyRandom::new(1), 120.0).unwrap_err();
        assert_eq!(bad("test_note = 60\nrange = [1, 2]\n"), "unknown key 'range'");
        assert_eq!(bad("[set]\nMono = \"on\"\n"), "needs a test_note from 0 to 127");
        assert!(bad("test_note = 60\n[draw]\n\"A level\" = [0.1]\n").contains("a range is two numbers or a list of names"));
        assert!(bad("test_note = 60\n[[mod]]\nsource = \"LFO 3\"\ntarget = \"pitch\"\namount = 0.5\n").contains("'Mod 1 source' is one of"));
        assert!(bad("test_note = 60\n[[mod]]\nsource = \"LFO 1\"\ntarget = \"pitch\"\n").contains("mod slot 1 needs a amount"));
    }

    #[test]
    fn parts_and_choices() {
        let r = recipes("[growl.a]\ntest_note = 41\n[growl.b]\ntest_note = 41\nwords = [\"vowel\"]\n[drums.kick]\nchoices = [{ synth = \"Synth kick\", note = 60 }]\n[instruments]\npiano = [\"no_such_piano\"]\n");
        assert_eq!(r.parts(), vec!["growl", "drums.kick", "piano"]);
        let pick = |part: &str, words: &str, recipe: Option<&str>| r.choose(part, words, recipe, &mut PyRandom::new(1), 120.0);
        assert_eq!(pick("bass", "", Some("b")).unwrap().name, "growl b");
        let k = pick("drums.kick", "", None).unwrap();
        assert_eq!((k.name.as_str(), k.note), ("drums.kick Synth kick", Some(60)));
        assert_eq!(pick("piano", "", None).err().unwrap(), "the instrument 'no_such_piano' isn't installed");
        assert_eq!(pick("drums", "", None).err().unwrap(), "drums are several sounds; use one piece: drums.kick");
        assert_eq!(pick("flute", "", None).err().unwrap(), "no sound for the part 'flute'; parts: growl, drums.kick, piano");
        assert!(pick("drums.kick", "", Some("x")).err().unwrap().starts_with("recipe= is for the synth parts"));
        assert!(pick("growl", "", Some("c")).err().unwrap().contains("no growl recipe 'c'; recipes: a, b"));
        // a word of the recipe's makes it four times as likely
        let mut seen = std::collections::HashMap::new();
        for seed in 0..200 {
            *seen.entry(r.choose("growl", "vowel", None, &mut PyRandom::new(seed), 120.0).unwrap().name).or_insert(0) += 1;
        }
        assert!(seen["growl b"] > 2 * seen["growl a"], "{seen:?}");
    }
}
