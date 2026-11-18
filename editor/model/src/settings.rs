//! Settings of the music creator app (port of tools/music/settings.py): where its tools,
//! samples, plugins, songs and reports live. The file is TOML, read from MUSIC_SETTINGS when that
//! is set, else from %APPDATA%\music-editor\settings.toml (~/.config/music-editor/settings.toml
//! off Windows). Every key is optional.

use crate::paths::{self, pyp};
use crate::song::toml_err;
use std::path::{Path, PathBuf};

/// The settings window also writes `playback`, `update_url` and the tables `[audio]`, `[agent]`, `[versions]` and `[storage]` (docs/app_shell.md, part 8); only the editor reads them.
pub const KEYS: [&str; 19] = ["tools", "projects", "sample_folders", "instrument_folders", "plugin_folders", "blocked_plugins", "song_folders", "reports", "mcp_port", "playback", "audio", "agent", "versions", "storage", "update_url", "preset_favourites", "shortcuts", "theme", "windows"];
pub const MCP_PORT: i64 = 7391;

#[derive(Clone, Debug)]
pub struct Settings {
    pub tools: PathBuf,
    /// The projects folder: one folder per project (docs/app_shell.md, part 2).
    pub projects: PathBuf,
    pub sample_folders: Vec<PathBuf>,
    /// More folders of instrument files, beside the ones that come with the app
    /// (`instrument_folders`; docs/instrument_files.md).
    pub instrument_folders: Vec<PathBuf>,
    pub plugin_folders: Vec<PathBuf>,
    pub song_folders: Vec<PathBuf>,
    pub reports: PathBuf,
    pub mcp_port: i64,
    /// Where they were read from (None: defaults only).
    pub file: Option<PathBuf>,
    /// The code folder the defaults are relative to.
    pub code: PathBuf,
}

pub fn settings_file() -> PathBuf {
    if let Ok(e) = std::env::var("MUSIC_SETTINGS") {
        if !e.is_empty() {
            return pyp(&e);
        }
    }
    let base = if cfg!(windows) { std::env::var("APPDATA").ok().filter(|s| !s.is_empty()) } else { None };
    let base = base.map(|b| pyp(&b)).unwrap_or_else(|| home().join(".config"));
    base.join("music-editor").join("settings.toml")
}

fn home() -> PathBuf {
    std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).map(|h| pyp(&h)).unwrap_or_default()
}

fn default_tools() -> PathBuf {
    if let Ok(e) = std::env::var("PAPERWING_MUSIC_TOOLS") {
        if !e.is_empty() {
            return pyp(&e);
        }
    }
    let base = if cfg!(windows) { std::env::var("LOCALAPPDATA").ok().filter(|s| !s.is_empty()) } else { None };
    let base = base.map(|b| pyp(&b)).unwrap_or_else(|| home().join(".local").join("share"));
    base.join("music-editor").join("tools")
}

/// The Documents folder (it may be moved, for example into OneDrive), else ~/Documents.
pub fn documents_folder() -> PathBuf {
    dirs::document_dir().unwrap_or_else(|| home().join("Documents"))
}

pub fn default_projects() -> PathBuf {
    documents_folder().join("Music editor")
}

/// %LOCALAPPDATA%/music-editor/cache: the player's output files, one folder per project.
pub fn cache_folder() -> PathBuf {
    let base = if cfg!(windows) { std::env::var("LOCALAPPDATA").ok().filter(|s| !s.is_empty()) } else { None };
    let base = base.map(|b| pyp(&b)).unwrap_or_else(|| home().join(".cache"));
    base.join("music-editor").join("cache")
}

/// os.path.expandvars + expanduser for one path text.
fn expand(v: &str) -> String {
    let mut s = String::new();
    let cs: Vec<char> = v.chars().collect();
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        if c == '%' && cfg!(windows) {
            if let Some(j) = cs[i + 1..].iter().position(|&x| x == '%') {
                let name: String = cs[i + 1..i + 1 + j].iter().collect();
                if let Ok(val) = std::env::var(&name) {
                    s.push_str(&val);
                    i += j + 2;
                    continue;
                }
            }
        }
        if c == '$' {
            let (name, len) = if cs.get(i + 1) == Some(&'{') {
                match cs[i + 2..].iter().position(|&x| x == '}') {
                    Some(j) => (cs[i + 2..i + 2 + j].iter().collect::<String>(), j + 3),
                    None => (String::new(), 0),
                }
            } else {
                let n: String = cs[i + 1..].iter().take_while(|x| x.is_ascii_alphanumeric() || **x == '_').collect();
                let l = n.chars().count() + 1;
                (n, l)
            };
            if !name.is_empty() {
                if let Ok(val) = std::env::var(&name) {
                    s.push_str(&val);
                    i += len;
                    continue;
                }
            }
        }
        s.push(c);
        i += 1;
    }
    if s == "~" || s.starts_with("~/") || s.starts_with("~\\") {
        s = format!("{}{}", home().display(), &s[1..]);
    }
    s
}

/// The ids of the plugins the user blocked (`blocked_plugins`, like `vst3:<class id>` or
/// `clap:<plugin id>`; Settings > Plugins). A blocked plugin is not listed, not offered and not
/// loaded in a song.
fn blocked_of(d: &toml::Table, path: &Path) -> Result<Vec<String>, String> {
    match d.get("blocked_plugins") {
        None => Ok(vec![]),
        Some(toml::Value::Array(a)) => a
            .iter()
            .map(|x| match x {
                toml::Value::String(s) if !crate::py::strip(s).is_empty() => Ok(crate::py::strip(s).to_string()),
                _ => Err(format!("{}: blocked_plugins must be a list of plugin ids in quotes", path.display())),
            })
            .collect(),
        Some(_) => Err(format!("{}: blocked_plugins must be a list of plugin ids in quotes", path.display())),
    }
}

/// The blocked plugin ids in the settings file (`path`, or the default file). Empty when there is
/// no file.
pub fn blocked_plugins(path: Option<&Path>) -> Result<Vec<String>, String> {
    let path = path.map(|p| p.to_path_buf()).unwrap_or_else(settings_file);
    if !path.exists() {
        return Ok(vec![]);
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {}", path.display(), e))?;
    let d = text.parse::<toml::Table>().map_err(|e| format!("{}: not valid TOML: {}", path.display(), toml_err(&e, &text)))?;
    blocked_of(&d, &path)
}

/// Read the settings file (or the defaults when it does not exist).
pub fn load(path: Option<&Path>) -> Result<Settings, String> {
    let path = path.map(|p| p.to_path_buf()).unwrap_or_else(settings_file);
    let code = paths::code_dir();
    let here = code.join("tools").join("music");
    let mut d = toml::Table::new();
    if path.exists() {
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {}", path.display(), e))?;
        d = text.parse::<toml::Table>().map_err(|e| format!("{}: not valid TOML: {}", path.display(), toml_err(&e, &text)))?;
        let mut bad: Vec<&String> = d.keys().filter(|k| !KEYS.contains(&k.as_str())).collect();
        bad.sort();
        if !bad.is_empty() {
            return Err(format!(
                "{}: unknown setting{} {}; settings: {}",
                path.display(),
                if bad.len() > 1 { "s" } else { "" },
                bad.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "),
                KEYS.join(", ")
            ));
        }
    }
    let base = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let mk = |x: &str| -> PathBuf {
        let p = pyp(&expand(x));
        if p.is_absolute() {
            p
        } else {
            paths::resolve(&base.join(p))
        }
    };
    let one = |k: &str| -> Result<PathBuf, String> {
        match d.get(k) {
            Some(toml::Value::String(s)) if !crate::py::strip(s).is_empty() => Ok(mk(s)),
            _ => Err(format!("{}: {} must be a folder path in quotes", path.display(), k)),
        }
    };
    let many = |k: &str| -> Result<Vec<PathBuf>, String> {
        let bad = || format!("{}: {} must be a list of folder paths in quotes", path.display(), k);
        match d.get(k) {
            None => Ok(vec![]),
            Some(toml::Value::String(s)) if !crate::py::strip(s).is_empty() => Ok(vec![mk(s)]),
            Some(toml::Value::Array(a)) => {
                let mut out = vec![];
                for x in a {
                    match x {
                        toml::Value::String(s) if !crate::py::strip(s).is_empty() => out.push(mk(s)),
                        _ => return Err(bad()),
                    }
                }
                Ok(out)
            }
            Some(_) => Err(bad()),
        }
    };
    blocked_of(&d, &path)?;
    let port = match d.get("mcp_port") {
        None => MCP_PORT,
        Some(toml::Value::Integer(i)) if (1..=65535).contains(i) => *i,
        Some(_) => return Err(format!("{}: mcp_port must be a port number from 1 to 65535", path.display())),
    };
    let tools = if d.contains_key("tools") { one("tools")? } else { default_tools() };
    let projects = if d.contains_key("projects") { one("projects")? } else { default_projects() };
    let sample_folders = many("sample_folders")?;
    let instrument_folders = many("instrument_folders")?;
    let plugin_folders = many("plugin_folders")?;
    let mut song_folders = many("song_folders")?;
    if song_folders.is_empty() {
        song_folders = vec![here.join("songs")];
    }
    let reports = if d.contains_key("reports") { one("reports")? } else { paths::default_reports(&code) };
    Ok(Settings {
        tools,
        projects,
        sample_folders,
        instrument_folders,
        plugin_folders,
        song_folders,
        reports,
        mcp_port: port,
        file: if path.exists() { Some(path.clone()) } else { None },
        code,
    })
}

impl Settings {
    /// The settings as settings.py writes them (`settings.py init`).
    pub fn dumps(&self) -> String {
        let q = |p: &Path| format!("\"{}\"", paths::posix(p).replace('\\', "\\\\").replace('"', "\\\""));
        let here = self.code.join("tools").join("music");
        let mut lines = vec![
            "# Music creator app settings (tools/music/settings.py)".to_string(),
            format!("tools = {}", q(&self.tools)),
            format!("projects = {}", q(&self.projects)),
            format!("sample_folders = [{}]", self.sample_folders.iter().map(|p| q(p)).collect::<Vec<_>>().join(", ")),
            format!("plugin_folders = [{}]", self.plugin_folders.iter().map(|p| q(p)).collect::<Vec<_>>().join(", ")),
        ];
        if !self.instrument_folders.is_empty() {
            lines.push(format!("instrument_folders = [{}]", self.instrument_folders.iter().map(|p| q(p)).collect::<Vec<_>>().join(", ")));
        }
        if self.song_folders != vec![here.join("songs")] {
            lines.push(format!("song_folders = [{}]", self.song_folders.iter().map(|p| q(p)).collect::<Vec<_>>().join(", ")));
        } else {
            lines.push(format!("# song_folders = [{}]", q(&here.join("songs"))));
        }
        if self.reports != paths::default_reports(&self.code) {
            lines.push(format!("reports = {}", q(&self.reports)));
        } else {
            lines.push(format!("# reports = {}", q(&paths::default_reports(&self.code))));
        }
        lines.push(if self.mcp_port != MCP_PORT { format!("mcp_port = {}", self.mcp_port) } else { format!("# mcp_port = {MCP_PORT}") });
        lines.join("\n") + "\n"
    }
}
