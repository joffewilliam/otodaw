// Versions in the window (docs/app_shell.md, "Versions"): the list, what a version changed,
// restore, and the idle timer that makes a version after the `[versions]` idle minutes. The work
// is in editor/core/src/versions.rs; src/versions/dialog.ts draws the list.

use crate::App;
use editor_core::project::Layout;
use editor_core::versions::{self, Auto, Restored, Version};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};

/// How often the idle timer reads the `[versions]` idle minutes again.
const MINUTES_EVERY: Duration = Duration::from_secs(30);

fn open_song(app: &App) -> Result<PathBuf, String> {
    app.open.lock().unwrap().clone().ok_or_else(|| "No project is open.".into())
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

/// The open song's versions, newest first.
#[tauri::command]
pub async fn versions_list(app: State<'_, App>) -> Result<Vec<Version>, String> {
    let song = open_song(&app)?;
    blocking(move || versions::list(&song)).await
}

/// What a version changed against the one before it, in plain words.
#[tauri::command]
pub async fn versions_changes(app: State<'_, App>, hash: String) -> Result<Vec<String>, String> {
    let song = open_song(&app)?;
    blocking(move || versions::changes(&song, &hash)).await
}

/// Restore a version into the open song. Waits for the window's song changes, as Save version
/// does; the agent's batch goes on around it, one command at a time.
#[tauri::command]
pub async fn versions_restore(handle: AppHandle, hash: String) -> Result<Restored, String> {
    restore_in(&handle, hash, editor_core::session::USER).await
}

/// Restore a version, the page's and the agent's.
pub async fn restore_in(handle: &AppHandle, hash: String, who: &str) -> Result<Restored, String> {
    let app = handle.state::<App>();
    let _alone = app.ops.write().await;
    let song = open_song(&app)?;
    let ss = app.sessions.clone().ok_or_else(|| app.problem.lock().unwrap().clone())?;
    let r = versions::restore_as(&ss, &song, &hash, who).await?;
    let _ = handle.emit("versions", ());
    Ok(r)
}

/// The idle timer: once a second, look at the open song; after the idle minutes with no commands,
/// make a version if anything changed. It skips a second while Save version, Save as, Rename or a
/// restore runs.
pub fn start_idle(handle: AppHandle) {
    let run = move || {
        let mut auto: Option<Auto> = None;
        let mut read_at = Instant::now();
        loop {
            std::thread::sleep(versions::TICK);
            let app = handle.state::<App>();
            let Some(song) = app.open.lock().unwrap().clone() else {
                auto = None;
                continue;
            };
            if auto.as_ref().is_none_or(|a| a.song != song) {
                let Some(s) = app.settings_now() else { continue };
                auto = Some(Auto::new(Layout::of(&song, &s), s.versions.idle_minutes, s.versions.backups));
                read_at = Instant::now();
            } else if read_at.elapsed() >= MINUTES_EVERY {
                if let (Some(a), Some(s)) = (auto.as_mut(), app.settings_now()) {
                    a.set_minutes(s.versions.idle_minutes);
                    a.backups = s.versions.backups;
                }
                read_at = Instant::now();
            }
            let Ok(_alone) = app.ops.try_write() else { continue };
            let stepped = auto.as_mut().map(|a| a.step(Instant::now()));
            if let Some(e) = auto.as_mut().and_then(|a| a.take_backup_error()) {
                eprintln!("backup: {e}");
                let _ = handle.emit("backup-error", e);
            }
            match stepped {
                Some(Ok(Some(h))) => {
                    eprintln!("idle version {h} of {}", song.display());
                    let _ = handle.emit("versions", ());
                }
                Some(Err(e)) => eprintln!("idle version: {e}"),
                _ => {}
            }
        }
    };
    if let Err(e) = std::thread::Builder::new().name("idle-versions".into()).spawn(run) {
        eprintln!("idle versions: {e}");
    }
}
