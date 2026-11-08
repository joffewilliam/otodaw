//! Hosted VST3 and CLAP plugins in songs (docs/songrender.md, "Plugins").
//!
//! - `Catalog`: the model's `Plugins` seam. The plugin list is the plugin scanner's cache
//!   (`%LOCALAPPDATA%\music-editor\plugin-scan.json`, shared with the editor; scanned when it is
//!   empty). Parameter lists are read from the plugin once and kept in
//!   `%LOCALAPPDATA%\music-editor\cache\plugin-params`. Factory presets: VST3 `.vstpreset` files
//!   in the standard preset folders, and Surge XT's factory patches.
//! - `device`: a plugin of the song as an engine device for the mapping (`mapping.rs`): launched
//!   in its own plugin host process, its state file loaded, then the song's values set. A plugin
//!   that is missing or fails to load plays silence, with a warning.
//! - Warnings for the render output: plugins that were missing, failed, crashed or lost blocks in
//!   the renders since the last `render_notes`.

use music_model::seams::{PluginDesc, PluginParamDesc, Plugins, SeamError, SR as SeamR};
use music_model::song::{PluginInst, Song};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

// Warnings since the last `render_notes`, in order, without repeats.
thread_local! { static NOTES: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) }; }
/// Add a warning for the render output.
pub fn note(text: String) {
    NOTES.with(|notes| {
        let mut n = notes.borrow_mut();
        if !n.contains(&text) { n.push(text); }
    });
}

/// The warnings so far, and the problems of the plugin devices made since the last call (crashes,
/// lost blocks, errors). Clears both.
pub fn take_notes() -> Vec<String> {
    #[cfg(windows)]
    imp::check_devices();
    NOTES.with(|notes| std::mem::take(&mut *notes.borrow_mut()))
}

/// `%LOCALAPPDATA%\music-editor\plugin-scan.json`, or `MUSIC_PLUGIN_SCAN`.
pub fn scan_cache_path() -> PathBuf {
    if let Some(p) = std::env::var_os("MUSIC_PLUGIN_SCAN") {
        return PathBuf::from(p);
    }
    music_model::settings::cache_folder().parent().map(|p| p.to_path_buf()).unwrap_or_default().join("plugin-scan.json")
}

/// The plugin list for `music_model::seams::set_plugins`.
pub fn catalog() -> Box<dyn Plugins> {
    Box::new(Catalog)
}

/// The installed plugins (see the module notes). One per session; the plugin list and parameter
/// lists are shared by the whole process.
pub struct Catalog;

fn user(e: impl std::fmt::Display) -> SeamError {
    SeamError::User(e.to_string())
}

impl Plugins for Catalog {
    fn list(&mut self) -> SeamR<Vec<PluginDesc>> {
        imp::list().map_err(user)
    }
    fn params(&mut self, id: &str) -> SeamR<Vec<PluginParamDesc>> {
        imp::params(id).map_err(user)
    }
    fn presets(&mut self, id: &str) -> SeamR<Vec<String>> {
        Ok(imp::presets(id).map_err(user)?.into_iter().map(|(n, _)| n).collect())
    }
    fn preset_state(&mut self, id: &str, preset: &str) -> SeamR<Vec<u8>> {
        imp::preset_state(id, preset).map_err(user)
    }
    fn render_notes(&mut self) -> Vec<String> {
        take_notes()
    }
}

/// Where a plugin sits, for warnings: `track lead: plugin "Surge XT Effects" (vst3)`.
pub fn where_text(track: &str, p: &PluginInst) -> String {
    format!("track {track}: plugin \"{}\" ({})", p.name, p.format)
}

/// What sets a plugin device: the mapping keeps a device while this stays the same.
///
/// The ids of the set values are in it, the values are not: a kept device takes changed values
/// as set values (`Mapped::params`), so the notes it plays go on and it isn't launched again. A
/// value taken out of the song changes the key, and the new device has the state's value.
pub fn slot_key(p: &PluginInst, offline: bool) -> String {
    let ids: Vec<String> = p.params.iter().map(|q| q.id.to_string()).collect();
    format!("plugin:{}:{}:{}:{}:{}", p.key, p.id, p.state, ids.join(","), offline)
}

/// The values the song sets on plugin `p`: (parameter id, plain value).
pub fn values(p: &PluginInst) -> Vec<(u32, f64)> {
    p.params.iter().map(|q| (q.id, q.value.v)).collect()
}

// ---------------------------------------------------------------- VST3 presets and Surge patches
/// A `.vstpreset` file as this host's VST3 state (`MPV3`, component state, controller state).
/// Checks the preset is for `class_id` (32 hex digits).
pub fn vstpreset_state(data: &[u8], class_id: &str) -> Result<Vec<u8>, String> {
    if data.len() < 48 || &data[..4] != b"VST3" {
        return Err("not a VST3 preset file".into());
    }
    let cid = String::from_utf8_lossy(&data[8..40]).to_string();
    if !class_id.is_empty() && !cid.eq_ignore_ascii_case(class_id) {
        return Err(format!("the preset is for another plugin (class {cid})"));
    }
    let list = u64::from_le_bytes(data[40..48].try_into().unwrap()) as usize;
    let rd32 = |o: usize| data.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    let rd64 = |o: usize| data.get(o..o + 8).map(|b| u64::from_le_bytes(b.try_into().unwrap()) as usize);
    if data.get(list..list + 4) != Some(b"List") {
        return Err("the preset has no chunk list".into());
    }
    let n = rd32(list + 4).ok_or("the preset's chunk list is cut short")? as usize;
    let (mut comp, mut cont): (&[u8], &[u8]) = (&[], &[]);
    for k in 0..n {
        let e = list + 8 + k * 20;
        let id = data.get(e..e + 4).ok_or("the preset's chunk list is cut short")?;
        let off = rd64(e + 4).ok_or("the preset's chunk list is cut short")?;
        let size = rd64(e + 12).ok_or("the preset's chunk list is cut short")?;
        let body = data.get(off..off.saturating_add(size)).ok_or("a preset chunk runs past the end of the file")?;
        match id {
            b"Comp" => comp = body,
            b"Cont" => cont = body,
            _ => {}
        }
    }
    if comp.is_empty() {
        return Err("the preset has no component state".into());
    }
    let mut out = Vec::with_capacity(12 + comp.len() + cont.len());
    out.extend_from_slice(b"MPV3");
    out.extend_from_slice(&(comp.len() as u32).to_le_bytes());
    out.extend_from_slice(comp);
    out.extend_from_slice(&(cont.len() as u32).to_le_bytes());
    out.extend_from_slice(cont);
    Ok(out)
}

/// A Surge XT `.fxp` patch as Surge XT's VST3 state (the patch body after the 60-byte header, as
/// `edits::surge::render_surge` loads it).
pub fn surge_fxp_state(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() < 60 || &data[..4] != b"CcnK" || &data[8..12] != b"FPCh" {
        return Err("not a Surge chunk patch".into());
    }
    let body = &data[60..];
    let mut state = Vec::with_capacity(body.len() + 12);
    state.extend_from_slice(b"MPV3");
    state.extend_from_slice(&(body.len() as u32).to_le_bytes());
    state.extend_from_slice(body);
    state.extend_from_slice(&0u32.to_le_bytes());
    Ok(state)
}

/// Files with extension `ext` under `root`, as (name, path): the name is the path below `root`
/// without the extension, with `/` between folders. Sorted by name.
pub fn preset_files(root: &Path, ext: &str) -> Vec<(String, PathBuf)> {
    let mut out = vec![];
    let mut todo = vec![root.to_path_buf()];
    while let Some(d) = todo.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                todo.push(p);
            } else if p.extension().map(|x| x.eq_ignore_ascii_case(ext)).unwrap_or(false) {
                if let Ok(rel) = p.strip_prefix(root) {
                    let name = rel.with_extension("").to_string_lossy().replace('\\', "/");
                    out.push((name, p.clone()));
                }
            }
        }
    }
    out.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()).then(a.0.cmp(&b.0)));
    out
}

/// Plays silence: the stand-in for a plugin that is missing or failed to load.
pub struct Silent {
    pub name: String,
    pub kind: engine::DeviceKind,
}

impl engine::Device for Silent {
    fn info(&self) -> engine::DeviceInfo {
        engine::DeviceInfo { name: self.name.clone(), kind: self.kind, sidechain: false }
    }
    fn params(&self) -> Vec<engine::ParamInfo> {
        vec![]
    }
    fn prepare(&mut self, _: f64, _: usize) {}
    fn process(&mut self, ctx: engine::ProcessCtx<'_>) {
        for o in ctx.output {
            o.fill(0.0);
        }
    }
    fn reset(&mut self) {}
    fn param(&self, _: u32) -> f64 {
        0.0
    }
    fn set_param(&mut self, _: u32, _: f64) {}
    fn save_state(&self) -> Vec<u8> {
        vec![]
    }
    fn load_state(&mut self, _: &[u8]) -> Result<(), String> {
        Ok(())
    }
}

/// The engine device for plugin `p` on `track`: the plugin, or `Silent` (with a warning) when it
/// is missing or fails to load. `kind` is the slot it goes in. Second: the plugin's parameter ids
/// (empty for `Silent`), for automation.
pub fn device(song: &Song, track: &str, p: &PluginInst, kind: engine::DeviceKind, offline: bool) -> (Box<dyn engine::Device>, Vec<u32>) {
    match imp::launch(song, track, p, kind, offline) {
        Ok(d) => {
            let ids = engine::Device::params(&*d).iter().map(|q| q.id).collect();
            (d, ids)
        }
        Err(e) => {
            note(format!("{}: {e}; it plays silence", where_text(track, p)));
            (Box::new(Silent { name: p.name.clone(), kind }), vec![])
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use music_model::seams::PluginDesc;
    use plugdev::{DeviceOptions, PluginDevice, PluginEntry, PluginHandle, PluginRegistry, Range};
    use plughost::scan::{ScanCache, ScanOptions};
    use plughost::{Format, HostOptions, Kind, Plugin};
    use std::collections::HashMap;
    use std::sync::{Arc, OnceLock};

    static REGISTRY: Mutex<Option<Arc<PluginRegistry>>> = Mutex::new(None);
    static PARAMS: OnceLock<Mutex<HashMap<String, Vec<PluginParamDesc>>>> = OnceLock::new();
    // Handles of the plugin devices made since the last check, with where they sit.
    thread_local! { static DEVICES: std::cell::RefCell<Vec<(String, Live, u64, u64, bool)>> = const { std::cell::RefCell::new(Vec::new()) }; }
    // The newest live (not offline) device of each plugin key, for its window and its values.
    static LIVE: Mutex<Vec<(String, Live, u64)>> = Mutex::new(Vec::new());
    static LAUNCHES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

    /// A plugin device's control side, shared by the render warnings and the plugin's window.
    pub type Live = Arc<Mutex<PluginHandle>>;

    /// The newest live device of plugin `key` (`[plugins.<key>]`) that is still in the engine,
    /// with its launch number: a new number means the plugin was launched again.
    pub fn live(key: &str) -> Option<(Live, u64)> {
        let mut l = LIVE.lock().unwrap();
        // a handle in use (its window opening) is kept
        l.retain(|(_, h, _)| match h.try_lock() {
            Ok(h) => h.device_alive(),
            Err(std::sync::TryLockError::WouldBlock) => true,
            Err(_) => false,
        });
        l.iter().find(|(k, _, _)| k == key).map(|(_, h, n)| (h.clone(), *n))
    }

    fn keep_live(key: &str, h: Live) {
        let n = LAUNCHES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut l = LIVE.lock().unwrap();
        l.retain(|(k, _, _)| k != key);
        l.push((key.to_string(), h, n));
    }

    fn settings() -> Result<music_model::settings::Settings, String> {
        music_model::settings::load(None)
    }

    fn host() -> HostOptions {
        HostOptions { exe: crate::edits::surge::host_exe(), ..HostOptions::default() }
    }

    /// The plugin list: the scanner's cache, or a scan when the cache has none.
    pub fn registry() -> Result<Arc<PluginRegistry>, String> {
        let mut r = REGISTRY.lock().unwrap();
        if let Some(r) = r.as_ref() {
            return Ok(r.clone());
        }
        let cache = scan_cache_path();
        let mut reg = PluginRegistry::from_scan(&ScanCache::load(&cache).entries);
        if reg.entries.is_empty() {
            let st = settings()?;
            let folders = plugdev::registry::settings_folders(&st.plugin_folders, &st.tools);
            let opts = ScanOptions { exe: crate::edits::surge::host_exe(), ..ScanOptions::default() };
            reg = PluginRegistry::scan_with(&cache, &folders, &opts).map_err(|e| format!("the plugin scan failed: {e}"))?;
        }
        let reg = Arc::new(reg);
        *r = Some(reg.clone());
        Ok(reg)
    }

    /// Offer `entries` beside the scanned plugins (the plugin host's built-in test plugins, in
    /// tests). An entry with the id of a scanned one replaces it.
    pub fn add_plugins(entries: Vec<PluginEntry>) -> Result<(), String> {
        let reg = registry()?;
        let mut r = (*reg).clone();
        for e in entries {
            r.entries.retain(|x| x.id != e.id);
            r.entries.push(e);
        }
        *REGISTRY.lock().unwrap() = Some(Arc::new(r));
        Ok(())
    }

    fn format_word(f: Format) -> &'static str {
        match f {
            Format::Clap => "clap",
            Format::Vst3 => "vst3",
            _ => "internal",
        }
    }

    fn desc(e: &PluginEntry) -> PluginDesc {
        PluginDesc {
            id: e.id.clone(),
            name: e.name.clone(),
            vendor: e.vendor.clone(),
            version: e.version.clone(),
            format: format_word(e.format).into(),
            kind: if e.kind == Kind::Instrument { "instrument" } else { "effect" }.into(),
            category: e.category.clone(),
        }
    }

    pub fn list() -> Result<Vec<PluginDesc>, String> {
        Ok(registry()?.entries.iter().filter(|e| e.outputs > 0).map(desc).collect())
    }

    fn entry(id: &str) -> Result<PluginEntry, String> {
        registry()?.find(id).cloned().ok_or_else(|| format!("plugin {id} is not installed (plugins lists the installed ones)"))
    }

    fn params_file(e: &PluginEntry) -> PathBuf {
        let safe: String = e.id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '.' { c } else { '_' }).collect();
        let stamp = std::fs::metadata(&e.path).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
        music_model::settings::cache_folder().join("plugin-params").join(format!("{safe}-{}-{stamp}.json", e.version))
    }

    fn to_json(ps: &[PluginParamDesc]) -> String {
        let v: Vec<serde_json::Value> = ps
            .iter()
            .map(|p| serde_json::json!({"id": p.id, "name": p.name, "unit": p.unit, "min": p.min, "max": p.max, "default": p.default, "steps": p.steps, "read_only": p.read_only, "group": p.group}))
            .collect();
        serde_json::to_string(&v).unwrap()
    }

    fn from_json(t: &str) -> Option<Vec<PluginParamDesc>> {
        let v: Vec<serde_json::Value> = serde_json::from_str(t).ok()?;
        v.iter()
            .map(|p| {
                Some(PluginParamDesc {
                    id: p["id"].as_u64()? as u32,
                    name: p["name"].as_str()?.to_string(),
                    unit: p["unit"].as_str()?.to_string(),
                    min: p["min"].as_f64()?,
                    max: p["max"].as_f64()?,
                    default: p["default"].as_f64()?,
                    steps: p["steps"].as_u64()? as u32,
                    read_only: p["read_only"].as_bool()?,
                    group: p["group"].as_str()?.to_string(),
                })
            })
            .collect()
    }

    /// A plugin's parameters as plain values (hidden ones left out).
    pub fn params(id: &str) -> Result<Vec<PluginParamDesc>, String> {
        let cache = PARAMS.get_or_init(|| Mutex::new(HashMap::new()));
        if let Some(v) = cache.lock().unwrap().get(id) {
            return Ok(v.clone());
        }
        let e = entry(id)?;
        let file = params_file(&e);
        if let Some(v) = std::fs::read_to_string(&file).ok().and_then(|t| from_json(&t)) {
            cache.lock().unwrap().insert(id.to_string(), v.clone());
            return Ok(v);
        }
        let mut p = Plugin::launch(host(), e.plugin_ref()).map_err(|x| format!("{}: {x}", e.name))?;
        let raw = p.params().map_err(|x| format!("{}: {x}", e.name))?;
        let v: Vec<PluginParamDesc> = raw
            .iter()
            .filter(|q| !q.hidden)
            .map(|q| {
                let r = Range::of(q);
                PluginParamDesc { id: q.id, name: q.name.clone(), unit: q.unit.clone(), min: r.min, max: r.max, default: r.to_plain(q.default), steps: r.steps, read_only: q.read_only, group: q.group.clone() }
            })
            .collect();
        drop(p);
        if let Some(d) = file.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(&file, to_json(&v));
        cache.lock().unwrap().insert(id.to_string(), v.clone());
        Ok(v)
    }

    fn documents() -> PathBuf {
        music_model::settings::documents_folder()
    }

    /// (name, file) of the plugin's factory presets.
    pub fn presets(id: &str) -> Result<Vec<(String, PathBuf)>, String> {
        let e = entry(id)?;
        let mut out = vec![];
        if e.format == Format::Vst3 {
            let mut roots = vec![documents().join("VST3 Presets"), PathBuf::from(std::env::var("PROGRAMDATA").unwrap_or_else(|_| "C:/ProgramData".into())).join("VST3 Presets")];
            if let Ok(a) = std::env::var("APPDATA") {
                roots.push(PathBuf::from(a).join("VST3 Presets"));
            }
            for r in roots {
                let d = r.join(&e.vendor).join(&e.name);
                out.extend(preset_files(&d, "vstpreset"));
            }
            out.extend(preset_files(&Path::new(&e.path).join("Contents").join("Resources").join("Presets"), "vstpreset"));
            if e.name == "Surge XT" && e.vendor == "Surge Synth Team" {
                let st = settings()?;
                let sp = crate::edits::surge::SurgePaths::find(&st.tools, &st.plugin_folders);
                out.extend(preset_files(&sp.patches, "fxp"));
            }
        }
        let mut seen = std::collections::HashSet::new();
        out.retain(|(n, _)| seen.insert(n.clone()));
        Ok(out)
    }

    pub fn preset_state(id: &str, name: &str) -> Result<Vec<u8>, String> {
        let e = entry(id)?;
        let all = presets(id)?;
        let hit = all.iter().find(|(n, _)| n == name).or_else(|| {
            let lo = name.to_lowercase();
            let m: Vec<&(String, PathBuf)> = all.iter().filter(|(n, _)| n.to_lowercase() == lo || n.rsplit('/').next().map(|b| b.to_lowercase() == lo).unwrap_or(false)).collect();
            if m.len() == 1 {
                Some(m[0])
            } else {
                None
            }
        });
        let Some((_, path)) = hit else {
            if all.is_empty() {
                return Err(format!("{} has no factory presets this host can read", e.name));
            }
            let lo = name.to_lowercase();
            let near: Vec<&str> = all.iter().map(|(n, _)| n.as_str()).filter(|n| n.to_lowercase().contains(&lo)).take(8).collect();
            return Err(format!(
                "{} has no preset '{name}'; {}",
                e.name,
                if near.is_empty() { format!("plugins \"{}\" presets lists them", e.name) } else { format!("near: {}", near.join(", ")) }
            ));
        };
        let data = std::fs::read(path).map_err(|x| format!("{}: {x}", path.display()))?;
        let is_fxp = path.extension().map(|x| x.eq_ignore_ascii_case("fxp")).unwrap_or(false);
        let r = if is_fxp { surge_fxp_state(&data) } else { vstpreset_state(&data, &e.class_id) };
        r.map_err(|x| format!("{}: {x}", path.display()))
    }

    pub fn launch(song: &Song, track: &str, p: &PluginInst, kind: engine::DeviceKind, offline: bool) -> Result<Box<dyn engine::Device>, String> {
        let e = registry()?.find(&p.id).cloned().ok_or_else(|| "is not installed".to_string())?;
        let ek = if e.kind == Kind::Instrument { engine::DeviceKind::Instrument } else { engine::DeviceKind::Effect };
        if ek != kind {
            return Err(format!("is an {} here but the installed one is an {}", if kind == engine::DeviceKind::Instrument { "instrument" } else { "effect" }, if ek == engine::DeviceKind::Instrument { "instrument" } else { "effect" }));
        }
        let opts = if offline { DeviceOptions::offline() } else { DeviceOptions::default() };
        let (mut dev, handle) = PluginDevice::launch(host(), e.plugin_ref(), opts).map_err(|x| format!("failed to load: {x}"))?;
        if !p.state.is_empty() && song.state_path(p).is_none() {
            return Err("its state file cannot be resolved without a song path".into());
        }
        if let Some(path) = song.state_path(p) {
            let data = std::fs::read(&path).map_err(|x| format!("its state file {}: {x}", path.display()))?;
            engine::Device::load_state(&mut dev, &data).map_err(|x| format!("its state didn't load: {x}"))?;
        }
        let known: Vec<u32> = engine::Device::params(&dev).iter().map(|q| q.id).collect();
        let mut gone = vec![];
        for q in &p.params {
            if known.contains(&q.id) {
                engine::Device::set_param(&mut dev, q.id, q.value.v);
            } else {
                gone.push(q.id.to_string());
            }
        }
        if !gone.is_empty() {
            note(format!("{}: no parameter {} in the installed version {}; those values are left out", where_text(track, p), gone.join(", "), e.version));
        }
        if !p.version.is_empty() && p.version != e.version {
            note(format!("{}: the song was made with version {}, the installed one is {}", where_text(track, p), p.version, e.version));
        }
        let handle: Live = Arc::new(Mutex::new(handle));
        if !offline {
            keep_live(&p.key, handle.clone());
        }
        DEVICES.with(|devices| devices.borrow_mut().push((where_text(track, p), handle, 0, 0, false)));
        Ok(Box::new(dev))
    }

    /// What a plugin's window compares against when it closes: every value (normalized) and the
    /// whole state when its editor opened.
    pub struct EditorStart {
        pub values: Vec<(u32, f64)>,
        pub state: Option<Vec<u8>>,
    }

    pub fn editor_start(h: &PluginHandle) -> EditorStart {
        EditorStart { values: h.remote().values().unwrap_or_default(), state: h.save_state().ok() }
    }

    /// The command that puts what changed in plugin `key`'s own window since `start` into the
    /// song, as one change: the changed values (`<id>=<value>`, plain values) and, when its state
    /// changed, the new state file, written beside the song as a preset load writes it. None:
    /// nothing changed. Read-only and hidden values are left out.
    pub fn editor_changes(song: &Song, song_path: Option<&Path>, key: &str, h: &PluginHandle, start: &EditorStart) -> Result<Option<String>, String> {
        let p = song.plugins.get(key).ok_or_else(|| format!("plugin {key} is not in the song"))?;
        let (_, track, place) = song.plugin_uses().into_iter().find(|u| u.0 == key).ok_or_else(|| format!("plugin {key} is not used in the song"))?;
        let descs = params(&p.id)?;
        let now = h.remote().values().map_err(|e| format!("{}: {e}", p.name))?;
        let mut sets = vec![];
        for (id, v) in now {
            let before = start.values.iter().find(|x| x.0 == id).map(|x| x.1);
            if before.map(|b| (b - v).abs() <= 1e-7).unwrap_or(false) {
                continue;
            }
            let Some(d) = descs.iter().find(|d| d.id == id) else { continue };
            if d.read_only {
                continue;
            }
            let plain = h.to_plain(id, v).unwrap_or(v).clamp(d.min, d.max);
            if p.param(id).map(|q| (q.value.v - plain).abs() <= 1e-9).unwrap_or(false) {
                continue;
            }
            sets.push(format!("{id}={}", value_text(plain)));
        }
        let mut words = vec![];
        if let (Some(path), Ok(state)) = (song_path, h.save_state()) {
            if start.state.as_deref() != Some(&state[..]) && !state.is_empty() {
                let name = music_model::song::write_state(path, key, &state)?;
                if name != p.state {
                    words.push(format!("state={name}"));
                }
            }
        }
        if sets.is_empty() && words.is_empty() {
            return Ok(None);
        }
        words.extend(sets);
        let place = place.map(|j| (j + 1).to_string()).unwrap_or_else(|| music_model::song::INSTRUMENT_FX.to_string());
        Ok(Some(format!("fx {} set {place} {}", quote(&track), words.join(" "))))
    }

    /// A value for a command line: up to 6 decimals, no trailing zeros.
    pub fn value_text(v: f64) -> String {
        let t = format!("{v:.6}");
        let t = t.trim_end_matches('0').trim_end_matches('.');
        if t == "-0" { "0".into() } else { t.to_string() }
    }

    fn quote(w: &str) -> String {
        if !w.is_empty() && w.chars().all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c)) {
            w.to_string()
        } else {
            // the command line's quotes have no escapes
            if w.contains('"') { format!("'{w}'") } else { format!("\"{w}\"") }
        }
    }

    /// Problems of the devices made since the last call, as notes. Forgets them.
    pub fn check_devices() {
        DEVICES.with(|devices| {
            devices.borrow_mut().retain_mut(|(w, h, dead, missed, reported_start)| {
                let mut h = h.lock().unwrap();
                let notices = h.poll();
                let st = h.stats();
                let crashed = h.crashed() || notices.iter().any(|n| matches!(n, plugdev::Notice::Crashed { .. }));
                if *dead == 0 && (crashed || st.dead > 0) {
                    note(format!("{w} crashed; it played silence from then on ({} blocks)", st.dead));
                    *dead = st.dead.max(1);
                }
                if st.missed > *missed {
                    note(format!("{w} missed {} blocks (silent)", st.missed));
                    *missed = st.missed;
                }
                if st.not_prepared > 0 && !*reported_start {
                    note(format!("{w} couldn't start: {}", h.last_error().unwrap_or_else(|| "no reason given".into())));
                    *reported_start = true;
                }
                h.device_alive()
            });
        });
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    const NO: &str = "plugins need the Windows plugin host";
    pub fn list() -> Result<Vec<PluginDesc>, String> {
        Err(NO.into())
    }
    pub fn params(_: &str) -> Result<Vec<PluginParamDesc>, String> {
        Err(NO.into())
    }
    pub fn presets(_: &str) -> Result<Vec<(String, PathBuf)>, String> {
        Err(NO.into())
    }
    pub fn preset_state(_: &str, _: &str) -> Result<Vec<u8>, String> {
        Err(NO.into())
    }
    pub fn launch(_: &Song, _: &str, _: &PluginInst, _: engine::DeviceKind, _: bool) -> Result<Box<dyn engine::Device>, String> {
        Err(NO.into())
    }
}

#[cfg(windows)]
pub use imp::{add_plugins, editor_changes, editor_start, live, registry, value_text, EditorStart, Live};

