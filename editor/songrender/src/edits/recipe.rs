//! `resample synth`: one held note of a Surge XT recipe of the song's genre (`edit.render_synth`
//! on `framework/sound.py`'s `build`): pick or name the recipe, draw its ranges with Python's
//! random numbers for the seed, write the patch on the CC0 "Init Saw" template, calibrate the level
//! and the octave on test notes, then render the note.
//!
//! The patch files (`<tools>/cache/framework_patches/<label>_<hash>.fxp`) and the renders
//! (`<tools>/cache/stems`) are the same files Python writes, so the two share them.

use crate::edits::pyrandom::PyRandom;
use crate::edits::surge::{notes_events, plugin_render, Midi, SurgePaths, SR};
use indexmap::IndexMap;
use regex::Regex;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use toml::Value;

pub const TARGET_PEAK_DB: f64 = -12.0;

const OSC_TYPES: &[&str] = &["Classic", "Sine", "Wavetable", "S&H Noise", "Audio In", "FM3", "FM2", "Window", "Modern", "String", "Twist", "Alias"];
const FILTER_TYPES: &[&str] = &[
    "Off", "LP 12 dB", "LP 24 dB", "LP Legacy Ladder", "HP 12 dB", "HP 24 dB", "BP 12 dB", "N 12 dB", "FX Comb +", "FX Sample & Hold", "LP Vintage Ladder", "LP OB-Xd 12 dB",
    "LP OB-Xd 24 dB", "LP K35", "HP K35", "LP Diode Ladder", "LP Cutoff Warp", "HP Cutoff Warp", "N Cutoff Warp", "BP Cutoff Warp", "HP OB-Xd 12 dB", "N OB-Xd 12 dB",
    "BP OB-Xd 12 dB", "BP 24 dB", "N 24 dB", "FX Comb -", "FX Allpass", "FX Cutoff Warp AP", "LP Res Warp", "HP Res Warp", "N Res Warp", "BP Res Warp", "FX Res Warp AP", "MULTI Tri-pole",
];
const WS_TYPES: &[&str] = &[
    "Off", "Soft", "Hard", "Asymmetric", "Sine", "Digital", "Soft Harmonic 2", "Soft Harmonic 3", "Soft Harmonic 4", "Soft Harmonic 5", "Full Wave", "Half Wave Positive",
    "Half Wave Negative", "Soft Rectifier", "Single Fold", "Double Fold", "West Coast Fold", "Additive 1+2", "Additive 1+3", "Additive 1+4", "Additive 1+5", "Additive 12345",
    "Additive Saw 3", "Additive Square 3", "Fuzz", "Fuzz Soft Clip", "Heavy Fuzz", "Fuzz Center", "Fuzz Soft Edge", "Sin+x", "Sin 2x + x", "Sin 3x + x", "Sin 7x + x", "Sin 10x + x",
    "2 Cycle", "7 Cycle", "10 Cycle", "2 Cycle Bound", "7 Cycle Bound", "10 Cycle Bound", "Medium", "OJD", "Soft Single Fold",
];
const LFO_SHAPES: &[&str] = &["Sine", "Triangle", "Square", "Sawtooth", "Noise", "Sample & Hold", "Envelope", "Step Sequencer", "MSEG", "Formula"];
const LFO_TRIGGER: &[&str] = &["Freerun", "Keytrigger", "Random"];
const FM_ROUTING: &[&str] = &["Off", "2 > 1", "3 > 2 > 1", "2 > 1 < 3"];
const PLAY_MODES: &[&str] = &["Poly", "Mono", "Mono (single trigger)", "Mono (fingered portamento)", "Mono (single trigger & fingered portamento)", "Latch (monophonic)"];
const FILTER_CONFIG: &[&str] = &["Serial 1", "Serial 2", "Serial 3", "Dual 1", "Dual 2", "Stereo", "Ring", "Wide"];
const OSC_ROUTE: &[&str] = &["Filter 1", "Both", "Filter 2"];

/// Oscillator params stored as whole numbers, per oscillator type index.
fn osc_int_param(osc_type: i64, param: i64) -> bool {
    let set: &[i64] = match osc_type {
        0 => &[6],
        1 => &[0, 2, 6],
        2 => &[6],
        6 => &[1, 3],
        7 => &[2, 6],
        8 => &[6],
        9 => &[0],
        10 => &[0],
        _ => &[],
    };
    set.contains(&param)
}

fn re(p: &str) -> Regex {
    Regex::new(p).unwrap()
}

fn discrete_table(name: &str) -> Option<&'static [&'static str]> {
    let pats: [(&str, &'static [&'static str]); 9] = [
        (r"^a_osc\d_type$", OSC_TYPES),
        (r"^a_filter\d_type$", FILTER_TYPES),
        (r"^a_ws_type$", WS_TYPES),
        (r"^a_lfo\d+_shape$", LFO_SHAPES),
        (r"^a_lfo\d+_trigmode$", LFO_TRIGGER),
        (r"^a_fm_switch$", FM_ROUTING),
        (r"^a_polymode$", PLAY_MODES),
        (r"^a_fb_config$", FILTER_CONFIG),
        (r"^a_route_\w+$", OSC_ROUTE),
    ];
    // re.match anchors at the start only; the patterns end in $ themselves
    pats.iter().find(|(p, _)| re(p).is_match(name)).map(|(_, t)| *t)
}

/// A recipe value: a number (int or float), a bool, or text.
#[derive(Clone, Debug, PartialEq)]
pub enum RV {
    I(i64),
    F(f64),
    B(bool),
    S(String),
}

impl RV {
    fn f(&self) -> Result<f64, String> {
        match self {
            RV::I(i) => Ok(*i as f64),
            RV::F(f) => Ok(*f),
            RV::B(b) => Ok(*b as i64 as f64),
            RV::S(s) => music_model::py::parse_float(s).ok_or_else(|| format!("could not convert string to float: '{s}'")),
        }
    }
    fn of(v: &Value) -> Result<RV, String> {
        Ok(match v {
            Value::Integer(i) => RV::I(*i),
            Value::Float(f) => RV::F(*f),
            Value::Boolean(b) => RV::B(*b),
            Value::String(s) => RV::S(s.clone()),
            o => return Err(format!("recipe value {o} is not a number or a name")),
        })
    }
}

/// sound.note_value_hz: '1/8' -> cycles per second at bpm.
pub fn note_value_hz(value: &str, bpm: f64) -> Result<f64, String> {
    let r = re(r"^(\d+)/(\d+)([TD]?)$");
    let c = r.captures(value.trim()).ok_or_else(|| format!("note value must look like 1/8, 1/8T or 1/4D, got '{value}'"))?;
    let mut beats = 4.0 * c[1].parse::<f64>().unwrap() / c[2].parse::<f64>().unwrap();
    beats *= match &c[3] {
        "T" => 2.0 / 3.0,
        "D" => 1.5,
        _ => 1.0,
    };
    Ok(bpm / 60.0 / beats)
}

/// sound.to_surge: recipe value -> the value Surge stores in the patch XML.
pub fn to_surge(name: &str, v: &RV, bpm: f64) -> Result<f64, String> {
    if let Some(table) = discrete_table(name) {
        return match v {
            RV::S(s) => table.iter().position(|t| t == s).map(|i| i as f64).ok_or_else(|| format!("{name}: '{s}' is not one of {table:?}")),
            o => Ok(o.f()?.trunc()),
        };
    }
    if name.ends_with("_cutoff") || name == "a_lowcut" {
        return Ok(12.0 * (v.f()? / 440.0).log2());
    }
    if re(r"^a_(env\d_(attack|decay|release)|lfo\d+_(delay|attack|hold|decay|release)|portamento)$").is_match(name) {
        let ms = match v {
            RV::S(s) => 1000.0 / note_value_hz(s, bpm)?,
            o => o.f()?,
        };
        return Ok((ms.max(0.1) / 1000.0).log2());
    }
    if re(r"^a_lfo\d+_rate$").is_match(name) {
        return Ok(match v {
            RV::S(s) => note_value_hz(s, bpm)?.log2(),
            o => o.f()?.log2(),
        });
    }
    if name == "a_volume" || name.starts_with("a_level_") {
        return Ok(10f64.powf(v.f()? / 20.0).powf(1.0 / 3.0));
    }
    v.f()
}

/// The Surge XT patch: the chunk after the 60-byte fxp header is 'sub3', uint32 xml size, six
/// uint32 wavetable sizes, the XML, then wavetable data.
pub struct Patch {
    header: Vec<u8>,
    wt_sizes: Vec<u8>,
    pub xml: String,
    tail: Vec<u8>,
}

impl Patch {
    pub fn new(fxp: &[u8]) -> Result<Patch, String> {
        if fxp.len() < 92 || &fxp[60..64] != b"sub3" {
            return Err("not a Surge sub3 patch".into());
        }
        let body = &fxp[60..];
        let n = u32::from_le_bytes(body[4..8].try_into().unwrap()) as usize;
        let xml = String::from_utf8(body.get(32..32 + n).ok_or("Surge patch: truncated XML")?.to_vec()).map_err(|_| "Surge patch: XML is not UTF-8")?;
        Ok(Patch { header: fxp[..60].to_vec(), wt_sizes: body[8..32].to_vec(), xml, tail: body[32 + n..].to_vec() })
    }

    fn elem(&self, name: &str) -> Result<(usize, usize), String> {
        let r = re(&format!(r#"<{} type="\d" value="[^"]*"[^>]*?(/>|>)"#, regex::escape(name)));
        r.find(&self.xml).map(|m| (m.start(), m.end())).ok_or_else(|| format!("Surge patch has no parameter '{name}'"))
    }

    /// Patch.set: the stored value, int or float by the parameter's type (oscillator params by
    /// their oscillator's type).
    pub fn set(&mut self, name: &str, value: f64) -> Result<(), String> {
        let (a, b) = self.elem(name)?;
        let mut tag = self.xml[a..b].to_string();
        let mut is_int = tag.contains(r#"type="0""#);
        if let Some(c) = re(r"^a_osc(\d)_param(\d)$").captures(name) {
            let tr = re(&format!(r#"<a_osc{}_type type="0" value="(\d+)""#, &c[1]));
            let ot: i64 = tr.captures(&self.xml).ok_or_else(|| format!("Surge patch has no a_osc{}_type", &c[1]))?[1].parse().unwrap();
            is_int = osc_int_param(ot, c[2].parse().unwrap());
            tag = re(r#"type="\d""#).replacen(&tag, 1, format!(r#"type="{}""#, if is_int { 0 } else { 2 }).as_str()).to_string();
        }
        let val = if is_int { format!("{}", crate::analysis::key::py_round(value) as i64) } else { format!("{value:.8}") };
        let new = re(r#"value="[^"]*""#).replacen(&tag, 1, format!(r#"value="{val}""#).as_str()).to_string();
        self.xml = format!("{}{}{}", &self.xml[..a], new, &self.xml[b..]);
        Ok(())
    }

    /// Patch.add_mod: a modulation routing under the target parameter.
    pub fn add_mod(&mut self, target: &str, source: i64, depth: f64) -> Result<(), String> {
        let (a, b) = self.elem(target)?;
        let tag = &self.xml[a..b];
        let route = format!(r#"<modrouting source="{source}" depth="{depth:.6}" muted="0" source_index="0" />"#);
        let new = if let Some(t) = tag.strip_suffix("/>") { format!("{}>{route}</{target}>", t.trim_end()) } else { format!("{tag}{route}") };
        self.xml = format!("{}{}{}", &self.xml[..a], new, &self.xml[b..]);
        Ok(())
    }

    pub fn fxp(&self, name: &str) -> Vec<u8> {
        let x = self.xml.as_bytes();
        let mut body = b"sub3".to_vec();
        body.extend_from_slice(&(x.len() as u32).to_le_bytes());
        body.extend_from_slice(&self.wt_sizes);
        body.extend_from_slice(x);
        body.extend_from_slice(&self.tail);
        let mut h = self.header.clone();
        let size = (h.len() + body.len() - 8) as i32;
        h[4..8].copy_from_slice(&size.to_be_bytes());
        let mut nm: Vec<u8> = name.chars().map(|c| if c.is_ascii() { c as u8 } else { b'?' }).take(27).collect();
        nm.resize(28, 0);
        h[28..56].copy_from_slice(&nm);
        h[56..60].copy_from_slice(&(body.len() as i32).to_be_bytes());
        h.extend_from_slice(&body);
        h
    }
}

/// sound.save_patch: `<patch dir>/<label>_<sha256[:16]>.fxp`, written once.
pub fn save_patch(dir: &Path, p: &Patch, label: &str) -> Result<PathBuf, String> {
    let data = p.fxp(label);
    let h: String = Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
    let path = dir.join(format!("{label}_{}.fxp", &h[..16]));
    if !path.exists() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&tmp, &data).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(path)
}

/// sound._draw: [lo, hi] numbers -> a uniform draw (whole numbers if both are), a list of names ->
/// one of them, else the value as it is.
fn draw(v: &Value, rng: &mut PyRandom, key: &str, drawn: &mut IndexMap<String, RV>) -> Result<RV, String> {
    if let Value::Array(a) = v {
        let nums = a.len() == 2 && a.iter().all(|x| matches!(x, Value::Integer(_) | Value::Float(_)));
        if nums {
            let x = match (&a[0], &a[1]) {
                (Value::Integer(lo), Value::Integer(hi)) => RV::I(rng.randint(*lo, *hi)?),
                (lo, hi) => {
                    let f = |x: &Value| x.as_float().or_else(|| x.as_integer().map(|i| i as f64)).unwrap();
                    RV::F(music_model::py::round(rng.uniform(f(lo), f(hi)), 4))
                }
            };
            drawn.insert(key.to_string(), x.clone());
            return Ok(x);
        }
        if !a.is_empty() && a.iter().all(|x| x.is_str()) {
            let i = rng.choice(a.len())?;
            let x = RV::S(a[i].as_str().unwrap().to_string());
            drawn.insert(key.to_string(), x.clone());
            return Ok(x);
        }
        return Err(format!("{key}: a recipe list is two numbers or a list of names"));
    }
    RV::of(v)
}

/// Modulation sources as stored in `<modrouting source="N">`.
fn mod_source(name: &str) -> Option<i64> {
    match name {
        "velocity" => Some(1),
        "keytrack" => Some(2),
        "modwheel" => Some(6),
        "amp_env" => Some(15),
        "filter_env" => Some(16),
        _ => {
            if let Some(k) = name.strip_prefix("scene_lfo").and_then(|k| k.parse::<i64>().ok()) {
                return (1..=6).contains(&k).then_some(22 + k);
            }
            name.strip_prefix("lfo").and_then(|k| k.parse::<i64>().ok()).filter(|k| (1..=6).contains(k)).map(|k| 16 + k)
        }
    }
}

fn tbl<'a>(v: &'a Value, k: &str) -> Option<&'a toml::map::Map<String, Value>> {
    v.get(k).and_then(|x| x.as_table())
}

/// sound.patch_from_recipe -> (patch path, drawn values).
pub fn patch_from_recipe(r: &Value, rng: &mut PyRandom, bpm: f64, label: &str, init: &Path, dir: &Path) -> Result<(PathBuf, IndexMap<String, RV>), String> {
    let mut drawn = IndexMap::new();
    let mut p = Patch::new(&std::fs::read(init).map_err(|e| format!("{}: {e}", init.display()))?)?;
    let mut values: IndexMap<String, RV> = IndexMap::new();
    if let Some(s) = tbl(r, "set") {
        for (k, v) in s {
            values.insert(k.clone(), RV::of(v)?);
        }
    }
    if let Some(d) = tbl(r, "draw") {
        for (k, v) in d {
            let x = draw(v, rng, k, &mut drawn)?;
            values.insert(k.clone(), x);
        }
    }
    let lfos: Vec<Value> = r.get("lfo").and_then(|l| l.as_array()).cloned().unwrap_or_default();
    let slot_of = |lfo: &Value, i: usize| lfo.get("slot").and_then(|s| s.as_integer()).unwrap_or(i as i64);
    for (i, lfo) in lfos.iter().enumerate() {
        let pre = format!("a_lfo{}_", slot_of(lfo, i));
        for k in ["shape", "rate", "trigmode", "phase", "deform", "unipolar", "magnitude", "attack", "decay", "sustain", "release"] {
            if let Some(v) = lfo.get(k) {
                let key = format!("{pre}{k}");
                let x = draw(v, rng, &key, &mut drawn)?;
                values.insert(key, x);
            }
        }
        values.entry(format!("{pre}trigmode")).or_insert(RV::S("Keytrigger".into()));
    }
    // oscillator types before their params (a stable sort)
    let mut order: Vec<&String> = values.keys().collect();
    order.sort_by_key(|k| !k.ends_with("_type"));
    for k in order {
        p.set(k, to_surge(k, &values[k], bpm)?)?;
    }
    for (i, lfo) in lfos.iter().enumerate() {
        let slot = slot_of(lfo, i);
        let src = if slot < 6 { 17 + slot } else { 23 + slot - 6 };
        if let Some(to) = lfo.get("to").and_then(|t| t.as_table()) {
            for (tgt, d) in to {
                let dv = draw(d, rng, &format!("lfo{slot}->{tgt}"), &mut drawn)?.f()?;
                p.add_mod(tgt, src, dv)?;
            }
        }
    }
    for m in r.get("mod").and_then(|m| m.as_array()).cloned().unwrap_or_default() {
        let source = m.get("source").and_then(|s| s.as_str()).ok_or("recipe mod: no source")?;
        let target = m.get("target").and_then(|s| s.as_str()).ok_or("recipe mod: no target")?;
        let depth = m.get("depth").ok_or("recipe mod: no depth")?;
        let dv = draw(depth, rng, &format!("{source}->{target}"), &mut drawn)?.f()?;
        let src = mod_source(source).ok_or_else(|| format!("'{source}'"))?;
        p.add_mod(target, src, dv)?;
    }
    Ok((save_patch(dir, &p, label)?, drawn))
}

/// sound.pick_recipe: a weighted choice; each recipe word found in `words` multiplies its weight by 4.
pub fn pick_recipe(table: &toml::map::Map<String, Value>, words: &str, rng: &mut PyRandom) -> Result<String, String> {
    let ws: std::collections::HashSet<String> = re("[a-z]+").find_iter(&words.to_lowercase()).map(|m| m.as_str().to_string()).collect();
    let mut names: Vec<&String> = table.keys().collect();
    names.sort();
    let weights: Vec<f64> = names
        .iter()
        .map(|n| {
            let r = &table[n.as_str()];
            let rw: std::collections::HashSet<String> = r.get("words").and_then(|w| w.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()).unwrap_or_default();
            let hits = ws.intersection(&rw).count() as i32;
            let w = r.get("weight").and_then(|w| w.as_float().or_else(|| w.as_integer().map(|i| i as f64))).unwrap_or(1.0);
            w * 4f64.powi(hits)
        })
        .collect();
    Ok(names[rng.choices_weighted(&weights)?].clone())
}

/// A built synth part (the fields of the spec the render needs).
#[derive(Clone, Debug)]
pub struct SynthSpec {
    pub recipe: String,
    pub source: PathBuf,
    pub gain_db: f64,
    pub transpose: i64,
    pub tune_cents: Option<f64>,
    pub drawn: IndexMap<String, RV>,
}

/// Where the recipe side reads and writes.
#[derive(Clone, Debug)]
pub struct RecipeConfig {
    /// framework/recipes.
    pub recipes: PathBuf,
    pub repo: PathBuf,
    pub tools: PathBuf,
    pub sfizz: PathBuf,
    /// `<tools>/cache` (framework_patches, stems).
    pub cache: PathBuf,
    pub surge: SurgePaths,
    pub no_cache: bool,
}

const SYNTH_PARTS: [&str; 5] = ["growl", "sub", "lead", "pad", "fx"];

fn alias(part: &str) -> &str {
    match part {
        "bass" | "mid_bass" => "growl",
        "riser" | "impact" => "fx",
        "melody" | "hook" => "lead",
        p => p,
    }
}

/// sound.build(genre, part, words, rng, bpm, recipe=...) for a synth part, calibrated.
pub fn build(cfg: &RecipeConfig, genre_id: &str, part: &str, words: &str, rng: &mut PyRandom, bpm: f64, recipe: Option<&str>) -> Result<SynthSpec, String> {
    let path = cfg.recipes.join(format!("{genre_id}.toml"));
    if !path.exists() {
        return Err(format!("no sound recipes for genre '{genre_id}' ({})", path.display()));
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let recipes: Value = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let pk = alias(part);
    if pk == "drums" || !SYNTH_PARTS.contains(&pk) {
        return Err(format!(
            "resample synth {part}: '{pk}' is a catalogue instrument (sfizz); only the Surge XT parts ({}) are built here",
            SYNTH_PARTS.join(", ")
        ));
    }
    let table = recipes.get(pk).and_then(|t| t.as_table()).filter(|t| !t.is_empty()).ok_or_else(|| {
        let mut known: Vec<&String> = recipes.as_table().map(|t| t.iter().filter(|(_, v)| v.is_table()).map(|(k, _)| k).collect()).unwrap_or_default();
        known.sort();
        format!("no '{pk}' recipes; known parts: {known:?}")
    })?;
    let name = match recipe {
        Some(r) => r.to_string(),
        None => pick_recipe(table, words, rng)?,
    };
    let r = table.get(&name).ok_or_else(|| {
        let mut ks: Vec<&String> = table.keys().collect();
        ks.sort();
        format!("no {pk} recipe '{name}'; recipes: {}", ks.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "))
    })?;
    let label = format!("{genre_id}_{pk}_{name}");
    let init = cfg.surge.patches.join("Templates").join("Init Saw.fxp");
    let pdir = cfg.cache.join("framework_patches");
    let (source, drawn) = patch_from_recipe(r, rng, bpm, &label, &init, &pdir)?;
    let mut spec = SynthSpec { recipe: name.clone(), source, gain_db: 0.0, transpose: 0, tune_cents: None, drawn };
    // calibrate: level on the test note (or chord), octave on oscillator 1 alone
    let test_note = r.get("test_note").and_then(|v| v.as_integer().or_else(|| v.as_float().map(|f| f as i64))).ok_or("recipe has no test_note")?;
    let pitched = r.get("pitched").and_then(|v| v.as_bool()).unwrap_or(true);
    let att = {
        let v = spec.drawn.get("a_env1_attack").cloned().or_else(|| tbl(r, "set").and_then(|s| s.get("a_env1_attack")).map(|v| RV::of(v)).transpose().ok().flatten()).unwrap_or(RV::F(1.0));
        match v {
            RV::S(s) => 1.0 / note_value_hz(&s, bpm)?,
            o => o.f()? / 1000.0,
        }
    };
    let hold = f64::max(1.0, att + 0.5);
    let chord: Vec<i64> = r.get("test_chord").and_then(|c| c.as_array()).filter(|a| !a.is_empty()).map(|a| a.iter().filter_map(|x| x.as_integer()).collect()).unwrap_or_else(|| vec![0]);
    let keys: Vec<i64> = chord.iter().map(|i| test_note + i).collect();
    let x = plugin_render(&cfg.surge, &cfg.cache, &spec.source, &notes_events(&keys, hold), hold + 1.0, cfg.no_cache)?;
    let peak = crate::analysis::peak([&x[0], &x[1]]) as f64;
    if peak < 1e-5 {
        return Err(format!("{name}: test notes {keys:?} are silent"));
    }
    spec.gain_db = music_model::py::round(TARGET_PEAK_DB - 20.0 * peak.log10(), 1);
    if pitched {
        let dry = dry_patch(&spec.source, &pdir)?;
        let h2 = f64::max(hold, 0.6);
        let y = plugin_render(&cfg.surge, &cfg.cache, &dry, &notes_events(&[test_note], h2), h2 + 0.5, cfg.no_cache)?;
        let m = crate::analysis::pitch::mono([&y[0], &y[1]]);
        let f = crate::analysis::yin_pitch(&m, SR, 25.0, 4200.0, 0.05, 0.4, 0.12).ok_or_else(|| format!("{name}: no pitch found on oscillator 1 for test note {test_note}"))?;
        let c = crate::analysis::pitch::cents(f, test_note as f64);
        let octs = crate::analysis::key::py_round(c / 1200.0) as i64;
        if octs != 0 {
            spec.transpose = -12 * octs;
        }
        spec.tune_cents = Some(music_model::py::round(c - 1200.0 * octs as f64, 1));
    }
    Ok(spec)
}

/// sound.dry_patch: oscillator 1 alone, unfiltered and unshaped, for the pitch measurement.
pub fn dry_patch(source: &Path, dir: &Path) -> Result<PathBuf, String> {
    let mut p = Patch::new(&std::fs::read(source).map_err(|e| format!("{}: {e}", source.display()))?)?;
    for (k, v) in [("a_filter1_type", 0.0), ("a_filter2_type", 0.0), ("a_ws_type", 0.0), ("a_mute_o2", 1.0), ("a_mute_o3", 1.0), ("a_mute_noise", 1.0)] {
        p.set(k, v)?;
    }
    let stem = source.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let base = match stem.rsplit_once('_') {
        Some((a, _)) => a.to_string(),
        None => stem,
    };
    save_patch(dir, &p, &format!("{base}_dry"))
}

/// edit.render_synth's note: (key, hold seconds, render length).
pub fn render_note(cfg: &RecipeConfig, spec: &SynthSpec, note: i64, hold: f64) -> Result<[Vec<f32>; 2], String> {
    let k = note + spec.transpose;
    let ev = [Midi { bytes: [0x90, k as u8, 100], t: 0.0 }, Midi { bytes: [0x80, k as u8, 0], t: hold }];
    let y = plugin_render(&cfg.surge, &cfg.cache, &spec.source, &ev, hold + 1.0, cfg.no_cache)?;
    let g = crate::edits::ops::db2a(spec.gain_db) as f32;
    Ok([y[0].iter().map(|v| v * g).collect(), y[1].iter().map(|v| v * g).collect()])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-12
    }

    // values printed by framework/sound.py
    #[test]
    fn note_values() {
        assert!(close(note_value_hz("1/8", 140.0).unwrap(), 4.666666666666667));
        assert!(close(note_value_hz("1/4D", 150.0).unwrap(), 1.6666666666666667));
        assert!(close(note_value_hz("2/1T", 140.0).unwrap(), 0.43750000000000006));
        assert!(note_value_hz("1/8x", 140.0).is_err());
    }

    #[test]
    fn surge_values() {
        let s = |v: &str| RV::S(v.into());
        let cases = [
            ("a_osc1_type", s("FM2"), 6.0),
            ("a_filter1_cutoff", RV::F(880.0), 12.0),
            ("a_env1_attack", RV::I(250), -2.0),
            ("a_env2_release", s("1/4"), -1.222392421336448),
            ("a_volume", RV::F(-6.0), 0.7943282347242815),
            ("a_lfo0_rate", s("1/8T"), 2.807354922057604),
            ("a_lfo0_rate", RV::F(3.0), 1.584962500721156),
            ("a_polymode", s("Mono"), 1.0),
            ("a_lowcut", RV::I(55), -36.0),
        ];
        for (n, v, want) in cases {
            let got = to_surge(n, &v, 140.0).unwrap();
            assert!(close(got, want), "{n}: {got} != {want}");
        }
        assert!(to_surge("a_osc1_type", &s("Nope"), 140.0).is_err());
    }

    #[test]
    fn mod_sources() {
        assert_eq!(mod_source("lfo1"), Some(17));
        assert_eq!(mod_source("scene_lfo6"), Some(28));
        assert_eq!(mod_source("filter_env"), Some(16));
        assert_eq!(mod_source("lfo7"), None);
    }

    fn patch(xml: &str) -> Patch {
        let mut f = vec![0u8; 60];
        f[..4].copy_from_slice(b"CcnK");
        f[8..12].copy_from_slice(b"FPCh");
        f.extend_from_slice(b"sub3");
        f.extend_from_slice(&(xml.len() as u32).to_le_bytes());
        f.extend_from_slice(&[0u8; 24]);
        f.extend_from_slice(xml.as_bytes());
        f.extend_from_slice(b"tail");
        Patch::new(&f).unwrap()
    }

    #[test]
    fn patch_edits() {
        let mut p = patch(r#"<a_osc1_type type="0" value="0" /><a_osc1_param6 type="2" value="0.5" /><a_volume type="2" value="0.1" ></a_volume>"#);
        p.set("a_osc1_type", 1.0).unwrap();
        p.set("a_osc1_param6", 2.6).unwrap(); // a Sine's param 6 is a whole number
        p.set("a_volume", 0.5).unwrap();
        p.add_mod("a_osc1_param6", 17, 0.25).unwrap();
        p.add_mod("a_volume", 15, -1.0).unwrap();
        assert_eq!(
            p.xml,
            r#"<a_osc1_type type="0" value="1" /><a_osc1_param6 type="0" value="3"><modrouting source="17" depth="0.250000" muted="0" source_index="0" /></a_osc1_param6><a_volume type="2" value="0.50000000" ><modrouting source="15" depth="-1.000000" muted="0" source_index="0" /></a_volume>"#
        );
        let f = p.fxp("growl_x");
        assert_eq!(&f[28..35], b"growl_x");
        assert_eq!(i32::from_be_bytes(f[56..60].try_into().unwrap()) as usize, f.len() - 60);
        assert_eq!(Patch::new(&f).unwrap().xml, p.xml);
        assert!(p.set("a_nosuch", 1.0).is_err());
    }
}