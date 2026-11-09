// File menu items for the private word bank; nothing here works without <tools>/word_bank_venv
// (editor/core/src/word_bank.rs). Starting the work returns at once; it runs in its own process.

use crate::App;
use editor_core::settings::Settings;
use editor_core::word_bank;
use serde_json::{json, Value};
use std::path::PathBuf;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;

fn settings(app: &App) -> Result<Settings, String> {
    app.settings_now().ok_or_else(|| app.problem.lock().unwrap().clone())
}

#[tauri::command]
pub fn words_available(app: State<App>) -> bool {
    settings(&app).map(|s| word_bank::available(&s)).unwrap_or(false)
}

/// File > Import vocals...: the normal file picker, then queue what was picked.
#[tauri::command]
pub async fn words_import(handle: AppHandle) -> Result<Vec<String>, String> {
    let s = settings(&handle.state::<App>())?;
    if !word_bank::available(&s) {
        return Err("Not available.".into());
    }
    let h = handle.clone();
    let files = tauri::async_runtime::spawn_blocking(move || h.dialog().file().set_title("Import vocals").add_filter("Audio", &["mp3", "wav"]).blocking_pick_files()).await.map_err(|e| e.to_string())?;
    let Some(files) = files else { return Ok(vec![]) };
    let files: Vec<PathBuf> = files.into_iter().filter_map(|f| f.into_path().ok()).collect();
    tauri::async_runtime::spawn_blocking(move || word_bank::add_files(&s, &files)).await.map_err(|e| e.to_string())?
}

/// File > Vocals from link...
#[tauri::command]
pub async fn words_add_link(app: State<'_, App>, url: String) -> Result<Vec<String>, String> {
    let s = settings(&app)?;
    tauri::async_runtime::spawn_blocking(move || word_bank::add_link(&s, &url)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn words_progress(app: State<App>) -> Vec<Value> {
    let Ok(s) = settings(&app) else { return vec![] };
    word_bank::progress(&s).into_iter().map(|w| json!({"name": w.name, "status": w.status, "words": w.words, "error": w.error, "progress": w.progress})).collect()
}
