// The browser panel's commands (docs/app_shell.md, "Browser"): the sample index and its search,
// the preview player, and the plugin list. The work is in editor/core/src/browser (the index, the
// query, the tree, the preview) and editor/plugdev (the plugin list from the scanner).

use crate::App;
use editor_core::browser::library::Library;
use editor_core::browser::preview::{self, Event, Fit, Previewer, Request, SongRef, PREVIEW_GAIN_DB};
use editor_core::browser::{search, tree};
use music_model::userlib::{self, UserLib};
use plugdev::PluginRegistry;
use plughost::scan::{ScanCache, ScanOptions};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;
use tauri::{AppHandle, Emitter, State};

static APP: OnceLock<AppHandle> = OnceLock::new();

/// Called once the window exists, so preview events can reach the page.
pub fn set_app(h: AppHandle) {
    let _ = APP.set(h);
}

fn emit(name: &str, v: Value) {
    if let Some(h) = APP.get() {
        let _ = h.emit(name, v);
    }
}

/// What the commands share.
pub struct Browser {
    lib: Mutex<Option<Arc<Library>>>,
    tree: Mutex<Option<Value>>,
    preview: Previewer,
    plugins: Mutex<Value>,
}

/// The two sides of the preview player. The mixer goes to the sound device (`audio::start`), the
/// player into the app's state.
pub fn preview_pair() -> (Previewer, preview::PreviewMixer) {
    preview::new(|e| match e {
        Event::Started(s) => emit(
            "browser-preview",
            json!({ "type": "started", "id": s.id, "prepMs": s.prep_ms, "queueMs": s.queue_ms, "deviceMs": s.device_ms, "totalMs": s.total_ms, "cached": s.cached, "seconds": s.seconds }),
        ),
        Event::Failed { id, error } => emit("browser-preview", json!({ "type": "failed", "id": id, "error": error })),
    })
}

impl Browser {
    pub fn new(preview: Previewer) -> Browser {
        Browser { lib: Mutex::new(None), tree: Mutex::new(None), preview, plugins: Mutex::new(json!({ "plugins": [], "failed": 0, "scanning": false })) }
    }

    /// Drop the loaded sample index: the next `browser_load` reads the new file (after a rescan).
    pub fn forget_library(&self) {
        *self.lib.lock().unwrap() = None;
        *self.tree.lock().unwrap() = None;
    }

    /// Play a sound file once through the output at the preview level (Settings > Audio).
    pub fn play_file(&self, path: PathBuf) {
        self.preview.play(Request { id: "test-sound".into(), path, fit: Fit::none(), looping: false, gain_db: gain_db() });
    }

    fn library(&self) -> Result<Arc<Library>, String> {
        self.lib.lock().unwrap().clone().ok_or_else(|| "The sample library isn't loaded.".to_string())
    }
}

/// `%LOCALAPPDATA%\music-editor\plugin-scan.json`: what the plugin scanner found.
fn scan_cache() -> PathBuf {
    editor_core::settings::cache_folder().parent().map(|p| p.to_path_buf()).unwrap_or_default().join("plugin-scan.json")
}

/// The user's starred and tagged samples: a file beside the settings file.
fn marks_file() -> PathBuf {
    userlib::file_in(editor_core::settings::settings_file().parent().unwrap_or(std::path::Path::new("")))
}

/// The marks, or none when the file doesn't read (the panel shows the problem on a change).
fn marks() -> UserLib {
    UserLib::load(&marks_file()).unwrap_or_default()
}

/// Read the sample index (once) and build the tree.
#[tauri::command]
pub async fn browser_load(app: State<'_, App>, b: State<'_, Browser>) -> Result<Value, String> {
    if let (Some(l), Some(t)) = (b.lib.lock().unwrap().clone(), b.tree.lock().unwrap().clone()) {
        return Ok(json!({ "samples": l.samples().count(), "built": l.built, "loadMs": 0, "tree": t }));
    }
    let tools = app.settings.as_ref().ok_or_else(|| app.problem.lock().unwrap().clone())?.tools.clone();
    let path = Library::index_path(&tools);
    let t0 = Instant::now();
    let lib = tauri::async_runtime::spawn_blocking(move || Library::load(&path)).await.map_err(|e| e.to_string())??;
    let nodes = tree::samples_tree(&lib, &marks());
    let load_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let n = lib.samples().count();
    let built = lib.built.clone();
    let tree_json = serde_json::to_value(&nodes).map_err(|e| e.to_string())?;
    *b.lib.lock().unwrap() = Some(Arc::new(lib));
    *b.tree.lock().unwrap() = Some(tree_json.clone());
    Ok(json!({ "samples": n, "built": built, "loadMs": load_ms, "tree": tree_json }))
}

/// The search box's text (the `find` syntax and plain words) inside a node's scope.
#[tauri::command]
pub async fn browser_search(b: State<'_, Browser>, text: String, scope: Option<String>, key: Option<String>, limit: usize, starred: Option<bool>) -> Result<Value, String> {
    let lib = b.library()?;
    let r = tauri::async_runtime::spawn_blocking(move || search(&lib, &text, scope.as_deref(), key.as_deref(), limit, &marks(), starred.unwrap_or(false)))
        .await
        .map_err(|e| e.to_string())??;
    serde_json::to_value(r).map_err(|e| e.to_string())
}

/// Star (`on`) or unstar a sample. Returns the tree, whose counts changed.
#[tauri::command]
pub fn browser_favourite(b: State<Browser>, id: String, on: bool) -> Result<Value, String> {
    change_marks(&b, &id, |u| {
        u.set_favourite(&id, on);
        Ok(())
    })
}

/// Give a sample one of the user's tags (`on`) or take it off. Returns the tree.
#[tauri::command]
pub fn browser_tag(b: State<Browser>, id: String, tag: String, on: bool) -> Result<Value, String> {
    let tag = userlib::clean_tag(&tag)?;
    change_marks(&b, &id, |u| {
        if on {
            u.add_tag(&id, &tag);
        } else {
            u.remove_tag(&id, &tag);
        }
        Ok(())
    })
}

fn change_marks(b: &Browser, id: &str, f: impl FnOnce(&mut UserLib) -> Result<(), String>) -> Result<Value, String> {
    let lib = b.library()?;
    if lib.get(id).is_none() {
        return Err(format!("No sample {id}."));
    }
    let file = marks_file();
    let mut u = UserLib::load(&file)?;
    f(&mut u)?;
    u.save(&file)?;
    let tree_json = serde_json::to_value(tree::samples_tree(&lib, &u)).map_err(|e| e.to_string())?;
    *b.tree.lock().unwrap() = Some(tree_json.clone());
    Ok(json!({ "tree": tree_json }))
}

/// The preview level in dB: PREVIEW_GAIN_DB, or MUSIC_EDITOR_PREVIEW_DB when it is set (testing
/// the window on another monitor with the sound low).
fn gain_db() -> f32 {
    std::env::var("MUSIC_EDITOR_PREVIEW_DB").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(PREVIEW_GAIN_DB)
}

/// Play a sample. With `follow`, loops go to the song's tempo and keys to the song's key. Returns
/// at once; `browser-preview` events say when the sound starts or why it can't.
#[tauri::command]
pub async fn browser_preview(b: State<'_, Browser>, id: String, bpm: f64, key: String, follow: bool) -> Result<Value, String> {
    let lib = b.library()?;
    let rec = lib.get(&id).ok_or_else(|| format!("No sample {id}."))?;
    let path = rec.path.clone().ok_or("This one has no sound file.")?;
    let fit = if follow { preview::fit(rec, &SongRef { bpm, key }) } else { Fit::none() };
    let text = fit.text.clone();
    b.preview.play(Request { id, path: PathBuf::from(path), fit, looping: rec.kind == "loop", gain_db: gain_db() });
    Ok(json!({ "fit": text }))
}

#[tauri::command]
pub fn browser_stop(b: State<Browser>) {
    b.preview.stop();
}

/// Is a preview playing, and where (seconds).
#[tauri::command]
pub fn browser_preview_state(b: State<Browser>) -> Value {
    let (pos, len) = b.preview.position();
    json!({ "playing": b.preview.playing(), "pos": pos, "len": len })
}

fn plugins_json(reg: &PluginRegistry, scanning: bool) -> Value {
    let list: Vec<Value> = reg
        .entries
        .iter()
        .filter(|e| e.outputs > 0)
        .map(|e| {
            json!({
                "id": e.id, "name": e.name, "vendor": e.vendor, "version": e.version,
                "kind": if e.kind == plughost::Kind::Instrument { "instrument" } else { "effect" },
                "format": e.format.as_str(), "category": e.category,
            })
        })
        .collect();
    // the files the scanner couldn't use, for Settings > Plugins
    let failed: Vec<Value> = reg
        .failed
        .iter()
        .map(|f| {
            let name = std::path::Path::new(&f.path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| f.path.clone());
            json!({ "name": name, "path": f.path, "format": f.format.as_str(), "error": f.error })
        })
        .collect();
    json!({ "plugins": list, "failed": reg.failed.len(), "failed_list": failed, "scanning": scanning })
}

/// The plugins the scanner found last time (no scan), then a scan in the background for changes.
/// The result of the scan arrives as `browser-plugins`.
#[tauri::command]
pub async fn browser_plugins(app: State<'_, App>, b: State<'_, Browser>, rescan: bool) -> Result<Value, String> {
    let cache = scan_cache();
    let folders = app.settings_now().map(|s| plugdev::registry::settings_folders(&s.plugin_folders, &s.tools)).unwrap_or_default();
    let known = PluginRegistry::from_scan(&ScanCache::load(&cache).entries);
    let first = plugins_json(&known, rescan);
    *b.plugins.lock().unwrap() = first.clone();
    if rescan {
        tauri::async_runtime::spawn_blocking(move || {
            let v = match PluginRegistry::scan_with(&cache, &folders, &ScanOptions::default()) {
                Ok(reg) => {
                    let mut v = plugins_json(&reg, false);
                    v["error"] = Value::Null;
                    v
                }
                Err(e) => {
                    let mut v = plugins_json(&PluginRegistry::from_scan(&ScanCache::load(&cache).entries), false);
                    v["error"] = json!(format!("The plugin scan failed: {e}"));
                    v
                }
            };
            emit("browser-plugins", v);
        });
    }
    Ok(first)
}
