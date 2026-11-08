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

/// The effects the song model knows, in its order.
#[tauri::command]
pub fn effect_names() -> Vec<&'static str> {
    music_model::fx::EFFECTS.iter().map(|k| k.name).collect()
}
