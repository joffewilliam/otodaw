//! The built-in instruments as the song sees them (docs/instruments.md, "In songs"): a
//! `[plugins.<key>]` table with `format = "builtin"` and `id = "builtin:synth"`,
//! `"builtin:drums"` or `"builtin:sampler"`, or `"builtin:inst:<id>"` for an instrument file
//! (`instfile.rs`, docs/instrument_files.md; its kind word here is `instrument`), or
//! `"builtin:gen:<id>"` for a generated instrument (`GENERATED`; its kind word is its own), or
//! `"builtin:sfz:<path>"` for an SFZ file (`sfz.rs`, docs/sfz.md; its kind word is `instrument`
//! too, so it has an instrument file's parameters). Their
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

/// A generated instrument (`editor/instruments/src/generated`): code makes its sound, so its
/// parameters shape the instrument itself and every song can have its own version of it.
pub struct Generated {
    /// Its kind word, and the name `instruments::generated::percussion_keys::make` takes.
    pub word: &'static str,
    /// The `id` of its song table.
    pub id: &'static str,
    /// The name it loads by. An instrument file of the same kind has the plain name.
    pub name: &'static str,
    pub family: &'static str,
    /// More words a search finds it by.
    pub words: &'static [&'static str],
    /// General MIDI programs it stands for.
    pub programs: &'static [u8],
    /// The keys it plays.
    pub range: (u8, u8),
    /// The controls its row in the `instruments` search names.
    pub set: &'static str,
}

/// The generated instruments that load by name (`named::generated`).
// The generated drum kit and tine electric piano are not registered because the owner hasn't approved their sound.
pub const GENERATED: [Generated; 5] = [
    Generated { word: "marimba", id: "builtin:gen:marimba", name: "Marimba (generated)", family: "mallets", words: &["mallet", "wood", "bars"], programs: &[12], range: (36, 96), set: "mallet hardness, strike position, resonators, bar damping" },
    Generated { word: "xylophone", id: "builtin:gen:xylophone", name: "Xylophone (generated)", family: "mallets", words: &["mallet", "wood", "bars"], programs: &[13], range: (65, 108), set: "mallet hardness, strike position, resonators, bar damping" },
    Generated { word: "vibraphone", id: "builtin:gen:vibraphone", name: "Vibraphone (generated)", family: "mallets", words: &["vibes", "mallet", "metal", "bars"], programs: &[11], range: (53, 89), set: "mallet hardness, strike position, resonators, motor speed, motor depth" },
    Generated { word: "cowbell", id: "builtin:gen:cowbell", name: "Cowbell (generated)", family: "percussion", words: &["bell", "latin"], programs: &[], range: (48, 72), set: "tune, decay, stick hardness, mute on release" },
    Generated { word: "drawbar organ", id: "builtin:gen:drawbar_organ", name: "Drawbar organ (generated)", family: "organ", words: &["tonewheel", "rotary", "electric", "keys"], programs: &[16, 17, 18], range: (36, 96), set: "drawbars, percussion, key click, rotary speaker, drive" },
];

/// The generated instrument with this song id.
pub fn generated(id: &str) -> Option<&'static Generated> {
    GENERATED.iter().find(|g| g.id == id)
}

/// The generated instrument with this kind word.
pub fn generated_kind(kind: &str) -> Option<&'static Generated> {
    GENERATED.iter().find(|g| g.word == kind)
}

/// The kind word of every instrument file (`builtin:inst:<id>`).
pub const INSTRUMENT: &str = "instrument";

/// The instrument file's id in a built-in id (`builtin:inst:grand_piano` -> `grand_piano`).
pub fn file_id(id: &str) -> Option<&str> {
    id.strip_prefix(crate::instfile::ID_PREFIX).filter(|x| !x.is_empty())
}

/// The kind word of a built-in id (`builtin:synth` -> `synth`; an instrument file or an SFZ file
/// -> `instrument`; a generated instrument -> its own, `marimba`), or None.
pub fn kind_of(id: &str) -> Option<&'static str> {
    KINDS
        .iter()
        .find(|k| k.1 == id)
        .map(|k| k.0)
        .or_else(|| file_id(id).map(|_| INSTRUMENT))
        .or_else(|| crate::sfz::path_of(id).map(|_| INSTRUMENT))
        .or_else(|| generated(id).map(|g| g.word))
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
        _ => match generated_kind(kind).and_then(|g| instruments::generated::percussion_keys::make(g.word)) {
            Some(d) => d,
            None => Box::new(instruments::Sampler::new()),
        },
    }
}

/// The parameters of a built-in instrument (by its kind word: `synth`, `drums`, `sampler`,
/// `instrument`, a generated instrument's), as the plugin list gives them for hosted plugins.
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

/// The section of a parameter, from its name: the heading it is listed under (`fx <track> show
/// instrument`) and a word a search finds it by. The synth: `Osc A`, `Sub`, `Noise`, `Filter 1`,
/// `Filters` (what both share), `Shaper`, `Amp`, `Amp envelope`, `Envelope 2`, `LFO 1`, `Mod 4`,
/// `Voice`. The drum sampler: `Pad 3`. The sampler: `Amp envelope`, `Filter`, `Loop`, `Slices`.
/// Anything else: `Main`.
fn group_of(kind: &str, name: &str) -> String {
    let w: Vec<&str> = name.split(' ').collect();
    let numbered = w.get(1).map(|x| !x.is_empty() && x.chars().all(|c| c.is_ascii_digit())).unwrap_or(false);
    let two = || w.iter().take(2).copied().collect::<Vec<_>>().join(" ");
    match (kind, w[0]) {
        ("drums", "Pad") => two(),
        ("synth", "A" | "B" | "C") => format!("Osc {}", w[0]),
        ("synth", "Filter" | "LFO" | "Mod" | "Envelope") if numbered => two(),
        ("synth", "Filter") => "Filters".into(),
        ("synth", "Velocity") if name.ends_with("cutoff") => "Filters".into(),
        ("synth", "Sub" | "Noise" | "Shaper") => w[0].to_string(),
        ("synth", "Amp") => "Amp envelope".into(),
        ("synth", "Gain" | "Pan" | "Velocity") => "Amp".into(),
        ("synth", _) => "Voice".into(),
        ("sampler", "Attack" | "Decay" | "Sustain" | "Release") => "Amp envelope".into(),
        ("sampler", "Filter" | "Cutoff" | "Resonance" | "Key") => "Filter".into(),
        ("sampler", _) if name.ends_with("to cutoff") => "Filter".into(),
        ("sampler", "Loop") => "Loop".into(),
        ("sampler", "Slice" | "Slices" | "First") => "Slices".into(),
        ("drawbar organ", "Drawbar") => "Drawbars".into(),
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

/// An SFZ file's values before any are set: its regions have their own envelopes, so Attack and
/// Release start at 0 and add to them.
pub fn sfz_values() -> Vec<f64> {
    let mut v = preset_values(INSTRUMENT, "");
    v[inst::ATTACK as usize] = 0.0;
    v[inst::RELEASE as usize] = 0.0;
    v
}

/// `base_values` for a built-in id (`builtin:synth`, `builtin:inst:<id>`) and a preset name.
pub fn base_values_of(id: &str, preset: &str) -> Vec<f64> {
    if crate::sfz::path_of(id).is_some() {
        return sfz_values();
    }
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
        return Err(format!("id '{}': a built-in instrument is {}, {}<instrument id> or {}<path>", p.id, KINDS.iter().map(|k| k.1).collect::<Vec<_>>().join(", "), crate::instfile::ID_PREFIX, crate::sfz::ID_PREFIX));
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
        "drums" => PADS,
        _ => 0,
    };
    if p.samples.len() > most {
        return Err(match kind {
            "synth" => "samples: the synth plays no samples".to_string(),
            INSTRUMENT => "samples: an instrument file has its own samples".to_string(),
            "sampler" => "samples: the sampler plays one sample".to_string(),
            "drums" => format!("samples: the drum sampler has {PADS} pads"),
            _ => format!("samples: {} plays no samples", the(kind)),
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
