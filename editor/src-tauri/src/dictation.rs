// The chat's microphone button (editor/core/src/dictation.rs): listen, then return the words said.
// The work is blocking (the sound device, the speech model), so it runs off the main thread.

use crate::App;
use editor_core::dictation::{self, Dictation};
use editor_core::settings::Settings;
use tauri::State;

fn settings(app: &App) -> Result<Settings, String> {
    app.settings_now().ok_or_else(|| app.problem.lock().unwrap().clone())
}

/// True when the speech model's Python is installed; the button is hidden otherwise.
#[tauri::command]
pub fn dictate_available(app: State<App>) -> bool {
    settings(&app).map(|s| dictation::available(&s)).unwrap_or(false)
}

/// Start listening on the default input.
#[tauri::command]
pub async fn dictate_start(app: State<'_, App>, d: State<'_, Dictation>) -> Result<(), String> {
    let s = settings(&app)?;
    let d = d.inner().clone();
    tauri::async_runtime::spawn_blocking(move || d.start(&s)).await.map_err(|e| e.to_string())?
}

/// Stop listening and return the words said; empty for a press too short to be speech.
#[tauri::command]
pub async fn dictate_stop(d: State<'_, Dictation>) -> Result<String, String> {
    let d = d.inner().clone();
    tauri::async_runtime::spawn_blocking(move || d.stop()).await.map_err(|e| e.to_string())?
}

/// Stop listening and drop what was heard.
#[tauri::command]
pub fn dictate_cancel(d: State<Dictation>) {
    d.cancel();
}
