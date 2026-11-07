//! The settings file the Python side reads (tools/music/settings.py): where the tools, songs and
//! reports live. The editor reads the same file and the same defaults.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Settings {
    pub tools: PathBuf,
    /// The projects folder: one folder per project (docs/app_shell.md, part 2).
    pub projects: PathBuf,
    pub song_folders: Vec<PathBuf>,
    pub reports: PathBuf,
    /// The code folder: the repository with tools/music/daw/worker.py.
    pub code: PathBuf,
    /// Port of the editor's MCP server on 127.0.0.1 (`mcp_port`, default 7391).
    pub mcp_port: u16,
    /// What plays the song (`playback`, default `rust`).
    pub playback: Playback,
}

/// What plays the song: the Rust engine live (`rust`), or the Python render worker's files
/// (`python`, kept for one release).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Playback {
    #[default]
    Rust,
    Python,
}

pub const MCP_PORT: u16 = 7391;

pub fn settings_file() -> PathBuf {
    if let Ok(p) = std::env::var("MUSIC_SETTINGS") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    let base = std::env::var("APPDATA").map(PathBuf::from).unwrap_or_else(|_| {
        PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config")
    });
    base.join("music-editor").join("settings.toml")
}

/// The code folder: MUSIC_CODE, else the first folder up from the program or the current folder
/// that holds tools/music/daw/worker.py, else the repository this was built from.
pub fn code_folder() -> PathBuf {
    if let Ok(p) = std::env::var("MUSIC_CODE") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    let has = |d: &Path| d.join("tools/music/daw/worker.py").exists();
    let mut starts = vec![];
    if let Ok(e) = std::env::current_exe() {
        starts.push(e);
    }
    if let Ok(c) = std::env::current_dir() {
        starts.push(c);
    }
    for s in starts {
        let mut d = Some(s.as_path());
        while let Some(x) = d {
            if has(x) {
                return x.to_path_buf();
            }
            d = x.parent();
        }
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap_or_default()
}

/// `Documents\Music editor` (the Documents folder may be moved, for example into OneDrive).
pub fn default_projects() -> PathBuf {
    let docs = dirs::document_dir().unwrap_or_else(|| PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default()).join("Documents"));
    docs.join("Music editor")
}

/// `%LOCALAPPDATA%\music-editor\cache`: the player's output files, one folder per project.
pub fn cache_folder() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|_| {
        PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".cache")
    });
    base.join("music-editor").join("cache")
}

fn path_of(v: &toml::Value, base: &Path) -> Option<PathBuf> {
    let s = v.as_str()?.trim();
    if s.is_empty() {
        return None;
    }
    let p = PathBuf::from(s);
    Some(if p.is_absolute() { p } else { base.join(p) })
}

impl Settings {
    pub fn load() -> Result<Settings, String> {
        Settings::load_from(&settings_file(), &code_folder())
    }

    pub fn load_from(file: &Path, code: &Path) -> Result<Settings, String> {
        let base = file.parent().unwrap_or(Path::new(".")).to_path_buf();
        let d: toml::Table = if file.exists() {
            let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
            text.parse().map_err(|e| format!("{}: not valid TOML: {e}", file.display()))?
        } else {
            toml::Table::new()
        };
        let tools = match d.get("tools").and_then(|v| path_of(v, &base)) {
            Some(p) => p,
            None => match std::env::var("PAPERWING_MUSIC_TOOLS") {
                Ok(p) if !p.is_empty() => PathBuf::from(p),
                _ => PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_default()).join("music-editor").join("tools"),
            },
        };
        let projects = d.get("projects").and_then(|v| path_of(v, &base)).unwrap_or_else(default_projects);
        let mut song_folders: Vec<PathBuf> = match d.get("song_folders") {
            Some(toml::Value::Array(a)) => a.iter().filter_map(|v| path_of(v, &base)).collect(),
            Some(v) => path_of(v, &base).into_iter().collect(),
            None => vec![],
        };
        if song_folders.is_empty() {
            song_folders.push(code.join("tools").join("music").join("songs"));
        }
        let reports = d.get("reports").and_then(|v| path_of(v, &base)).unwrap_or_else(|| code.join("reports").join("daw"));
        let mcp_port = match d.get("mcp_port") {
            None => MCP_PORT,
            Some(v) => match v.as_integer() {
                Some(n @ 1..=65535) => n as u16,
                _ => return Err(format!("{}: mcp_port must be a port number from 1 to 65535", file.display())),
            },
        };
        let playback = match d.get("playback") {
            None => Playback::Rust,
            Some(v) => match v.as_str() {
                Some("rust") => Playback::Rust,
                Some("python") => Playback::Python,
                _ => return Err(format!("{}: playback must be \"rust\" or \"python\"", file.display())),
            },
        };
        Ok(Settings { tools, projects, song_folders, reports, code: code.to_path_buf(), mcp_port, playback })
    }

    /// The Python of the tools folder's venv (setup.py makes it).
    pub fn python(&self) -> PathBuf {
        let win = self.tools.join("venv").join("Scripts").join("python.exe");
        if win.exists() || cfg!(windows) {
            win
        } else {
            self.tools.join("venv").join("bin").join("python")
        }
    }

    pub fn worker_script(&self) -> PathBuf {
        self.code.join("tools").join("music").join("daw").join("worker.py")
    }

    /// Song names: the projects in the projects folder, then the songs in the song folders, first
    /// folder first, each name once.
    pub fn songs(&self) -> Vec<(String, PathBuf)> {
        let mut out: Vec<(String, PathBuf)> = crate::project::projects_in(&self.projects);
        for d in &self.song_folders {
            let Ok(rd) = std::fs::read_dir(d) else { continue };
            let mut here: Vec<(String, PathBuf)> = rd
                .flatten()
                .filter_map(|e| {
                    let n = e.file_name().to_string_lossy().to_string();
                    n.strip_suffix(".song.toml").map(|s| (s.to_string(), e.path()))
                })
                .collect();
            here.sort();
            for (n, p) in here {
                if !out.iter().any(|(m, _)| *m == n) {
                    out.push((n, p));
                }
            }
        }
        out
    }
}
