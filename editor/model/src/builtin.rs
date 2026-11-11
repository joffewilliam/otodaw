//! The built-in instruments as the song sees them (docs/instruments.md, "In songs"): a
//! `[plugins.<key>]` table with `format = "builtin"` and `id = "builtin:synth"`,
//! `"builtin:drums"` or `"builtin:sampler"`, or `"builtin:inst:<id>"` for an instrument file
//! (`instfile.rs`, docs/instrument_files.md; its kind word here is `instrument`). Their
//! parameters, ranges and presets come from the instruments themselves (`editor/instruments`),
//! so the song checks and the commands can't drift from what plays.

use crate::seams::PluginParamDesc;
use crate::song::PluginInst;
use engine::Device;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// (word in commands, id, name shown).
pub const KINDS: [(&str, &str, &str); 3] = [("synth", "builtin:synth", "Synth"), ("drums", "builtin:drums", "Drum sampler"), ("sampler", "builtin:sampler", "Sampler")];

/// Drum pads.
pub const PADS: usize = 16;

/// The kind word of every instrument file (`builtin:inst:<id>`).
pub const INSTRUMENT: &str = "instrument";

/// The instrument file's id in a built-in id (`builtin:inst:grand_piano` -> `grand_piano`).
pub fn file_id(id: &str) -> Option<&str> {
    id.strip_prefix(crate::instfile::ID_PREFIX).filter(|x| !x.is_empty())
}

/// The command word of a built-in id (`builtin:synth` -> `synth`; an instrument file ->
/// `instrument`), or None.
pub fn kind_of(id: &str) -> Option<&'static str> {
    KINDS.iter().find(|k| k.1 == id).map(|k| k.0).or_else(|| file_id(id).map(|_| INSTRUMENT))
}

/// The kind for a command word (any case).
pub fn by_word(w: &str) -> Option<(&'static str, &'static str, &'static str)> {
    let w = w.to_lowercase();
    KINDS.iter().find(|k| k.0 == w).copied()
}

fn make(kind: &str) -> Box<dyn Device> {
    match kind {
        "synth" => Box::new(instruments::Synth::new()),
        "drums" => Box::new(instruments::Drums::new()),
        INSTRUMENT => Box::new(instruments::Sampler::instrument()),
        _ => Box::new(instruments::Sampler::new()),
    }
}

/// The parameters of a built-in instrument (`synth`, `drums` or `sampler`), as the plugin list
/// gives them for hosted plugins.
pub fn params(kind: &str) -> Vec<PluginParamDesc> {
    static CACHE: OnceLock<Mutex<HashMap<String, Vec<PluginParamDesc>>>> = OnceLock::new();
    let mut c = CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap_or_else(|e| e.into_inner());
    c.entry(kind.to_string())
        .or_insert_with(|| {
            make(kind)
                .params()
                .into_iter()
                .map(|q| PluginParamDesc {
                    id: q.id,
                    name: q.name.clone(),
                    unit: q.unit.to_string(),
                    min: q.min,
                    max: q.max,
                    default: q.default,
                    steps: q.steps.map(|n| n.saturating_sub(1)).unwrap_or(0),
                    read_only: false,
                    group: group_of(kind, &q.name),
                })
                .collect()
        })
        .clone()
}

/// A panel group for a parameter, from its name: `Pad 3`, `Osc A`, `Filter 2`, `LFO 1`, `Mod 4`,
/// `Sub`, `Noise`, `Loop`, `Slices` or `Main`.
fn group_of(kind: &str, name: &str) -> String {
    let w: Vec<&str> = name.split(' ').collect();
    let numbered = w.get(1).map(|x| !x.is_empty() && x.chars().all(|c| c.is_ascii_digit())).unwrap_or(false);
    let two = || w.iter().take(2).copied().collect::<Vec<_>>().join(" ");
    match (kind, w[0]) {
        ("drums", "Pad") => two(),
        ("synth", "A" | "B" | "C") => format!("Osc {}", w[0]),
        ("synth", "Filter" | "LFO" | "Mod" | "Env") if numbered => two(),
        ("synth", "Amp" | "Sub" | "Noise" | "Shaper") => w[0].to_string(),
        ("sampler", "Filter") => "Filter".into(),
        ("sampler", "Loop") => "Loop".into(),
        ("sampler", "Slice" | "Slices" | "First") => "Slices".into(),
        _ => "Main".into(),
    }
}

/// The factory presets of a built-in instrument (only the synth has them).
pub fn presets(kind: &str) -> Vec<&'static str> {
    if kind == "synth" {
        instruments::synth::presets::NAMES.to_vec()
    } else {
        vec![]
    }
}

/// The factory presets by group, groups and presets in the instrument's order: (group, presets).
pub fn preset_groups(kind: &str) -> Vec<(&'static str, Vec<&'static str>)> {
    use instruments::synth::presets;
    if kind != "synth" {
        return vec![];
    }
    presets::GROUPS.iter().map(|g| (*g, presets::LIST.iter().filter(|p| p.group == *g).map(|p| p.name).collect())).collect()
}

/// The synth's factory wavetables for drawing, in the order of the oscillators' table choices:
/// (name, at most `frames` cycles evenly spaced over the table, each `samples` values in -1..1).
/// See `instruments::wavetable::Wavetable::drawing`.
pub fn synth_tables(frames: usize, samples: usize) -> Vec<(&'static str, Vec<Vec<f32>>)> {
    let tables = instruments::wavetable::factory();
    instruments::wavetable::FACTORY.iter().zip(tables).map(|(name, t)| (*name, t.drawing(frames, samples))).collect()
}

/// The preset by name (any case) -> its proper name.
pub fn preset_name(kind: &str, name: &str) -> Option<&'static str> {
    presets(kind).into_iter().find(|p| p.eq_ignore_ascii_case(name))
}

/// Every parameter's value under a preset ("" = the defaults), by id.
pub fn preset_values(kind: &str, preset: &str) -> Vec<f64> {
    static CACHE: OnceLock<Mutex<HashMap<String, Vec<f64>>>> = OnceLock::new();
    let mut c = CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap_or_else(|e| e.into_inner());
    c.entry(format!("{kind}|{preset}"))
        .or_insert_with(|| {
            let d: Box<dyn Device> = match (kind, preset) {
                ("synth", p) if !p.is_empty() => match instruments::Synth::preset(p) {
                    Some(s) => Box::new(s),
                    None => make(kind),
                },
                _ => make(kind),
            };
            // by id, not by place in the list: retired parameters are left out of the list, so
            // the ids after one are not their places
            let ps = d.params();
            let mut v = vec![0.0; ps.iter().map(|q| q.id as usize + 1).max().unwrap_or(0)];
            for q in &ps {
                v[q.id as usize] = d.param(q.id);
            }
            v
        })
        .clone()
}

/// An instrument file's parameter ids (`instruments::sampler::INSTRUMENT_PARAMS`).
pub mod inst {
    pub const VOLUME: u32 = 0;
    pub const ATTACK: u32 = 1;
    pub const RELEASE: u32 = 2;
    pub const CUTOFF: u32 = 3;
    pub const TUNE: u32 = 4;
    pub const VELOCITY: u32 = 5;
}

/// A kit's Velocity sensitivity before it is set.
pub const KIT_VELOCITY: f64 = 0.8;

/// An instrument file's values before any are set: its own volume, attack and release.
pub fn file_values(d: &crate::instfile::Def) -> Vec<f64> {
    let mut v = preset_values(INSTRUMENT, "");
    v[inst::VOLUME as usize] = d.gain_db;
    v[inst::ATTACK as usize] = d.envelope.attack_ms;
    v[inst::RELEASE as usize] = d.envelope.release_ms;
    if d.kind == crate::instfile::Kind::Kit {
        // a hit's level follows its velocity a little less than a held note's
        v[inst::VELOCITY as usize] = KIT_VELOCITY;
    }
    v
}

/// Every parameter's value on `p` before any are set, by id: its preset's values, or, for an
/// instrument file, the file's own (the plain defaults when it isn't installed).
pub fn base_values(p: &PluginInst) -> Vec<f64> {
    base_values_of(&p.id, &p.preset)
}

/// `base_values` for a built-in id (`builtin:synth`, `builtin:inst:<id>`) and a preset name.
pub fn base_values_of(id: &str, preset: &str) -> Vec<f64> {
    match file_id(id) {
        Some(f) => match crate::instfile::library().get(f) {
            Some(d) => file_values(d),
            None => preset_values(INSTRUMENT, ""),
        },
        None => preset_values(kind_of(id).unwrap_or("synth"), preset),
    }
}

/// The value of every parameter of `p`: its preset's values, then the values set on it.
pub fn values(p: &PluginInst) -> Vec<(u32, f64)> {
    let kind = kind_of(&p.id).unwrap_or("synth");
    let base = base_values(p);
    params(kind)
        .iter()
        .map(|q| {
            let v = p.param(q.id).map(|x| x.value.v).unwrap_or_else(|| base.get(q.id as usize).copied().unwrap_or(q.default));
            (q.id, v)
        })
        .collect()
}

/// The song checks of a built-in table (the plugin checks that apply to every format ran first).
pub fn check(p: &PluginInst) -> Result<(), String> {
    let Some(kind) = kind_of(&p.id) else {
        return Err(format!("id '{}': a built-in instrument is {} or {}<instrument id>", p.id, KINDS.iter().map(|k| k.1).collect::<Vec<_>>().join(", "), crate::instfile::ID_PREFIX));
    };
    if !p.vendor.is_empty() || !p.version.is_empty() || !p.state.is_empty() {
        return Err("a built-in instrument has no vendor, version or state; its values are in params".into());
    }
    if !p.preset.is_empty() && !presets(kind).contains(&p.preset.as_str()) {
        let ps = presets(kind);
        return Err(if ps.is_empty() { format!("preset '{}': {} has no presets", p.preset, the(kind)) } else { format!("preset '{}': use one of {}", p.preset, ps.join(", ")) });
    }
    let most = match kind {
        "synth" | INSTRUMENT => 0,
        "sampler" => 1,
        _ => PADS,
    };
    if p.samples.len() > most {
        return Err(match kind {
            "synth" => "samples: the synth plays no samples".to_string(),
            INSTRUMENT => "samples: an instrument file has its own samples".to_string(),
            "sampler" => "samples: the sampler plays one sample".to_string(),
            _ => format!("samples: the drum sampler has {PADS} pads"),
        });
    }
    let ps = params(kind);
    for q in &p.params {
        let Some(d) = ps.iter().find(|d| d.id == q.id) else {
            return Err(format!("params: {} has no parameter {}", the(kind), q.id));
        };
        if q.value.v < d.min || q.value.v > d.max {
            return Err(format!("params id {} ({}): {} is outside {}..{}", q.id, d.name, crate::py::g(q.value.v), crate::py::g(d.min), crate::py::g(d.max)));
        }
    }
    Ok(())
}

/// `the synth`, `the sampler`, `an instrument file`.
fn the(kind: &str) -> String {
    if kind == INSTRUMENT {
        "an instrument file".to_string()
    } else {
        format!("the {kind}")
    }
}
