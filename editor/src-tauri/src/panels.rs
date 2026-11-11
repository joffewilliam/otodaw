// The windows of single panels (docs/editor.md, "Shortcuts, themes and panel windows"): the mixer,
// the channel rack and the piano roll can leave the main window. The panel's window loads the
// same page (src/popmode.ts reads the window's label, `pop-<panel>`), which shows that panel
// alone. The song, undo and the keys work there as in the main window because the panel reads the
// song from Rust like the main window does. Where a window was is kept in settings.toml
// ([windows.<panel>], editor_core::settings).

use crate::App;
use editor_core::settings::{self, Place, POP_PANELS};
use serde_json::json;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, Window, WindowEvent};

const PREFIX: &str = "pop-";
/// A window moved and resized by hand saves its place after this long without a change.
const SAVE_AFTER: Duration = Duration::from_millis(600);

/// The last place of each panel window, and a number that changes with each change of it.
static PLACES: Mutex<Option<HashMap<String, Place>>> = Mutex::new(None);
static CHANGES: AtomicU64 = AtomicU64::new(0);

fn panel_ok(panel: &str) -> Result<(), String> {
    if POP_PANELS.contains(&panel) {
        Ok(())
    } else {
        Err(format!("{panel} can't have a window of its own."))
    }
}

fn title(panel: &str) -> &'static str {
    match panel {
        "mixer" => "Mixer",
        "rack" => "Channel rack",
        _ => "Piano roll",
    }
}

/// MUSIC_EDITOR_WINDOW is set: a test run, which must not take the focus.
pub(crate) fn test_run() -> Option<(i32, i32)> {
    let v = std::env::var("MUSIC_EDITOR_WINDOW").ok()?;
    let n: Vec<i32> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
    (n.len() >= 2).then(|| (n[0], n[1]))
}

/// Whether a window at `p` would show on some monitor (a monitor may be gone since it was saved).
pub(crate) fn on_screen(app: &AppHandle, p: &Place) -> bool {
    let monitors = app.available_monitors().unwrap_or_default();
    if monitors.is_empty() {
        return true;
    }
    monitors.iter().any(|m| {
        let (mp, ms) = (m.position(), m.size());
        // the top-left corner of the window is on the monitor, with some of the window inside
        p.x >= mp.x - 40 && p.y >= mp.y - 10 && p.x < mp.x + ms.width as i32 - 80 && p.y < mp.y + ms.height as i32 - 40
    })
}

/// How far down and right a panel's first window sits from the main window's, so that windows
/// opened together don't cover each other: each panel one step further than the one before.
fn step(panel: &str) -> i32 {
    let i = POP_PANELS.iter().position(|p| *p == panel).unwrap_or(0) as i32;
    i * 50
}

/// Where a new window goes: where it was last, else beside the main window, each panel a step
/// further down and right (a test run: from 40 px down and right of MUSIC_EDITOR_WINDOW's place).
fn place_for(app: &AppHandle, panel: &str) -> Place {
    let saved = app.state::<App>().settings_now().and_then(|s| s.windows.get(panel).copied());
    if let Some(p) = saved.filter(|p| on_screen(app, p)) {
        return p;
    }
    let (w, h) = match panel {
        "mixer" => (1200, 620),
        "rack" => (900, 560),
        _ => (1100, 640),
    };
    let (x, y) = match test_run() {
        Some((x, y)) => (x + 40 + step(panel), y + 40 + step(panel)),
        None => app
            .get_webview_window("main")
            .and_then(|m| m.outer_position().ok())
            .map(|p| (p.x + 60 + step(panel), p.y + 60 + step(panel)))
            .unwrap_or((100, 100)),
    };
    Place { x, y, w, h }
}

/// Open the panel's window, or bring it forward when it is open. A test run opens it without
/// taking the focus.
#[tauri::command]
pub async fn panel_pop(app: AppHandle, panel: String) -> Result<(), String> {
    panel_ok(&panel)?;
    let label = format!("{PREFIX}{panel}");
    let quiet = test_run().is_some();
    if let Some(w) = app.get_webview_window(&label) {
        if !quiet {
            let _ = w.set_focus();
        }
        return Ok(());
    }
    let p = place_for(&app, &panel);
    let scale = app
        .available_monitors()
        .unwrap_or_default()
        .into_iter()
        .find(|m| {
            let (mp, ms) = (m.position(), m.size());
            p.x >= mp.x && p.x < mp.x + ms.width as i32 && p.y >= mp.y && p.y < mp.y + ms.height as i32
        })
        .map(|m| m.scale_factor())
        .unwrap_or(1.0);
    let mut b = tauri::WebviewWindowBuilder::new(&app, &label, tauri::WebviewUrl::App("index.html".into()))
        .title(title(&panel))
        .min_inner_size(300.0, 200.0)
        .position(p.x as f64 / scale, p.y as f64 / scale)
        .inner_size(p.w as f64 / scale, p.h as f64 / scale);
    if quiet {
        b = b.focused(false);
    }
    let win = b.build().map_err(|e| e.to_string())?;
    // once more in physical pixels, now the window is on its monitor
    let _ = win.set_position(PhysicalPosition::new(p.x, p.y));
    let _ = win.set_size(PhysicalSize::new(p.w, p.h));
    PLACES.lock().unwrap().get_or_insert_with(HashMap::new).insert(panel, p);
    Ok(())
}

/// Close the panel's window; the panel goes back into the main window (the page hears
/// "panel-closed").
#[tauri::command]
pub async fn panel_back(app: AppHandle, panel: String) -> Result<(), String> {
    panel_ok(&panel)?;
    if let Some(w) = app.get_webview_window(&format!("{PREFIX}{panel}")) {
        w.destroy().map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn save_place(app: &AppHandle, panel: &str) {
    let Some(p) = PLACES.lock().unwrap().as_ref().and_then(|m| m.get(panel).copied()) else { return };
    let Some(s) = app.state::<App>().settings_now() else { return };
    let patch = json!({ "windows": { panel: { "x": p.x, "y": p.y, "w": p.w, "h": p.h } } });
    if let Err(e) = settings::write_patch(&settings::settings_file(), &s.code, &patch) {
        eprintln!("panel window place not saved: {e}");
    }
}

/// Every window event of the app: a panel window's place is kept as it changes, and its closing
/// puts the panel back; the main window closing closes the panel windows.
pub fn window_event(window: &Window, event: &WindowEvent) {
    let label = window.label().to_string();
    let app = window.app_handle().clone();
    if label == "main" {
        if let WindowEvent::Destroyed = event {
            for (l, w) in app.webview_windows() {
                if l.starts_with(PREFIX) {
                    let _ = w.destroy();
                }
            }
        }
        return;
    }
    let Some(panel) = label.strip_prefix(PREFIX).map(String::from) else { return };
    match event {
        WindowEvent::Moved(_) | WindowEvent::Resized(_) => {
            let (Ok(pos), Ok(size)) = (window.outer_position(), window.inner_size()) else { return };
            // a minimized window reports a place far off screen
            if size.width < 200 || size.height < 200 || pos.x < -30000 || pos.y < -30000 {
                return;
            }
            PLACES.lock().unwrap().get_or_insert_with(HashMap::new).insert(panel.clone(), Place { x: pos.x, y: pos.y, w: size.width, h: size.height });
            let n = CHANGES.fetch_add(1, Ordering::SeqCst) + 1;
            std::thread::spawn(move || {
                std::thread::sleep(SAVE_AFTER);
                if CHANGES.load(Ordering::SeqCst) == n {
                    save_place(&app, &panel);
                }
            });
        }
        WindowEvent::Destroyed => {
            save_place(&app, &panel);
            let _ = app.emit("panel-closed", &panel);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_panel_window_opens_at_its_own_place() {
        let mut steps: Vec<i32> = POP_PANELS.iter().map(|p| step(p)).collect();
        steps.sort();
        steps.dedup();
        assert_eq!(steps.len(), POP_PANELS.len());
        assert!(steps.windows(2).all(|w| w[1] - w[0] >= 40));
    }
}
