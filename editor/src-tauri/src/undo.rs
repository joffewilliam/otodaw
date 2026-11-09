// The undo history panel's commands (docs/editor.md, "Undo history"). The work is in
// editor/core/src/undo.rs; src/history/ draws the panel.

use crate::projects::open_song_path;
use crate::App;
use editor_core::session::Edit;
use editor_core::undo;
use serde_json::Value;
use tauri::State;

/// The open song's undo steps: `{ current, steps: [{ what, who, time, agent }] }`, state 0 first.
#[tauri::command]
pub fn undo_history(app: State<App>) -> Result<Value, String> {
    let song = open_song_path(&app)?;
    let s = app.settings_now().ok_or_else(|| app.problem.lock().unwrap().clone())?;
    Ok(undo::to_json(&undo::list(&song, &s)))
}

/// Take the song to state `index` of its undo history as one operation.
#[tauri::command]
pub async fn undo_goto(app: State<'_, App>, index: usize) -> Result<Edit, String> {
    let _change = app.ops.read().await;
    let song = open_song_path(&app)?;
    let s = app.settings_now().ok_or_else(|| app.problem.lock().unwrap().clone())?;
    let ss = app.sessions.as_ref().ok_or_else(|| app.problem.lock().unwrap().clone())?;
    undo::goto(ss, &song, &s, index).await
}
