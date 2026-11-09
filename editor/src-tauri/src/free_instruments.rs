// The free instruments rows of Settings > Plugins and the first-launch dialog. The downloads are in
// editor/core/src/free_instruments.rs; this file connects them to the page and reloads the plugin
// and sample lists when a download finishes.

use crate::{appsettings, browser, App};
use editor_core::free_instruments::{self as fi, Downloader, Group, Row};
use serde_json::Value;
use std::sync::OnceLock;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

#[derive(Default)]
pub struct FreeInstruments(OnceLock<Downloader>);

impl FreeInstruments {
    fn get(&self) -> Result<&Downloader, String> {
        self.0.get().ok_or_else(|| "The settings could not be read.".to_string())
    }
}

/// Start the downloader with the running app's tools folder.
pub fn start(handle: &AppHandle, tools: std::path::PathBuf, code: &std::path::Path) {
    let plan = fi::plan_for(code);
    if let Err(e) = &plan {
        eprintln!("free instruments: {e}");
    }
    let (notify_handle, done_handle) = (handle.clone(), handle.clone());
    let notify = Box::new(move |rows: &[Row]| {
        let _ = notify_handle.emit("free-instruments", fi::state_json(rows));
    });
    let finished = Box::new(move |groups: &[Group]| after_install(&done_handle, groups));
    let d = Downloader::new(tools, plan, notify, finished);
    let _ = handle.state::<FreeInstruments>().0.set(d);
}

/// Reload what the new files changed: the plugin list (sfizz, Surge XT) and the sample library.
fn after_install(handle: &AppHandle, groups: &[Group]) {
    if groups.contains(&Group::Synth) {
        browser::scan_when_free(&handle.state::<App>(), &handle.state::<browser::Browser>());
    }
    if groups.contains(&Group::Orchestra) {
        while matches!(appsettings::scan_state(), editor_core::mcp::Scan::Running) {
            std::thread::sleep(Duration::from_millis(250));
        }
        if let Err(e) = appsettings::rescan_in(handle) {
            eprintln!("free instruments: the sample scan did not start: {e}");
        }
    }
}

fn state(d: &Downloader) -> Value {
    fi::state_json(&d.rows())
}

#[tauri::command]
pub fn free_instruments_state(f: State<FreeInstruments>) -> Result<Value, String> {
    Ok(state(f.get()?))
}

/// Queue the rows. Starting one counts as answering the first-launch offer.
#[tauri::command]
pub fn free_instruments_download(f: State<FreeInstruments>, ids: Vec<String>) -> Result<Value, String> {
    let d = f.get()?;
    fi::set_asked()?;
    for id in ids {
        let g = Group::from_id(&id).ok_or("No such row.")?;
        d.start(g)?;
    }
    Ok(state(d))
}

#[tauri::command]
pub fn free_instruments_cancel(f: State<FreeInstruments>, id: String) -> Result<(), String> {
    let g = Group::from_id(&id).ok_or("No such row.")?;
    f.get()?.cancel(g);
    Ok(())
}

/// **Not now**: the rows stay in Settings > Plugins.
#[tauri::command]
pub fn free_instruments_not_now() -> Result<(), String> {
    fi::set_asked()
}
