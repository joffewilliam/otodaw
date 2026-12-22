// The music editor app (docs/editor.md): the window, the sound device and the commands the web
// UI calls. The player, song reader and worker client are in editor/core.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod acp;
mod acp_chat;
mod acp_mcp;
mod acp_term;
mod agent_lock;
mod agents;
mod autorec;
mod backups;
mod appsettings;
mod audio;
mod audition;
mod browser;
mod export;
mod layout;
mod mixer;
mod options;
mod panels;
mod plugwin;
mod projects;
mod recovery;
mod sound_prep;
mod synthwin;
mod undo;
mod updates;
mod versions;
mod dictation;
mod word_bank;
mod midi;
mod record;

use editor_core::engine::{Engine, SR};
use editor_core::mcp;
use editor_core::mixer::Msg;
use editor_core::session::{self, Sessions};
use editor_core::settings::{settings_file, Settings};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use tauri::{Emitter, Manager, State};

pub struct App {
    pub settings: Option<Settings>,
    pub engine: Option<Engine>,
    /// Why there is no engine or no sound, for the top bar.
    pub problem: Mutex<String>,
    /// The open song file. None: the start screen shows.
    pub open: Mutex<Option<PathBuf>>,
    /// The window's song changes (BPM, key, undo, import) share this; Save version, Save as and
    /// Rename take it alone, so they run after the changes asked for before them.
    pub ops: tauri::async_runtime::RwLock<()>,
    /// Render and check runs going on. Rename waits for none.
    pub renders: std::sync::atomic::AtomicUsize,
    /// The song commands, shared by the window's edits and the agent's MCP tools.
    pub sessions: Option<Arc<Sessions>>,
}

impl App {
    /// The settings as the file has them now, so what the settings window changes (the projects
    /// folder, the plugin and sample folders) applies at once. What the running parts were
    /// started with, the tools folder, the MCP port and the code folder, stays as it was until
    /// the app starts again.
    pub fn settings_now(&self) -> Option<Settings> {
        self.settings.as_ref().map(Settings::refreshed)
    }
}

/// A song by name (the projects folder first, then the song folders) or by path.
fn song_path(app: &App, name: &str) -> Option<PathBuf> {
    let p = PathBuf::from(name);
    if p.exists() {
        return Some(p);
    }
    app.settings_now()?.songs().into_iter().find(|(n, _)| n == name).map(|(_, p)| p)
}

fn songs(app: &App) -> Vec<String> {
    app.settings_now().map(|s| s.songs().into_iter().map(|(n, _)| n).collect()).unwrap_or_default()
}

/// The MCP server's open_song tool.
fn open_song_in(handle: &tauri::AppHandle, name: &str) -> Result<PathBuf, String> {
    let p = song_path(&handle.state::<App>(), name).ok_or_else(|| format!("No song {name}"))?;
    projects::open_path(handle, &p)
}

/// What the MCP server sees of the editor.
struct McpHost(tauri::AppHandle);

impl mcp::Host for McpHost {
    fn songs(&self) -> Vec<String> {
        songs(&self.0.state::<App>())
    }
    fn open_song(&self, name: &str) -> Result<PathBuf, String> {
        open_song_in(&self.0, name)
    }
    fn status(&self) -> mcp::Status {
        let app = self.0.state::<App>();
        match &app.engine {
            Some(e) => mcp::status_of(e),
            None => mcp::Status { error: app.problem.lock().unwrap().clone(), ..Default::default() },
        }
    }
    fn agent_transport(&self) -> mcp::AgentTransport {
        // the settings file as it is now, so a switch in the settings window applies at once
        match self.0.state::<App>().settings_now() {
            Some(s) => mcp::AgentTransport { play: s.agent.play, record: s.agent.record },
            None => mcp::AgentTransport { play: false, record: false },
        }
    }
    fn recording(&self) -> bool {
        record::is_recording(&self.0.state::<record::Rec>()) || self.0.state::<midi::Midi>().is_recording()
    }
    fn transport(&self, action: mcp::Transport) -> Result<(), String> {
        use mcp::Transport as T;
        let app = self.0.state::<App>();
        let e = app.engine.as_ref().ok_or("There is no sound engine.")?;
        match action {
            T::Play => e.send(Msg::Play),
            T::Stop => e.send(Msg::Stop),
            T::Seek(f) => e.send(Msg::Seek(f)),
            T::Loop(a, b) => e.send(Msg::Loop(a, b)),
            T::RecordStart(p) => {
                return record::start_pass(&app, &self.0.state::<record::Rec>(), p.track, p.from_bar, p.punch, p.loop_bars, p.count_in);
            }
            T::RecordStop { keep: true } => return record::stop_pass(&app, &self.0.state::<record::Rec>()),
            T::RecordStop { keep: false } => return record::cancel_pass(&app, &self.0.state::<record::Rec>()),
        }
        Ok(())
    }
    fn live_levels(&self) -> Option<Value> {
        self.0.state::<App>().engine.as_ref().map(|e| e.levels())
    }
    // The project and library actions of the agent's tools run the page's own handler bodies. The
    // tools call these on a blocking thread, so waiting on the app's runtime here is safe.
    fn settings_now(&self) -> Option<Settings> {
        self.0.state::<App>().settings_now()
    }
    fn save_as(&self, name: &str, parent: &std::path::Path) -> Result<PathBuf, String> {
        tauri::async_runtime::block_on(projects::save_as_in(&self.0, name.to_string(), parent.to_string_lossy().to_string()))
    }
    fn rename(&self, name: &str) -> Result<PathBuf, String> {
        tauri::async_runtime::block_on(projects::rename_in(&self.0, name.to_string()))
    }
    fn import_audio(&self, files: Vec<PathBuf>) -> Result<Vec<String>, String> {
        let app = self.0.state::<App>();
        tauri::async_runtime::block_on(projects::import_audio_in(&app, files))
    }
    fn open_backup(&self, _sessions: &Sessions, name: &str, who: &str) -> Result<(Option<String>, bool), String> {
        tauri::async_runtime::block_on(backups::open_in(&self.0, name.to_string(), Some(who)))
    }
    fn restore_version(&self, _sessions: &Sessions, hash: &str, who: &str) -> Result<editor_core::versions::Restored, String> {
        tauri::async_runtime::block_on(versions::restore_in(&self.0, hash.to_string(), who))
    }
    fn samples_rescan(&self) -> Result<(), String> {
        appsettings::rescan_in(&self.0)
    }
    fn samples_scan(&self) -> mcp::Scan {
        appsettings::scan_state()
    }
}

#[tauri::command]
fn song(app: State<App>) -> Value {
    match &app.engine {
        Some(e) => json!({ "version": e.view().song_version, "song": e.song.lock().unwrap().clone() }),
        None => json!({ "version": 0, "song": null }),
    }
}

/// A built-in instrument's parameters, presets and the values under `preset` ("" = the defaults),
/// for the instrument panel (src/rack/instrument.ts). `kind` is its song id without `builtin:`:
/// `synth`, `drums`, `sampler`, or `inst:<id>` or `gen:<id>` for an instrument with a name.
#[tauri::command]
fn builtin_instrument(kind: String, preset: String) -> Value {
    use music_model::builtin;
    let id = format!("builtin:{kind}");
    let Some(word) = builtin::kind_of(&id) else {
        return json!({ "params": [], "presets": [], "values": [] });
    };
    let params: Vec<Value> = builtin::params(word)
        .iter()
        .map(|q| json!({ "id": q.id, "name": q.name, "unit": q.unit, "min": q.min, "max": q.max, "default": q.default, "steps": q.steps, "group": q.group }))
        .collect();
    // the presets by group too, for the panel's list: `[{ group, presets }]`
    let groups: Vec<Value> = builtin::preset_groups(word).into_iter().map(|(g, names)| json!({ "group": g, "presets": names })).collect();
    json!({ "params": params, "presets": builtin::presets(word), "preset_groups": groups, "values": builtin::base_values_of(&id, &preset) })
}

/// The instruments that load by name, by family, for the instrument panel: `[{ family, items:
/// [{ name, id, preset }] }]`, `id` as `builtin_instrument` takes it. A synth preset has the id
/// `synth` and its preset; the others have no preset.
#[tauri::command]
fn named_instruments() -> Value {
    let list = music_model::named::list();
    let families: Vec<Value> = list
        .by_family()
        .into_iter()
        .map(|(family, items)| {
            let items: Vec<Value> = items.iter().map(|n| json!({ "name": n.name, "id": n.plugin_id.trim_start_matches("builtin:"), "preset": n.preset })).collect();
            json!({ "family": family, "items": items })
        })
        .collect();
    json!(families)
}

#[tauri::command]
fn state(app: State<App>) -> Value {
    let problem = app.problem.lock().unwrap().clone();
    let Some(e) = &app.engine else {
        return json!({ "sr": SR, "problem": problem });
    };
    let s = &e.shared;
    let v = e.view.lock().unwrap();
    let pending = s.pending_at.load(Ordering::Relaxed);
    json!({
        "sr": SR,
        "pos": s.pos.load(Ordering::Relaxed),
        "playing": s.playing.load(Ordering::Relaxed),
        "loop": [s.loop_a.load(Ordering::Relaxed), s.loop_b.load(Ordering::Relaxed)],
        "pending": if pending == u64::MAX { Value::Null } else { json!(pending) },
        "song_name": v.song_name,
        "song_version": v.song_version,
        "ready_version": v.ready_version,
        "live_version": e.live.lock().unwrap().log.version,
        "rendering": v.rendering,
        // "rust": the live engine plays the song; "python": the render worker's files
        "playback": e.playback(),
        "samples_done": v.samples_done,
        "samples_total": v.samples_total,
        "building": v.building,
        "missing": v.missing,
        "error": v.error,
        "problem": problem,
    })
}

/// The change log since entry `since`, and the outlines and stripes for the song version the
/// marks are for.
#[tauri::command]
fn live(app: State<App>, since: u64) -> Value {
    let Some(e) = &app.engine else { return json!(null) };
    let l = e.live.lock().unwrap();
    let first = l.log.entries.front().map(|x| x.n).unwrap_or(0);
    json!({
        "version": l.log.version,
        "song_version": l.song_version,
        "first": first,
        "entries": l.log.entries_since(since),
        "marks": l.log.marks_json(&l.doc),
    })
}

/// What change log entry n changed, on the song as it is now.
#[tauri::command]
fn entry(app: State<App>, n: u64) -> Value {
    let Some(e) = &app.engine else { return json!(null) };
    let l = e.live.lock().unwrap();
    json!({ "song_version": l.song_version, "marks": l.log.entry_json(n, &l.doc) })
}

/// The samples the timeline can draw waveforms for, and what it needs to draw each (peaks.rs).
#[tauri::command]
fn peak_info(app: State<App>) -> Value {
    match &app.engine {
        Some(e) => e.peaks.info(),
        None => json!({ "version": 0, "samples": {} }),
    }
}

/// One zoom level of a sample's peaks: little-endian f32 pairs (min, max), stereo combined.
#[tauri::command]
fn peak_data(app: State<App>, id: String, level: usize) -> Result<tauri::ipc::Response, String> {
    let e = app.engine.as_ref().ok_or("No render worker")?;
    e.peaks.data(&id, level).map(tauri::ipc::Response::new).ok_or_else(|| format!("No peaks {id} level {level}"))
}

#[tauri::command]
fn toggle(app: State<App>, rec: State<record::Rec>, midi: State<midi::Midi>) -> Result<(), String> {
    if record::is_recording(&rec) {
        return record::stop_pass(&app, &rec);
    }
    if midi.is_recording() {
        return midi::midi_stop(app, midi);
    }
    if let Some(e) = &app.engine {
        e.send(Msg::Toggle);
    }
    Ok(())
}

#[tauri::command]
fn seek(app: State<App>, frame: u64) {
    if let Some(e) = &app.engine {
        e.send(Msg::Seek(frame));
    }
}

#[tauri::command]
fn set_loop(app: State<App>, a: u64, b: u64) {
    if let Some(e) = &app.engine {
        e.send(Msg::Loop(a, b));
    }
}

/// MUSIC_EDITOR_WINDOW="x,y,w,h" in physical pixels: open there, without taking focus (testing
/// on another monitor).
fn window_place() -> Option<(i32, i32, u32, u32)> {
    let v = std::env::var("MUSIC_EDITOR_WINDOW").ok()?;
    let n: Vec<i64> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
    match n.as_slice() {
        [x, y] => Some((*x as i32, *y as i32, 1600, 900)),
        [x, y, w, h] => Some((*x as i32, *y as i32, *w as u32, *h as u32)),
        _ => None,
    }
}

fn main() {
    if editor_core::word_bank::worker_main(&std::env::args().collect::<Vec<_>>()) {
        return;
    }
    let (settings, mut problem) = match Settings::load() {
        Ok(s) => (Some(s), String::new()),
        Err(e) => (None, e),
    };
    let mut engine = None;
    // the browser's sample preview plays through the same device as the song
    let (previewer, preview_mixer) = browser::preview_pair();
    let mut preview_mixer = Some(preview_mixer);
    let mut sessions = None;
    if let Some(s) = &settings {
        match Engine::start(s.clone(), None) {
            Ok((e, port)) => {
                match audio::start(port, preview_mixer.take().unwrap()) {
                    Ok((name, rate)) => eprintln!("sound: {name} at {rate} Hz"),
                    Err(err) => problem = err,
                }
                if let Some(why) = e.no_sound() {
                    problem = format!("No sound: {why}. Song edits still work.");
                }
                engine = Some(e);
            }
            Err(e) => problem = e,
        }
        // done and pick commit through libgit2, as Save version does (versions.rs)
        editor_core::versions::install();
        // the song commands: in this process, one warm session per open song (session.rs)
        let file = settings_file();
        let make = session::Audio::rust(s);
        match Sessions::start(session::model_settings(s, &file), make, None) {
            Ok(ss) => sessions = Some(Arc::new(ss)),
            Err(e) => problem = e,
        }
    }
    // MUSIC_EDITOR_SONG opens a song (a song file, a project folder or a song name) at start;
    // otherwise the start screen shows.
    let first = std::env::var("MUSIC_EDITOR_SONG").ok().filter(|s| !s.is_empty());
    let chat = acp_chat::Chat::new(settings.clone());
    let app_state = App {
        settings,
        engine,
        problem: Mutex::new(problem),
        open: Mutex::new(None),
        ops: Default::default(),
        renders: Default::default(),
        sessions: sessions.clone(),
    };
    let recovery = recovery::Recovery::start(&settings_file());
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(updates::Updates::default())
        .manage(app_state)
        .manage(recovery)
        .manage(chat)
        .manage(editor_core::dictation::Dictation::default())
        .manage(export::Exports::default())
        .manage(browser::Browser::new(previewer))
        .on_window_event(|w, e| {
            panels::window_event(w, e);
            synthwin::window_event(w, e);
        })
        .invoke_handler(tauri::generate_handler![
            browser::browser_load, browser::browser_search, browser::browser_favourite, browser::browser_tag, browser::browser_preview, browser::browser_stop,
            browser::browser_preview_state, browser::browser_plugins, browser::plugin_block,
            undo::undo_history, undo::undo_goto,
            song, builtin_instrument, named_instruments, state, live, entry, peak_info, peak_data, toggle, seek, set_loop,
            projects::project_state, projects::project_list, projects::project_open, projects::project_pick,
            projects::recent_clear, projects::project_new, projects::template_list, projects::template_save, projects::project_save_version, projects::pick_folder, projects::pick_sfz,
            projects::project_save_as, projects::project_rename, projects::project_show, projects::project_import, word_bank::words_available, word_bank::words_import, word_bank::words_add_link, word_bank::words_progress, dictation::dictate_available, dictation::dictate_start, dictation::dictate_stop, dictation::dictate_cancel,
            projects::project_import_files, projects::project_import_lines, projects::project_render, projects::song_set, projects::edit,
            projects::project_close, projects::open_guide, projects::licences_text, projects::open_logs,
            projects::demo_name, projects::demo_open,
            projects::snap_layouts,
            recovery::recovery_offer, recovery::recovery_clear,
            updates::update_check, updates::update_install,
            acp_chat::chat_state, acp_chat::chat_use, acp_chat::chat_restart, acp_chat::chat_new,
            acp_chat::chat_send, acp_chat::chat_apply, acp_chat::chat_stop, acp_chat::chat_signin,
            acp_chat::term_write, acp_chat::term_resize, acp_chat::term_close,
            layout::layout_load, layout::layout_save,
            appsettings::settings_get, appsettings::settings_set, appsettings::audio_state, appsettings::audio_test,
            appsettings::midi_ports, appsettings::samples_rescan, appsettings::repo_status, appsettings::github_connected,
            appsettings::repo_setup, appsettings::repo_prompt, appsettings::onboarding_done, appsettings::onboarding_set,
            appsettings::open_page,
            appsettings::plugin_default_folders,
            agents::agent_check, agents::agent_latest, agents::agent_install, agents::agent_key_set, agents::agent_key_clear, agents::agent_signout, agents::builtin_check,
            acp_chat::agent_prompt, acp_chat::agent_signin, acp_chat::agent_reconnect,
            mixer::levels, mixer::spectrum, mixer::solo, mixer::preview, mixer::preview_clear, mixer::listen_volume, mixer::effect_names, mixer::effect_params, mixer::lane_params, mixer::knob_params, mixer::plugin_presets, mixer::plugin_favourite,
            plugwin::plugin_window, plugwin::plugin_window_close, plugwin::plugin_windows,
            panels::panel_pop, panels::panel_back,
            synthwin::synth_window, synthwin::synth_window_track, synthwin::synth_window_retrack, synthwin::synth_window_close, synthwin::synth_windows, synthwin::synth_windows_show, synthwin::synth_windows_shown,
            synthwin::instrument_preview, synthwin::audition_control, synthwin::synth_tables,
            autorec::autorec_set, autorec::autorec_state, autorec::autorec_touch, autorec::autorec_move, autorec::autorec_release,
            audition::audition_sample, audition::audition_key, audition::audio_muted,
            backups::backups_list, backups::backups_open,
            versions::versions_list, versions::versions_changes, versions::versions_restore,
            export::export_audio, export::export_progress, export::export_cancel, export::export_folder, export::export_show,
            record::rec_inputs, record::rec_state, record::rec_input, record::rec_close, record::rec_set,
            record::rec_start, record::rec_stop, record::rec_cancel,
            midi::midi_state, midi::midi_input, midi::midi_arm, midi::midi_start, midi::midi_stop, midi::midi_cancel,
            midi::midi_learn, midi::midi_learn_cancel, midi::midi_forget, midi::midi_import, midi::midi_import_file,
            // sound options (docs/editor.md part 6)
            options::options_state, options::options_play, options::options_stop, options::options_pick
        ])
        .manage(record::Rec::new())
        .manage(midi::Midi::new())
        .setup(move |app| {
            acp_chat::Chat::set_app(app.handle().clone());
            record::start_poll(app.handle().clone());
            midi::start_poll(app.handle().clone());
            browser::set_app(app.handle().clone());
            // a version after the [versions] idle minutes with no commands
            versions::start_idle(app.handle().clone());
            // the page draws the title bar and its menus (docs/app_shell.md part 1)
            let mut b = tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::App("index.html".into()))
                .title("Music editor")
                .decorations(false)
                .inner_size(1600.0, 900.0)
                .min_inner_size(900.0, 480.0);
            let place = window_place();
            if let Some((x, y, w, h)) = place {
                // builder sizes are logical: use the scale of the monitor under (x, y)
                let scale = app
                    .available_monitors()
                    .unwrap_or_default()
                    .into_iter()
                    .find(|m| {
                        let (p, s) = (m.position(), m.size());
                        x >= p.x && x < p.x + s.width as i32 && y >= p.y && y < p.y + s.height as i32
                    })
                    .map(|m| m.scale_factor())
                    .unwrap_or(1.0);
                b = b
                    .position(x as f64 / scale, y as f64 / scale)
                    .inner_size(w as f64 / scale, h as f64 / scale)
                    .focused(false);
            }
            let win = b.build()?;
            if let Some((x, y, w, h)) = place {
                // once more in physical pixels, now the window is on that monitor
                let _ = win.set_position(tauri::PhysicalPosition::new(x, y));
                let _ = win.set_size(tauri::PhysicalSize::new(w, h));
            }
            let st = app.state::<App>();
            // working files no song needs any more go, on a thread of their own (editor_core::storage)
            if let Some(s) = st.settings.clone() {
                editor_core::storage::clean_cache_soon(s);
            }
            if let Some(e) = &st.engine {
                let h = app.handle().clone();
                e.peaks.set_notify(Box::new(move || {
                    let _ = h.emit("peaks-ready", ());
                }));
            }
            // The agent's tools (docs/editor.md part 8). The chat side reads the URL, token and
            // inbox from the managed McpServer.
            if let (Some(s), Some(ss)) = (st.settings.clone(), sessions.clone()) {
                let host = std::sync::Arc::new(McpHost(app.handle().clone()));
                match mcp::McpServer::start(mcp::McpConfig::new(s, host, ss)) {
                    Ok(srv) => {
                        eprintln!("MCP server: {}", srv.url());
                        acp_mcp::wire(&srv);
                        app.manage(srv);
                    }
                    Err(e) => {
                        let mut p = st.problem.lock().unwrap();
                        if p.is_empty() {
                            *p = e;
                        }
                    }
                }
            }
            options::start_prebuild(app.handle().clone());
            if st.settings.is_some() {
                sound_prep::start(app.handle());
            }
            if let Some(n) = first.clone() {
                if let Err(e) = open_song_in(app.handle(), &n) {
                    *st.problem.lock().unwrap() = e;
                }
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("the music editor failed to start")
        .run(|app, event| {
            // a clean exit: nothing to offer at the next start (recovery.rs)
            if let tauri::RunEvent::Exit = event {
                sound_prep::stop(app);
                app.state::<recovery::Recovery>().exit();
            }
        });
}
