// What the mixer view (src/mixer/) asks of the player (docs/editor.md, the mixer view): output
// levels, solo, and the list of effects an insert slot can take.
use crate::App;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::State;

/// What one window hasn't read yet: the highest peaks since its last call.
struct Unread {
    levels: Value,
    asked: Instant,
}

/// A window that hasn't asked for this long no longer has levels kept for it.
const UNREAD_KEEP: Duration = Duration::from_secs(2);

static UNREAD: Mutex<Option<HashMap<String, Unread>>> = Mutex::new(None);

/// Add newly read levels to what a window hasn't read yet: the higher peak of each output and of
/// the master, and the newest set and loudness.
pub fn merge_levels(kept: &mut Value, new: &Value) {
    if kept.is_null() {
        *kept = new.clone();
        return;
    }
    let peak = |a: &Value, b: &Value| json!(a.as_f64().unwrap_or(0.0).max(b.as_f64().unwrap_or(0.0)));
    // another playing set: its outputs replace the old ones
    let same = kept["set"] == new["set"];
    let mut outs = if same { kept["outputs"].as_object().cloned().unwrap_or_default() } else { Default::default() };
    for (k, v) in new["outputs"].as_object().into_iter().flatten() {
        let p = outs.get(k).map_or_else(|| v.clone(), |o| peak(o, v));
        outs.insert(k.clone(), p);
    }
    *kept = json!({ "set": new["set"], "outputs": outs, "master": peak(&kept["master"], &new["master"]), "lufs": new["lufs"] });
}

/// Peaks since this window's last call, the master's peak after the limiter, and its momentary
/// loudness in LUFS (null while silent). Each window gets every peak: the mixer and a synth window
/// can both show levels. With the live engine (playback = "rust") every track, group and
/// return has a peak; with playback = "python" only the outputs the file mixer plays do (a group,
/// a return, a track outside a group).
#[tauri::command]
pub fn levels(app: State<App>, window: tauri::Window) -> Value {
    let Some(e) = &app.engine else { return json!({ "set": 0, "outputs": {}, "master": 0.0, "lufs": null }) };
    let mut all = UNREAD.lock().unwrap_or_else(|e| e.into_inner());
    let all = all.get_or_insert_with(HashMap::new);
    let new = e.levels();
    let now = Instant::now();
    all.retain(|_, u| now.duration_since(u.asked) < UNREAD_KEEP);
    for u in all.values_mut() {
        merge_levels(&mut u.levels, &new);
    }
    let mine = all.insert(window.label().to_string(), Unread { levels: Value::Null, asked: now });
    match mine {
        Some(mut u) if !u.levels.is_null() => u.levels.take(),
        _ => new,
    }
}

/// Solo these tracks, or none with an empty list (playback = "python": top-level outputs only).
/// For listening only; the song file doesn't hold it.
#[tauri::command]
pub fn solo(app: State<App>, names: Vec<String>) {
    if let Some(e) = &app.engine {
        e.set_solo(names);
    }
}

/// Hear a fader or pan drag before it is in the song (the mixer view commits it on mouse-up).
/// Both are optional: a missing one keeps the song's value.
#[tauri::command]
pub fn preview(app: State<App>, name: String, volume_db: Option<f64>, pan: Option<f64>) {
    if let Some(e) = &app.engine {
        e.set_preview(&name, volume_db, pan);
    }
}

/// The master volume slider: how loud the speakers play, in dB (0 is the song as it is, +6 the
/// most, -60 and below silent). For listening only: the song file, renders and exports don't
/// have it.
#[tauri::command]
pub fn listen_volume(db: f64) {
    editor_core::output::set_listen_db(db as f32);
}

/// Drop every drag preview; the song's values play again.
#[tauri::command]
pub fn preview_clear(app: State<App>) {
    if let Some(e) = &app.engine {
        e.clear_preview();
    }
}

/// The effect parameters an automation lane can draw, per effect the song model knows:
/// `[{ name, params: [{ name, lo, hi, unit }] }]`, only the ones `automate` takes.
#[tauri::command]
pub fn effect_params() -> Value {
    let list: Vec<Value> = music_model::fx::EFFECTS
        .iter()
        .map(|k| {
            let ps: Vec<Value> = k
                .params
                .iter()
                .filter(|p| p.auto)
                .map(|p| json!({ "name": p.name, "lo": p.lo_f(), "hi": p.hi_f(), "unit": p.unit }))
                .collect();
            json!({ "name": k.name, "params": ps })
        })
        .collect();
    Value::Array(list)
}

/// The plugin parameters an automation lane can draw on `track` of the open song: its insert
/// plugins and its instrument (hosted or built-in), as `automate` takes them:
/// `{ params: [{ fx, plugin, id, name, min, max, unit, steps }], errors: [...] }` with `fx` the
/// plugin's place in the chain or "instrument". A plugin that can't be read is in `errors`.
#[tauri::command]
pub fn lane_params(app: State<App>, track: String) -> Result<Value, String> {
    let Some(path) = app.open.lock().unwrap().clone() else {
        return Ok(json!({ "params": [], "errors": [] }));
    };
    let song = music_model::song::Song::load(&path)?;
    let mut plugins = music_model::seams::make_plugins();
    let (ps, errors) = music_model::commands::lane_params(&song, plugins.as_mut(), &track)?;
    let params: Vec<Value> = ps
        .iter()
        .map(|q| {
            let fx = match &q.fx {
                music_model::song::FxRef::N(n) => json!(n),
                music_model::song::FxRef::Name(s) => json!(s),
            };
            let p = &q.param;
            json!({ "fx": fx, "plugin": q.plugin, "id": p.id, "name": p.name, "min": p.min, "max": p.max, "unit": p.unit, "steps": p.steps })
        })
        .collect();
    Ok(json!({ "params": params, "errors": errors }))
}

/// The bands of the spectrum analyser at `fx` (its place in the chain, from 1) on `track`, as the live
/// engine publishes them: `{ bands: [dB, ...], count }`, 64 values from 20 Hz to 20 kHz; `count` grows
/// with every update. Null when the engine is not playing that effect (no project, no live engine, or
/// the effect is not an analyser).
#[tauri::command]
pub fn spectrum(track: String, fx: String) -> Value {
    let Ok(place) = fx.parse::<usize>() else { return Value::Null };
    match songrender::taps::read(&track, place) {
        Some((bands, count)) => json!({ "bands": bands, "count": count }),
        None => Value::Null,
    }
}

/// The effects the song model knows, in its order.
#[tauri::command]
pub fn effect_names() -> Vec<&'static str> {
    music_model::fx::EFFECTS.iter().map(|k| k.name).collect()
}

/// The values an insert or a plugin instrument shows as knobs: `fx` is the effect's place from 1
/// or "instrument". A built-in effect: `{ kind: "effect", name, params: [{ name, lo, hi, unit,
/// value, choices, auto, whole, switch }] }` (whole: the value takes whole numbers; switch: an on/off value, 0 or 1). A hosted plugin:
/// `{ kind: "plugin", key, name, open, params: [{ id,
/// name, min, max, unit, steps, group, value, set }] }`, its values as the song sets them, else as
/// the playing plugin has them, else its defaults (`set`: the song sets it); read-only ones are
/// left out.
#[tauri::command]
pub fn knob_params(app: State<App>, track: String, fx: String) -> Result<Value, String> {
    let path = app.open.lock().unwrap().clone().ok_or("No project is open.")?;
    let song = music_model::song::Song::load(&path)?;
    knob_values(&song, &track, &fx, music_model::seams::make_plugins().as_mut())
}

/// The presets of the hosted plugin at `fx` (an effect's place, or "instrument") on `track`, and the
/// ones starred for it in the settings `file`: `{ names: [...], favourites: [...] }`. A built-in
/// effect or instrument, or a plugin that reports no presets, has none.
#[tauri::command]
pub fn plugin_presets(app: State<App>, track: String, fx: String) -> Result<Value, String> {
    let path = app.open.lock().unwrap().clone().ok_or("No project is open.")?;
    let song = music_model::song::Song::load(&path)?;
    Ok(preset_list(&song, &track, &fx, music_model::seams::make_plugins().as_mut(), &editor_core::settings::settings_file()))
}

/// Star (`on`) or unstar preset `name` of the plugin at `fx` on `track`, kept per plugin in the
/// app's settings, not in the song. Returns the plugin's starred presets.
#[tauri::command]
pub fn plugin_favourite(app: State<App>, track: String, fx: String, name: String, on: bool) -> Result<Vec<String>, String> {
    let path = app.open.lock().unwrap().clone().ok_or("No project is open.")?;
    let song = music_model::song::Song::load(&path)?;
    let code = app.settings.as_ref().map(|s| s.code.clone()).unwrap_or_default();
    editor_core::presets::set_favourite(&song, &track, &fx, &name, on, &editor_core::settings::settings_file(), &code)
}

pub use editor_core::presets::preset_list;

pub fn knob_values(song: &music_model::song::Song, track: &str, fx: &str, plugins: &mut dyn music_model::seams::Plugins) -> Result<Value, String> {
    use music_model::fx::Val;
    let t = song.track(track)?;
    if fx != music_model::song::INSTRUMENT_FX {
        let n: usize = fx.parse().map_err(|_| format!("effect '{fx}': use its place in the chain"))?;
        let spec = t.fx.get(n.wrapping_sub(1)).ok_or_else(|| format!("{track} has no effect {fx}"))?;
        if music_model::song::plugin_key_of(spec).is_none() {
            let eff = music_model::fx::parse(spec)?;
            let ps: Vec<Value> = eff
                .kind
                .params
                .iter()
                .map(|p| {
                    let v = match eff.get(p.name) {
                        Val::F(x) => json!(x),
                        Val::S(s) => json!(s),
                    };
                    let d = match p.default_val() {
                        Val::F(x) => json!(x),
                        Val::S(s) => json!(s),
                    };
                    json!({ "name": p.name, "lo": p.lo_f(), "hi": p.hi_f(), "unit": p.unit, "value": v, "default": d, "choices": p.choices, "auto": p.auto, "whole": p.whole(), "switch": p.switch })
                })
                .collect();
            return Ok(json!({ "kind": "effect", "name": eff.name(), "params": ps }));
        }
    }
    let key = crate::plugwin::plugin_key(song, track, fx)?;
    let p = &song.plugins[&key];
    if p.is_builtin() {
        return Err(format!("{} is a built-in instrument", p.name));
    }
    let descs = plugins.params(&p.id).map_err(|e| match e {
        music_model::seams::SeamError::User(m) | music_model::seams::SeamError::Internal(m) => m,
    })?;
    #[cfg(windows)]
    let live = songrender::plugins::live(&key).map(|x| x.0);
    let playing = |_id: u32| -> Option<f64> {
        #[cfg(windows)]
        if let Some(h) = &live {
            // a window opening holds the plugin for a moment: the default shows then
            return h.try_lock().ok().and_then(|h| h.value(_id));
        }
        None
    };
    let ps: Vec<Value> = descs
        .iter()
        .filter(|d| !d.read_only)
        .map(|d| {
            let set = p.param(d.id).map(|q| q.value.v);
            let value = set.or_else(|| playing(d.id)).unwrap_or(d.default);
            json!({ "id": d.id, "name": d.name, "min": d.min, "max": d.max, "unit": d.unit, "steps": d.steps, "group": d.group, "value": value, "set": set.is_some() })
        })
        .collect();
    Ok(json!({ "kind": "plugin", "key": key, "name": p.name, "open": crate::plugwin::plugin_windows().contains(&key), "params": ps }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unread_levels_keep_the_highest_peak_of_each_output() {
        let mut kept = Value::Null;
        merge_levels(&mut kept, &json!({ "set": 3, "outputs": { "Bass": 0.2, "Lead": 0.9 }, "master": 0.5, "lufs": -20.0 }));
        merge_levels(&mut kept, &json!({ "set": 3, "outputs": { "Bass": 0.7, "Lead": 0.1, "Pad": 0.3 }, "master": 0.4, "lufs": null }));
        assert_eq!(kept, json!({ "set": 3, "outputs": { "Bass": 0.7, "Lead": 0.9, "Pad": 0.3 }, "master": 0.5, "lufs": null }));
    }

    #[test]
    fn another_playing_set_replaces_the_outputs() {
        let mut kept = json!({ "set": 3, "outputs": { "Bass": 0.9 }, "master": 0.1, "lufs": null });
        merge_levels(&mut kept, &json!({ "set": 4, "outputs": { "Lead": 0.2 }, "master": 0.3, "lufs": -14.0 }));
        assert_eq!(kept, json!({ "set": 4, "outputs": { "Lead": 0.2 }, "master": 0.3, "lufs": -14.0 }));
    }
}
