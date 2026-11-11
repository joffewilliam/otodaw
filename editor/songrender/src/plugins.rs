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
    // files an instrument file's background loading could not read
    for text in crate::instfile::take_problems() {
        note(text);
    }
    NOTES.with(|notes| std::mem::take(&mut *notes.borrow_mut()))
}

thread_local! { static LATENCY: std::cell::RefCell<Vec<(engine::DeviceId, u32)>> = const { std::cell::RefCell::new(Vec::new()) }; }

/// The live plugin devices (made on this thread with `device_as`) that reported a new latency
/// since the last call, with the latency, newest last. The engine reads a device's latency only
/// when it builds a graph, so the player records each one (`Engine::set_device_latency`) and maps
/// the song again to redo the delay compensation. Clears the list.
pub fn take_latency_changes() -> Vec<(engine::DeviceId, u32)> {
    #[cfg(windows)]
    imp::check_devices();
    LATENCY.with(|l| std::mem::take(&mut *l.borrow_mut()))
}

/// Tests only (feature `test-deadline`, never in the app): longer waits for the plugins launched
/// from now on, so tests that run on a busy machine wait for the plugin host instead of failing.
#[cfg(feature = "test-deadline")]
#[derive(Debug, Clone, Copy)]
pub struct TestWaits {
    /// How long each block of a live plugin waits for the plugin before it is silent, in place
    /// of half the block. A test runs the live player's audio side as fast as it can, so the
    /// host process can miss the real-time deadline a sound card would give it. A crash still
    /// ends the wait at once.
    pub block: std::time::Duration,
    /// How long a new plugin host process may take to start, in place of 10 s.
    pub host_start: std::time::Duration,
}

#[cfg(feature = "test-deadline")]
static TEST_WAITS: Mutex<Option<TestWaits>> = Mutex::new(None);

/// Tests only (feature `test-deadline`): the waits for the plugins launched from now on. None:
/// the app's waits again.
#[cfg(feature = "test-deadline")]
pub fn set_test_waits(w: Option<TestWaits>) {
    *TEST_WAITS.lock().unwrap() = w;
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

use crate::builtins::Kept;

impl Plugins for Catalog {
    fn list(&mut self) -> SeamR<Vec<PluginDesc>> {
        imp::list().map_err(user)
    }
    fn params(&mut self, id: &str) -> SeamR<Vec<PluginParamDesc>> {
        imp::params(id).map_err(user)
    }
    fn output_buses(&mut self, id: &str) -> SeamR<Vec<String>> {
        imp::output_buses(id).map_err(user)
    }
    fn presets(&mut self, id: &str) -> SeamR<Vec<String>> {
        Ok(imp::presets(id).map_err(user)?.into_iter().map(|(n, _)| n).collect())
    }
    fn preset_state(&mut self, id: &str, preset: &str) -> SeamR<Vec<u8>> {
        imp::preset_state(id, preset).map_err(user)
    }
    fn blocked(&mut self) -> SeamR<Vec<PluginDesc>> {
        imp::blocked_list().map_err(user)
    }
    fn sampled(&mut self) -> SeamR<Vec<music_model::seams::SampledDesc>> {
        imp::sampled().map_err(user)
    }
    // a built-in instrument that loads by name is measured in this process (`builtins::sound`);
    // every other sound is a plugin's
    fn check_sound(&mut self, id: &str, preset: Option<&str>) -> SeamR<Option<music_model::seams::SoundFacts>> {
        if let Some(r) = crate::builtins::sound(id, Kept::Use) {
            return r.map_err(user);
        }
        imp::check_sound(id, preset).map(Some).map_err(user)
    }
    fn check_sound_again(&mut self, id: &str, preset: Option<&str>) -> SeamR<Option<music_model::seams::SoundFacts>> {
        if let Some(r) = crate::builtins::sound(id, Kept::Use) {
            return r.map_err(user);
        }
        imp::check_sound_again(id, preset).map(Some).map_err(user)
    }
    fn test_sound(&mut self, id: &str, preset: Option<&str>) -> SeamR<Option<music_model::seams::SoundFacts>> {
        if let Some(r) = crate::builtins::sound(id, Kept::Redo) {
            return r.map_err(user);
        }
        imp::test_sound(id, preset).map(Some).map_err(user)
    }
    fn sound_checked(&mut self, id: &str, preset: Option<&str>) -> bool {
        self.kept_sound(id, preset).is_some()
    }
    fn kept_sound(&mut self, id: &str, preset: Option<&str>) -> Option<music_model::seams::SoundFacts> {
        if let Some(r) = crate::builtins::sound(id, Kept::Only) {
            return r.ok().flatten();
        }
        imp::kept_sound(id, preset)
    }
    fn forget_sounds(&mut self, id: &str) -> SeamR<usize> {
        if let Some(n) = crate::builtins::forget_sound(id) {
            return Ok(n);
        }
        let n = imp::forget_sounds(id).map_err(user)?;
        if let Some(f) = FORGOTTEN.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            f();
        }
        Ok(n)
    }
    fn kept_sounds(&mut self, sounds: &[(String, Option<String>)]) -> Vec<Option<music_model::seams::SoundFacts>> {
        if sounds.iter().any(|s| music_model::builtin::kind_of(&s.0).is_some()) {
            return sounds.iter().map(|s| self.kept_sound(&s.0, s.1.as_deref())).collect();
        }
        imp::kept_sounds(sounds)
    }
    fn render_notes(&mut self) -> Vec<String> {
        take_notes()
    }
}

static FORGOTTEN: Mutex<Option<Box<dyn Fn() + Send + Sync>>> = Mutex::new(None);

/// Call `f` each time kept sound test results are dropped (`Plugins::forget_sounds`), so the
/// background tests (`editor_core::sound_prep`) run again.
pub fn when_sounds_forgotten(f: impl Fn() + Send + Sync + 'static) {
    *FORGOTTEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(f));
}

/// Make the next plugin list read the scanner's cache again (after the app scanned the plugin
/// folders). Plugins added with `add_plugins` are dropped.
pub fn reload_registry() {
    #[cfg(windows)]
    imp::reload();
}

/// Where a plugin sits, for warnings: `track lead: plugin "Surge XT Effects" (vst3)`.
pub fn where_text(track: &str, p: &PluginInst) -> String {
    format!("track {track}: plugin \"{}\" ({})", p.name, p.format)
}

/// What sets a plugin device: the mapping keeps a device while this stays the same.
///
/// The set values are not in it, nor which parameters the song sets: a kept device takes changed
/// and added values as set values (`Mapped::params`), so the notes it plays go on, the edits made
/// in its own window stay and it isn't launched again. A value taken out of the song goes back to
/// the value the plugin had after its load and state (`device`), as a new device would have it.
pub fn slot_key(p: &PluginInst, offline: bool) -> String {
    let mut k = format!("plugin:{}:{}:{}:{}", p.key, p.id, p.state, offline);
    if !p.key_from.is_empty() {
        k.push_str(":sc");
    }
    if p.multi_out {
        k.push_str(":multi");
    }
    k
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

/// The sounds of a Spitfire plugin, from its library on disk: the vendor's presets (the `NKS`
/// folder beside the patch folder), and with none of those every patch file. Read from disk at
/// most once in ten seconds: a song with many tracks of the plugin asks once for each.
fn spitfire_library(plugin: &str) -> SpitfireLibrary {
    static KEPT: Mutex<Option<(String, std::time::Instant, SpitfireLibrary)>> = Mutex::new(None);
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((name, at, library)) = kept.as_ref() {
        if name == plugin && at.elapsed() < std::time::Duration::from_secs(10) {
            return library.clone();
        }
    }
    let library = std::sync::Arc::new(read_spitfire_library(plugin));
    *kept = Some((plugin.to_string(), std::time::Instant::now(), library.clone()));
    library
}

type SpitfireLibrary = std::sync::Arc<(Vec<crate::spitfire::Sound>, Vec<crate::spitfire::Patch>)>;

fn read_spitfire_library(plugin: &str) -> (Vec<crate::spitfire::Sound>, Vec<crate::spitfire::Patch>) {
    let Ok(appdata) = std::env::var("APPDATA") else { return (vec![], vec![]) };
    let file = Path::new(&appdata).join("Spitfire Audio").join("Settings").join("Spitfire.properties");
    let (mut files, mut presets) = (vec![], vec![]);
    for root in crate::spitfire::patch_roots(&file, plugin) {
        files.extend(preset_files(&root, "zmulti").into_iter().map(|(n, _)| n));
        if let Some(library) = root.parent() {
            presets.extend(preset_files(&library.join("NKS"), "nksf").into_iter().filter_map(|(_, f)| std::fs::read(f).ok()).filter_map(|b| crate::spitfire::nks_xml(&b)));
        }
    }
    let sounds = crate::spitfire::sounds(&presets, &files);
    let patches = if sounds.is_empty() { crate::spitfire::patches(&files) } else { vec![] };
    (sounds, patches)
}

/// The state a song's plugin is given: its state file as it is, except a state the first
/// version of the Spitfire patch chooser made, which is rebuilt so its patch plays its own keys
/// (`spitfire::repaired`). Renders key on this, so a song with such a state is rendered again.
pub fn state_as_loaded(plugin: &str, data: Vec<u8>) -> Vec<u8> {
    if !crate::spitfire::is_first_version(&data) {
        return data;
    }
    crate::spitfire::repaired(&data, &spitfire_library(plugin).0).unwrap_or(data)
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
/// (empty for `Silent`), for automation. Third: every parameter's plain value after the plugin
/// loaded and took its state, before the song's values were set: what a value the song stops
/// setting goes back to.
pub fn device(song: &Song, track: &str, p: &PluginInst, kind: engine::DeviceKind, offline: bool) -> (Box<dyn engine::Device>, Vec<u32>, Vec<(u32, f64)>) {
    device_as(song, track, p, kind, offline, None)
}

/// `device`, for the engine slot `id`: a live device that reports a new latency while it plays is
/// listed by `take_latency_changes` under this id.
pub fn device_as(song: &Song, track: &str, p: &PluginInst, kind: engine::DeviceKind, offline: bool, id: Option<engine::DeviceId>) -> (Box<dyn engine::Device>, Vec<u32>, Vec<(u32, f64)>) {
    match imp::launch(song, track, p, kind, offline, id) {
        Ok((d, base)) => {
            let ids = engine::Device::params(&*d).iter().map(|q| q.id).collect();
            (d, ids, base)
        }
        Err(e) => {
            note(format!("{}: {e}; it plays silence", where_text(track, p)));
            (Box::new(Silent { name: p.name.clone(), kind }), vec![], vec![])
        }
    }
}

/// Why a blocked plugin is not loaded, for the messages.
pub const BLOCKED_WHY: &str = "blocked in Settings > Plugins";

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
    // The plugin devices made on this thread that the engine still has.
    thread_local! { static DEVICES: std::cell::RefCell<Vec<Watched>> = const { std::cell::RefCell::new(Vec::new()) }; }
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

    /// Live device `h` of plugin `key` was started again after a crash: a new launch number, so
    /// its window opens the editor again. Nothing when a newer device has its place.
    fn relaunched(key: &str, h: &Live) {
        let n = LAUNCHES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut l = LIVE.lock().unwrap();
        if let Some(e) = l.iter_mut().find(|(k, x, _)| k == key && Arc::ptr_eq(x, h)) {
            e.2 = n;
        }
    }

    /// Live device `h` of plugin `key` is given up: it has no window any more.
    fn forget_live(key: &str, h: &Live) {
        LIVE.lock().unwrap().retain(|(k, x, _)| !(k == key && Arc::ptr_eq(x, h)));
    }

    /// Crashes of a live device within this long count together.
    const CRASH_SPAN: std::time::Duration = std::time::Duration::from_secs(60);
    /// A live device that crashes this many times within `CRASH_SPAN` is not started again.
    const MAX_CRASHES: usize = 3;

    /// A plugin device the render warnings watch (`check_devices`).
    struct Watched {
        /// Where it sits, for the warnings.
        place: String,
        key: String,
        handle: Live,
        offline: bool,
        /// Dead blocks when its crash was reported (offline), missed blocks reported so far.
        dead: u64,
        missed: u64,
        reported_start: bool,
        /// Live: when it crashed, within the last `CRASH_SPAN`.
        crashes: Vec<std::time::Instant>,
        /// Live: a restart that runs on its own thread, and its result once done.
        restart: Option<Arc<Mutex<Option<Result<(), String>>>>>,
        /// Live: crashed too often or failed to start again; stays silent.
        given_up: bool,
        /// Live: the engine slot it plays in, for its latency changes.
        id: Option<engine::DeviceId>,
    }
    // The blocked plugin ids as the settings file had them the last time it read.
    static BLOCKED: Mutex<Vec<String>> = Mutex::new(Vec::new());

    /// The ids of the plugins the user blocked (`blocked_plugins` in the settings file). The file
    /// is read each time, so a change in Settings > Plugins counts at once; a file that doesn't
    /// read leaves the list as it was.
    pub fn blocked_ids() -> Vec<String> {
        let mut g = BLOCKED.lock().unwrap();
        if let Ok(v) = music_model::settings::blocked_plugins(None) {
            *g = v;
        }
        g.clone()
    }

    pub fn reload() {
        *REGISTRY.lock().unwrap() = None;
    }

    /// The blocked plugins that are installed.
    pub fn blocked_list() -> Result<Vec<PluginDesc>, String> {
        let ids = blocked_ids();
        Ok(registry()?.entries.iter().filter(|e| e.outputs > 0 && ids.contains(&e.id)).map(desc).collect())
    }

    fn settings() -> Result<music_model::settings::Settings, String> {
        music_model::settings::load(None)
    }

    fn host() -> HostOptions {
        #[allow(unused_mut)]
        let mut o = HostOptions { exe: crate::edits::surge::host_exe(), ..HostOptions::default() };
        #[cfg(feature = "test-deadline")]
        if let Some(w) = *TEST_WAITS.lock().unwrap() {
            o.start_timeout = w.host_start;
        }
        o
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
        // read and write under one lock, so two threads adding plugins keep both lists
        let mut g = REGISTRY.lock().unwrap();
        let mut r = (*g.clone().unwrap_or(reg)).clone();
        for e in entries {
            r.entries.retain(|x| x.id != e.id);
            r.entries.push(e);
        }
        *g = Some(Arc::new(r));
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
        let blocked = blocked_ids();
        Ok(registry()?.entries.iter().filter(|e| e.outputs > 0 && !blocked.contains(&e.id)).map(desc).collect())
    }

    fn entry(id: &str) -> Result<PluginEntry, String> {
        let e = registry()?.find(id).cloned().ok_or_else(|| format!("plugin {id} is not installed (plugins lists the installed ones)"))?;
        if blocked_ids().contains(&e.id) {
            return Err(format!("plugin {id} is blocked ({BLOCKED_WHY})"));
        }
        Ok(e)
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
    /// The names of a plugin's extra output buses, in the order of its extra outputs (loads it).
    pub fn output_buses(id: &str) -> Result<Vec<String>, String> {
        let e = entry(id)?;
        let p = Plugin::launch(host(), e.plugin_ref()).map_err(|x| format!("{}: {x}", e.name))?;
        let info = p.info().clone();
        let main = info.outputs.iter().position(|b| b.main).or(if info.outputs.is_empty() { None } else { Some(0) });
        Ok(plughost::protocol::ActiveBuses::new(&info, false, true).outputs.iter().filter(|b| Some(b.0) != main).map(|b| info.outputs[b.0].name.clone()).collect())
    }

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
    /// sfizz reports a sound before it has finished loading every sample.
    const SFIZZ_LOAD_MS: u64 = 750;
    /// How long a sound check waits for a plugin to start playing.
    const LOAD_LIMIT: std::time::Duration = std::time::Duration::from_secs(15);
    const CHECK_BLOCK: usize = 256;
    const CHECK_RATE: f64 = 48000.0;

    fn spitfire_sounds(e: &PluginEntry) -> super::SpitfireLibrary {
        if e.vendor != "Spitfire Audio" || e.format != Format::Vst3 {
            return Default::default();
        }
        super::spitfire_library(&e.name)
    }

    /// The plugin's own state with its default sound loaded, kept so each sound doesn't relaunch
    /// the plugin and wait for it. A sound's state is this one with its XML replaced.
    fn spitfire_default(e: &PluginEntry) -> Result<Vec<u8>, String> {
        use sha2::{Digest, Sha256};
        let hash: String = Sha256::digest(format!("{}|{}", e.id, e.version)).iter().take(12).map(|b| format!("{b:02x}")).collect();
        let file = settings()?.tools.join("cache").join(format!("default_state_{hash}.bin"));
        if let Ok(state) = std::fs::read(&file) {
            if crate::spitfire::names_a_patch(&state) {
                return Ok(state);
            }
        }
        let mut p = Plugin::launch(host(), e.plugin_ref()).map_err(|x| format!("{}: failed to load: {x}", e.name))?;
        p.prepare(plughost::ProcessSetup { sample_rate: CHECK_RATE, max_block: CHECK_BLOCK as u32, offline: true, sidechain: false, multi_out: false }).map_err(|x| format!("{}: {x}", e.name))?;
        let t0 = std::time::Instant::now();
        loop {
            play(&mut p, &[], 4)?;
            let state = p.save_state().map_err(|x| format!("{}: {x}", e.name))?;
            if crate::spitfire::names_a_patch(&state) {
                if let Some(d) = file.parent() {
                    let _ = std::fs::create_dir_all(d);
                }
                let _ = std::fs::write(&file, &state);
                return Ok(state);
            }
            if t0.elapsed() > LOAD_LIMIT {
                return Err(format!("{} didn't load its default sound", e.name));
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
    }

    // ------------------------------------------------------------ the sound test
    // (docs/plughost.md, "Sound test"; the notes and what they measure: `crate::sound_test`)
    use crate::sound_test;
    use music_model::seams::SoundFacts;

    const _: () = assert!(CHECK_BLOCK == sound_test::BLOCK && CHECK_RATE == sound_test::RATE);

    /// The number of the sound test that made a kept result. Results without it are from the
    /// test before: they lack what this one measures, so they count as not tested.
    const TEST: u64 = 2;
    /// How many tests of a sound may find no sound before it is kept as silent.
    const MAX_TRIES: u64 = 3;

    fn checks_file() -> Result<PathBuf, String> {
        Ok(settings()?.tools.join("cache").join("sound_checks.json"))
    }

    type Checks = serde_json::Map<String, serde_json::Value>;

    fn read_checks() -> Checks {
        checks_file().ok().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    /// One writer at a time in this process: the search and the background tests both add
    /// results, and a read, add, write that overlapped another would lose its entries.
    static CHECKS_WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Read the kept results, change them with `change` and write them back.
    fn change_checks<T>(change: impl FnOnce(&mut Checks) -> T) -> Option<T> {
        let file = checks_file().ok()?;
        let _one_writer = CHECKS_WRITE.lock().unwrap_or_else(|e| e.into_inner());
        let mut all = read_checks();
        let out = change(&mut all);
        let tmp = file.with_extension("tmp");
        if let Some(d) = file.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if std::fs::write(&tmp, serde_json::Value::Object(all).to_string()).is_ok() {
            let _ = std::fs::rename(&tmp, &file);
        }
        Some(out)
    }

    fn facts_json(f: &SoundFacts) -> serde_json::Value {
        serde_json::json!({ "test": TEST, "sounds": f.sounds, "low": f.low, "high": f.high, "attack_ms": f.attack_ms, "sustains": f.sustains, "tone": f.tone, "load_ms": f.load_ms, "fingerprint": f.fingerprint, "mean_hz": f.mean_hz, "decay_ms": f.decay_ms, "noise": f.noise, "pitch": f.pitch, "off_semis": f.off_semis, "off_cents": f.off_cents })
    }

    fn facts_from(v: &serde_json::Value) -> Option<SoundFacts> {
        Some(SoundFacts {
            sounds: v["sounds"].as_bool()?,
            low: v["low"].as_i64()?,
            high: v["high"].as_i64()?,
            attack_ms: v["attack_ms"].as_i64()?,
            sustains: v["sustains"].as_bool()?,
            tone: v["tone"].as_str()?.to_string(),
            load_ms: v["load_ms"].as_u64()?,
            fingerprint: v["fingerprint"].as_str()?.to_string(),
            mean_hz: v["mean_hz"].as_f64()?,
            decay_ms: v["decay_ms"].as_i64()?,
            noise: v["noise"].as_f64()?,
            pitch: v["pitch"].as_str()?.to_string(),
            off_semis: v["off_semis"].as_i64()?,
            off_cents: v["off_cents"].as_f64()?,
            not_loaded: false,
        })
    }

    /// What is kept about one sound.
    enum Kept {
        /// Nothing, or a result of the test before this one.
        No,
        /// This many tests found no sound: it may not have loaded in time.
        NotLoaded(u64),
        Facts(SoundFacts),
    }

    fn kept_in(all: &Checks, key: &str) -> Kept {
        let Some(v) = all.get(key).filter(|v| v["test"].as_u64() == Some(TEST)) else { return Kept::No };
        if let Some(n) = v["not_loaded"].as_u64() {
            return Kept::NotLoaded(n);
        }
        facts_from(v).map(Kept::Facts).unwrap_or(Kept::No)
    }

    fn not_loaded() -> SoundFacts {
        SoundFacts { not_loaded: true, ..Default::default() }
    }

    fn state_key(e: &PluginEntry, state: &[u8]) -> String {
        use sha2::{Digest, Sha256};
        let hash: String = Sha256::digest(state).iter().take(12).map(|b| format!("{b:02x}")).collect();
        format!("{}|{}|state:{hash}", e.id, e.version)
    }

    fn preset_key(e: &PluginEntry, name: &str) -> String {
        format!("{}|{}|preset:{name}", e.id, e.version)
    }

    /// Run `blocks` blocks with `events` on the first; every sample of the first channels, mixed.
    fn play(p: &mut Plugin, events: &[plughost::Event], blocks: usize) -> Result<Vec<f32>, String> {
        let (_, outs) = p.channels().ok_or("the plugin isn't ready")?;
        let mut bufs = vec![vec![0f32; CHECK_BLOCK]; outs as usize];
        let transport = plughost::Transport { playing: 1, tempo: 120.0, ..plughost::Transport::default() };
        let mut mixed = Vec::with_capacity(blocks * CHECK_BLOCK);
        for i in 0..blocks {
            let mut s: Vec<&mut [f32]> = bufs.iter_mut().map(|b| &mut b[..]).collect();
            let e: &[plughost::Event] = if i == 0 { events } else { &[] };
            if p.process(&[], &mut s, e, &transport, plughost::Deadline::Offline) != plughost::Status::Ok {
                return Err("the plugin stopped".into());
            }
            for f in 0..CHECK_BLOCK {
                mixed.push(bufs.iter().map(|b| b[f]).sum::<f32>() / outs.max(1) as f32);
            }
        }
        Ok(mixed)
    }

    /// A hosted plugin as the sound test's player. The song position moves on at 120 bpm, as it
    /// does when a song plays, so sounds that follow the tempo run.
    struct Hosted {
        p: Plugin,
        bufs: Vec<Vec<f32>>,
        pos: i64,
    }

    /// The plugin in its own host process, ready to play, with `state` loaded.
    fn hosted(e: &PluginEntry, state: &[u8]) -> Result<Hosted, String> {
        let mut p = Plugin::launch(host(), e.plugin_ref()).map_err(|x| format!("{}: failed to load: {x}", e.name))?;
        p.prepare(plughost::ProcessSetup { sample_rate: CHECK_RATE, max_block: CHECK_BLOCK as u32, offline: true, sidechain: false, multi_out: false }).map_err(|x| format!("{}: {x}", e.name))?;
        if !state.is_empty() {
            p.load_state(state).map_err(|x| format!("{}: {x}", e.name))?;
        }
        let (_, outs) = p.channels().ok_or("the plugin isn't ready")?;
        Ok(Hosted { p, bufs: vec![vec![0f32; CHECK_BLOCK]; outs as usize], pos: 0 })
    }

    impl sound_test::Player for Hosted {
        fn play(&mut self, on: &[u8], off: &[u8], blocks: usize) -> Result<Vec<f32>, String> {
            let events: Vec<plughost::Event> = off.iter().map(|k| plughost::Event::note_off(0, *k)).chain(on.iter().map(|k| plughost::Event::note_on(0, *k, 0.8))).collect();
            let outs = self.bufs.len().max(1) as f32;
            let mut mixed = Vec::with_capacity(blocks * CHECK_BLOCK);
            for i in 0..blocks {
                let beat = self.pos as f64 / CHECK_RATE * 2.0;
                let transport = plughost::Transport { playing: 1, tempo: 120.0, sample_pos: self.pos, beat_pos: beat, bar_start: (beat / 4.0).floor() * 4.0, ..plughost::Transport::default() };
                let mut s: Vec<&mut [f32]> = self.bufs.iter_mut().map(|b| &mut b[..]).collect();
                let e: &[plughost::Event] = if i == 0 { &events } else { &[] };
                if self.p.process(&[], &mut s, e, &transport, plughost::Deadline::Offline) != plughost::Status::Ok {
                    return Err("the plugin stopped".into());
                }
                self.pos += CHECK_BLOCK as i64;
                for f in 0..CHECK_BLOCK {
                    mixed.push(self.bufs.iter().map(|b| b[f]).sum::<f32>() / outs);
                }
            }
            Ok(mixed)
        }
        fn reset(&mut self) -> Result<(), String> {
            self.p.reset();
            Ok(())
        }
    }

    /// How long test number `n` of a sound (1 is the first) waits for its first sound. The first
    /// test waits four times the slowest load among the plugin's kept results that sound, at
    /// least 5 s and at most 15 s (15 s while fewer than 5 are kept). Each later test waits twice
    /// as long as the one before it: a sound that had not loaded gets more time, and a sound
    /// that is silent costs little.
    fn load_limit(e: &PluginEntry, all: &Checks, n: u64) -> std::time::Duration {
        let own = format!("{}|", e.id);
        let loads: Vec<u64> = all.iter().filter(|(k, v)| k.starts_with(&own) && v["sounds"].as_bool() == Some(true)).filter_map(|(_, v)| v["load_ms"].as_u64()).collect();
        let most = LOAD_LIMIT.as_millis() as u64;
        let first = if loads.len() < 5 { most } else { (4 * loads.iter().max().copied().unwrap_or(0)).clamp(5000, most) };
        std::time::Duration::from_millis(first << (n.clamp(1, MAX_TRIES) - 1))
    }

    /// The keys a catalogue instrument plays and its test note, for the sound test.
    fn catalogue_keys(spec: &serde_json::Value) -> (Vec<u8>, Option<u8>) {
        let list = |v: &serde_json::Value| v.as_array().map(|a| a.iter().filter_map(|x| x.as_u64()).filter(|k| *k < 128).map(|k| k as u8).collect::<Vec<u8>>()).unwrap_or_default();
        let mut keys = list(&spec["keep_keys"]);
        if keys.is_empty() {
            if let [lo, hi] = list(&spec["range"]).as_slice() {
                keys = (*lo..=*hi).collect();
            }
        }
        (keys, spec["test_note"].as_u64().filter(|k| *k < 128).map(|k| k as u8))
    }

    /// When a sound is tested.
    #[derive(Clone, Copy, PartialEq)]
    enum When {
        /// Unless a result is kept. A sound that didn't load in time is left for the background.
        Search,
        /// Unless a result is kept. A sound that didn't load in time is tested again.
        Background,
        /// Now, whatever is kept.
        Now,
    }

    /// The facts about a plugin's sound: the kept ones, or from a test (see `When`).
    fn sound(id: &str, preset: Option<&str>, when: When) -> Result<SoundFacts, String> {
        let e = entry(id)?;
        let all = read_checks();
        let named = preset.map(|n| preset_key(&e, n));
        let mut tries = 0;
        if let (Some(k), true) = (&named, when != When::Now) {
            match kept_in(&all, k) {
                Kept::Facts(f) => return Ok(f),
                Kept::NotLoaded(_) if when == When::Search => return Ok(not_loaded()),
                Kept::NotLoaded(n) => tries = n,
                Kept::No => {}
            }
        }
        let (state, keys, held_key) = match preset {
            Some(name) if is_sfizz(&e) => {
                let (state, spec) = sfizz_preset(&e, name)?;
                let (keys, held) = spec.as_ref().map(catalogue_keys).unwrap_or_default();
                (state, keys, held)
            }
            Some(name) => (preset_state(id, name)?, vec![], None),
            None => (vec![], vec![], None),
        };
        let by_state = state_key(&e, &state);
        if when != When::Now {
            match kept_in(&all, &by_state) {
                Kept::Facts(f) => {
                    // another preset with the same state was tested: this one has its result
                    if let Some(k) = named {
                        change_checks(|all| all.get(&by_state).cloned().map(|v| all.insert(k, v)));
                    }
                    return Ok(f);
                }
                Kept::NotLoaded(_) if when == When::Search => return Ok(not_loaded()),
                Kept::NotLoaded(n) => tries = tries.max(n),
                Kept::No => {}
            }
        }
        // a test asked for by name waits as long as the last test of a sound does
        let n = if when == When::Now { MAX_TRIES } else { tries + 1 };
        let opt = sound_test::Options { keys, held_key, ..sound_test::Options::new(load_limit(&e, &all, n)) };
        let out = match sound_test::run(&mut hosted(&e, &state)?, &opt) {
            Ok(out) => out,
            // the plugin's process ended (Surge XT's sometimes has by the first block): once
            // more, in a new one
            Err(_) => sound_test::run(&mut hosted(&e, &state)?, &opt)?,
        };
        let silent = SoundFacts::default();
        let (facts, mut kept) = match out {
            sound_test::Outcome::Sound(m) => {
                let f = SoundFacts {
                    sounds: true,
                    low: m.low as i64,
                    high: m.high as i64,
                    attack_ms: m.held.attack_ms,
                    sustains: m.held.sustains,
                    tone: m.held.tone,
                    load_ms: m.load_ms,
                    fingerprint: m.held.fingerprint,
                    mean_hz: m.held.mean_hz,
                    decay_ms: m.held.decay_ms,
                    noise: m.held.noise,
                    pitch: m.pitch.kind.to_string(),
                    off_semis: m.pitch.off_semis,
                    off_cents: m.pitch.off_cents,
                    not_loaded: false,
                };
                let v = facts_json(&f);
                (f, v)
            }
            sound_test::Outcome::Broken => {
                let v = facts_json(&silent);
                (silent, v)
            }
            sound_test::Outcome::NotLoaded if n >= MAX_TRIES => {
                let mut v = facts_json(&silent);
                v["tries"] = n.into();
                (silent, v)
            }
            sound_test::Outcome::NotLoaded => (not_loaded(), serde_json::json!({ "test": TEST, "not_loaded": n })),
        };
        change_checks(|all| {
            for k in [Some(by_state), named].into_iter().flatten() {
                // a load time a render measured stays until a test has its own
                if let (true, Some(old)) = (facts.not_loaded, all.get(&k)) {
                    for field in ["load_ms", "probed"] {
                        if !old[field].is_null() {
                            kept[field] = old[field].clone();
                        }
                    }
                }
                all.insert(k, kept.clone());
            }
        });
        Ok(facts)
    }

    /// The facts about a sound, tested now when none are kept. A sound that didn't load in time
    /// comes back as not loaded (`SoundFacts::not_loaded`) and is not tested again here.
    pub fn check_sound(id: &str, preset: Option<&str>) -> Result<SoundFacts, String> {
        sound(id, preset, When::Search)
    }

    /// `check_sound`, but a sound that didn't load in time is tested again, with a longer wait.
    /// After `MAX_TRIES` tests without a sound it is kept as silent.
    pub fn check_sound_again(id: &str, preset: Option<&str>) -> Result<SoundFacts, String> {
        sound(id, preset, When::Background)
    }

    /// Test the sound now and keep the new result in place of the old one.
    pub fn test_sound(id: &str, preset: Option<&str>) -> Result<SoundFacts, String> {
        sound(id, preset, When::Now)
    }

    /// The kept facts about this sound, if this test made them. Tests nothing.
    pub fn kept_sound(id: &str, preset: Option<&str>) -> Option<SoundFacts> {
        let e = entry(id).ok()?;
        let key = match preset {
            Some(name) => preset_key(&e, name),
            None => state_key(&e, &[]),
        };
        match kept_in(&read_checks(), &key) {
            Kept::Facts(f) => Some(f),
            _ => None,
        }
    }

    /// The kept results for these sounds, with one read of the file. Nothing is played.
    pub fn kept_sounds(sounds: &[(String, Option<String>)]) -> Vec<Option<SoundFacts>> {
        let all = read_checks();
        let mut entries: HashMap<&str, Option<PluginEntry>> = HashMap::new();
        sounds
            .iter()
            .map(|(id, preset)| {
                let e = entries.entry(id.as_str()).or_insert_with(|| entry(id).ok()).as_ref()?;
                let key = match preset {
                    Some(name) => preset_key(e, name),
                    None => state_key(e, &[]),
                };
                match kept_in(&all, &key) {
                    Kept::Facts(f) => Some(f),
                    _ => None,
                }
            })
            .collect()
    }

    /// Drop the kept results of every sound of the plugin, so they are tested again. The number
    /// of sounds that had one.
    pub fn forget_sounds(id: &str) -> Result<usize, String> {
        let e = entry(id)?;
        let (own, default) = (format!("{}|", e.id), state_key(&e, &[]));
        Ok(change_checks(|all| {
            let n = all.keys().filter(|k| k.starts_with(&own) && (k.contains("|preset:") || **k == default)).count();
            all.retain(|k, _| !k.starts_with(&own));
            n
        })
        .unwrap_or(0))
    }

    /// How long a render waits for this plugin to load its sound: renders don't wait on their
    /// own, and a plugin still loading plays silence. The time is the kept one for this state.
    /// With none kept, a second copy of the plugin plays notes until one sounds, which is the
    /// wait itself and no more: the render runs no sound test.
    fn load_wait(e: &PluginEntry, state: &[u8]) -> std::time::Duration {
        let key = state_key(e, state);
        let all = read_checks();
        let known = all.get(&key).and_then(|v| {
            let silent = v["test"].as_u64() == Some(TEST) && v["sounds"].as_bool() == Some(false) && v["not_loaded"].is_null();
            // a silent result of the test before this one may be wrong, so its load time is not used
            if silent { Some(0) } else if v["sounds"].as_bool() == Some(true) || v["probed"].as_bool() == Some(true) { v["load_ms"].as_u64() } else { None }
        });
        let measured = known.unwrap_or_else(|| {
            let opt = sound_test::Options::new(load_limit(e, &all, 1));
            let Ok(first) = hosted(e, state).and_then(|mut h| sound_test::first_sound(&mut h, &opt)) else { return 0 };
            let ms = first.map(|f| f.load_ms).unwrap_or(0);
            change_checks(|all| {
                let v = all.entry(key).or_insert_with(|| serde_json::json!({}));
                v["load_ms"] = ms.into();
                v["probed"] = true.into();
            });
            ms
        });
        let margin = if measured > 0 { measured + 500 } else { 0 };
        std::time::Duration::from_millis(margin.max(if e.name == "sfizz" { SFIZZ_LOAD_MS } else { 0 }))
    }

    fn is_sfizz(e: &PluginEntry) -> bool {
        e.name == "sfizz" && e.format == Format::Vst3
    }

    /// An SFZ instrument sfizz can play: from the catalogue (`spec`) or a sample folder (`file`).
    struct Sfz {
        name: String,
        spec: Option<serde_json::Value>,
        file: PathBuf,
    }

    fn sfz_instruments() -> Result<Vec<Sfz>, String> {
        let st = settings()?;
        let cfg = crate::edits::EditConfig::with_tools(&st.code, &st.tools, &st.plugin_folders);
        let mut out: Vec<Sfz> = crate::edits::catalogue::playable(&cfg.recipe).into_iter().map(|(name, spec)| Sfz { name, spec: Some(spec), file: PathBuf::new() }).collect();
        for folder in &st.sample_folders {
            let top = folder.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            out.extend(preset_files(folder, "sfz").into_iter().map(|(name, file)| Sfz { name: format!("{top}/{name}"), spec: None, file }));
        }
        Ok(out)
    }

    /// The MIDI notes a catalogue instrument plays.
    fn keys_text(spec: &serde_json::Value) -> String {
        let list = |v: &serde_json::Value| v.as_array().map(|a| a.iter().filter_map(|x| x.as_i64()).collect::<Vec<i64>>()).unwrap_or_default();
        let kept = list(&spec["keep_keys"]);
        if !kept.is_empty() {
            return kept.iter().map(|k| k.to_string()).collect::<Vec<_>>().join(" ");
        }
        match list(&spec["range"]).as_slice() {
            [lo, hi] => format!("{lo}-{hi}"),
            _ => String::new(),
        }
    }

    pub fn sampled() -> Result<Vec<music_model::seams::SampledDesc>, String> {
        let reg = registry()?;
        let blocked = blocked_ids();
        let Some(e) = reg.instruments().find(|e| is_sfizz(e) && !blocked.contains(&e.id)) else {
            return Ok(vec![]);
        };
        Ok(sfz_instruments()?
            .into_iter()
            .map(|x| music_model::seams::SampledDesc {
                plugin: e.name.clone(),
                plugin_id: e.id.clone(),
                about: x.spec.as_ref().and_then(|s| s["use"].as_str()).unwrap_or_default().to_string(),
                keys: x.spec.as_ref().map(keys_text).unwrap_or_default(),
                name: x.name,
            })
            .collect())
    }

    /// sfizz with the named instrument loaded, as a preset's state, and the instrument's
    /// catalogue entry when it has one.
    fn sfizz_preset(e: &PluginEntry, name: &str) -> Result<(Vec<u8>, Option<serde_json::Value>), String> {
        let all = sfz_instruments()?;
        let Some(hit) = all.iter().find(|x| x.name.eq_ignore_ascii_case(name)) else {
            let lo = name.to_lowercase();
            let near: Vec<&str> = all.iter().map(|x| x.name.as_str()).filter(|n| n.to_lowercase().contains(&lo)).take(8).collect();
            return Err(format!("no sampled instrument '{name}'{}", if near.is_empty() { String::new() } else { format!("; near: {}", near.join(", ")) }));
        };
        let sfz = match &hit.spec {
            Some(spec) => {
                let st = settings()?;
                crate::edits::catalogue::track_sfz(&crate::edits::EditConfig::with_tools(&st.code, &st.tools, &st.plugin_folders).recipe, spec)?
            }
            None => hit.file.clone(),
        };
        let (_dev, handle) = PluginDevice::launch(host(), e.plugin_ref(), DeviceOptions::offline()).map_err(|x| format!("{}: failed to load: {x}", e.name))?;
        let state = handle.save_state().map_err(|x| format!("{}: {x}", e.name))?;
        Ok((crate::edits::catalogue::sfizz_state_with(&state, &sfz)?, hit.spec.clone()))
    }

    pub fn presets(id: &str) -> Result<Vec<(String, PathBuf)>, String> {
        let e = entry(id)?;
        if is_sfizz(&e) {
            return Ok(sfz_instruments()?.into_iter().map(|x| (x.name, x.file)).collect());
        }
        let library = spitfire_sounds(&e);
        let (sounds, patches) = &*library;
        if !sounds.is_empty() || !patches.is_empty() {
            return Ok(sounds.iter().map(|x| &x.preset).chain(patches.iter().map(|x| &x.preset)).map(|n| (n.clone(), PathBuf::new())).collect());
        }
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
        if is_sfizz(&e) {
            return Ok(sfizz_preset(&e, name)?.0);
        }
        let library = spitfire_sounds(&e);
        let (sounds, patches) = &*library;
        if !sounds.is_empty() || !patches.is_empty() {
            if let Some(hit) = sounds.iter().find(|x| x.preset.eq_ignore_ascii_case(name)) {
                return hit.state(&spitfire_default(&e)?);
            }
            if let Some(hit) = patches.iter().find(|x| x.preset.eq_ignore_ascii_case(name)) {
                return crate::spitfire::patch_state(&spitfire_default(&e)?, hit);
            }
            let lo = name.to_lowercase();
            let near: Vec<&str> = sounds.iter().map(|x| x.preset.as_str()).chain(patches.iter().map(|x| x.preset.as_str())).filter(|n| n.to_lowercase().contains(&lo)).take(8).collect();
            return Err(format!("{} has no sound '{name}'{}", e.name, if near.is_empty() { String::new() } else { format!("; near: {}", near.join(", ")) }));
        }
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

    pub fn launch(song: &Song, track: &str, p: &PluginInst, kind: engine::DeviceKind, offline: bool, id: Option<engine::DeviceId>) -> Result<(Box<dyn engine::Device>, Vec<(u32, f64)>), String> {
        let e = registry()?.find(&p.id).cloned().ok_or_else(|| "is not installed".to_string())?;
        if blocked_ids().contains(&e.id) {
            return Err(format!("is blocked ({BLOCKED_WHY})"));
        }
        let ek = if e.kind == Kind::Instrument { engine::DeviceKind::Instrument } else { engine::DeviceKind::Effect };
        if ek != kind {
            return Err(format!("is an {} here but the installed one is an {}", if kind == engine::DeviceKind::Instrument { "instrument" } else { "effect" }, if ek == engine::DeviceKind::Instrument { "instrument" } else { "effect" }));
        }
        #[allow(unused_mut)]
        let mut opts = if offline { DeviceOptions::offline() } else { DeviceOptions::default() };
        #[cfg(feature = "test-deadline")]
        if !offline {
            opts.deadline = TEST_WAITS.lock().unwrap().map(|w| w.block);
        }
        opts.sidechain = !p.key_from.is_empty();
        opts.multi_out = p.multi_out;
        let (mut dev, handle) = PluginDevice::launch(host(), e.plugin_ref(), opts).map_err(|x| format!("failed to load: {x}"))?;
        if !p.state.is_empty() && song.state_path(p).is_none() {
            return Err("its state file cannot be resolved without a song path".into());
        }
        let mut loaded = vec![];
        if let Some(path) = song.state_path(p) {
            let data = super::state_as_loaded(&p.name, std::fs::read(&path).map_err(|x| format!("its state file {}: {x}", path.display()))?);
            engine::Device::load_state(&mut dev, &data).map_err(|x| format!("its state didn't load: {x}"))?;
            loaded = data;
        }
        if offline && ek == engine::DeviceKind::Instrument {
            std::thread::sleep(load_wait(&e, &loaded));
        }
        let known: Vec<u32> = engine::Device::params(&dev).iter().map(|q| q.id).collect();
        let base: Vec<(u32, f64)> = known.iter().map(|id| (*id, engine::Device::param(&dev, *id))).collect();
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
        let w = Watched { place: where_text(track, p), key: p.key.clone(), handle, offline, dead: 0, missed: 0, reported_start: false, crashes: vec![], restart: None, given_up: false, id: if offline { None } else { id } };
        DEVICES.with(|devices| devices.borrow_mut().push(w));
        Ok((Box::new(dev), base))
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

    /// Problems of the plugin devices since the last call, as notes; forgets the devices the
    /// engine has freed. A live device that crashed is started again on its own thread, with
    /// its state and values (`PluginHandle::recover`); it is silent until then. One that crashes
    /// `MAX_CRASHES` times within `CRASH_SPAN` stays silent. An offline device (a render) that
    /// crashed plays silence to the end of the render.
    pub fn check_devices() {
        DEVICES.with(|devices| devices.borrow_mut().retain_mut(check_device));
    }

    fn check_device(d: &mut Watched) -> bool {
        if let Some(r) = &d.restart {
            let Some(done) = r.lock().unwrap().take() else { return true };
            d.restart = None;
            match done {
                Ok(()) => {
                    note(format!("{} crashed and was restarted", d.place));
                    relaunched(&d.key, &d.handle);
                }
                Err(e) => {
                    note(format!("{} crashed and didn't restart ({e}); it plays silence", d.place));
                    d.given_up = true;
                    forget_live(&d.key, &d.handle);
                }
            }
        }
        let mut h = match d.handle.try_lock() {
            Ok(h) => h,
            Err(std::sync::TryLockError::WouldBlock) => return true,
            Err(_) => return false,
        };
        let notices = h.poll();
        if let Some(id) = d.id {
            for n in &notices {
                if let plugdev::Notice::LatencyChanged { latency } = n {
                    LATENCY.with(|l| l.borrow_mut().push((id, *latency)));
                }
            }
        }
        let st = h.stats();
        let crashed = h.crashed() || notices.iter().any(|n| matches!(n, plugdev::Notice::Crashed { .. }));
        if d.offline {
            if d.dead == 0 && (crashed || st.dead > 0) {
                note(format!("{} crashed; it played silence from then on ({} blocks)", d.place, st.dead));
                d.dead = st.dead.max(1);
            }
        } else if crashed && !d.given_up && h.device_alive() {
            let now = std::time::Instant::now();
            d.crashes.retain(|t| now.duration_since(*t) < CRASH_SPAN);
            d.crashes.push(now);
            if d.crashes.len() >= MAX_CRASHES {
                note(format!("{} crashed {} times in a minute; it plays silence", d.place, d.crashes.len()));
                d.given_up = true;
                forget_live(&d.key, &d.handle);
            } else {
                note(format!("{} crashed; restarting it", d.place));
                let done = Arc::new(Mutex::new(None));
                let (live, out) = (d.handle.clone(), done.clone());
                let started = std::thread::Builder::new().name(format!("restart {}", d.key)).spawn(move || {
                    let r = live.lock().unwrap().recover().map_err(|e| e.to_string());
                    *out.lock().unwrap() = Some(r);
                });
                match started {
                    Ok(_) => d.restart = Some(done),
                    Err(e) => {
                        note(format!("{} crashed and didn't restart ({e}); it plays silence", d.place));
                        d.given_up = true;
                        forget_live(&d.key, &d.handle);
                    }
                }
            }
        }
        if st.missed > d.missed {
            note(format!("{} missed {} blocks (silent)", d.place, st.missed));
            d.missed = st.missed;
        }
        if st.not_prepared > 0 && !d.reported_start {
            note(format!("{} couldn't start: {}", d.place, h.last_error().unwrap_or_else(|| "no reason given".into())));
            d.reported_start = true;
        }
        h.device_alive() || d.restart.is_some()
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    const NO: &str = "plugins need the Windows plugin host";
    pub fn list() -> Result<Vec<PluginDesc>, String> {
        Err(NO.into())
    }
    pub fn blocked_list() -> Result<Vec<PluginDesc>, String> {
        Err(NO.into())
    }
    pub fn output_buses(_: &str) -> Result<Vec<String>, String> {
        Err(NO.into())
    }
    pub fn params(_: &str) -> Result<Vec<PluginParamDesc>, String> {
        Err(NO.into())
    }
    pub fn presets(_: &str) -> Result<Vec<(String, PathBuf)>, String> {
        Err(NO.into())
    }
    pub fn sampled() -> Result<Vec<music_model::seams::SampledDesc>, String> {
        Err(NO.into())
    }
    pub fn check_sound(_: &str, _: Option<&str>) -> Result<music_model::seams::SoundFacts, String> {
        Err(NO.into())
    }
    pub fn check_sound_again(_: &str, _: Option<&str>) -> Result<music_model::seams::SoundFacts, String> {
        Err(NO.into())
    }
    pub fn test_sound(_: &str, _: Option<&str>) -> Result<music_model::seams::SoundFacts, String> {
        Err(NO.into())
    }
    pub fn kept_sound(_: &str, _: Option<&str>) -> Option<music_model::seams::SoundFacts> {
        None
    }
    pub fn forget_sounds(_: &str) -> Result<usize, String> {
        Err(NO.into())
    }
    pub fn kept_sounds(sounds: &[(String, Option<String>)]) -> Vec<Option<music_model::seams::SoundFacts>> {
        sounds.iter().map(|_| None).collect()
    }
    pub fn preset_state(_: &str, _: &str) -> Result<Vec<u8>, String> {
        Err(NO.into())
    }
    pub fn launch(_: &Song, _: &str, _: &PluginInst, _: engine::DeviceKind, _: bool, _: Option<engine::DeviceId>) -> Result<(Box<dyn engine::Device>, Vec<(u32, f64)>), String> {
        Err(NO.into())
    }
}

#[cfg(windows)]
pub use imp::{add_plugins, editor_changes, editor_start, live, registry, value_text, EditorStart, Live};

/// The kept sound test result of one sound of a plugin (`preset` None: its default sound), if any.
pub(crate) fn kept_sound(id: &str, preset: Option<&str>) -> Option<music_model::seams::SoundFacts> {
    imp::kept_sounds(&[(id.to_string(), preset.map(str::to_string))]).into_iter().next().flatten()
}

