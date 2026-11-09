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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;
use tauri::{AppHandle, Emitter, Manager, State};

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
    /// A plugin scan is running.
    scanning: Arc<AtomicBool>,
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
        Browser { lib: Mutex::new(None), tree: Mutex::new(None), preview, plugins: Mutex::new(json!({ "plugins": [], "failed": 0, "scanning": false })), scanning: Arc::new(AtomicBool::new(false)) }
    }

    /// Drop the loaded sample index: the next `browser_load` reads the new file (after a rescan).
    pub fn forget_library(&self) {
        *self.lib.lock().unwrap() = None;
        *self.tree.lock().unwrap() = None;
    }

    /// Read the index again after a rescan. Searches keep the old library until the new one is in.
    pub fn reload_library(&self, tools: &std::path::Path) {
        let loaded = Library::load(&Library::index_path(tools)).map_err(|e| e.to_string()).and_then(|lib| {
            let nodes = tree::samples_tree(&lib, &marks());
            serde_json::to_value(&nodes).map(|t| (lib, t)).map_err(|e| e.to_string())
        });
        match loaded {
            Ok((lib, t)) => {
                *self.lib.lock().unwrap() = Some(Arc::new(lib));
                *self.tree.lock().unwrap() = Some(t);
            }
            Err(_) => self.forget_library(),
        }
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

/// Clears the scanning flag when the scan thread ends, also when it panics.
struct Reset(Arc<AtomicBool>);

impl Drop for Reset {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// One plugin as the page shows it.
fn plugin_json(e: &plugdev::PluginEntry, blocked: bool) -> Value {
    json!({
        "id": e.id, "name": e.name, "vendor": e.vendor, "version": e.version,
        "kind": if e.kind == plughost::Kind::Instrument { "instrument" } else { "effect" },
        "format": e.format.as_str(), "category": e.category, "blocked": blocked,
    })
}

/// The plugin list for the page. `plugins` holds the plugins to offer, so a blocked plugin is not
/// in it; Settings > Plugins reads `blocked` as well, to let the user unblock one. `failed_list`
/// holds the files the scanner couldn't use, with the reason.
fn plugins_json(reg: &PluginRegistry, blocked_ids: &[String], scanning: bool) -> Value {
    let (open, blocked) = reg.split_blocked(blocked_ids);
    let list: Vec<Value> = open.entries.iter().filter(|e| e.outputs > 0).map(|e| plugin_json(e, false)).collect();
    let blocked: Vec<Value> = blocked.iter().filter(|e| e.outputs > 0).map(|e| plugin_json(e, true)).collect();
    let failed: Vec<Value> = reg
        .failed
        .iter()
        .map(|f| {
            let name = std::path::Path::new(&f.path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| f.path.clone());
            json!({ "name": name, "path": f.path, "format": f.format.as_str(), "error": f.error, "status": f.status })
        })
        .collect();
    json!({ "plugins": list, "blocked": blocked, "failed": reg.failed.len(), "failed_list": failed, "scanning": scanning })
}

fn blocked_now(app: &App) -> Vec<String> {
    app.settings_now().map(|s| s.blocked_plugins).unwrap_or_default()
}

/// The plugins the scanner found last time (no scan), then, with `rescan`, a scan in the
/// background. While it runs, `plugin-scan` events say how far it is: files done, files to scan,
/// the file that just finished and, when it failed, crashed or timed out, why. The end of the
/// scan arrives as `browser-plugins` with the new list and `scanning` false. `retry` scans the
/// files that failed before once more (the Rescan button); without it a failed file waits until
/// it changes. A plugin that crashes in the scan is listed as failed; the scan goes on.
#[tauri::command]
pub async fn browser_plugins(app: State<'_, App>, b: State<'_, Browser>, rescan: bool, retry: Option<bool>) -> Result<Value, String> {
    Ok(plugins_and_scan(&app, &b, rescan, retry))
}

/// `browser_plugins`' work, for a caller that isn't the page (the free instruments download).
pub fn plugins_and_scan(app: &App, b: &Browser, rescan: bool, retry: Option<bool>) -> Value {
    let cache = scan_cache();
    let folders = app.settings_now().map(|s| plugdev::registry::settings_folders(&s.plugin_folders, &s.tools)).unwrap_or_default();
    let known = PluginRegistry::from_scan(&ScanCache::load(&cache).entries);
    // one scan at a time: a second request gets the state of the one running
    let start = rescan && !b.scanning.swap(true, Ordering::SeqCst);
    let first = plugins_json(&known, &blocked_now(app), b.scanning.load(Ordering::SeqCst));
    *b.plugins.lock().unwrap() = first.clone();
    if start {
        let flag = Reset(b.scanning.clone());
        tauri::async_runtime::spawn_blocking(move || {
            let opts = ScanOptions { retry_failed: retry.unwrap_or(false), ..ScanOptions::default() };
            let progress = |p: &plughost::scan::ScanProgress| {
                emit("plugin-scan", json!({ "done": p.done, "total": p.total, "path": p.path, "status": p.status, "error": p.error }));
            };
            let result = PluginRegistry::scan_with_progress(&cache, &folders, &opts, &progress);
            let blocked = APP.get().map(|h| blocked_now(&h.state::<App>())).unwrap_or_default();
            let v = match result {
                Ok(reg) => {
                    let mut v = plugins_json(&reg, &blocked, false);
                    v["error"] = Value::Null;
                    v
                }
                Err(e) => {
                    let mut v = plugins_json(&PluginRegistry::from_scan(&ScanCache::load(&cache).entries), &blocked, false);
                    v["error"] = json!(format!("The plugin scan failed: {e}"));
                    v
                }
            };
            // the song engine reads the new list too
            songrender::plugins::reload_registry();
            if let Some(h) = APP.get() {
                crate::sound_prep::after_scan(h);
            }
            flag.0.store(false, Ordering::SeqCst);
            emit("browser-plugins", v);
        });
    }
    first
}

/// Scan for plugins, waiting first for a scan already running to finish. Runs on the caller's
/// thread: use a thread that can wait. The free instruments download calls this when it finishes.
pub fn scan_when_free(app: &App, b: &Browser) {
    while b.scanning.load(Ordering::SeqCst) {
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    plugins_and_scan(app, b, true, Some(false));
}

/// Block (`blocked` true) or unblock a plugin by id. A blocked plugin is not offered in the
/// browser, not listed for the agent, and not loaded in a song (the song says so). The agent has
/// no tool for this. Returns the new plugin list, which also goes out as `browser-plugins`.
#[tauri::command]
pub async fn plugin_block(app: State<'_, App>, b: State<'_, Browser>, id: String, blocked: bool) -> Result<Value, String> {
    let s = app.settings_now().ok_or_else(|| app.problem.lock().unwrap().clone())?;
    let mut ids = s.blocked_plugins.clone();
    ids.retain(|x| *x != id);
    if blocked {
        ids.push(id);
    }
    let (file, code) = (editor_core::settings::settings_file(), s.code.clone());
    let patch = json!({ "blocked_plugins": ids });
    tauri::async_runtime::spawn_blocking(move || editor_core::settings::write_patch(&file, &code, &patch)).await.map_err(|e| e.to_string())??;
    let reg = PluginRegistry::from_scan(&ScanCache::load(&scan_cache()).entries);
    let v = plugins_json(&reg, &blocked_now(&app), b.scanning.load(Ordering::SeqCst));
    emit("browser-plugins", v.clone());
    Ok(v)
}
