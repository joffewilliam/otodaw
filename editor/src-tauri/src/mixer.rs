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

/// The effects the song model knows, in its order.
#[tauri::command]
pub fn effect_names() -> Vec<&'static str> {
    music_model::fx::EFFECTS.iter().map(|k| k.name).collect()
}
