// What the mixer view (src/mixer/) asks of the player (docs/editor.md, the mixer view): output
// levels, solo, and the list of effects an insert slot can take.
use crate::App;
use serde_json::{json, Value};
use tauri::State;

/// Peaks since the last call, the master's peak after the limiter, and its momentary loudness in
/// LUFS (null while silent). With the live engine (playback = "rust") every track, group and
/// return has a peak; with playback = "python" only the outputs the file mixer plays do (a group,
/// a return, a track outside a group).
#[tauri::command]
pub fn levels(app: State<App>) -> Value {
    match &app.engine {
        Some(e) => e.levels(),
        None => json!({ "set": 0, "outputs": {}, "master": 0.0, "lufs": null }),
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
/// value, choices, auto, whole }] }` (whole: the value takes whole numbers). A hosted plugin:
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
    let key = crate::plugwin::plugin_key(&song, &track, &fx)?;
    let id = song.plugins[&key].id.clone();
    let code = app.settings.as_ref().map(|s| s.code.clone()).unwrap_or_default();
    editor_core::settings::set_favourite(&editor_core::settings::settings_file(), &code, &id, &name, on)
}

pub fn preset_list(song: &music_model::song::Song, track: &str, fx: &str, plugins: &mut dyn music_model::seams::Plugins, settings_file: &std::path::Path) -> Value {
    let none = json!({ "names": [], "favourites": [], "state": "" });
    let Ok(key) = crate::plugwin::plugin_key(song, track, fx) else { return none };
    let p = &song.plugins[&key];
    if p.is_builtin() {
        return none;
    }
    let names = plugins.presets(&p.id).unwrap_or_default();
    if names.is_empty() {
        return none;
    }
    // a star on a preset the plugin no longer has is not shown
    let favourites: Vec<String> = editor_core::settings::favourites(settings_file, &p.id).into_iter().filter(|f| names.contains(f)).collect();
    json!({ "names": names, "favourites": favourites, "state": p.state })
}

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
                    json!({ "name": p.name, "lo": p.lo_f(), "hi": p.hi_f(), "unit": p.unit, "value": v, "default": d, "choices": p.choices, "auto": p.auto, "whole": p.whole() })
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
