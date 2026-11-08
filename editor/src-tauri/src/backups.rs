// File > Open backup...: the song's rolling backups (editor_core::backups) and opening one.

use crate::App;
use editor_core::backups::{self, Backup};
use tauri::{AppHandle, Emitter, Manager, State};

fn open_song(app: &App) -> Result<std::path::PathBuf, String> {
    app.open.lock().unwrap().clone().ok_or_else(|| "No project is open.".into())
}

/// The open song's backups, newest first.
#[tauri::command]
pub async fn backups_list(app: State<'_, App>) -> Result<Vec<Backup>, String> {
    let song = open_song(&app)?;
    tokio::task::spawn_blocking(move || backups::list(&song)).await.map_err(|e| e.to_string())
}

/// Open a backup: it becomes the song as one change with an undo step. The song as it is now is
/// backed up first. -> whether the song changed.
#[tauri::command]
pub async fn backups_open(handle: AppHandle, name: String) -> Result<bool, String> {
    open_in(&handle, name, None).await.map(|(_, changed)| changed)
}

/// Open a backup, the page's and the agent's. With `agent` (`agent:<name>`) a version of the
/// song as it is now is made before, and its hash is returned. -> (that version, whether the song changed).
pub async fn open_in(handle: &AppHandle, name: String, agent: Option<&str>) -> Result<(Option<String>, bool), String> {
    let app = handle.state::<App>();
    let _alone = app.ops.write().await;
    let song = open_song(&app)?;
    let ss = app.sessions.clone().ok_or_else(|| app.problem.lock().unwrap().clone())?;
    let keep = app.settings_now().map(|s| s.versions.backups).unwrap_or(editor_core::settings::BACKUPS);
    let (before, changed) = if let Some(who) = agent {
        backups::open_after_version(&ss, &song, &name, keep, who).await?
    } else {
        (None, backups::open(&ss, &song, &name, keep).await?)
    };
    let _ = handle.emit("versions", ());
    Ok((before, changed))
}
