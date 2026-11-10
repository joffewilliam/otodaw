//! Cache keys, worked out as the Python tools do, so both editors find the same files:
//!
//! - `chain_key`: `edit.Editor._chain_key_of`, the hash of a sample's source file identity and its
//!   edit chain (and what the chain depends on: bpm, genre, key, layered samples, rendered tracks).
//! - `render_chain_key`, `render_final_key`: `render.Renderer._chain_key_of` and `_final_key_of`,
//!   which `resample track|group` puts in its sample's key.
//!
//! Each is sha256 of Python's `json.dumps` of the parts, first 24 hex digits.

use music_model::py::PyVal;
use music_model::song::{Automation, Num, Song, CLIP_FIELDS};
use sha2::{Digest, Sha256};

/// edit.EDIT_VERSION: bump when an edit's output changes.
pub const EDIT_VERSION: i64 = 2;
/// render.RENDER_VERSION.
pub const RENDER_VERSION: i64 = 1;

pub fn sha24(text: &str) -> String {
    let h = Sha256::digest(text.as_bytes());
    h.iter().map(|b| format!("{b:02x}")).collect::<String>()[..24].to_string()
}

/// A copy with every dict's keys sorted (json.dumps(sort_keys=True)).
pub fn sorted(v: PyVal) -> PyVal {
    match v {
        PyVal::Dict(d) => {
            let mut items: Vec<(String, PyVal)> = d.into_iter().map(|(k, v)| (k, sorted(v))).collect();
            items.sort_by(|a, b| a.0.cmp(&b.0));
            PyVal::Dict(items.into_iter().collect())
        }
        PyVal::List(l) => PyVal::List(l.into_iter().map(sorted).collect()),
        o => o,
    }
}

pub fn num(n: Option<Num>) -> PyVal {
    n.map(|n| n.pyval()).unwrap_or(PyVal::None)
}

fn s(v: &str) -> PyVal {
    PyVal::Str(v.to_string())
}

fn dict(items: Vec<(&str, PyVal)>) -> PyVal {
    PyVal::Dict(items.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

/// song.py `auto_key` (dataclasses.asdict(Automation), lfo only when set).
pub fn automation_dict(a: &Automation) -> PyVal {
    let mut items = vec![
        ("track", s(&a.track)),
        ("param", s(&a.param)),
        ("points", PyVal::List(a.points.iter().map(|p| p.pyval()).collect())),
        ("fx", a.fx.as_ref().map(|f| f.pyval()).unwrap_or(PyVal::None)),
    ];
    if let Some(l) = &a.lfo {
        items.push(("lfo", l.pyval()));
    }
    dict(items)
}

/// What the render keys need from the sample editor: a sample's chain key.
pub trait SampleKeys {
    fn sample_chain_key(&mut self, song: &Song, base: &str) -> Result<String, String>;
}

/// `Renderer._sample_key`: the chain key of the sample, plus ".<slice>".
fn sample_key(song: &Song, ed: &mut dyn SampleKeys, name: &str) -> Result<String, String> {
    match name.split_once('.') {
        Some((b, sl)) => Ok(format!("{}.{sl}", ed.sample_chain_key(song, b)?)),
        None => ed.sample_chain_key(song, name),
    }
}

/// What the plugins of track `name` are set to: the plugin tables and their state files.
fn plugin_key(song: &Song, name: &str) -> String {
    let mut out = String::new();
    for (k, _, _) in song.plugin_uses().into_iter().filter(|(_, t, _)| t == name) {
        let Some(p) = song.plugins.get(&k) else { continue };
        out += &format!("{k} {p:?}");
        if let Some(path) = song.state_path(p) {
            if let Ok(bytes) = std::fs::read(path) {
                // what the plugin is given: for one old kind of state that isn't the file
                let bytes = crate::plugins::state_as_loaded(&p.name, bytes);
                out += &format!(" {:x}", Sha256::digest(&bytes));
            }
        }
        out.push('\n');
    }
    out
}

/// `Renderer._chain_key_of(name, win)`: everything a track's effects output depends on.
pub fn render_chain_key(song: &Song, ed: &mut dyn SampleKeys, name: &str, win: (i64, i64)) -> Result<String, String> {
    // a track's pattern hits and notes are its clips here, so an edit of the pattern changes the key
    let flat = music_model::pattern::flat(song)?;
    let song: &Song = &flat;
    let t = song.track(name)?;
    let mut parts = vec![
        ("v", PyVal::Int(RENDER_VERSION)),
        ("win", PyVal::List(vec![PyVal::Int(win.0), PyVal::Int(win.1)])),
        ("sr", PyVal::Int(48000)),
        ("bpm", num(song.info.bpm)),
        ("key", s(&song.info.key)),
        ("kind", s(&t.kind)),
        ("fx", PyVal::List(t.fx.iter().map(|f| s(f)).collect())),
        ("auto", PyVal::List(song.automation.iter().filter(|a| a.track == name && a.fx.is_some()).map(automation_dict).collect())),
    ];
    // what a plugin plays changes the sound: only a Rust song has them, so Python's keys stay as they are
    let plugins = plugin_key(song, name);
    if !plugins.is_empty() {
        parts.push(("plugins", s(&plugins)));
    }
    if t.kind == "track" {
        let clips: Vec<_> = song.clips_on(name).into_iter().map(|(_, c)| c).collect();
        let cl: Vec<PyVal> = clips
            .iter()
            .map(|c| {
                let mut d: Vec<(String, PyVal)> = CLIP_FIELDS.iter().map(|k| (k.to_string(), c.field(k))).collect();
                // only a stretched clip has it, so the keys of other songs stay Python's
                if c.stretched() {
                    d.push(("stretch".into(), c.field("stretch")));
                }
                // and only a panned or pitched clip has these
                for k in ["pan", "pitch"] {
                    if c.field(k) != music_model::song::Clip::default_of(k) {
                        d.push((k.into(), c.field(k)));
                    }
                }
                PyVal::Dict(d.into_iter().collect())
            })
            .collect();
        let mut keys = std::collections::BTreeSet::new();
        for c in &clips {
            // a note clip on an instrument track has no sample
            if !c.sample.is_empty() {
                keys.insert(sample_key(song, ed, &c.sample)?);
            }
        }
        if let Some(p) = song.instrument(name) {
            for n in p.samples.iter().filter(|n| !n.is_empty()) {
                keys.insert(sample_key(song, ed, n)?);
            }
        }
        parts.push(("clips", PyVal::List(cl)));
        parts.push(("samples", PyVal::List(keys.into_iter().map(PyVal::Str).collect())));
    } else if t.kind == "group" {
        let kids: Vec<String> = song.children(name).iter().map(|c| c.name.clone()).collect();
        let mut ins = vec![];
        for c in kids {
            ins.push(PyVal::Str(render_final_key(song, ed, &c, win)?));
        }
        // sends into the group (only a Rust song has them, so Python's keys stay as they are)
        for o in &song.tracks {
            if let Some(lv) = o.sends.get(name) {
                let mut x = vec![s(&o.name), lv.pyval(), PyVal::Str(render_final_key(song, ed, &o.name, win)?)];
                if o.pre_sends.contains(name) {
                    x.push(s("pre"));
                }
                ins.push(PyVal::List(x));
            }
        }
        parts.push(("in", PyVal::List(ins)));
    } else {
        let mut ins = vec![];
        for o in &song.tracks {
            if let Some(lv) = o.sends.get(name) {
                let mut x = vec![s(&o.name), lv.pyval(), PyVal::Str(render_final_key(song, ed, &o.name, win)?)];
                if o.pre_sends.contains(name) {
                    x.push(s("pre"));
                }
                ins.push(PyVal::List(x));
            }
        }
        parts.push(("in", PyVal::List(ins)));
    }
    Ok(sha24(&sorted(dict(parts)).json(true)))
}

/// `Renderer._final_key_of(name, win)`: the chain, the fader, the mute and the sidechain.
pub fn render_final_key(song: &Song, ed: &mut dyn SampleKeys, name: &str, win: (i64, i64)) -> Result<String, String> {
    let t = song.track(name)?.clone();
    let sc = PyVal::Dict(t.sidechain.clone());
    let sck = match t.sc_from() {
        Some(from) if !t.sidechain.is_empty() => PyVal::Str(render_chain_key(song, ed, &from, win)?),
        _ => PyVal::None,
    };
    let parts = vec![
        ("chain", PyVal::Str(render_chain_key(song, ed, name, win)?)),
        ("vol", t.volume_db.pyval()),
        ("pan", t.pan.pyval()),
        ("mute", PyVal::Bool(t.mute)),
        ("sc", sc),
        ("sck", sck),
        ("auto", PyVal::List(song.automation.iter().filter(|a| a.track == name && a.fx.is_none()).map(automation_dict).collect())),
    ];
    Ok(sha24(&sorted(dict(parts)).json(true)))
}
