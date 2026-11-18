// Projects in the window (docs/app_shell.md parts 1 to 4): the start screen's list, open, new,
// save version, save as, rename, import audio, render and check, the top bar's BPM and key, undo
// and close, and `edit`, the UI's hand edits. The work on disk is in editor/core/src/project.rs;
// every song change runs through the command layer: the warm sessions (editor_core::session) for
// hand edits, or a run of its own (editor_core::daw) for new, rename, import and render.

use crate::App;
use editor_core::project::{self, Layout};
use editor_core::session::Edit;
use editor_core::{daw, settings::Settings};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;

/// A path without Windows' `\\?\` prefix, so it reads well and compares with paths typed by hand.
fn plain(p: &Path) -> PathBuf {
    let c = p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let s = c.to_string_lossy().to_string();
    PathBuf::from(s.strip_prefix(r"\\?\").map(String::from).unwrap_or(s))
}

/// The song file a dropped or picked path means: a song file, or a project folder.
pub fn song_file_of(p: &Path) -> Result<PathBuf, String> {
    if p.is_dir() {
        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let song = p.join(format!("{name}{}", project::SONG_EXT));
        if song.is_file() {
            return Ok(song);
        }
        return Err(format!("{name} has no {name}{}.", project::SONG_EXT));
    }
    if p.is_file() && p.to_string_lossy().ends_with(project::SONG_EXT) {
        return Ok(p.to_path_buf());
    }
    if !p.exists() {
        return Err(format!("{} is gone.", p.display()));
    }
    Err("That isn't a song file.".into())
}

fn settings(app: &App) -> Result<Settings, String> {
    app.settings_now().ok_or_else(|| app.problem.lock().unwrap().clone())
}

pub(crate) fn open_song_path(app: &App) -> Result<PathBuf, String> {
    app.open.lock().unwrap().clone().ok_or_else(|| "No project is open.".into())
}

/// What the title bar, the menus and the start screen show.
pub fn state_json(app: &App) -> Value {
    let open = app.open.lock().unwrap().clone();
    let now = app.settings_now();
    let s = now.as_ref();
    let open_v = match (&open, s) {
        (Some(p), Some(s)) => {
            let lay = Layout::of(p, s);
            json!({
                "path": p,
                "name": lay.name,
                "folder": lay.folder,
                "project": lay.project,
                "versions": project::has_versions(p),
            })
        }
        _ => Value::Null,
    };
    let projects = s.map(|s| s.projects.clone()).unwrap_or_default();
    json!({
        "open": open_v,
        "projects": projects,
        "untitled": project::next_untitled(&projects),
        "problem": app.problem.lock().unwrap().clone(),
    })
}

fn push(handle: &AppHandle) {
    let _ = handle.emit("project", state_json(&handle.state::<App>()));
}

/// Open a song in the player: the window, the agent's open_song tool and the start screen all
/// come here.
pub fn open_path(handle: &AppHandle, path: &Path) -> Result<PathBuf, String> {
    let app = handle.state::<App>();
    let s = settings(&app)?;
    let e = app.engine.as_ref().ok_or_else(|| app.problem.lock().unwrap().clone())?;
    let song = plain(&song_file_of(path)?);
    // the working files of the song that closes and the one that opens (editor_core::storage)
    let before = app.open.lock().unwrap().clone();
    if let Some(old) = before.filter(|old| *old != song) {
        editor_core::storage::song_closed(&s, &old);
    }
    editor_core::storage::song_opening(&s, &song);
    editor_core::storage::song_opened(&s, &song);
    e.open(&song);
    if let Some(ss) = &app.sessions {
        ss.warm(&song); // the first hand edit or agent run is then quick
    }
    *app.open.lock().unwrap() = Some(song.clone());
    if let Some(r) = handle.try_state::<crate::recovery::Recovery>() {
        r.set_song(Some(&song));
        r.clear();
    }
    let lay = Layout::of(&song, &s);
    if lay.project {
        crate::acp_chat::chats_in_project(&lay.name, &lay.folder);
    }
    if let Err(err) = project::recent_add(&project::recent_file(), &song, None) {
        eprintln!("recent list: {err}");
    }
    // synth windows of tracks that don't play the synth in this song close
    crate::synthwin::song_opened(handle, &song);
    push(handle);
    Ok(song)
}

/// Let go of the open song: the start screen shows.
fn close_open(handle: &AppHandle) {
    let app = handle.state::<App>();
    if let Some(e) = &app.engine {
        e.close();
    }
    let was = app.open.lock().unwrap().take();
    if let (Some(old), Ok(s)) = (was, settings(&app)) {
        editor_core::storage::song_closed(&s, &old);
    }
    if let Some(r) = handle.try_state::<crate::recovery::Recovery>() {
        r.set_song(None);
    }
    crate::synthwin::close_all(handle);
    push(handle);
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

// ------------------------------------------------------------------ commands for the UI

#[tauri::command]
pub fn project_state(app: State<App>) -> Value {
    state_json(&app)
}

/// The start screen's list: `recent` (newest first, also the Open recent menu), then `others`,
/// every other project in the projects folder, last changed first. Song files that are gone are
/// left out.
#[tauri::command]
pub async fn project_list(app: State<'_, App>) -> Result<Value, String> {
    let projects = app.settings_now().map(|s| s.projects);
    blocking(move || {
        let recent = project::recent_load(&project::recent_file());
        let out: Vec<project::Summary> = recent.iter().filter(|p| p.is_file()).map(|p| project::summary(p)).collect();
        let seen = |p: &Path, out: &[project::Summary]| {
            let k = p.to_string_lossy().to_lowercase();
            out.iter().any(|s| s.path.to_lowercase() == k)
        };
        let mut rest: Vec<project::Summary> = projects
            .map(|f| project::projects_in(&f))
            .unwrap_or_default()
            .into_iter()
            .map(|(_, p)| plain(&p))
            .filter(|p| !seen(p, &out))
            .map(|p| project::summary(&p))
            .collect();
        rest.sort_by(|a, b| b.changed.cmp(&a.changed));
        Ok(json!({ "recent": out, "others": rest }))
    })
    .await
}

#[tauri::command]
pub fn project_open(handle: AppHandle, path: String) -> Result<(), String> {
    open_path(&handle, Path::new(&path)).map(|_| ())
}

/// Open project...: a Windows file picker for song files.
#[tauri::command]
pub async fn project_pick(handle: AppHandle) -> Result<bool, String> {
    let start = handle.state::<App>().settings_now().map(|s| s.projects);
    let h = handle.clone();
    let picked = blocking(move || {
        let mut d = h.dialog().file().set_title("Open project").add_filter("Song", &["song.toml"]);
        if let Some(f) = start.filter(|f| f.is_dir()) {
            d = d.set_directory(f);
        }
        Ok(d.blocking_pick_file())
    })
    .await?;
    let Some(p) = picked else { return Ok(false) };
    let p = p.into_path().map_err(|e| e.to_string())?;
    open_path(&handle, &p)?;
    Ok(true)
}

#[tauri::command]
pub fn recent_clear(handle: AppHandle) -> Result<(), String> {
    project::recent_clear(&project::recent_file())?;
    push(&handle);
    Ok(())
}

/// New project: make the folder and its empty song in the projects folder, then open it.
#[tauri::command]
pub async fn project_new(handle: AppHandle, name: String, template: Option<String>) -> Result<(), String> {
    let s = settings(&handle.state::<App>())?;
    let name = name.trim().to_string();
    let song = blocking(move || {
        std::fs::create_dir_all(&s.projects).map_err(|e| format!("{}: {e}", s.projects.display()))?;
        project::create(&s, &s.projects, &name, template.as_deref())
    })
    .await?;
    open_path(&handle, &song)?;
    Ok(())
}

/// The templates a new project can start from: `[{ name, factory }]`.
#[tauri::command]
pub fn template_list(handle: AppHandle) -> Result<Value, String> {
    let s = settings(&handle.state::<App>())?;
    Ok(Value::Array(daw::templates(&s).into_iter().map(|(name, factory)| json!({ "name": name, "factory": factory })).collect()))
}

/// File > Save as template: the open song as a template, nothing rendered.
#[tauri::command]
pub async fn template_save(app: State<'_, App>, name: String) -> Result<String, String> {
    change(&app, format!("template save {}", daw::quote(name.trim()))).await
}

/// Save version: `{ version: hash or null when nothing changed since the last version,
/// backupError: why the backup of the song failed, or null }`. A failed backup never stops the
/// version.
#[tauri::command]
pub async fn project_save_version(app: State<'_, App>) -> Result<Value, String> {
    let _alone = app.ops.write().await;
    let s = settings(&app)?;
    let keep = s.versions.backups;
    let song = open_song_path(&app)?;
    blocking(move || {
        let backup_error = editor_core::backups::keep(&song, keep).err();
        let version = project::save_version(&s, &song, "Saved")?;
        Ok(json!({ "version": version, "backupError": backup_error }))
    })
    .await
}

/// An SFZ file picker (the instrument panel's SFZ button), starting in `start` when it is a folder.
#[tauri::command]
pub async fn pick_sfz(handle: AppHandle, start: String) -> Result<Option<String>, String> {
    let h = handle.clone();
    blocking(move || {
        let mut d = h.dialog().file().set_title("Open SFZ file").add_filter("SFZ", &["sfz"]);
        if Path::new(&start).is_dir() {
            d = d.set_directory(&start);
        }
        Ok(d.blocking_pick_file().and_then(|p| p.into_path().ok()).map(|p| p.to_string_lossy().replace('\\', "/")))
    })
    .await
}

/// A folder picker (Save as's Change).
#[tauri::command]
pub async fn pick_folder(handle: AppHandle, start: String) -> Result<Option<String>, String> {
    let h = handle.clone();
    blocking(move || {
        let mut d = h.dialog().file().set_title("Pick a folder");
        if Path::new(&start).is_dir() {
            d = d.set_directory(&start);
        }
        Ok(d.blocking_pick_folder().and_then(|p| p.into_path().ok()).map(|p| p.to_string_lossy().to_string()))
    })
    .await
}

/// Save as: copy the project to `folder\name`, then open the copy.
#[tauri::command]
pub async fn project_save_as(handle: AppHandle, name: String, folder: String) -> Result<(), String> {
    save_as_in(&handle, name, folder).await.map(|_| ())
}

/// Save as, the page's and the agent's: returns the opened copy's song file.
pub async fn save_as_in(handle: &AppHandle, name: String, folder: String) -> Result<PathBuf, String> {
    let app = handle.state::<App>();
    let _alone = app.ops.write().await;
    let s = settings(&app)?;
    let song = open_song_path(&app)?;
    let name = name.trim().to_string();
    let copy = blocking(move || {
        let parent = PathBuf::from(folder.trim());
        if !parent.is_dir() {
            return Err(format!("{} is not a folder.", parent.display()));
        }
        project::save_as(&s, &song, &parent, &name)
    })
    .await?;
    open_path(handle, &copy)
}

/// Rename: the player lets go of the song while its folder and files are renamed.
#[tauri::command]
pub async fn project_rename(handle: AppHandle, name: String) -> Result<(), String> {
    rename_in(&handle, name).await.map(|_| ())
}

/// Rename, the page's and the agent's: returns the reopened song file.
pub async fn rename_in(handle: &AppHandle, name: String) -> Result<PathBuf, String> {
    let app = handle.state::<App>();
    let _alone = app.ops.write().await;
    let s = settings(&app)?;
    let song = open_song_path(&app)?;
    let name = name.trim().to_string();
    project::check_name(&name)?;
    if !Layout::of(&song, &s).project {
        return Err("Only a project folder can be renamed. Save as makes one.".into());
    }
    // a render reads the song and writes into the folder until it ends
    if app.renders.load(Ordering::SeqCst) > 0 {
        return Err("Wait for Render and check to finish.".into());
    }
    if let Some(e) = &app.engine {
        e.close();
    }
    let (old, s2) = (song.clone(), s.clone());
    let result = blocking(move || project::rename(&s2, &old, &name)).await;
    match result {
        Ok(new_song) => {
            let lay = Layout::of(&new_song, &s);
            // a turn still running saves its thread under the old name: into the new folder too
            crate::acp_chat::chats_in_project(&project::name_of(&song), &lay.folder);
            let _ = project::recent_add(&project::recent_file(), &new_song, Some(&song));
            open_path(handle, &new_song)
        }
        Err(err) => {
            let _ = open_path(handle, &song);
            Err(err)
        }
    }
}

#[tauri::command]
pub fn project_show(app: State<App>) -> Result<(), String> {
    let song = open_song_path(&app)?;
    explorer(song.parent().ok_or("No folder")?)
}

/// Open a file or folder the way Explorer does.
fn explorer(p: &Path) -> Result<(), String> {
    open_target(&p.to_string_lossy())
}

/// Open a file, a folder or a web address the way Explorer does (the default app or browser).
pub fn open_target(target: &str) -> Result<(), String> {
    let mut cmd = std::process::Command::new("explorer.exe");
    cmd.arg(target);
    cmd.spawn().map(|_| ()).map_err(|e| format!("explorer: {e}"))
}

/// Import audio...: pick audio files, copy them into the project's samples folder and add them to
/// the song. Returns the new sample names.
#[tauri::command]
pub async fn project_import(handle: AppHandle) -> Result<Vec<String>, String> {
    let app = handle.state::<App>();
    let s = settings(&app)?;
    let song = open_song_path(&app)?;
    if !Layout::of(&song, &s).project {
        return Err("Only a project folder takes imported audio. Save as makes one.".into());
    }
    let h = handle.clone();
    let files = blocking(move || Ok(h.dialog().file().set_title("Import audio").add_filter("Audio", project::AUDIO_EXT).blocking_pick_files()))
        .await?;
    let Some(files) = files else { return Ok(vec![]) };
    let files: Vec<PathBuf> = files.into_iter().filter_map(|f| f.into_path().ok()).collect();
    let _change = app.ops.read().await;
    // the project may have been renamed while the picker was open
    if open_song_path(&app)? != song {
        return Err("The project changed. Import again.".into());
    }
    import_files(s, song, files).await
}

/// Audio files dropped on the window.
#[tauri::command]
pub async fn project_import_files(app: State<'_, App>, files: Vec<String>) -> Result<Vec<String>, String> {
    import_audio_in(&app, files.into_iter().map(PathBuf::from).collect()).await
}

/// Copy audio files into the open project and add them to the song, the page's drop and the agent's
/// `import_audio`. Returns the new sample names.
pub async fn import_audio_in(app: &App, files: Vec<PathBuf>) -> Result<Vec<String>, String> {
    let _change = app.ops.read().await;
    let s = settings(app)?;
    let song = open_song_path(app)?;
    import_files(s, song, files).await
}

/// Audio files dropped on the playlist: copy them into the project's samples folder and return
/// the `sample` lines that add them and their lengths; the playlist runs those lines in one batch
/// with its clips.
#[tauri::command]
pub async fn project_import_lines(app: State<'_, App>, files: Vec<String>) -> Result<Vec<project::Imported>, String> {
    let _change = app.ops.read().await;
    let s = settings(&app)?;
    let song = open_song_path(&app)?;
    let files: Vec<PathBuf> = files.into_iter().map(PathBuf::from).collect();
    blocking(move || project::import_audio_lines(&s, &song, &files)).await
}

async fn import_files(s: Settings, song: PathBuf, files: Vec<PathBuf>) -> Result<Vec<String>, String> {
    blocking(move || project::import_audio(&s, &song, &files)).await
}

/// Run commands on the open song as the user in a run of their own (Render and check: it must
/// not hold up hand edits). Returns what the command layer printed; a failed command is an error
/// with its error line.
async fn run_user(app: &App, commands: String) -> Result<String, String> {
    let s = settings(app)?;
    let song = open_song_path(app)?;
    let out = blocking(move || daw::run(&s, &song, "user", &commands)).await?;
    if out.ok {
        Ok(out.text)
    } else {
        Err(out.error_line())
    }
}

/// Hand edits: `lines` as one batch on the open song as the user, through the warm session the
/// agent's tools use too. Runs alongside other changes, never alongside Save version, Save as or
/// Rename.
pub async fn edit_lines(app: &App, lines: &[String]) -> Edit {
    let _change = app.ops.read().await;
    let Some(ss) = app.sessions.as_ref() else {
        return Edit::refused(app.problem.lock().unwrap().clone());
    };
    match open_song_path(app) {
        Ok(song) => ss.edit(&song, lines).await,
        Err(e) => Edit::refused(e),
    }
}

/// A song change from the window's own controls; a failed command is an error with its error line.
async fn change(app: &App, commands: String) -> Result<String, String> {
    let e = edit_lines(app, &[commands]).await;
    if e.ok {
        Ok(e.output.join("\n"))
    } else {
        Err(e.error_line())
    }
}

/// `invoke('edit', { lines })` -> `{ ok, output }`: the UI's hand edits (playlist, piano roll,
/// mixer, channel rack, browser, Undo and Redo). They show in the timeline and play from the
/// next bar the same way the agent's changes do: the editor sees the song file change.
#[tauri::command]
pub async fn edit(app: State<'_, App>, lines: Vec<String>) -> Result<Edit, String> {
    Ok(edit_lines(&app, &lines).await)
}

/// Counts a Render and check run while it lives.
struct Rendering<'a>(&'a AtomicUsize);

impl<'a> Rendering<'a> {
    fn start(n: &'a AtomicUsize) -> Self {
        n.fetch_add(1, Ordering::SeqCst);
        Rendering(n)
    }
}

impl Drop for Rendering<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Render and check: `render all`, then `measure all`. Returns the measure report. It doesn't take
/// the song changes' lock, so BPM, key and Save version still work while it runs.
#[tauri::command]
pub async fn project_render(app: State<'_, App>) -> Result<String, String> {
    let _r = Rendering::start(&app.renders);
    run_user(&app, "render all\nmeasure all".into()).await
}

/// The top bar's BPM and key, and Project settings: `song bpm= key= bars=`. An empty value clears
/// BPM or key.
#[tauri::command]
pub async fn song_set(app: State<'_, App>, bpm: Option<String>, key: Option<String>, bars: Option<String>) -> Result<(), String> {
    let mut parts = vec!["song".to_string()];
    if let Some(b) = bpm {
        let b = b.trim();
        // the command layer checks the range; this keeps the field to one number
        if !b.is_empty() && b.parse::<f64>().is_err() {
            return Err("BPM is a number.".into());
        }
        parts.push(format!("bpm={b}"));
    }
    if let Some(k) = key {
        let k = k.trim();
        parts.push(if k.is_empty() { "key=".into() } else { format!("key={}", daw::quote(k)) });
    }
    if let Some(n) = bars {
        let n = n.trim();
        if n.parse::<u32>().map(|v| v == 0).unwrap_or(true) {
            return Err("Length is a whole number of bars.".into());
        }
        parts.push(format!("bars={n}"));
    }
    if parts.len() == 1 {
        return Ok(());
    }
    change(&app, parts.join(" ")).await.map(|_| ())
}

#[tauri::command]
pub fn project_close(handle: AppHandle) {
    close_open(&handle);
}

/// Help > Agent command guide: docs/guide/index.md in the default app for .md files. The topic
/// files it names are beside it.
#[tauri::command]
pub fn open_guide(app: State<App>) -> Result<(), String> {
    let s = settings(&app)?;
    let f = s.code.join("docs").join("guide").join("index.md");
    if !f.is_file() {
        return Err(format!("No guide at {}.", f.display()));
    }
    explorer(&f)
}

/// Help > Demo song and the start screen's button: the name of the demo song the app ships
/// (`<install>\demo`), or null when there is none.
#[tauri::command]
pub fn demo_name(app: State<App>) -> Option<String> {
    let s = app.settings_now()?;
    project::demos(&s.code).into_iter().next().map(|(n, _)| n)
}

/// Open the demo song: a copy in the projects folder, so the bundled one is never changed.
#[tauri::command]
pub async fn demo_open(handle: AppHandle) -> Result<(), String> {
    let s = settings(&handle.state::<App>())?;
    let song = blocking(move || {
        let (_, demo) = project::demos(&s.code).into_iter().next().ok_or("No demo song.")?;
        project::copy_demo(&s, &demo, &s.projects)
    })
    .await?;
    open_path(&handle, &song)?;
    Ok(())
}

/// Help > Licences: the text of docs/licences.txt (shipped with the app, made by tools/licences.py).
#[tauri::command]
pub fn licences_text(app: State<App>) -> Result<String, String> {
    let s = settings(&app)?;
    let f = s.code.join("docs").join("licences.txt");
    std::fs::read_to_string(&f).map_err(|_| format!("No licences file at {}.", f.display()))
}

/// Help > Open log folder: the open song's commands.log folder, or the app's own folder (settings,
/// recent list, chats of loose songs) when no project is open.
#[tauri::command]
pub fn open_logs(app: State<App>) -> Result<(), String> {
    let dir = match (app.open.lock().unwrap().clone(), app.settings.as_ref()) {
        (Some(p), Some(s)) => Layout::of(&p, s).logs,
        _ => editor_core::settings::settings_file().parent().map(Path::to_path_buf).unwrap_or_default(),
    };
    let _ = std::fs::create_dir_all(&dir);
    explorer(&dir)
}

/// Windows 11 shows its snap layouts for Win+Z. The title bar is drawn by the page, so hovering
/// its maximize button asks for them this way. Only when this window is already the foreground
/// window, so the keys never land in another app.
#[tauri::command]
pub fn snap_layouts(win: tauri::WebviewWindow) {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_LWIN};
        use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        let Ok(h) = win.hwnd() else { return };
        if GetForegroundWindow() as usize != h.0 as usize {
            return;
        }
        let key = |vk: u16, up: bool| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { 0 }, time: 0, dwExtraInfo: 0 } },
        };
        let z = b'Z' as u16;
        let keys = [key(VK_LWIN, false), key(z, false), key(z, true), key(VK_LWIN, true)];
        SendInput(keys.len() as u32, keys.as_ptr(), std::mem::size_of::<INPUT>() as i32);
    }
    #[cfg(not(windows))]
    let _ = win;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn song_file_of_a_folder_a_song_file_and_other_files() {
        let d = std::env::temp_dir().join(format!("me_projects_{}", std::process::id()));
        let p = d.join("lofi_rain");
        std::fs::create_dir_all(&p).unwrap();
        let song = p.join("lofi_rain.song.toml");
        std::fs::write(&song, "[song]\nname = \"lofi_rain\"\nbars = 8\n").unwrap();
        std::fs::write(p.join("notes.txt"), "").unwrap();
        assert_eq!(song_file_of(&p).unwrap(), song);
        assert_eq!(song_file_of(&song).unwrap(), song);
        assert_eq!(song_file_of(&p.join("notes.txt")).unwrap_err(), "That isn't a song file.");
        assert!(song_file_of(&d).unwrap_err().contains("has no"));
        assert!(song_file_of(&p.join("gone.song.toml")).unwrap_err().contains("is gone"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_projects_chats_go_in_its_folder() {
        let root = Path::new("C:/chats");
        assert_eq!(crate::acp_chat::chats_folder(root, "loose_song"), root.join("loose_song"));
        crate::acp_chat::chats_in_project("my_project", Path::new("D:/Music editor/my_project"));
        assert_eq!(crate::acp_chat::chats_folder(root, "my_project"), Path::new("D:/Music editor/my_project").join("chats"));
        // after a rename the old name maps to the new folder too
        crate::acp_chat::chats_in_project("my_project", Path::new("D:/Music editor/renamed"));
        assert_eq!(crate::acp_chat::chats_folder(root, "my_project"), Path::new("D:/Music editor/renamed").join("chats"));
    }
}
