//! Projects on disk (docs/app_shell.md, part 2): one folder per project with the song, its notes
//! and options files, `samples\`, `renders\`, `.history\` and `commands.log`. The player's output
//! files go in `%LOCALAPPDATA%\music-editor\cache\<project>`. The same rules are in
//! tools/music/daw/layout.py.
//!
//! Versions are Git commits made with libgit2 (the `git2` crate), so buyers need no Git. A commit
//! holds only one project's song, notes and options files. A project that isn't inside a Git
//! repository has no versions.

use crate::daw;
use crate::live::{lock_owner, pid_alive, ReadLock};
use crate::settings::Settings;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

pub const SONG_EXT: &str = ".song.toml";
/// Bars of a new project's ruler (part 4).
pub const NEW_BARS: u32 = 64;
/// Lines the projects folder's .gitignore holds, so `git status` shows only song files.
pub const GITIGNORE: &[&str] = &["*/renders/", "*/samples/words/", "*/.history/", "*/chats/", "*/commands.log", "*/changes.jsonl", "*.song.toml.lock", "*.tmp"];

pub fn name_of(song: &Path) -> String {
    let n = song.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    n.strip_suffix(SONG_EXT).or_else(|| n.strip_suffix(".toml")).unwrap_or(&n).to_string()
}

/// A song file in a folder of its own name is a project.
pub fn is_project(song: &Path) -> bool {
    let n = song.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    n.ends_with(SONG_EXT) && song.parent().and_then(|p| p.file_name()).map(|f| f.to_string_lossy() == name_of(song)).unwrap_or(false)
}

/// The project's folder name in the cache folder: `<name>-<8 hex digits>`, the digits a hash of the
/// project folder's full path. So two projects of the same name in different folders, and the
/// cache's own folders (`peaks`), never share a folder. tools/music/daw/layout.py makes the same
/// name: the path is made absolute, `\\?\` is dropped, `/` becomes `\`, trailing `\` go, ASCII
/// letters are lowercased, and the UTF-8 bytes are hashed with 32-bit FNV-1a.
pub fn cache_name(name: &str, folder: &Path) -> String {
    let abs = std::path::absolute(folder).unwrap_or_else(|_| folder.to_path_buf());
    let full = abs.to_string_lossy();
    let s: &str = &full;
    let s = s.strip_prefix(r"\\?\").unwrap_or(s).replace('/', "\\");
    let s = s.trim_end_matches('\\').to_ascii_lowercase();
    let mut h: u32 = 0x811c_9dc5;
    for b in s.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    format!("{name}-{h:08x}")
}

/// Keeps `text` as the song's first message when the song has no clips yet: a turn that starts
/// on an empty song is the one that says what the song is to be, and `done` holds the song
/// against it (`music_model::quality::Brief`).
pub fn keep_first_message(settings: &Settings, song: &Path, text: &str) {
    if music_model::song::Song::load(song).is_ok_and(|s| s.clips.is_empty()) {
        let _ = music_model::quality::Brief::store(&Layout::of(song, settings).logs, text);
    }
}

/// Where a song's files go.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub song: PathBuf,
    pub name: String,
    /// The folder that holds the song file (the project folder for a project).
    pub folder: PathBuf,
    pub project: bool,
    pub history: PathBuf,
    /// commands.log and changes.jsonl.
    pub logs: PathBuf,
    pub renders: PathBuf,
    /// The player's output files.
    pub outputs: PathBuf,
    pub samples: Option<PathBuf>,
}

impl Layout {
    pub fn of(song: &Path, settings: &Settings) -> Layout {
        Layout::with(song, &settings.reports, &crate::settings::cache_folder())
    }

    pub fn with(song: &Path, reports: &Path, cache: &Path) -> Layout {
        let name = name_of(song);
        let folder = song.parent().map(Path::to_path_buf).unwrap_or_default();
        if is_project(song) {
            Layout {
                song: song.to_path_buf(),
                history: folder.join(".history"),
                logs: folder.clone(),
                renders: folder.join("renders"),
                outputs: cache.join(cache_name(&name, &folder)),
                samples: Some(folder.join("samples")),
                project: true,
                folder,
                name,
            }
        } else {
            let rep = reports.join(&name);
            Layout {
                song: song.to_path_buf(),
                history: folder.join(".history").join(&name),
                logs: rep.clone(),
                renders: rep.clone(),
                outputs: rep.join("outputs"),
                samples: None,
                project: false,
                folder,
                name,
            }
        }
    }

    /// The song's own files: what a version holds.
    pub fn song_files(&self) -> Vec<PathBuf> {
        ["song", "notes", "options"].iter().map(|k| self.folder.join(format!("{}.{k}.toml", self.name))).collect()
    }

    /// The folder of the song's plugin sounds, `<name>.plugins` beside the song: the saved state
    /// of each hosted plugin. Without it a plugin track plays nothing.
    pub fn plugins(&self) -> PathBuf {
        music_model::song::plugins_dir(&self.song)
    }
}

/// The files in `dir` and its folders; none when it doesn't exist.
fn files_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    let mut out = vec![];
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(files_in(&p));
        } else {
            out.push(p);
        }
    }
    out.sort();
    out
}

/// The projects in a projects folder: (name, song file), sorted by name.
pub fn projects_in(folder: &Path) -> Vec<(String, PathBuf)> {
    let Ok(rd) = std::fs::read_dir(folder) else { return vec![] };
    let mut out: Vec<(String, PathBuf)> = rd
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            let song = e.path().join(format!("{n}{SONG_EXT}"));
            song.is_file().then_some((n, song))
        })
        .collect();
    out.sort();
    out
}

/// A project name is the folder and file name, and the song's name (song.py: letters, digits,
/// `_` and `-`).
pub fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("Type a name.".into());
    }
    if name.len() > 64 {
        return Err("Use 64 characters or fewer.".into());
    }
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Err("Use letters, digits, _ and - only.".into());
    }
    let base = name.to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&base.as_str())
        || ((base.starts_with("COM") || base.starts_with("LPT")) && base.len() == 4 && base.as_bytes()[3].is_ascii_digit());
    if reserved {
        return Err("Windows keeps that name. Pick another.".into());
    }
    Ok(())
}

/// The first `untitled_<n>` with no folder in `parent`.
pub fn next_untitled(parent: &Path) -> String {
    (1..).map(|n| format!("untitled_{n}")).find(|n| !parent.join(n).exists()).unwrap()
}

/// Make the project folder and its empty song through the command layer. In a Git repository the
/// empty song is the first version. Returns the song file.
pub fn create(settings: &Settings, parent: &Path, name: &str, template: Option<&str>) -> Result<PathBuf, String> {
    check_name(name)?;
    let folder = parent.join(name);
    if folder.exists() {
        return Err(format!("{name} already exists."));
    }
    std::fs::create_dir_all(folder.join("samples")).map_err(|e| format!("{}: {e}", folder.display()))?;
    std::fs::create_dir_all(folder.join("renders")).map_err(|e| format!("{}: {e}", folder.display()))?;
    let song = folder.join(format!("{name}{SONG_EXT}"));
    let command = match template {
        Some(t) => format!("template new {}", daw::quote(t)),
        None => format!("new bars={NEW_BARS}"),
    };
    let out = daw::run(settings, &song, "user", &command);
    match out {
        Ok(o) if o.ok && song.is_file() => {}
        Ok(o) => {
            let _ = std::fs::remove_dir_all(&folder);
            return Err(o.error_line());
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&folder);
            return Err(e);
        }
    }
    if let Some(repo) = repo_for(&folder) {
        let mut files = Layout::of(&song, settings).song_files();
        files.extend(ensure_gitignore(&repo, parent));
        commit_paths(&repo, &files, "New project")?;
    }
    Ok(song)
}

// ------------------------------------------------------------------ Git

/// The repository that holds `folder`, if any.
pub fn repo_for(folder: &Path) -> Option<git2::Repository> {
    let repo = git2::Repository::discover(folder).ok()?;
    if repo.is_bare() {
        return None;
    }
    Some(repo)
}

/// Whether a song has versions: it is inside a Git repository.
pub fn has_versions(song: &Path) -> bool {
    song.parent().and_then(repo_for).is_some()
}

/// Make `folder` a Git repository with the projects .gitignore (onboarding, part 7).
pub fn init_repo(folder: &Path) -> Result<(), String> {
    std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let repo = git2::Repository::init(folder).map_err(|e| e.message().to_string())?;
    ensure_gitignore(&repo, folder);
    Ok(())
}

/// Add the projects lines to the .gitignore of a repository whose top folder is the projects
/// folder, and return that file so the next version holds it. Other repositories are left as they
/// are.
fn ensure_gitignore(repo: &git2::Repository, projects: &Path) -> Option<PathBuf> {
    let top = repo.workdir()?;
    let same = |a: &Path, b: &Path| a.canonicalize().ok().is_some_and(|x| b.canonicalize().ok().is_some_and(|y| x == y));
    if !same(top, projects) {
        return None;
    }
    let f = top.join(".gitignore");
    let have = std::fs::read_to_string(&f).unwrap_or_default();
    let missing: Vec<&str> = GITIGNORE.iter().copied().filter(|l| !have.lines().any(|h| h.trim() == *l)).collect();
    if missing.is_empty() {
        return Some(f);
    }
    let mut text = have.clone();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    for l in missing {
        text.push_str(l);
        text.push('\n');
    }
    std::fs::write(&f, text).ok().map(|_| f)
}

pub(crate) fn rel_path(repo: &git2::Repository, p: &Path) -> Result<String, String> {
    let top = repo.workdir().ok_or("The repository has no working folder.")?;
    // Compare plain, canonical paths: no \\?\ prefix, any case (Windows paths ignore case).
    let plain = |p: &Path| -> String {
        let c = p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        let s = c.to_string_lossy().replace('\\', "/");
        s.strip_prefix("//?/").map(str::to_string).unwrap_or(s).trim_end_matches('/').to_string()
    };
    let top = plain(top);
    // the file may be gone (a rename): resolve its folder
    let dir = plain(p.parent().ok_or("No folder")?);
    let file = p.file_name().ok_or("No file name")?.to_string_lossy().to_string();
    let inside = dir.len() >= top.len() && dir[..top.len()].eq_ignore_ascii_case(&top) && (dir.len() == top.len() || dir.as_bytes()[top.len()] == b'/');
    if !inside {
        return Err(format!("{} is not inside {top}", p.display()));
    }
    let sub = dir[top.len()..].trim_start_matches('/');
    Ok(if sub.is_empty() { file } else { format!("{sub}/{file}") })
}

/// Commit `files` (they may be missing: then they leave the version) with `message`. Only these
/// files go in the commit; other changed or staged files stay as they are. Returns the short hash,
/// or None when the files match the last version.
pub fn commit_paths(repo: &git2::Repository, files: &[PathBuf], message: &str) -> Result<Option<String>, String> {
    let err = |e: git2::Error| e.message().to_string();
    let mut index = repo.index().map_err(err)?;
    let head = repo.head().ok().and_then(|h| h.peel_to_commit().ok());
    let base = match &head {
        Some(c) => c.tree().map_err(err)?,
        None => {
            let id = repo.treebuilder(None).and_then(|b| b.write()).map_err(err)?;
            repo.find_tree(id).map_err(err)?
        }
    };
    let mut update = git2::build::TreeUpdateBuilder::new();
    let mut any = false;
    for f in files {
        let rel = rel_path(repo, f)?;
        if f.is_file() {
            index.add_path(Path::new(&rel)).map_err(err)?;
            let entry = index.get_path(Path::new(&rel), 0).ok_or("The file did not reach the index.")?;
            update.upsert(rel.as_str(), entry.id, git2::FileMode::Blob);
            any = true;
        } else if base.get_path(Path::new(&rel)).is_ok() || index.get_path(Path::new(&rel), 0).is_some() {
            let _ = index.remove_path(Path::new(&rel));
            update.remove(rel.as_str());
            any = true;
        }
    }
    if !any {
        return Ok(None);
    }
    index.write().map_err(err)?;
    let tree_id = update.create_updated(repo, &base).map_err(err)?;
    if tree_id == base.id() && head.is_some() {
        return Ok(None);
    }
    let tree = repo.find_tree(tree_id).map_err(err)?;
    let sig = repo.signature().or_else(|_| git2::Signature::now("Music editor", "music-editor@localhost")).map_err(err)?;
    let parents: Vec<&git2::Commit> = head.iter().collect();
    let id = repo.commit(Some("HEAD"), &sig, &sig, message, &tree, &parents).map_err(err)?;
    Ok(Some(id.to_string()[..7].to_string()))
}

/// Save version: commit the song's own files. Ok(None) when nothing changed since the last
/// version; Err when the song has no repository.
pub fn save_version(settings: &Settings, song: &Path, message: &str) -> Result<Option<String>, String> {
    let lay = Layout::of(song, settings);
    let repo = repo_for(&lay.folder).ok_or("This project has no versions.")?;
    commit_paths(&repo, &lay.song_files(), message)
}

// ------------------------------------------------------------------ the song lock

/// Wait for the song lock (a command may be running), then hold it. A lock whose process ended is
/// taken over.
pub fn wait_lock(song: &Path, timeout: Duration) -> Result<ReadLock, String> {
    let t0 = Instant::now();
    loop {
        if let Some(l) = ReadLock::try_take(song) {
            return Ok(l);
        }
        if let Some(pid) = lock_owner(song) {
            if !pid_alive(pid) {
                let _ = std::fs::remove_file(format!("{}.lock", song.display()));
                continue;
            }
        }
        if t0.elapsed() > timeout {
            return Err("A command is still running on this song. Try again when it ends.".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

// ------------------------------------------------------------------ rename, save as, import

fn rename_song_name(settings: &Settings, song: &Path, name: &str) -> Result<(), String> {
    let out = daw::run(settings, song, "user", &format!("song name={name}"))?;
    if out.ok {
        Ok(())
    } else {
        Err(out.error_line())
    }
}

/// Rename a project: its folder, its song, notes and options files, its plugin sounds and the song's name. Waits
/// for the song lock so no command runs during the rename. Returns the new song file.
pub fn rename(settings: &Settings, song: &Path, new_name: &str) -> Result<PathBuf, String> {
    check_name(new_name)?;
    let lay = Layout::of(song, settings);
    if !lay.project {
        return Err("Only a project folder can be renamed. Save as makes one.".into());
    }
    if new_name == lay.name {
        return Ok(song.to_path_buf());
    }
    let parent = lay.folder.parent().ok_or("No parent folder")?.to_path_buf();
    let new_folder = parent.join(new_name);
    if new_folder.exists() && !same_file(&new_folder, &lay.folder) {
        return Err(format!("{new_name} already exists."));
    }
    let old_plugin_files = files_in(&lay.plugins());
    let new_song = {
        let _lock = wait_lock(song, Duration::from_secs(30))?;
        for (old, new) in lay.song_files().iter().zip(Layout::with(&new_folder.join(format!("{new_name}{SONG_EXT}")), &settings.reports, &crate::settings::cache_folder()).song_files()) {
            if old.exists() {
                let target = lay.folder.join(new.file_name().unwrap());
                std::fs::rename(old, &target).map_err(|e| format!("{}: {e}", old.display()))?;
            }
        }
        // the plugin sounds' folder is named after the song too
        let plugins = lay.plugins();
        let moved_plugins = lay.folder.join(format!("{new_name}.plugins"));
        if plugins.is_dir() {
            std::fs::rename(&plugins, &moved_plugins).map_err(|e| format!("{}: {e}", plugins.display()))?;
        }
        // the lock file moves with the song name: drop it under its old name first
        drop(_lock);
        std::fs::rename(&lay.folder, &new_folder).map_err(|e| {
            // put the files back so the project still opens
            for (old, new) in lay.song_files().iter().zip(["song", "notes", "options"]) {
                let moved = lay.folder.join(format!("{new_name}.{new}.toml"));
                if moved.exists() {
                    let _ = std::fs::rename(&moved, old);
                }
            }
            if moved_plugins.is_dir() {
                let _ = std::fs::rename(&moved_plugins, &plugins);
            }
            format!("{}: {e}", lay.folder.display())
        })?;
        new_folder.join(format!("{new_name}{SONG_EXT}"))
    };
    rename_song_name(settings, &new_song, new_name)?;
    let old_cache = lay.outputs.clone();
    if old_cache.exists() {
        let new_cache = Layout::of(&new_song, settings).outputs;
        let _ = std::fs::remove_dir_all(&new_cache);
        // the folder's mark names the song file, which just moved
        if std::fs::rename(&old_cache, &new_cache).is_ok() {
            music_model::song_cache::mark(&new_cache, &new_song);
        }
    }
    if let Some(repo) = repo_for(&new_folder) {
        let new_lay = Layout::of(&new_song, settings);
        let mut files = lay.song_files();
        files.extend(old_plugin_files);
        files.extend(new_lay.song_files());
        files.extend(files_in(&new_lay.plugins()));
        commit_paths(&repo, &files, &format!("Renamed from {}", lay.name))?;
    }
    Ok(new_song)
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    for e in std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))?.flatten() {
        let p = e.path();
        let t = to.join(e.file_name());
        if p.is_dir() {
            copy_dir(&p, &t)?;
        } else {
            std::fs::copy(&p, &t).map_err(|e| format!("{}: {e}", p.display()))?;
        }
    }
    Ok(())
}

/// Save as: copy the project (song, notes, options, plugin sounds and samples; not its renders, undo steps, logs
/// or chats) to `parent\new_name`, with the new name. A flat song becomes a project this way. In
/// a Git repository the copy's first version is `Copied from <old name>`. Returns the copy's song.
pub fn save_as(settings: &Settings, song: &Path, parent: &Path, new_name: &str) -> Result<PathBuf, String> {
    check_name(new_name)?;
    if parent.join(new_name).exists() {
        return Err(format!("{new_name} already exists."));
    }
    let _lock = wait_lock(song, Duration::from_secs(30))?;
    copy_project(settings, song, parent, new_name)
}

/// Write a fresh copy's name into its song file. The name is part of making the copy, not an
/// edit: going through the command layer would log it as a change by the user (an agent that
/// called save_as was told of a hand edit) and leave an undo step that renames the copy back.
fn name_the_copy(song: &Path, name: &str) -> Result<(), String> {
    let mut s = music_model::song::Song::load(song)?;
    s.set_song(Some(name.to_string()), None, None, None, None)?;
    s.save(song)
}

/// Copy `song`'s project to `parent\new_name` and give it the new name (save as and the demo
/// song). `song` is only read.
fn copy_project(settings: &Settings, song: &Path, parent: &Path, new_name: &str) -> Result<PathBuf, String> {
    let lay = Layout::of(song, settings);
    let folder = parent.join(new_name);
    let new_song = folder.join(format!("{new_name}{SONG_EXT}"));
    // working files a removed project of this name and place left are not the copy's
    let _ = std::fs::remove_dir_all(Layout::of(&new_song, settings).outputs);
    let result = (|| {
        std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        for (old, new) in lay.song_files().iter().zip(Layout::of(&new_song, settings).song_files()) {
            if old.exists() {
                std::fs::copy(old, &new).map_err(|e| format!("{}: {e}", old.display()))?;
            }
        }
        if let Some(s) = &lay.samples {
            if s.is_dir() {
                copy_dir(s, &folder.join("samples"))?;
            }
        }
        let plugins = lay.plugins();
        if plugins.is_dir() {
            copy_dir(&plugins, &Layout::of(&new_song, settings).plugins())?;
        }
        let _ = std::fs::create_dir_all(folder.join("samples"));
        let _ = std::fs::create_dir_all(folder.join("renders"));
        Ok::<(), String>(())
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&folder);
        return Err(e);
    }
    if new_name != lay.name {
        if let Err(e) = name_the_copy(&new_song, new_name) {
            let _ = std::fs::remove_dir_all(&folder);
            return Err(e);
        }
    }
    if let Some(repo) = repo_for(&folder) {
        let new_lay = Layout::of(&new_song, settings);
        let mut files = new_lay.song_files();
        files.extend(files_in(&new_lay.plugins()));
        files.extend(ensure_gitignore(&repo, parent));
        commit_paths(&repo, &files, &format!("Copied from {}", lay.name))?;
    }
    Ok(new_song)
}

// ------------------------------------------------------------------ demo songs

/// The demo songs the app ships: `<code>\demo\<name>\<name>.song.toml`, by name. The installer
/// bundles the `demo` folder; with no demo there, Help > Demo song stays greyed out.
pub fn demos(code: &Path) -> Vec<(String, PathBuf)> {
    let Ok(rd) = std::fs::read_dir(code.join("demo")) else { return vec![] };
    let mut out: Vec<(String, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let song = e.path().join(format!("{name}{SONG_EXT}"));
            song.is_file().then_some((name, song))
        })
        .collect();
    out.sort();
    out
}

/// Help > Demo song: a copy of the bundled demo in `parent` (named as the demo, or `<name>_2`,
/// `<name>_3`, ... when that is taken), so the bundled files are never changed. Returns the
/// copy's song file.
pub fn copy_demo(settings: &Settings, demo_song: &Path, parent: &Path) -> Result<PathBuf, String> {
    let name = Layout::of(demo_song, settings).name;
    let free = std::iter::once(name.clone())
        .chain((2..).map(|n| format!("{name}_{n}")))
        .find(|n| !parent.join(n).exists())
        .unwrap();
    std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    copy_project(settings, demo_song, parent, &free)
}

/// A sample name from a file name: `Scream 02.wav` -> `scream_02`.
pub fn sample_name(file: &Path) -> String {
    let stem = file.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mut n: String = stem.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    while n.contains("__") {
        n = n.replace("__", "_");
    }
    let n = n.trim_matches('_').to_string();
    if n.is_empty() {
        "sample".into()
    } else {
        n
    }
}

pub const AUDIO_EXT: &[&str] = &["wav", "flac", "aif", "aiff", "mp3", "ogg"];

/// Import audio: copy the files into the project's samples folder and add each as a song sample
/// (`sample <name> samples/<file>`), so the song still plays if the original moves. Returns the
/// sample names.
pub fn import_audio(settings: &Settings, song: &Path, files: &[PathBuf]) -> Result<Vec<String>, String> {
    let list = import_audio_lines(settings, song, files)?;
    if list.is_empty() {
        return Ok(vec![]);
    }
    let lines: Vec<String> = list.iter().map(|x| x.line.clone()).collect();
    let out = daw::run(settings, song, "user", &lines.join("\n"))?;
    if !out.ok {
        return Err(out.error_line());
    }
    Ok(list.into_iter().map(|x| x.name).collect())
}

/// One imported file: the sample name, the `sample` line that adds it and its length.
#[derive(Clone, Debug, Serialize)]
pub struct Imported {
    pub name: String,
    pub line: String,
    pub seconds: f64,
}

/// The first half of an import: copy the files into the project's samples folder and give the
/// `sample` lines that add them, without running them (a drop on the playlist runs them in the
/// same batch as its clips, so the whole drop is one undo step).
pub fn import_audio_lines(settings: &Settings, song: &Path, files: &[PathBuf]) -> Result<Vec<Imported>, String> {
    let lay = Layout::of(song, settings);
    let dir = lay.samples.clone().ok_or("Only a project folder takes imported audio. Save as makes one.")?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let have: Vec<String> = crate::song::Song::load(song).map(|s| s.clips.iter().map(|c| c.sample.clone()).collect()).unwrap_or_default();
    let text = std::fs::read_to_string(song).unwrap_or_default();
    let taken = |n: &str| have.iter().any(|h| h == n) || text.contains(&format!("[samples.{n}]"));
    let mut lines = vec![];
    let mut names = vec![];
    for f in files {
        let ext = f.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        if !AUDIO_EXT.contains(&ext.as_str()) {
            return Err(format!("{} is not an audio file.", f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()));
        }
        let file_name = f.file_name().ok_or("No file name")?.to_string_lossy().to_string();
        let mut target = dir.join(&file_name);
        let mut k = 2;
        while target.exists() && !same_file(&target, f) {
            target = dir.join(format!("{}_{k}.{ext}", f.file_stem().unwrap().to_string_lossy()));
            k += 1;
        }
        if !same_file(&target, f) {
            std::fs::copy(f, &target).map_err(|e| format!("{}: {e}", f.display()))?;
        }
        let base = sample_name(&target);
        let mut name = base.clone();
        let mut k = 2;
        while taken(&name) || names.contains(&name) {
            name = format!("{base}_{k}");
            k += 1;
        }
        let rel = format!("samples/{}", target.file_name().unwrap().to_string_lossy());
        let seconds = crate::browser::preview::audio_seconds(&target)?;
        lines.push(Imported { name: name.clone(), line: format!("sample {name} {}", daw::quote(&rel)), seconds });
        names.push(name);
    }
    Ok(lines)
}

// ------------------------------------------------------------------ the recent list

/// `%APPDATA%\music-editor\recent.toml`: the last projects opened, newest first.
pub fn recent_file() -> PathBuf {
    crate::settings::settings_file().with_file_name("recent.toml")
}

pub const RECENT_KEEP: usize = 10;

pub fn recent_load(file: &Path) -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(file) else { return vec![] };
    let Ok(t) = text.parse::<toml::Table>() else { return vec![] };
    t.get("projects")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_str()).map(PathBuf::from).collect())
        .unwrap_or_default()
}

fn recent_save(file: &Path, items: &[PathBuf]) -> Result<(), String> {
    let mut t = toml::Table::new();
    t.insert("projects".into(), toml::Value::Array(items.iter().map(|p| toml::Value::String(p.to_string_lossy().to_string())).collect()));
    if let Some(d) = file.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let text = format!("# Recent projects of the music editor, newest first\n{}", toml::to_string(&t).map_err(|e| e.to_string())?);
    music_model::durable::write(file, &file.with_extension("toml.tmp"), text.as_bytes())
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase().replace('/', "\\") == b.to_string_lossy().to_lowercase().replace('/', "\\")
}

/// Put `song` first in the list (and drop `also`, the name it had before a rename).
pub fn recent_add(file: &Path, song: &Path, also: Option<&Path>) -> Result<(), String> {
    let mut items = recent_load(file);
    items.retain(|p| !same_path(p, song) && !also.is_some_and(|a| same_path(p, a)));
    items.insert(0, song.to_path_buf());
    items.truncate(RECENT_KEEP);
    recent_save(file, &items)
}

pub fn recent_clear(file: &Path) -> Result<(), String> {
    recent_save(file, &[])
}

/// What the start screen shows of one song file.
#[derive(Clone, Debug, Serialize)]
pub struct Summary {
    pub name: String,
    pub path: String,
    pub folder: String,
    pub bpm: f64,
    pub key: String,
    pub bars: u32,
    /// (name, first bar, last bar)
    pub sections: Vec<(String, u32, u32)>,
    /// Seconds since 1970 of the song file's last change.
    pub changed: u64,
    pub missing: bool,
}

pub fn summary(song: &Path) -> Summary {
    let changed = std::fs::metadata(song)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let folder = song.parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    match crate::song::Song::load(song) {
        Ok(s) => Summary {
            name: s.song.name.clone(),
            path: song.to_string_lossy().to_string(),
            folder,
            bpm: s.song.bpm,
            key: s.song.key.clone(),
            bars: s.song.bars,
            sections: s.song.sections.iter().map(|x| (x.name.clone(), x.bars[0], x.bars[1])).collect(),
            changed,
            missing: false,
        },
        Err(_) => Summary {
            name: name_of(song),
            path: song.to_string_lossy().to_string(),
            folder,
            bpm: 0.0,
            key: String::new(),
            bars: 0,
            sections: vec![],
            changed,
            missing: true,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("me_project_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn write_song(folder: &Path, name: &str, body: &str) -> PathBuf {
        std::fs::create_dir_all(folder).unwrap();
        let p = folder.join(format!("{name}{SONG_EXT}"));
        std::fs::write(&p, format!("[song]\nname = \"{name}\"\nbars = 64\n{body}")).unwrap();
        p
    }

    fn head_files(repo: &git2::Repository) -> Vec<String> {
        let tree = repo.head().unwrap().peel_to_tree().unwrap();
        let mut out = vec![];
        tree.walk(git2::TreeWalkMode::PreOrder, |dir, e| {
            if e.kind() == Some(git2::ObjectType::Blob) {
                out.push(format!("{dir}{}", e.name().unwrap()));
            }
            git2::TreeWalkResult::Ok
        })
        .unwrap();
        out.sort();
        out
    }

    #[test]
    fn layout_of_a_project_and_a_flat_song() {
        let p = Path::new("D:/Music editor/riddim_01/riddim_01.song.toml");
        let l = Layout::with(p, Path::new("D:/reports"), Path::new("C:/cache"));
        assert!(l.project && l.name == "riddim_01");
        assert_eq!(l.history, Path::new("D:/Music editor/riddim_01/.history"));
        assert_eq!(l.logs, Path::new("D:/Music editor/riddim_01"));
        assert_eq!(l.renders, Path::new("D:/Music editor/riddim_01/renders"));
        assert_eq!(l.outputs, Path::new("C:/cache").join(cache_name("riddim_01", Path::new("D:/Music editor/riddim_01"))));
        assert_eq!(l.song_files()[1], Path::new("D:/Music editor/riddim_01/riddim_01.notes.toml"));
        let f = Layout::with(Path::new("D:/code/tools/music/songs/riddim_01.song.toml"), Path::new("D:/reports"), Path::new("C:/cache"));
        assert!(!f.project);
        assert_eq!(f.history, Path::new("D:/code/tools/music/songs/.history/riddim_01"));
        assert_eq!(f.logs, Path::new("D:/reports/riddim_01"));
        assert_eq!(f.outputs, Path::new("D:/reports/riddim_01/outputs"));
    }

    #[test]
    fn cache_names_differ_by_folder_and_match_layout_py() {
        let a = cache_name("riddim_01", Path::new("D:/Music editor/riddim_01"));
        // the same folder written another way
        assert_eq!(a, cache_name("riddim_01", Path::new(r"d:\music editor\riddim_01\")));
        assert_ne!(a, cache_name("riddim_01", Path::new("E:/Other/riddim_01")));
        assert!(a.starts_with("riddim_01-") && a.len() == "riddim_01-".len() + 8);
        // the same vector is in tools/music/daw/test_commands.py
        #[cfg(windows)]
        assert_eq!(a, "riddim_01-4361b332");
    }

    #[test]
    fn names() {
        assert!(check_name("untitled_1").is_ok() && check_name("lofi-rain").is_ok());
        assert!(check_name("").is_err() && check_name("my song").is_err() && check_name("a/b").is_err());
        assert!(check_name("con").is_err() && check_name("COM1").is_err() && check_name("comics").is_ok());
        let d = tmp("untitled");
        assert_eq!(next_untitled(&d), "untitled_1");
        std::fs::create_dir(d.join("untitled_1")).unwrap();
        assert_eq!(next_untitled(&d), "untitled_2");
        assert_eq!(sample_name(Path::new("C:/x/Scream 02 (wet).WAV")), "scream_02_wet");
    }

    #[test]
    fn projects_in_lists_only_project_folders() {
        let d = tmp("list");
        write_song(&d.join("b_song"), "b_song", "");
        write_song(&d.join("a_song"), "a_song", "");
        std::fs::create_dir_all(d.join("not_a_project")).unwrap();
        write_song(&d.join("odd"), "other", "");
        let names: Vec<String> = projects_in(&d).into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["a_song", "b_song"]);
    }

    #[test]
    fn commits_hold_only_the_projects_song_files() {
        let d = tmp("git");
        init_repo(&d).unwrap();
        assert!(std::fs::read_to_string(d.join(".gitignore")).unwrap().contains("*/renders/"));
        let repo = git2::Repository::open(&d).unwrap();
        let song = write_song(&d.join("riddim_01"), "riddim_01", "");
        std::fs::write(d.join("riddim_01").join("riddim_01.options.toml"), "").unwrap();
        std::fs::write(d.join("riddim_01").join("commands.log"), "x").unwrap();
        let other = write_song(&d.join("lofi"), "lofi", "");
        // a staged change elsewhere stays staged and out of the commit
        let mut idx = repo.index().unwrap();
        idx.add_path(Path::new("lofi/lofi.song.toml")).unwrap();
        idx.write().unwrap();
        let lay = Layout::with(&song, &d.join("reports"), &d.join("cache"));
        let h = commit_paths(&repo, &lay.song_files(), "New project").unwrap();
        assert!(h.is_some());
        assert_eq!(head_files(&repo), ["riddim_01/riddim_01.options.toml", "riddim_01/riddim_01.song.toml"]);
        let c = repo.head().unwrap().peel_to_commit().unwrap();
        assert_eq!(c.message(), Some("New project"));
        assert!(repo.index().unwrap().get_path(Path::new("lofi/lofi.song.toml"), 0).is_some(), "the other staged file stays staged");
        // nothing changed: no commit
        assert_eq!(commit_paths(&repo, &lay.song_files(), "Saved").unwrap(), None);
        // a change: one commit with the song only
        std::fs::write(&song, "[song]\nname = \"riddim_01\"\nbars = 32\n").unwrap();
        let h2 = commit_paths(&repo, &lay.song_files(), "Saved").unwrap().unwrap();
        assert_ne!(Some(h2.clone()), h);
        let c2 = repo.head().unwrap().peel_to_commit().unwrap();
        assert_eq!(c2.parent_count(), 1);
        let diff = repo.diff_tree_to_tree(Some(&c.tree().unwrap()), Some(&c2.tree().unwrap()), None).unwrap();
        let changed: Vec<String> = diff.deltas().map(|x| x.new_file().path().unwrap().to_string_lossy().replace('\\', "/")).collect();
        assert_eq!(changed, ["riddim_01/riddim_01.song.toml"]);
        // the working tree is clean for that file afterwards
        let st = repo.status_file(Path::new("riddim_01/riddim_01.song.toml")).unwrap();
        assert!(st.is_empty(), "{st:?}");
        // a removed file leaves the next version
        std::fs::remove_file(d.join("riddim_01").join("riddim_01.options.toml")).unwrap();
        commit_paths(&repo, &lay.song_files(), "Saved").unwrap().unwrap();
        assert_eq!(head_files(&repo), ["riddim_01/riddim_01.song.toml"]);
        let _ = other;
    }

    #[test]
    fn a_plain_folder_has_no_versions() {
        // the temp folder is not inside a repository on a normal machine; check before relying on it
        let d = tmp("plain");
        if git2::Repository::discover(&d).is_ok() {
            return;
        }
        let song = write_song(&d.join("x"), "x", "");
        assert!(!has_versions(&song));
        let s = Settings::load_from(&d.join("none.toml"), &d).unwrap();
        assert!(save_version(&s, &song, "Saved").is_err());
    }

    #[test]
    fn recent_list_keeps_ten_newest_first() {
        let d = tmp("recent");
        let f = d.join("recent.toml");
        assert!(recent_load(&f).is_empty());
        for i in 0..12 {
            recent_add(&f, &d.join(format!("p{i}.song.toml")), None).unwrap();
        }
        let l = recent_load(&f);
        assert_eq!(l.len(), RECENT_KEEP);
        assert_eq!(l[0], d.join("p11.song.toml"));
        recent_add(&f, &d.join("p5.song.toml"), None).unwrap();
        let l = recent_load(&f);
        assert_eq!(l[0], d.join("p5.song.toml"));
        assert_eq!(l.iter().filter(|p| p.ends_with("p5.song.toml")).count(), 1);
        recent_add(&f, &d.join("renamed.song.toml"), Some(&d.join("p5.song.toml"))).unwrap();
        assert!(!recent_load(&f).iter().any(|p| p.ends_with("p5.song.toml")));
        recent_clear(&f).unwrap();
        assert!(recent_load(&f).is_empty());
    }

    #[test]
    fn the_demo_song_opens_as_a_copy_and_the_bundled_files_stay() {
        let d = tmp("demo");
        let code = d.join("install");
        let projects = d.join("projects");
        assert!(demos(&code).is_empty(), "no demo folder: nothing to open");
        let demo = write_song(&code.join("demo").join("first_riddim"), "first_riddim", "bpm = 140.0\n");
        std::fs::create_dir_all(code.join("demo/first_riddim/samples")).unwrap();
        std::fs::write(code.join("demo/first_riddim/samples/kick.wav"), b"RIFF").unwrap();
        std::fs::create_dir_all(code.join("demo/not_a_project")).unwrap();
        assert_eq!(demos(&code), [("first_riddim".to_string(), demo.clone())]);
        let before = std::fs::read(&demo).unwrap();
        let s = Settings::from_text(Some(&format!("projects = \"{}\"\n", projects.display().to_string().replace('\\', "/"))), &d.join("settings.toml"), &code).unwrap();
        let one = copy_demo(&s, &demo, &projects).unwrap();
        assert_eq!(one, projects.join("first_riddim").join("first_riddim.song.toml"));
        assert!(projects.join("first_riddim/samples/kick.wav").is_file());
        // a second copy takes the next free name and its song is named to match
        let two = copy_demo(&s, &demo, &projects).unwrap();
        assert_eq!(two, projects.join("first_riddim_2").join("first_riddim_2.song.toml"));
        assert!(std::fs::read_to_string(&two).unwrap().contains("name = \"first_riddim_2\""));
        // the bundled demo is only read
        assert_eq!(std::fs::read(&demo).unwrap(), before);
        let left: Vec<String> = std::fs::read_dir(code.join("demo/first_riddim")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        assert_eq!(left.len(), 2, "{left:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn summary_reads_the_song_file() {
        let d = tmp("summary");
        let p = write_song(&d.join("s"), "s", "bpm = 140.0\nkey = \"F minor\"\nsections = [ { name = \"drop\", bars = [9, 24] } ]\n");
        let s = summary(&p);
        assert_eq!((s.bpm, s.key.as_str(), s.bars, s.missing), (140.0, "F minor", 64, false));
        assert_eq!(s.sections, [("drop".to_string(), 9, 24)]);
        let gone = summary(&d.join("gone").join("gone.song.toml"));
        assert!(gone.missing && gone.name == "gone");
    }

    /// Settings with the real tools folder (for Python) and `d` as the projects folder. None when
    /// this machine has no tools venv.
    fn real_settings(d: &Path) -> Option<Settings> {
        let mut s = Settings::load().ok()?;
        if !s.python().exists() {
            eprintln!("no Python at {}: skipped", s.python().display());
            return None;
        }
        s.projects = d.to_path_buf();
        s.reports = d.join("reports");
        Some(s)
    }

    #[test]
    fn create_rename_save_as_and_import_through_the_command_layer() {
        let d = tmp("flow");
        let Some(s) = real_settings(&d) else { return };
        init_repo(&d).unwrap();
        let repo = git2::Repository::open(&d).unwrap();
        // new project: folder, empty song with no bpm or key, first version
        let song = create(&s, &d, "untitled_1", None).unwrap();
        assert_eq!(song, d.join("untitled_1").join("untitled_1.song.toml"));
        assert!(d.join("untitled_1/samples").is_dir() && d.join("untitled_1/renders").is_dir());
        let text = std::fs::read_to_string(&song).unwrap();
        assert!(text.contains("bars = 64") && !text.contains("bpm") && !text.contains("key"), "{text}");
        assert!(d.join("untitled_1/commands.log").is_file());
        assert!(!d.join("reports").exists());
        assert_eq!(repo.head().unwrap().peel_to_commit().unwrap().message(), Some("New project"));
        assert_eq!(head_files(&repo), [".gitignore", "untitled_1/untitled_1.song.toml"]);
        assert!(create(&s, &d, "untitled_1", None).unwrap_err().contains("already exists"));
        // from a factory template: its tracks, under the new project's name
        let from = create(&s, &d, "band_1", Some("Four-track band")).unwrap();
        let text = std::fs::read_to_string(&from).unwrap();
        assert!(text.contains("name = \"band_1\"") && text.matches("[[tracks]]").count() == 4, "{text}");
        assert!(create(&s, &d, "band_2", Some("No such")).unwrap_err().contains("There is no template No such"));
        assert!(!d.join("band_2").exists());
        // bpm and key by hand, through the command layer
        let o = daw::run(&s, &song, "user", &format!("song bpm=140 key={}", daw::quote("F minor"))).unwrap();
        assert!(o.ok, "{}", o.text);
        let o = daw::run(&s, &song, "user", "song bpm=900").unwrap();
        assert!(!o.ok && o.error_line().contains("outside"), "{}", o.text);
        assert!(save_version(&s, &song, "Saved").unwrap().is_some());
        assert_eq!(save_version(&s, &song, "Saved").unwrap(), None);
        // import audio: copied in, added as a song sample by a relative path
        let wav = d.join("Scream 1.wav");
        let tone: Vec<f32> = (0..9600).map(|i| 0.3 * ((i / 2) as f32 * 0.05).sin()).collect();
        crate::wav::write_f32_stereo(&wav, &tone, 48000).unwrap();
        let names = import_audio(&s, &song, &[wav.clone()]).unwrap();
        assert_eq!(names, ["scream_1"]);
        assert!(d.join("untitled_1/samples/Scream 1.wav").is_file());
        assert!(std::fs::read_to_string(&song).unwrap().contains("from = \"samples/Scream 1.wav\""));
        // a hosted plugin's sound, in the folder named after the song
        std::fs::create_dir_all(d.join("untitled_1/untitled_1.plugins")).unwrap();
        std::fs::write(d.join("untitled_1/untitled_1.plugins/p1.abc.state"), b"sound").unwrap();
        // rename: folder, files, plugin sounds and the song's name; the version records it
        let renamed = rename(&s, &song, "dub_one").unwrap();
        assert_eq!(renamed, d.join("dub_one").join("dub_one.song.toml"));
        assert!(!d.join("untitled_1").exists());
        assert!(std::fs::read_to_string(&renamed).unwrap().contains("name = \"dub_one\""));
        assert_eq!(std::fs::read(d.join("dub_one/dub_one.plugins/p1.abc.state")).unwrap(), b"sound");
        assert_eq!(repo.head().unwrap().peel_to_commit().unwrap().message(), Some("Renamed from untitled_1"));
        let files = head_files(&repo);
        assert!(files.contains(&"dub_one/dub_one.song.toml".to_string()) && !files.iter().any(|f| f.starts_with("untitled_1/")), "{files:?}");
        assert!(files.contains(&"dub_one/dub_one.plugins/p1.abc.state".to_string()), "{files:?}");
        // save as: a copy with its samples, a new name and a first version
        std::fs::write(renamed.parent().unwrap().join("renders").join("mix.wav"), b"RIFF").unwrap();
        let copy = save_as(&s, &renamed, &d, "dub_two").unwrap();
        assert_eq!(std::fs::read_dir(copy.parent().unwrap().join("renders")).unwrap().count(), 0, "renders aren't copied");
        assert!(std::fs::read_to_string(&copy).unwrap().contains("name = \"dub_two\""));
        assert!(d.join("dub_two/samples/Scream 1.wav").is_file());
        // its plugin sounds come along, or every plugin track of the copy would play nothing
        assert_eq!(std::fs::read(d.join("dub_two/dub_two.plugins/p1.abc.state")).unwrap(), b"sound");
        assert!(head_files(&repo).contains(&"dub_two/dub_two.plugins/p1.abc.state".to_string()));
        assert!(!d.join("dub_two/commands.log").exists() || std::fs::read_to_string(d.join("dub_two/commands.log")).unwrap().lines().count() == 1, "the copy starts its own log");
        assert_eq!(repo.head().unwrap().peel_to_commit().unwrap().message(), Some("Copied from dub_one"));
        assert!(save_as(&s, &renamed, &d, "dub_two").unwrap_err().contains("already exists"));
        // the projects folder lists both
        let names: Vec<String> = projects_in(&d).into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["band_1", "dub_one", "dub_two"]);
    }

    #[test]
    fn wait_lock_takes_over_a_stale_lock() {
        let d = tmp("lock");
        let song = write_song(&d, "x", "");
        std::fs::write(format!("{}.lock", song.display()), r#"{"pid": 4294967000}"#).unwrap();
        let l = wait_lock(&song, Duration::from_secs(2)).unwrap();
        drop(l);
        let held = ReadLock::try_take(&song).unwrap();
        assert!(wait_lock(&song, Duration::from_millis(200)).is_err());
        drop(held);
    }
}
