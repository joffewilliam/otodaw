//! Where a song's files go (port of tools/music/daw/layout.py; docs/app_shell.md, part 2).
//!
//! A project is a folder that holds a song of the same name: `riddim_01/riddim_01.song.toml`. Its
//! undo steps go in `riddim_01/.history/`, `commands.log` and `changes.jsonl` beside the song,
//! renders in `riddim_01/renders/`, imported audio in `riddim_01/samples/`, and the player's output
//! files in `%LOCALAPPDATA%/music-editor/cache/riddim_01-<8 hex digits>/`.
//!
//! Any other song file is a flat song, as in tools/music/songs: undo steps in `.history/<song>/`
//! beside it, logs and renders in `<reports>/<song>/` (settings), player output in
//! `<reports>/<song>/outputs/`.

use std::path::{Path, PathBuf};

/// `x.song.toml` -> `x`; `x.toml` -> `x`; else the file stem.
pub fn song_name_of(path: &Path) -> String {
    let n = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    for suf in [".song.toml", ".toml"] {
        if let Some(b) = n.strip_suffix(suf) {
            return b.to_string();
        }
    }
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A song file in a folder of its own name.
pub fn is_project(path: &Path) -> bool {
    let n = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let parent = path.parent().and_then(|p| p.file_name()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    n.ends_with(".song.toml") && parent == song_name_of(path)
}

/// The project's folder name in the cache folder: `<name>-<8 hex digits>`, the digits a hash of
/// the project folder's full path (absolute, no `\\?\` prefix, `/` as `\`, no trailing `\`, ASCII
/// letters lowercased, 32-bit FNV-1a over the UTF-8 bytes). Same rules as layout.py and
/// editor/core/src/project.rs.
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

/// The folder in `outputs` for a render with stems, which is what `levels` measures. Stems are
/// large and only the newest set is read, so they stay out of the project and only that set is kept.
pub const MEASURED_RENDERS: &str = "measured";

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub song: PathBuf,
    pub name: String,
    /// The folder that holds the song file.
    pub folder: PathBuf,
    pub project: bool,
    /// Undo snapshots.
    pub history: PathBuf,
    /// commands.log and changes.jsonl.
    pub logs: PathBuf,
    /// Render, measure and audition output.
    pub renders: PathBuf,
    /// The player's output files.
    pub outputs: PathBuf,
    /// Imported audio (projects only).
    pub samples: Option<PathBuf>,
}

/// The layout of a song file; `reports` and `cache` come from the settings.
pub fn of(path: &Path, reports: &Path, cache: &Path) -> Layout {
    let name = song_name_of(path);
    let folder = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    if is_project(path) {
        return Layout {
            song: path.to_path_buf(),
            history: folder.join(".history"),
            logs: folder.clone(),
            renders: folder.join("renders"),
            outputs: cache.join(cache_name(&name, &folder)),
            samples: Some(folder.join("samples")),
            name,
            folder,
            project: true,
        };
    }
    let rep = reports.join(&name);
    Layout {
        song: path.to_path_buf(),
        history: folder.join(".history").join(&name),
        logs: rep.clone(),
        renders: rep.clone(),
        outputs: rep.join("outputs"),
        samples: None,
        name,
        folder,
        project: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_and_flat_songs() {
        let p = Path::new("D:/Music editor/lofi_rain/lofi_rain.song.toml");
        let l = of(p, Path::new("D:/r"), Path::new("C:/cache"));
        assert!(l.project && l.logs == Path::new("D:/Music editor/lofi_rain") && l.history.ends_with(".history"));
        assert_eq!(l.outputs, Path::new("C:/cache").join(cache_name("lofi_rain", Path::new("D:/Music editor/lofi_rain"))));
        let f = of(Path::new("D:/songs/x.song.toml"), Path::new("D:/r"), Path::new("C:/cache"));
        assert!(!f.project && f.logs == Path::new("D:/r/x") && f.history == Path::new("D:/songs/.history/x"));
        assert!(!is_project(Path::new("D:/a/b.song.toml")) && !is_project(Path::new("D:/b/b.toml")));
    }

    #[test]
    fn cache_name_matches_layout_py() {
        let a = cache_name("riddim_01", Path::new("D:/Music editor/riddim_01"));
        assert_eq!(a, cache_name("riddim_01", Path::new(r"d:\music editor\riddim_01\")));
        assert_ne!(a, cache_name("riddim_01", Path::new("E:/Other/riddim_01")));
        // the same vector is in tools/music/daw/test_commands.py
        #[cfg(windows)]
        assert_eq!(a, "riddim_01-4361b332");
    }
}
