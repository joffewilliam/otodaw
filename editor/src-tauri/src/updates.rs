// Help > Check for updates (docs/app_shell.md, part 9, "Updates"). Tauri's updater reads the
// update file at the `update_url` setting, compares its version with this app's, downloads the
// new installer and checks it against the public key in tauri.conf.json (ed25519, minisign)
// before it runs it. With no `update_url` the app never checks, so it calls nothing on the
// internet until the user sets an address.

use crate::App;
use serde_json::{json, Value};
use std::sync::Mutex;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_updater::{Update, UpdaterExt};

/// The update the last check found, kept for **Install**.
#[derive(Default)]
pub struct Updates {
    found: Mutex<Option<Update>>,
}

fn address(app: &App) -> Result<tauri::Url, String> {
    let s = app.settings_now().ok_or_else(|| app.problem.lock().unwrap().clone())?;
    let u = s.update_url.ok_or("No update address. Set one in Settings > General.")?;
    tauri::Url::parse(&u).map_err(|e| format!("{u}: {e}"))
}

fn updater(handle: &AppHandle, url: tauri::Url) -> Result<tauri_plugin_updater::Updater, String> {
    let h = handle.clone();
    handle
        .updater_builder()
        .endpoints(vec![url])
        .map_err(|e| e.to_string())?
        .timeout(std::time::Duration::from_secs(30))
        // a clean exit before the installer replaces the app: nothing to reopen at the next start
        .on_before_exit(move || {
            if let Some(r) = h.try_state::<crate::recovery::Recovery>() {
                r.exit();
            }
        })
        .build()
        .map_err(|e| e.to_string())
}

/// This app's version, and the newer one at the update address (null when this is the newest).
#[tauri::command]
pub async fn update_check(handle: AppHandle, app: State<'_, App>, updates: State<'_, Updates>) -> Result<Value, String> {
    let url = address(&app)?;
    let current = handle.package_info().version.to_string();
    let found = updater(&handle, url)?.check().await.map_err(|e| format!("Can't check for updates: {e}"))?;
    let out = match &found {
        Some(u) => json!({ "current": current, "version": u.version, "notes": u.body }),
        None => json!({ "current": current, "version": null, "notes": null }),
    };
    *updates.found.lock().unwrap() = found;
    Ok(out)
}

/// Download the update the last check found, check its signature, then run its installer: the app
/// closes, the installer replaces it in the same folder and starts the new version.
#[tauri::command]
pub async fn update_install(handle: AppHandle, updates: State<'_, Updates>) -> Result<(), String> {
    // a clone: after a failed download or a refused signature, Install can be tried again
    let u = updates.found.lock().unwrap().clone().ok_or("Check for updates first.")?;
    u.download_and_install(|_, _| {}, || {}).await.map_err(|e| format!("The update didn't install: {e}"))?;
    // Windows doesn't come back here: the installer runs and this process exits. Elsewhere the
    // new files are in place, so start them.
    handle.restart();
}
