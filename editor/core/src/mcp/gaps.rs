//! The project and library tools: what the page does with its File menu, Versions list, Open backup,
//! plugin presets and sample folders, for the agent (docs/daw_commands.md, "Projects, versions and
//! library tools"). Each tool runs the code the page's handler runs (the `Host` methods, `project`,
//! `backups`, `versions`, `presets`, `midi`), under the rules the other tools keep:
//!
//! - A tool that changes something works only during an agent turn, never while a recording is
//!   going, and logs as `agent:<name>`. The listing tools (`plugin_presets`, `backups`, `versions`)
//!   only read.
//! - Restoring a version or opening a backup first saves the song as it is now as a version, and is
//!   one undo step. A song with no versions (a plain folder) is refused, because nothing would hold
//!   what it was.
//! - `save_as` and `rename_project` stay inside the projects folder and never overwrite a project.
//!   They refuse while the song plays (opening the copy would stop the user's playback) or a batch
//!   still runs.
//! - Imports take files from the open project's folder and the user's sample folders only. The
//!   page takes any audio or MIDI file the user picks or drops, but the agent has no file dialog:
//!   the user's pick is the permission, so the agent gets the folders the user has already named.
//!   The file type rule (audio extensions, `.mid`/`.midi`) is the page's.

use super::tools::{read_only, schema, song_edit};
use super::{Host, Scan, Status, Turn};
use crate::project::{self, Layout};
use crate::session::Sessions;
use crate::settings::Settings;
use rmcp::model::{JsonObject, Tool};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

pub const TOOLS: [&str; 11] = [
    "save_as",
    "rename_project",
    "import_audio",
    "rescan_samples",
    "plugin_presets",
    "plugin_favourite",
    "backups",
    "open_backup",
    "versions",
    "restore_version",
    "save_file",
];

/// How long `rescan_samples` waits for the scan before it returns and the scan goes on.
const SCAN_WAIT: Duration = Duration::from_secs(120);
/// The longest lists the tools return.
const LIST_MAX: usize = 100;

pub(super) fn tool_list() -> Vec<Tool> {
    let none = || schema(json!({"type": "object", "properties": {}, "additionalProperties": false}));
    vec![
        Tool::new(
            "save_as",
            "Saves the open project as a new project under a new name and opens the copy, like File > Save as. The copy goes in \
             the projects folder (or a folder inside it). Refuses a name that exists. The old project stays as it was.",
            schema(json!({
                "type": "object",
                "properties": {
                    "name": {"type": "string", "description": "New project name: letters, digits, _ and -"},
                    "folder": {"type": "string", "description": "A folder inside the projects folder (default: the projects folder)"}
                },
                "required": ["name"],
                "additionalProperties": false
            })),
        )
        .with_annotations(song_edit()),
        Tool::new(
            "rename_project",
            "Renames the open project (its folder, files and song name). Refuses a name that exists. Only a project folder in the \
             projects folder can be renamed; save_as makes one from a loose song.",
            schema(json!({
                "type": "object",
                "properties": {"name": {"type": "string", "description": "New name: letters, digits, _ and -"}},
                "required": ["name"],
                "additionalProperties": false
            })),
        )
        .with_annotations(song_edit()),
        Tool::new(
            "import_audio",
            "Copies audio files (wav, flac, aif, aiff, mp3, ogg) into the open project's samples folder and adds each as a sample. \
             The files must be in the project folder or one of the user's sample folders. Returns the sample names.",
            schema(json!({
                "type": "object",
                "properties": {"files": {"type": "array", "items": {"type": "string"}, "description": "Full paths, or paths inside the project folder"}},
                "required": ["files"],
                "additionalProperties": false
            })),
        )
        .with_annotations(song_edit()),
        Tool::new(
            "import_midi",
            "Adds the notes of a MIDI file (.mid, .midi) to a track that has an instrument, as one note clip from a bar. The file must \
             be in the project folder or one of the user's sample folders. One undo step.",
            schema(json!({
                "type": "object",
                "properties": {
                    "track": {"type": "string"},
                    "path": {"type": "string", "description": "Full path, or a path inside the project folder"},
                    "at_bar": {"type": "integer", "description": "Bar the file's first beat lands on (default 1)"}
                },
                "required": ["track", "path"],
                "additionalProperties": false
            })),
        )
        .with_annotations(song_edit()),
        Tool::new(
            "rescan_samples",
            "Scans the user's sample folders again after files were added, so find sees them. Waits for the scan to end (up to 2 minutes).",
            none(),
        )
        .with_annotations(song_edit()),
        Tool::new(
            "plugin_presets",
            "Lists the presets of the plugin on a track, with the ones the user starred. A built-in effect or instrument, or a plugin \
             without presets, has none.",
            schema(json!({
                "type": "object",
                "properties": {
                    "track": {"type": "string"},
                    "fx": {"type": "string", "description": "The effect's place in the chain from 1, or instrument (default)"}
                },
                "required": ["track"],
                "additionalProperties": false
            })),
        )
        .with_annotations(read_only()),
        Tool::new(
            "plugin_favourite",
            "Stars or unstars a preset of the plugin on a track, in the list the user sees. The star belongs to the plugin, not the song.",
            schema(json!({
                "type": "object",
                "properties": {
                    "track": {"type": "string"},
                    "fx": {"type": "string", "description": "The effect's place in the chain from 1, or instrument (default)"},
                    "name": {"type": "string", "description": "A preset name from plugin_presets"},
                    "on": {"type": "boolean", "description": "true stars (default), false removes the star"}
                },
                "required": ["track", "name"],
                "additionalProperties": false
            })),
        )
        .with_annotations(song_edit()),
        Tool::new("backups", "Lists the open song's backups, newest first.", none()).with_annotations(read_only()),
        Tool::new(
            "open_backup",
            "Makes a backup the song. First saves the song as it is now as a version, so you can go back with restore_version, and it \
             is one undo step. Name from backups.",
            schema(json!({
                "type": "object",
                "properties": {"name": {"type": "string", "description": "A backup name from backups"}},
                "required": ["name"],
                "additionalProperties": false
            })),
        )
        .with_annotations(song_edit()),
        Tool::new(
            "versions",
            "Lists the saved versions of the open song, newest first: hash, time and message.",
            schema(json!({
                "type": "object",
                "properties": {"limit": {"type": "integer", "description": "How many (default 20, most 100)"}},
                "additionalProperties": false
            })),
        )
        .with_annotations(read_only()),
        Tool::new(
            "restore_version",
            "Makes a saved version the song. First saves the song as it is now as a version, so nothing is lost; it is one undo step. \
             Hash from versions.",
            schema(json!({
                "type": "object",
                "properties": {"hash": {"type": "string", "description": "A version hash from versions"}},
                "required": ["hash"],
                "additionalProperties": false
            })),
        )
        .with_annotations(song_edit()),
        Tool::new(
            "save_file",
            "Saves a text file, such as a new genre file. Use this for every text file. It works only inside the projects, song and \
             sample folders, makes any missing folders, and replaces a file that's there. To change the song itself, use run.",
            schema(json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "Where the file goes: a full path, or a path from the open project's folder"},
                    "text": {"type": "string", "description": "What the file holds"}
                },
                "required": ["path", "text"],
                "additionalProperties": false
            })),
        )
        .with_annotations(song_edit()),
    ]
}

/// What a tool call needs from the server.
pub(super) struct Ctx<'a> {
    pub host: &'a Arc<dyn Host>,
    pub settings: &'a Settings,
    pub sessions: &'a Arc<Sessions>,
    pub turn: &'a Turn,
    /// `agent:<name>`.
    pub who: &'a str,
    pub ct: &'a CancellationToken,
}

impl Ctx<'_> {
    /// The settings as the file has them now.
    fn settings(&self) -> Settings {
        self.host.settings_now().unwrap_or_else(|| self.settings.clone())
    }

    /// The open song, else the refusal.
    fn song(&self) -> Result<(PathBuf, Status), String> {
        let st = self.host.status();
        match st.song_path.clone() {
            Some(p) => Ok((p, st)),
            None => Err("No song is open. Call open_song with a song name first.".into()),
        }
    }

    /// The rules of a tool that changes something: your turn, and no recording going.
    fn may_change(&self, tool: &str) -> Result<(), String> {
        if !self.turn.running() {
            return Err(format!("{tool} works only during your turn."));
        }
        if self.host.recording() {
            return Err("A recording is going. Nothing changes the project until it stops.".into());
        }
        Ok(())
    }

    /// The same, for a tool that opens another project (the user's playback would stop).
    fn may_switch(&self, tool: &str) -> Result<(PathBuf, Status), String> {
        let (song, st) = self.song()?;
        self.may_change(tool)?;
        if st.playing {
            return Err("The song is playing, so the project can't change under it. Playback is the user's; try again when it stops.".into());
        }
        Ok((song, st))
    }
}

fn arg<'a>(args: &'a JsonObject, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

/// Whether the real path of the second is inside the first (so `..` and links do not get out).
fn inside(root: &Path, p: &Path) -> bool {
    match (root.canonicalize(), p.canonicalize()) {
        (Ok(r), Ok(p)) => p.starts_with(r),
        _ => false,
    }
}

/// A file an import may read: it exists, has one of the extensions, and is in the open project's
/// folder or one of the user's sample folders. A relative path is inside the project folder.
pub(super) fn import_path(settings: &Settings, song: &Path, raw: &str, exts: &[&str]) -> Result<PathBuf, String> {
    let lay = Layout::of(song, settings);
    if !lay.project {
        return Err("Only a project folder takes imports. save_as makes one.".into());
    }
    let p = PathBuf::from(raw.trim());
    let p = if p.is_absolute() { p } else { lay.folder.join(p) };
    if !p.is_file() {
        return Err(format!("{} is not a file.", p.display()));
    }
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if !exts.contains(&ext.as_str()) {
        return Err(format!("{} is not a {} file.", p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(), exts.join(", ")));
    }
    let roots = std::iter::once(lay.folder.clone()).chain(settings.sample_folders.iter().cloned());
    if !roots.into_iter().any(|r| inside(&r, &p)) {
        return Err(format!(
            "{} is outside the project folder and the sample folders. Imports read only from those; ask the user to add the folder to the sample folders in Settings.",
            p.display()
        ));
    }
    p.canonicalize().map_err(|e| format!("{}: {e}", p.display()))
}

pub(super) const MIDI_EXT: &[&str] = &["mid", "midi"];

pub(super) async fn call(cx: Ctx<'_>, name: &str, args: &JsonObject) -> Result<String, String> {
    match name {
        "save_as" => save_as(&cx, args).await,
        "rename_project" => rename_project(&cx, args).await,
        "import_audio" => import_audio(&cx, args).await,
        "rescan_samples" => rescan_samples(&cx).await,
        "plugin_presets" => plugin_presets(&cx, args).await,
        "plugin_favourite" => plugin_favourite(&cx, args).await,
        "backups" => backups(&cx).await,
        "open_backup" => open_backup(&cx, args).await,
        "versions" => versions(&cx, args).await,
        "restore_version" => restore_version(&cx, args).await,
        "save_file" => save_file(&cx, args).await,
        _ => Err(format!("no tool {name}")),
    }
}

async fn save_file(cx: &Ctx<'_>, args: &JsonObject) -> Result<String, String> {
    cx.may_change("save_file")?;
    let raw = arg(args, "path").ok_or("save_file takes path: where the file goes")?.to_string();
    let text = args.get("text").and_then(Value::as_str).ok_or("save_file takes text: what the file holds")?.to_string();
    let s = cx.settings();
    let base = match cx.host.status().song_path {
        Some(song) => Layout::of(&song, &s).folder,
        None => s.projects.clone(),
    };
    let saved = blocking(move || crate::agent_files::save_text(&crate::agent_files::roots(&s), &base, &raw, &text)).await?;
    Ok(format!("Saved {}.", saved.display()))
}

async fn save_as(cx: &Ctx<'_>, args: &JsonObject) -> Result<String, String> {
    let (_, _) = cx.may_switch("save_as")?;
    let name = arg(args, "name").ok_or("save_as takes name: the new project's name")?.to_string();
    project::check_name(&name)?;
    let s = cx.settings();
    let root = s.projects.clone();
    let parent = match arg(args, "folder") {
        None => root.clone(),
        Some(f) => {
            let f = PathBuf::from(f);
            if f.is_absolute() { f } else { root.join(f) }
        }
    };
    if !root.exists() {
        std::fs::create_dir_all(&root).map_err(|e| format!("{}: {e}", root.display()))?;
    }
    if !parent.is_dir() {
        return Err(format!("{} is not a folder.", parent.display()));
    }
    if !inside(&root, &parent) {
        return Err(format!("save_as keeps projects in the projects folder, {}. {} is outside it.", root.display(), parent.display()));
    }
    if parent.join(&name).exists() {
        return Err(format!("{name} already exists in {}. Pick another name.", parent.display()));
    }
    let host = cx.host.clone();
    let (n2, p2) = (name.clone(), parent.clone());
    blocking(move || host.save_as(&n2, &p2)).await?;
    Ok(format!("Saved as {name} in {}. The copy is open now; the old project is as it was.", parent.display()))
}

async fn rename_project(cx: &Ctx<'_>, args: &JsonObject) -> Result<String, String> {
    let (song, _) = cx.may_switch("rename_project")?;
    let name = arg(args, "name").ok_or("rename_project takes name: the new name")?.to_string();
    project::check_name(&name)?;
    let s = cx.settings();
    let lay = Layout::of(&song, &s);
    if !lay.project {
        return Err("Only a project folder can be renamed. save_as makes one.".into());
    }
    if !lay.folder.parent().is_some_and(|p| inside(&s.projects, p)) {
        return Err(format!("rename_project works inside the projects folder, {}. This project is outside it.", s.projects.display()));
    }
    if name == lay.name {
        return Ok(format!("The project is already named {name}."));
    }
    let new_folder = lay.folder.with_file_name(&name);
    if new_folder.exists() {
        return Err(format!("{name} already exists. Pick another name."));
    }
    let host = cx.host.clone();
    let n2 = name.clone();
    blocking(move || host.rename(&n2)).await?;
    Ok(format!("Renamed {} to {name}. The project is open again under the new name.", lay.name))
}

async fn import_audio(cx: &Ctx<'_>, args: &JsonObject) -> Result<String, String> {
    let (song, _) = cx.song()?;
    cx.may_change("import_audio")?;
    let raw: Vec<&str> = args.get("files").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    if raw.is_empty() {
        return Err("import_audio takes files: a list of audio file paths".into());
    }
    if raw.len() > LIST_MAX {
        return Err(format!("Import at most {LIST_MAX} files at a time."));
    }
    let s = cx.settings();
    let mut files = vec![];
    for r in raw {
        files.push(import_path(&s, &song, r, project::AUDIO_EXT)?);
    }
    let host = cx.host.clone();
    let names = blocking(move || host.import_audio(files)).await?;
    Ok(format!("Added {} sample{}: {}. Place them with clip.", names.len(), if names.len() == 1 { "" } else { "s" }, names.join(", ")))
}

async fn rescan_samples(cx: &Ctx<'_>) -> Result<String, String> {
    cx.may_change("rescan_samples")?;
    if cx.host.samples_scan() != Scan::Running {
        match cx.host.samples_rescan() {
            Ok(()) => {}
            Err(e) if cx.host.samples_scan() == Scan::Running => {
                let _ = e; // started by someone else a moment ago: follow it
            }
            Err(e) => return Err(e),
        }
    }
    let end = Instant::now() + SCAN_WAIT;
    loop {
        match cx.host.samples_scan() {
            Scan::Done { ok: true, .. } => return Ok("Scanned the sample folders. find sees the new files.".into()),
            Scan::Done { ok: false, error } => return Err(format!("The scan failed: {error}")),
            Scan::Idle => return Err("The scan did not start.".into()),
            Scan::Running => {}
        }
        if Instant::now() >= end {
            return Ok("The scan is still running. Call rescan_samples again to wait for it.".into());
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(100)) => {}
            _ = cx.ct.cancelled() => return Err("Stopped. The scan goes on.".into()),
        }
    }
}

fn fx_of(args: &JsonObject) -> String {
    arg(args, "fx").unwrap_or(music_model::song::INSTRUMENT_FX).to_string()
}

/// The open song and its plugin's preset list: `(names, favourites)`.
async fn presets_of(cx: &Ctx<'_>, track: &str, fx: &str) -> Result<(PathBuf, Vec<String>, Vec<String>), String> {
    let (song, _) = cx.song()?;
    let (host, path, track, fx) = (cx.host.clone(), song.clone(), track.to_string(), fx.to_string());
    let (names, stars) = blocking(move || {
        let s = music_model::song::Song::load(&path)?;
        crate::presets::plugin_key(&s, &track, &fx)?;
        let v = crate::presets::preset_list(&s, &track, &fx, host.plugins().as_mut(), &host.settings_file());
        let list = |k: &str| -> Vec<String> { v[k].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default() };
        Ok((list("names"), list("favourites")))
    })
    .await?;
    Ok((song, names, stars))
}

async fn plugin_presets(cx: &Ctx<'_>, args: &JsonObject) -> Result<String, String> {
    let track = arg(args, "track").ok_or("plugin_presets takes track")?;
    let (_, names, stars) = presets_of(cx, track, &fx_of(args)).await?;
    if names.is_empty() {
        return Ok("No presets: the plugin reports none.".into());
    }
    let mut out = vec![format!("{} presets, {} starred:", names.len(), stars.len())];
    for n in names.iter().take(300) {
        out.push(if stars.contains(n) { format!("{n} (starred)") } else { n.clone() });
    }
    if names.len() > 300 {
        out.push(format!("... and {} more", names.len() - 300));
    }
    Ok(out.join("\n"))
}

async fn plugin_favourite(cx: &Ctx<'_>, args: &JsonObject) -> Result<String, String> {
    let (song, _) = cx.song()?;
    cx.may_change("plugin_favourite")?;
    let track = arg(args, "track").ok_or("plugin_favourite takes track")?.to_string();
    let name = arg(args, "name").ok_or("plugin_favourite takes name: a preset from plugin_presets")?.to_string();
    let on = args.get("on").and_then(Value::as_bool).unwrap_or(true);
    let fx = fx_of(args);
    let (_, names, _) = presets_of(cx, &track, &fx).await?;
    if !names.contains(&name) {
        return Err(format!("{name} is not a preset of that plugin. plugin_presets lists them."));
    }
    let (host, code) = (cx.host.clone(), cx.settings.code.clone());
    let stars = blocking(move || {
        let s = music_model::song::Song::load(&song)?;
        crate::presets::set_favourite(&s, &track, &fx, &name, on, &host.settings_file(), &code).map(|v| (v, name))
    })
    .await?;
    Ok(format!("{} {}. Starred for this plugin: {}.", stars.1, if on { "starred" } else { "unstarred" }, if stars.0.is_empty() { "none".into() } else { stars.0.join(", ") }))
}

async fn backups(cx: &Ctx<'_>) -> Result<String, String> {
    let (song, _) = cx.song()?;
    let list = blocking(move || Ok(crate::backups::list(&song))).await?;
    if list.is_empty() {
        return Ok("No backups yet. The editor keeps one each time a version is saved.".into());
    }
    let mut out: Vec<String> = list.iter().take(LIST_MAX).map(|b| format!("{}  {}  {} bytes", b.name, b.time, b.bytes)).collect();
    out.insert(0, format!("{} backups, newest first:", list.len()));
    Ok(out.join("\n"))
}

async fn open_backup(cx: &Ctx<'_>, args: &JsonObject) -> Result<String, String> {
    let (_, _) = cx.song()?;
    cx.may_change("open_backup")?;
    let name = arg(args, "name").ok_or("open_backup takes name: a backup from backups")?.to_string();
    let (host, sessions, who) = (cx.host.clone(), cx.sessions.clone(), cx.who.to_string());
    let n2 = name.clone();
    let (before, changed) = blocking(move || host.open_backup(&sessions, &n2, &who)).await?;
    if !changed {
        return Ok(format!("The backup {name} is the song as it is. Nothing changed."));
    }
    Ok(format!(
        "Opened the backup {name}. {} Undo takes it back in one step.",
        saved_before(&before)
    ))
}

fn saved_before(before: &Option<String>) -> String {
    match before {
        Some(h) => format!("The song as it was is saved as version {h}; restore_version {h} goes back to it."),
        None => "The song as it was matched the last version, so that version holds it (versions lists it).".into(),
    }
}

async fn versions(cx: &Ctx<'_>, args: &JsonObject) -> Result<String, String> {
    let (song, _) = cx.song()?;
    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(20).clamp(1, LIST_MAX as u64) as usize;
    let list = blocking(move || crate::versions::list(&song)).await?;
    if list.is_empty() {
        return Ok("No versions yet.".into());
    }
    let mut out: Vec<String> = list.iter().take(limit).map(|v| format!("{}  {}  {} ({})", v.hash, v.when, v.message, v.who)).collect();
    out.insert(0, format!("{} versions, newest first{}:", list.len(), if list.len() > limit { format!(", the newest {limit} shown") } else { String::new() }));
    Ok(out.join("\n"))
}

async fn restore_version(cx: &Ctx<'_>, args: &JsonObject) -> Result<String, String> {
    let (_, _) = cx.song()?;
    cx.may_change("restore_version")?;
    let hash = arg(args, "hash").ok_or("restore_version takes hash: a version from versions")?.to_string();
    let (host, sessions, who) = (cx.host.clone(), cx.sessions.clone(), cx.who.to_string());
    let h2 = hash.clone();
    let r = blocking(move || host.restore_version(&sessions, &h2, &who)).await?;
    if !r.changed {
        return Ok(format!("The version {hash} is the song as it is. Nothing changed."));
    }
    Ok(format!("Restored the version {hash}. {} Undo takes it back in one step.", saved_before(&r.before)))
}
