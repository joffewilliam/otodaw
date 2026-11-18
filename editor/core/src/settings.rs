//! The settings file the Python side reads (tools/music/settings.py): where the tools, songs and
//! reports live, and the choices the settings window makes. The editor reads the same file and the
//! same defaults, and writes it from the settings window (`write_patch`).
//!
//! Keys (docs/app_shell.md, part 8): `tools`, `projects`, `sample_folders`, `instrument_folders`, `plugin_folders`,
//! `song_folders`, `reports`, `mcp_port`, `update_url`, `[preset_favourites]` (plugin id = list of preset names; `favourites`, `set_favourite`), and the tables `[audio]`, `[agent]` (with `[agent.claude]`
//! and `[agent.codex]`), `[versions]` and `[storage]`. `tools/music/settings.py` and `editor/model/src/settings.rs`
//! accept the same keys.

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
    /// More sample folders for the library (`sample_folders`).
    pub sample_folders: Vec<PathBuf>,
    /// More folders of instrument files, beside the ones that come with the app
    /// (`instrument_folders`; docs/instrument_files.md).
    pub instrument_folders: Vec<PathBuf>,
    /// VST3 and CLAP folders the plugin scanner looks in, beside the standard ones (`plugin_folders`).
    pub plugin_folders: Vec<PathBuf>,
    /// Plugins the user blocked, by id (`vst3:<class id>`, `clap:<plugin id>`; `blocked_plugins`).
    /// A blocked plugin is not offered, not listed for the agent and not loaded in a song.
    pub blocked_plugins: Vec<String>,
    /// `[audio]`: the output device and buffer.
    pub audio: Audio,
    /// `[agent]`: which agent the chat starts with and how each one signs in.
    pub agent: Agent,
    /// `[versions]`: Git repository or plain folder, and the idle time before a version.
    pub versions: Versions,
    /// `[storage]`: the size limit of the songs' working files in the cache folder, and how many
    /// undo steps a project keeps when it closes.
    pub storage: Storage,
    /// Where Help > Check for updates looks (`update_url`): the address of the update file
    /// (`latest.json`). None: the app never checks, so it calls nothing on the internet.
    pub update_url: Option<String>,
    /// `[shortcuts]`: the keys the user changed, command id = key (`"Ctrl+B"`; empty: no key).
    pub shortcuts: std::collections::BTreeMap<String, String>,
    /// `[theme]`: dark or light, and the accent colour.
    pub theme: Theme,
    /// `[windows.<panel>]`: where a panel's own window was last.
    pub windows: std::collections::BTreeMap<String, Place>,
}

/// `[theme]`. No `accent` is the theme's own.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    /// `dark` or `light`.
    pub mode: String,
    /// `#rrggbb`.
    pub accent: Option<String>,
}

impl Default for Theme {
    fn default() -> Theme {
        Theme { mode: "dark".into(), accent: None }
    }
}

/// `[windows.<panel>]`: a window's place in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// The panels that can have a window of their own, as `[windows.<panel>]` names them.
pub const POP_PANELS: [&str; 3] = ["mixer", "rack", "piano"];
/// The windows whose place `[windows.<name>]` keeps: the panel windows, and `synth`, where the
/// last synth window was moved or sized by hand (one place for every synth window).
pub const WINDOW_PLACES: [&str; 4] = ["mixer", "rack", "piano", "synth"];
pub const THEME_MODES: [&str; 2] = ["dark", "light"];
pub const WINDOW_MIN: i64 = 200;
pub const WINDOW_MAX: i64 = 20000;

/// A shortcut command id: lower-case letters, digits, dots, dashes and underscores.
pub fn shortcut_id_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'_'))
}

/// A key combination as the page writes it (`Ctrl+Shift+S`, `F6`, `Del`), or empty for no key.
pub fn shortcut_key_ok(s: &str) -> bool {
    s.len() <= 32 && s.chars().all(|c| !c.is_control()) && s == s.trim()
}

/// `#rrggbb`.
pub fn accent_ok(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

/// Playback backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Playback {
    #[default]
    Rust,
    Python,

}

/// `[audio]`. Both keys are optional: no `output` is the Windows default device, no `buffer` the
/// device's own buffer size.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Audio {
    /// The output device by name.
    pub output: Option<String>,
    /// Frames per buffer.
    pub buffer: Option<u32>,
}

/// How an agent signs in: the vendor's own login (your plan), or an API key from Windows
/// Credential Manager.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Auth {
    #[default]
    Subscription,
    Key,
}

impl Auth {
    pub fn id(self) -> &'static str {
        match self {
            Auth::Subscription => "subscription",
            Auth::Key => "key",
        }
    }
}

/// `[agent]`: `use` is `claude`, `codex`, `openrouter`, `ollama` or `lmstudio`; `daily_limit` is the
/// spending limit per day in US dollars for an agent on an API key. `[agent.claude]` and
/// `[agent.codex]` hold `auth`, `model` and `effort`; `[agent.openrouter]`, `[agent.ollama]` and
/// `[agent.lmstudio]` (the built-in agent) hold `model`.
#[derive(Clone, Debug, PartialEq)]
pub struct Agent {
    pub use_: Option<String>,
    /// May the agent start, stop and move the playback while its turn runs (`play`, default on).
    pub play: bool,
    /// May the agent start a recording while its turn runs (`record`, default off).
    pub record: bool,
    pub claude: Auth,
    pub codex: Auth,
    /// The model the next chat uses; None: the agent's default (`default_model`).
    pub claude_model: Option<String>,
    pub codex_model: Option<String>,
    /// The effort the next chat uses; None: the adapter's own default.
    pub claude_effort: Option<String>,
    pub codex_effort: Option<String>,
    /// US dollars per day; None: no limit.
    pub daily_limit: Option<f64>,
    /// The built-in agent's model per provider (`openrouter`, `ollama`, `lmstudio`).
    pub builtin_models: std::collections::BTreeMap<String, String>,
}

impl Default for Agent {
    fn default() -> Agent {
        Agent {
            use_: None,
            play: true,
            record: false,
            claude: Auth::default(),
            codex: Auth::default(),
            claude_model: None,
            codex_model: None,
            claude_effort: None,
            codex_effort: None,
            daily_limit: None,
            builtin_models: Default::default(),
        }
    }
}

/// The built-in agent's providers, as `[agent.<id>]` names them.
pub const BUILTIN: [&str; 3] = ["openrouter", "ollama", "lmstudio"];

/// Every agent `[agent] use` takes.
pub const AGENT_IDS: [&str; 5] = ["claude", "codex", "openrouter", "ollama", "lmstudio"];

/// The highest spending limit per day the settings take, in US dollars.
pub const DAILY_LIMIT_MAX: f64 = 10_000.0;

/// The model an agent starts with when none is picked: the vendor's current best. Codex has no
/// fixed one here; its adapter's own default is the vendor's pick.
pub fn default_model(kind: &str) -> Option<&'static str> {
    match kind {
        "claude" => Some("claude-opus-5-5"),
        _ => None,
    }
}

/// A model id as the vendors write them: letters, digits and `-._:/[]@`, at most 100 characters
/// (LM Studio writes `qwen2.5-7b-instruct@q4_k_m`).
pub fn model_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 100 && s.chars().all(|c| c.is_ascii_alphanumeric() || "-._:/[]@".contains(c))
}

/// An effort level as the adapters write them (`low`, `medium`, `xhigh`): letters, digits, `-` and
/// `_`, at most 32 characters.
pub fn effort_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 32 && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
}

/// An update address the app may call: `https://`, or `http://` to this PC only (127.0.0.1,
/// localhost, [::1]) for a local test server. The download is checked against the app's
/// signing key either way.
pub fn update_url_ok(s: &str) -> bool {
    let s = s.trim();
    if s.contains(char::is_whitespace) {
        return false;
    }
    let host_part = |rest: &str| -> bool {
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        !rest[..end].is_empty() && !rest[..end].contains('@')
    };
    if let Some(rest) = s.strip_prefix("https://") {
        return host_part(rest);
    }
    if let Some(rest) = s.strip_prefix("http://") {
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let auth = &rest[..end];
        let host = if auth.starts_with("[::1]") { "[::1]" } else { auth.split(':').next().unwrap_or("") };
        let port_ok = match auth.strip_prefix(host) {
            Some("") => true,
            Some(p) => p.strip_prefix(':').is_some_and(|n| n.parse::<u16>().is_ok()),
            None => false,
        };
        return matches!(host, "127.0.0.1" | "localhost" | "[::1]") && port_ok;
    }
    false
}

pub fn limit_ok(n: f64) -> bool {
    n.is_finite() && n > 0.0 && n <= DAILY_LIMIT_MAX
}

impl Agent {
    pub fn auth(&self, kind: &str) -> Auth {
        if kind == "codex" {
            self.codex
        } else {
            self.claude
        }
    }

    /// The model the next chat with `kind` uses: the picked one, else the default.
    pub fn model(&self, kind: &str) -> Option<String> {
        if BUILTIN.contains(&kind) {
            return self.builtin_models.get(kind).cloned();
        }
        let picked = if kind == "codex" { &self.codex_model } else { &self.claude_model };
        picked.clone().or_else(|| default_model(kind).map(String::from))
    }

    /// The effort the next chat with `kind` uses: the picked one, else None (the adapter's own).
    pub fn effort(&self, kind: &str) -> Option<String> {
        if kind == "codex" { self.codex_effort.clone() } else { self.claude_effort.clone() }
    }
}

/// `[versions]`: `git = true` makes the projects folder one Git repository, `false` keeps it a
/// plain folder; no value means it is not chosen yet. `idle_minutes` is the quiet time before an
/// automatic version. `backups` is how many copies of the song file a project keeps in its
/// `backups` folder (0: none; `editor/core/src/backups.rs`).
#[derive(Clone, Debug, PartialEq)]
pub struct Versions {
    pub git: Option<bool>,
    pub idle_minutes: u32,
    pub backups: u32,
}

impl Default for Versions {
    fn default() -> Versions {
        Versions { git: None, idle_minutes: IDLE_MINUTES, backups: BACKUPS }
    }
}

/// `[storage]` (docs/app_shell.md, "Working files"). `cache_gb`: the most the songs' folders in
/// the cache folder take together, in GB; when they take more, the app removes the least recently
/// used ones at start (0: no limit). `undo_steps`: the undo steps a project keeps when it closes.
#[derive(Clone, Debug, PartialEq)]
pub struct Storage {
    pub cache_gb: f64,
    pub undo_steps: u32,
}

impl Default for Storage {
    fn default() -> Storage {
        Storage { cache_gb: CACHE_GB, undo_steps: UNDO_STEPS }
    }
}

impl Storage {
    /// The size limit in bytes; None: no limit.
    pub fn cache_bytes(&self) -> Option<u64> {
        (self.cache_gb > 0.0).then(|| (self.cache_gb * 1024.0 * 1024.0 * 1024.0) as u64)
    }
}

pub const CACHE_GB: f64 = music_model::song_cache::DEFAULT_GB;
pub const CACHE_GB_MAX: f64 = 1000.0;
pub const UNDO_STEPS: u32 = 200;
/// A project never keeps more: the model keeps this many while the project is open.
pub const UNDO_STEPS_MAX: u32 = music_model::commands::HISTORY_KEEP as u32;
pub const IDLE_MINUTES: u32 = 2;
pub const BACKUPS: u32 = 10;
pub const BACKUPS_MAX: u32 = 200;
pub const MCP_PORT: u16 = 7391;
pub const BUFFER_MIN: i64 = 16;
pub const BUFFER_MAX: i64 = 16384;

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
    let has = |d: &Path| d.join("tools/music/daw/worker.py").exists() || music_model::paths::installed_code(d);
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

/// A list of folder paths (or one path) under `key`.
fn folders(d: &toml::Table, key: &str, base: &Path, name: &str) -> Result<Vec<PathBuf>, String> {
    let bad = || format!("{name}: {key} must be a list of folder paths in quotes");
    match d.get(key) {
        None => Ok(vec![]),
        Some(toml::Value::Array(a)) => a.iter().map(|v| path_of(v, base).ok_or_else(bad)).collect(),
        Some(v) => path_of(v, base).map(|p| vec![p]).ok_or_else(bad),
    }
}

fn blocked(d: &toml::Table, name: &str) -> Result<Vec<String>, String> {
    let bad = || format!("{name}: blocked_plugins must be a list of plugin ids in quotes");
    match d.get("blocked_plugins") {
        None => Ok(vec![]),
        Some(toml::Value::Array(a)) => a
            .iter()
            .map(|v| match v {
                toml::Value::String(s) if !s.trim().is_empty() => Ok(s.trim().to_string()),
                _ => Err(bad()),
            })
            .collect(),
        Some(_) => Err(bad()),
    }
}

fn table<'a>(d: &'a toml::Table, key: &str, name: &str) -> Result<Option<&'a toml::Table>, String> {
    match d.get(key) {
        None => Ok(None),
        Some(toml::Value::Table(t)) => Ok(Some(t)),
        Some(_) => Err(format!("{name}: {key} must be a table, like [{key}]")),
    }
}

fn only_keys(t: &toml::Table, table: &str, keys: &[&str], name: &str) -> Result<(), String> {
    match t.keys().find(|k| !keys.contains(&k.as_str())) {
        Some(k) => Err(format!("{name}: unknown setting {table}.{k}; {table} settings: {}", keys.join(", "))),
        None => Ok(()),
    }
}

fn audio_of(d: &toml::Table, name: &str) -> Result<Audio, String> {
    let Some(t) = table(d, "audio", name)? else { return Ok(Audio::default()) };
    only_keys(t, "audio", &["output", "buffer"], name)?;
    let output = match t.get("output") {
        None => None,
        Some(toml::Value::String(s)) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Some(_) => return Err(format!("{name}: audio.output must be a device name in quotes")),
    };
    let buffer = match t.get("buffer") {
        None => None,
        Some(v) => match v.as_integer() {
            Some(n @ BUFFER_MIN..=BUFFER_MAX) => Some(n as u32),
            _ => return Err(format!("{name}: audio.buffer must be a number of frames from {BUFFER_MIN} to {BUFFER_MAX}")),
        },
    };
    Ok(Audio { output, buffer })
}

fn auth_of(t: Option<&toml::Table>, which: &str, name: &str) -> Result<(Auth, Option<String>, Option<String>), String> {
    let Some(t) = t else { return Ok((Auth::default(), None, None)) };
    only_keys(t, &format!("agent.{which}"), &["auth", "model", "effort"], name)?;
    let auth = match t.get("auth").map(|v| v.as_str()) {
        None => Auth::default(),
        Some(Some("subscription")) => Auth::Subscription,
        Some(Some("key")) => Auth::Key,
        Some(_) => return Err(format!("{name}: agent.{which}.auth must be \"subscription\" or \"key\"")),
    };
    let model = match t.get("model").map(|v| v.as_str()) {
        None => None,
        Some(Some(m)) if model_ok(m) => Some(m.to_string()),
        Some(_) => return Err(format!("{name}: agent.{which}.model must be a model name such as \"claude-opus-5-5\"")),
    };
    let effort = match t.get("effort").map(|v| v.as_str()) {
        None => None,
        Some(Some(e)) if effort_ok(e) => Some(e.to_string()),
        Some(_) => return Err(format!("{name}: agent.{which}.effort must be a level such as \"high\"")),
    };
    Ok((auth, model, effort))
}

fn agent_of(d: &toml::Table, name: &str) -> Result<Agent, String> {
    let Some(t) = table(d, "agent", name)? else { return Ok(Agent::default()) };
    only_keys(t, "agent", &["use", "daily_limit", "play", "record", "claude", "codex", "openrouter", "ollama", "lmstudio"], name)?;
    let flag = |key: &str, default: bool| -> Result<bool, String> {
        match t.get(key) {
            None => Ok(default),
            Some(v) => v.as_bool().ok_or_else(|| format!("{name}: agent.{key} must be true or false")),
        }
    };
    let (play, record) = (flag("play", true)?, flag("record", false)?);
    let use_ = match t.get("use").map(|v| v.as_str()) {
        None => None,
        Some(Some(s)) if AGENT_IDS.contains(&s) => Some(s.to_string()),
        Some(_) => return Err(format!("{name}: agent.use must be \"claude\", \"codex\", \"openrouter\", \"ollama\" or \"lmstudio\"")),
    };
    let mut builtin_models = std::collections::BTreeMap::new();
    for which in BUILTIN {
        let Some(b) = table(t, which, name)? else { continue };
        only_keys(b, &format!("agent.{which}"), &["model"], name)?;
        match b.get("model").map(|v| v.as_str()) {
            None => {}
            Some(Some(m)) if model_ok(m) => {
                builtin_models.insert(which.to_string(), m.to_string());
            }
            Some(_) => return Err(format!("{name}: agent.{which}.model must be a model name such as \"qwen2.5:7b\"")),
        }
    }
    let daily_limit = match t.get("daily_limit") {
        None => None,
        Some(v) => match v.as_float().or_else(|| v.as_integer().map(|n| n as f64)) {
            Some(n) if limit_ok(n) => Some(n),
            _ => return Err(format!("{name}: agent.daily_limit must be an amount of US dollars above 0 and at most {DAILY_LIMIT_MAX}")),
        },
    };
    let (claude, claude_model, claude_effort) = auth_of(table(t, "claude", name)?, "claude", name)?;
    let (codex, codex_model, codex_effort) = auth_of(table(t, "codex", name)?, "codex", name)?;
    Ok(Agent { use_, play, record, claude, codex, claude_model, codex_model, claude_effort, codex_effort, daily_limit, builtin_models })
}

fn versions_of(d: &toml::Table, name: &str) -> Result<Versions, String> {
    let Some(t) = table(d, "versions", name)? else { return Ok(Versions::default()) };
    only_keys(t, "versions", &["git", "idle_minutes", "backups"], name)?;
    let git = match t.get("git") {
        None => None,
        Some(toml::Value::Boolean(b)) => Some(*b),
        Some(_) => return Err(format!("{name}: versions.git must be true or false")),
    };
    let idle_minutes = match t.get("idle_minutes") {
        None => IDLE_MINUTES,
        Some(v) => match v.as_integer() {
            Some(n @ 1..=120) => n as u32,
            _ => return Err(format!("{name}: versions.idle_minutes must be a number of minutes from 1 to 120")),
        },
    };
    let backups = match t.get("backups") {
        None => BACKUPS,
        Some(v) => match v.as_integer() {
            Some(n @ 0..=200) => n as u32,
            _ => return Err(format!("{name}: versions.backups must be a number of copies from 0 to {BACKUPS_MAX}")),
        },
    };
    Ok(Versions { git, idle_minutes, backups })
}

fn storage_of(d: &toml::Table, name: &str) -> Result<Storage, String> {
    let Some(t) = table(d, "storage", name)? else { return Ok(Storage::default()) };
    only_keys(t, "storage", &["cache_gb", "undo_steps"], name)?;
    let cache_gb = match t.get("cache_gb") {
        None => CACHE_GB,
        Some(v) => match v.as_float().or(v.as_integer().map(|n| n as f64)) {
            Some(n) if (0.0..=CACHE_GB_MAX).contains(&n) => n,
            _ => return Err(format!("{name}: storage.cache_gb must be a number of GB from 0 (no limit) to {CACHE_GB_MAX}")),
        },
    };
    let undo_steps = match t.get("undo_steps") {
        None => UNDO_STEPS,
        Some(v) => match v.as_integer() {
            Some(n) if (1..=UNDO_STEPS_MAX as i64).contains(&n) => n as u32,
            _ => return Err(format!("{name}: storage.undo_steps must be a number of steps from 1 to {UNDO_STEPS_MAX}")),
        },
    };
    Ok(Storage { cache_gb, undo_steps })
}

fn shortcuts_of(d: &toml::Table, name: &str) -> Result<std::collections::BTreeMap<String, String>, String> {
    let mut out = std::collections::BTreeMap::new();
    let Some(t) = table(d, "shortcuts", name)? else { return Ok(out) };
    for (k, v) in t {
        if !shortcut_id_ok(k) {
            return Err(format!("{name}: shortcuts.{k} is not a command name"));
        }
        match v {
            toml::Value::String(s) if shortcut_key_ok(s) => {
                out.insert(k.clone(), s.clone());
            }
            _ => return Err(format!("{name}: shortcuts.{k} must be a key in quotes, like \"Ctrl+B\" (or \"\" for none)")),
        }
    }
    Ok(out)
}

fn theme_of(d: &toml::Table, name: &str) -> Result<Theme, String> {
    let Some(t) = table(d, "theme", name)? else { return Ok(Theme::default()) };
    only_keys(t, "theme", &["mode", "accent"], name)?;
    let mode = match t.get("mode") {
        None => "dark".to_string(),
        Some(toml::Value::String(s)) if THEME_MODES.contains(&s.as_str()) => s.clone(),
        Some(_) => return Err(format!("{name}: theme.mode must be \"dark\" or \"light\"")),
    };
    let accent = match t.get("accent") {
        None => None,
        Some(toml::Value::String(s)) if accent_ok(s) => Some(s.to_lowercase()),
        Some(_) => return Err(format!("{name}: theme.accent must be a colour like \"#4fb6c4\"")),
    };
    Ok(Theme { mode, accent })
}

fn windows_of(d: &toml::Table, name: &str) -> Result<std::collections::BTreeMap<String, Place>, String> {
    let mut out = std::collections::BTreeMap::new();
    let Some(t) = table(d, "windows", name)? else { return Ok(out) };
    only_keys(t, "windows", &WINDOW_PLACES, name)?;
    for (panel, v) in t {
        let w = v.as_table().ok_or_else(|| format!("{name}: windows.{panel} must be a table, like [windows.{panel}]"))?;
        only_keys(w, &format!("windows.{panel}"), &["x", "y", "w", "h"], name)?;
        let n = |k: &str, lo: i64, hi: i64| -> Result<i64, String> {
            match w.get(k).and_then(|v| v.as_integer()) {
                Some(n) if (lo..=hi).contains(&n) => Ok(n),
                _ => Err(format!("{name}: windows.{panel}.{k} must be a whole number from {lo} to {hi}")),
            }
        };
        let (lo, hi) = (-WINDOW_MAX, WINDOW_MAX);
        out.insert(panel.clone(), Place { x: n("x", lo, hi)? as i32, y: n("y", lo, hi)? as i32, w: n("w", WINDOW_MIN, WINDOW_MAX)? as u32, h: n("h", WINDOW_MIN, WINDOW_MAX)? as u32 });
    }
    Ok(out)
}

impl Settings {
    pub fn load() -> Result<Settings, String> {
        Settings::load_from(&settings_file(), &code_folder())
    }

    /// The file read again, so a change made in the settings window shows at once. `tools`,
    /// `mcp_port` and the code folder stay what this run started with: the engine, the server and
    /// the workers already use them. An unreadable file leaves `self`.
    pub fn refreshed(&self) -> Settings {
        match Settings::load() {
            Ok(mut s) => {
                s.tools = self.tools.clone();
                s.mcp_port = self.mcp_port;
                s.code = self.code.clone();
                s
            }
            Err(_) => self.clone(),
        }
    }

    pub fn load_from(file: &Path, code: &Path) -> Result<Settings, String> {
        let text = if file.exists() { Some(std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?) } else { None };
        Settings::from_text(text.as_deref(), file, code)
    }

    /// The settings in `text` (the content of `file`; None when there is no file).
    pub fn from_text(text: Option<&str>, file: &Path, code: &Path) -> Result<Settings, String> {
        let base = file.parent().unwrap_or(Path::new(".")).to_path_buf();
        let d: toml::Table = match text {
            Some(t) => t.parse().map_err(|e| format!("{}: not valid TOML: {e}", file.display()))?,
            None => toml::Table::new(),
        };
        let name = file.display().to_string();
        let tools = match d.get("tools").and_then(|v| path_of(v, &base)) {
            Some(p) => p,
            None => match std::env::var("PAPERWING_MUSIC_TOOLS") {
                Ok(p) if !p.is_empty() => PathBuf::from(p),
                _ => PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_default()).join("music-editor").join("tools"),
            },
        };
        let projects = d.get("projects").and_then(|v| path_of(v, &base)).unwrap_or_else(default_projects);
        let mut song_folders = folders(&d, "song_folders", &base, &name)?;
        if song_folders.is_empty() {
            song_folders.push(code.join("tools").join("music").join("songs"));
        }
        let reports = d.get("reports").and_then(|v| path_of(v, &base)).unwrap_or_else(|| music_model::paths::default_reports(code));
        let mcp_port = match d.get("mcp_port") {
            None => MCP_PORT,
            Some(v) => match v.as_integer() {
                Some(n @ 1..=65535) => n as u16,
                _ => return Err(format!("{name}: mcp_port must be a port number from 1 to 65535")),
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
        let update_url = match d.get("update_url") {
            None => None,
            Some(toml::Value::String(u)) if u.trim().is_empty() => None,
            Some(toml::Value::String(u)) if update_url_ok(u) => Some(u.trim().to_string()),
            Some(_) => return Err(format!("{name}: update_url must be an https:// address (or http:// to 127.0.0.1)")),
        };
        Ok(Settings {
            update_url,
            tools,
            projects,
            song_folders,
            reports,
            code: code.to_path_buf(),
            mcp_port,
            playback,
            sample_folders: folders(&d, "sample_folders", &base, &name)?,
            instrument_folders: folders(&d, "instrument_folders", &base, &name)?,
            plugin_folders: folders(&d, "plugin_folders", &base, &name)?,
            blocked_plugins: blocked(&d, &name)?,
            audio: audio_of(&d, &name)?,
            agent: agent_of(&d, &name)?,
            versions: versions_of(&d, &name)?,
            storage: storage_of(&d, &name)?,
            shortcuts: shortcuts_of(&d, &name)?,
            theme: theme_of(&d, &name)?,
            windows: windows_of(&d, &name)?,
        })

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

    /// The folder the agent adapters are installed in (`<tools>\agents`).
    pub fn agents_folder(&self) -> PathBuf {
        self.tools.join("agents")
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

    /// Every setting as the settings window shows it. Paths have forward slashes, as the file
    /// stores them.
    pub fn to_json(&self, file: &Path) -> serde_json::Value {
        let list = |v: &[PathBuf]| v.iter().map(|x| posix(x)).collect::<Vec<_>>();
        serde_json::json!({
            "file": posix(file),
            "tools": posix(&self.tools),
            "projects": posix(&self.projects),
            "reports": posix(&self.reports),
            "song_folders": list(&self.song_folders),
            "sample_folders": list(&self.sample_folders),
            "instrument_folders": list(&self.instrument_folders),
            "plugin_folders": list(&self.plugin_folders),
            "blocked_plugins": self.blocked_plugins,
            "mcp_port": self.mcp_port,
            "audio": { "output": self.audio.output, "buffer": self.audio.buffer },
            "agent": {
                "use": self.agent.use_.clone().unwrap_or_else(|| "claude".into()),
                "daily_limit": self.agent.daily_limit,
                "play": self.agent.play,
                "record": self.agent.record,
                "claude": { "auth": self.agent.claude.id(), "model": self.agent.model("claude"), "effort": self.agent.effort("claude") },
                "codex": { "auth": self.agent.codex.id(), "model": self.agent.model("codex"), "effort": self.agent.effort("codex") },
                "openrouter": { "model": self.agent.model("openrouter") },
                "ollama": { "model": self.agent.model("ollama") },
                "lmstudio": { "model": self.agent.model("lmstudio") },
            },
            "versions": { "git": self.versions.git, "idle_minutes": self.versions.idle_minutes, "backups": self.versions.backups },
            "storage": { "cache_gb": self.storage.cache_gb, "undo_steps": self.storage.undo_steps },
            "update_url": self.update_url,
            "shortcuts": self.shortcuts,
            "theme": { "mode": self.theme.mode, "accent": self.theme.accent },
            "windows": self.windows.iter().map(|(k, p)| (k.clone(), serde_json::json!({ "x": p.x, "y": p.y, "w": p.w, "h": p.h }))).collect::<serde_json::Map<_, _>>(),
        })
    }
}

/// A path with forward slashes, as the settings file writes it.
pub fn posix(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

// ------------------------------------------------------------------ writing

/// The settings window's changes to the file. `patch` is an object with any of the settings
/// (`projects`, `plugin_folders`, `audio: { output, buffer }`, ...); `null` removes a setting so its
/// default applies. The file's comments and other keys stay as they are. Nothing is written when a
/// value is wrong or the result would not read back.
pub fn write_patch(file: &Path, code: &Path, patch: &serde_json::Value) -> Result<(), String> {
    use serde_json::Value as J;
    let obj = patch.as_object().ok_or("The settings change must be an object.")?;
    let name = file.display().to_string();
    let text = if file.exists() { std::fs::read_to_string(file).map_err(|e| format!("{name}: {e}"))? } else { String::new() };
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| format!("{name}: not valid TOML: {e}"))?;
    for (k, v) in obj {
        match k.as_str() {
            "tools" | "projects" | "reports" => put(doc.as_table_mut(), k, one_path(k, v)?),
            "sample_folders" | "instrument_folders" | "plugin_folders" | "song_folders" => put(doc.as_table_mut(), k, path_list(k, v)?),
            "blocked_plugins" => put(doc.as_table_mut(), k, id_list(k, v)?),
            "mcp_port" => put(
                doc.as_table_mut(),
                k,
                match v {
                    J::Null => None,
                    J::Number(n) if n.as_i64().is_some_and(|n| (1..=65535).contains(&n)) => Some(toml_edit::value(n.as_i64().unwrap())),
                    _ => return Err("mcp_port must be a port number from 1 to 65535.".into()),
                },
            ),
            "update_url" => put(
                doc.as_table_mut(),
                k,
                match v {
                    J::Null => None,
                    J::String(u) if u.trim().is_empty() => None,
                    J::String(u) if update_url_ok(u) => Some(toml_edit::value(u.trim())),
                    _ => return Err("That is not an https:// address.".into()),
                },
            ),
            "audio" => {
                let o = sub(k, v, &["output", "buffer"])?;
                let t = child(doc.as_table_mut(), "audio");
                for (kk, vv) in o {
                    put(
                        t,
                        kk,
                        match (kk.as_str(), vv) {
                            (_, J::Null) => None,
                            ("output", J::String(s)) if !s.trim().is_empty() => Some(toml_edit::value(s.trim())),
                            ("output", _) => return Err("audio.output must be a device name.".into()),
                            (_, J::Number(n)) if n.as_i64().is_some_and(|n| (BUFFER_MIN..=BUFFER_MAX).contains(&n)) => Some(toml_edit::value(n.as_i64().unwrap())),
                            _ => return Err(format!("audio.buffer must be a number of frames from {BUFFER_MIN} to {BUFFER_MAX}.")),
                        },
                    );
                }
                tidy(doc.as_table_mut(), "audio");
            }
            "agent" => {
                let o = sub(k, v, &["use", "daily_limit", "play", "record", "claude", "codex", "openrouter", "ollama", "lmstudio"])?;
                for (kk, vv) in o {
                    match (kk.as_str(), vv) {
                        ("use", J::Null) => put(child(doc.as_table_mut(), "agent"), "use", None),
                        ("use", J::String(s)) if AGENT_IDS.contains(&s.as_str()) => put(child(doc.as_table_mut(), "agent"), "use", Some(toml_edit::value(s.as_str()))),
                        ("use", _) => return Err("No such agent.".into()),
                        ("play" | "record", J::Null) => put(child(doc.as_table_mut(), "agent"), kk, None),
                        ("play" | "record", J::Bool(b)) => put(child(doc.as_table_mut(), "agent"), kk, Some(toml_edit::value(*b))),
                        ("play" | "record", _) => return Err(format!("agent.{kk} must be true or false.")),
                        ("daily_limit", J::Null) => put(child(doc.as_table_mut(), "agent"), "daily_limit", None),
                        ("daily_limit", J::Number(n)) if n.as_f64().is_some_and(limit_ok) => {
                            put(child(doc.as_table_mut(), "agent"), "daily_limit", Some(toml_edit::value(n.as_f64().unwrap())))
                        }
                        ("daily_limit", _) => return Err(format!("The limit must be above 0 and at most {DAILY_LIMIT_MAX}.")),
                        (which, vv) => {
                            let fields: &[&str] = if BUILTIN.contains(&which) { &["model"] } else { &["auth", "model", "effort"] };
                            let a = sub(&format!("agent.{which}"), vv, fields)?;
                            for (field, val) in a {
                                let item = match (field.as_str(), val) {
                                    (_, J::Null) => None,
                                    ("auth", J::String(s)) if s == "subscription" || s == "key" => Some(toml_edit::value(s.as_str())),
                                    ("auth", _) => return Err(format!("agent.{which}.auth must be subscription or key.")),
                                    ("model", J::String(s)) if model_ok(s.trim()) => Some(toml_edit::value(s.trim())),
                                    ("effort", J::String(s)) if effort_ok(s.trim()) => Some(toml_edit::value(s.trim())),
                                    ("effort", _) => return Err("That is not an effort level.".into()),
                                    _ => return Err("That is not a model name.".into()),
                                };
                                put(child(child(doc.as_table_mut(), "agent"), which), field, item);
                            }
                            tidy(child(doc.as_table_mut(), "agent"), which);
                        }
                    }
                }
                tidy(doc.as_table_mut(), "agent");
            }
            "versions" => {
                let o = sub(k, v, &["git", "idle_minutes", "backups"])?;
                let t = child(doc.as_table_mut(), "versions");
                for (kk, vv) in o {
                    put(
                        t,
                        kk,
                        match (kk.as_str(), vv) {
                            (_, J::Null) => None,
                            ("git", J::Bool(b)) => Some(toml_edit::value(*b)),
                            ("git", _) => return Err("versions.git must be true or false.".into()),
                            ("backups", J::Number(n)) if n.as_i64().is_some_and(|n| (0..=BACKUPS_MAX as i64).contains(&n)) => Some(toml_edit::value(n.as_i64().unwrap())),
                            ("backups", _) => return Err(format!("versions.backups must be a number of copies from 0 to {BACKUPS_MAX}.")),
                            (_, J::Number(n)) if n.as_i64().is_some_and(|n| (1..=120).contains(&n)) => Some(toml_edit::value(n.as_i64().unwrap())),
                            _ => return Err("versions.idle_minutes must be a number of minutes from 1 to 120.".into()),
                        },
                    );
                }
                tidy(doc.as_table_mut(), "versions");
            }
            "shortcuts" => {
                // null: every key back to its own; { id: null } one key back; { id: "" } no key
                match v {
                    J::Null => {
                        doc.as_table_mut().remove("shortcuts");
                    }
                    J::Object(o) => {
                        for (id, key) in o {
                            if !shortcut_id_ok(id) {
                                return Err(format!("{id} is not a command name."));
                            }
                            let t = child(doc.as_table_mut(), "shortcuts");
                            match key {
                                J::Null => put(t, id, None),
                                J::String(s) if shortcut_key_ok(s) => put(t, id, Some(toml_edit::value(s.as_str()))),
                                _ => return Err(format!("The key for {id} must be text like Ctrl+B.")),
                            }
                        }
                        tidy(doc.as_table_mut(), "shortcuts");
                    }
                    _ => return Err("shortcuts must be an object.".into()),
                }
            }
            "theme" => {
                let o = sub(k, v, &["mode", "accent"])?;
                let t = child(doc.as_table_mut(), "theme");
                for (kk, vv) in o {
                    put(
                        t,
                        kk,
                        match (kk.as_str(), vv) {
                            (_, J::Null) => None,
                            ("mode", J::String(s)) if THEME_MODES.contains(&s.as_str()) => Some(toml_edit::value(s.as_str())),
                            ("mode", _) => return Err("theme.mode must be dark or light.".into()),
                            (_, J::String(s)) if accent_ok(s) => Some(toml_edit::value(s.to_lowercase())),
                            _ => return Err("theme.accent must be a colour like #4fb6c4.".into()),
                        },
                    );
                }
                tidy(doc.as_table_mut(), "theme");
            }
            "windows" => {
                let o = sub(k, v, &WINDOW_PLACES)?;
                for (panel, place) in o {
                    match place {
                        J::Null => {
                            if let Some(t) = doc.as_table_mut().get_mut("windows").and_then(|i| i.as_table_mut()) {
                                t.remove(panel);
                            }
                        }
                        J::Object(p) => {
                            let w = child(child(doc.as_table_mut(), "windows"), panel);
                            for f in ["x", "y", "w", "h"] {
                                let (lo, hi) = if f == "w" || f == "h" { (WINDOW_MIN, WINDOW_MAX) } else { (-WINDOW_MAX, WINDOW_MAX) };
                                match p.get(f) {
                                    Some(J::Number(n)) if n.as_i64().is_some_and(|n| (lo..=hi).contains(&n)) => {
                                        w.insert(f, toml_edit::value(n.as_i64().unwrap()));
                                    }
                                    _ => return Err(format!("windows.{panel}.{f} must be a whole number from {lo} to {hi}.")),
                                }
                            }
                        }
                        _ => return Err(format!("windows.{panel} must be an object with x, y, w and h.")),
                    }
                }
                if let Some(t) = doc.as_table_mut().get_mut("windows").and_then(|i| i.as_table_mut()) {
                    t.set_implicit(true);
                }
                tidy(doc.as_table_mut(), "windows");
            }
            "preset_favourites" => {
                let o = v.as_object().ok_or("preset_favourites must be an object.")?;
                for (id, list) in o {
                    let names: Vec<&str> = match list {
                        J::Null => vec![],
                        J::Array(a) => a.iter().map(|x| x.as_str().filter(|s| !s.is_empty())).collect::<Option<Vec<_>>>().ok_or("preset_favourites: each list holds preset names.")?,
                        _ => return Err("preset_favourites: each plugin has a list of preset names.".into()),
                    };
                    let t = child(doc.as_table_mut(), "preset_favourites");
                    if names.is_empty() {
                        t.remove(id);
                    } else {
                        let mut arr = toml_edit::Array::new();
                        for n in names {
                            arr.push(n);
                        }
                        t.insert(id, toml_edit::value(arr));
                    }
                }
                tidy(doc.as_table_mut(), "preset_favourites");
            }
            _ => return Err(format!("No setting {k}.")),
        }
    }
    let out = doc.to_string();
    // the file must read back
    Settings::from_text(Some(&out), file, code)?;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    music_model::durable::write(file, &file.with_extension("toml.tmp"), out.as_bytes()).map_err(|e| format!("{name}: {e}"))
}

/// The presets starred for plugin `id` in the settings `file`, in the order starred. A missing or
/// unreadable file has none.
pub fn favourites(file: &Path, id: &str) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(file) else { return vec![] };
    let Ok(d) = text.parse::<toml::Table>() else { return vec![] };
    d.get("preset_favourites")
        .and_then(|t| t.get(id))
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default()
}

/// Star (`on`) or unstar preset `name` of plugin `id` in the settings `file`. Returns the plugin's
/// favourites after the change.
pub fn set_favourite(file: &Path, code: &Path, id: &str, name: &str, on: bool) -> Result<Vec<String>, String> {
    if id.is_empty() || name.is_empty() {
        return Err("A favourite needs a plugin and a preset name.".into());
    }
    let mut list = favourites(file, id);
    list.retain(|n| n != name);
    if on {
        list.push(name.to_string());
    }
    write_patch(file, code, &serde_json::json!({ "preset_favourites": { id: list } }))?;
    Ok(favourites(file, id))
}

fn sub<'a>(key: &str, v: &'a serde_json::Value, allowed: &[&str]) -> Result<&'a serde_json::Map<String, serde_json::Value>, String> {
    let o = v.as_object().ok_or_else(|| format!("{key} must be an object."))?;
    match o.keys().find(|k| !allowed.contains(&k.as_str())) {
        Some(k) => Err(format!("No setting {key}.{k}.")),
        None => Ok(o),
    }
}

fn one_path(key: &str, v: &serde_json::Value) -> Result<Option<toml_edit::Item>, String> {
    match v {
        serde_json::Value::Null => Ok(None),
        serde_json::Value::String(s) if !s.trim().is_empty() => Ok(Some(toml_edit::value(s.trim().replace('\\', "/")))),
        _ => Err(format!("{key} must be a folder path.")),
    }
}

fn path_list(key: &str, v: &serde_json::Value) -> Result<Option<toml_edit::Item>, String> {
    match v {
        serde_json::Value::Null => Ok(None),
        serde_json::Value::Array(a) => {
            let mut arr = toml_edit::Array::new();
            for x in a {
                match x {
                    serde_json::Value::String(s) if !s.trim().is_empty() => arr.push(s.trim().replace('\\', "/")),
                    _ => return Err(format!("{key} must be a list of folder paths.")),
                }
            }
            Ok(Some(toml_edit::value(arr)))
        }
        _ => Err(format!("{key} must be a list of folder paths.")),
    }
}

/// A list of plugin ids, each once, in the order given. An empty list removes the key.
fn id_list(key: &str, v: &serde_json::Value) -> Result<Option<toml_edit::Item>, String> {
    match v {
        serde_json::Value::Null => Ok(None),
        serde_json::Value::Array(a) => {
            let mut seen: Vec<String> = vec![];
            for x in a {
                match x {
                    serde_json::Value::String(s) if !s.trim().is_empty() => {
                        if !seen.iter().any(|y| y == s.trim()) {
                            seen.push(s.trim().to_string());
                        }
                    }
                    _ => return Err(format!("{key} must be a list of plugin ids.")),
                }
            }
            if seen.is_empty() {
                return Ok(None);
            }
            let mut arr = toml_edit::Array::new();
            for s in seen {
                arr.push(s);
            }
            Ok(Some(toml_edit::value(arr)))
        }
        _ => Err(format!("{key} must be a list of plugin ids.")),
    }
}

/// Set `key` to `item`, or remove it.
fn put(t: &mut toml_edit::Table, key: &str, item: Option<toml_edit::Item>) {
    match item {
        Some(i) => {
            t.insert(key, i);
        }
        None => {
            t.remove(key);
        }
    }
}

/// The table `key` in `t`, made when it is missing.
fn child<'a>(t: &'a mut toml_edit::Table, key: &str) -> &'a mut toml_edit::Table {
    if !t.get(key).is_some_and(|i| i.is_table()) {
        t.insert(key, toml_edit::Item::Table(toml_edit::Table::new()));
    }
    t[key].as_table_mut().unwrap()
}

/// Drop table `key` of `t` when nothing is left in it.
fn tidy(t: &mut toml_edit::Table, key: &str) {
    if t.get(key).and_then(|i| i.as_table()).is_some_and(|c| c.is_empty()) {
        t.remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("settings-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn load(file: &Path) -> Settings {
        Settings::load_from(file, Path::new("C:/code")).unwrap()
    }

    /// A code folder that looks like an install folder (`installed_code`).
    fn install_folder(d: &Path) -> PathBuf {
        let code = d.join("Music editor");
        std::fs::create_dir_all(code.join("tools/music/sound_recipes")).unwrap();
        std::fs::create_dir_all(code.join("docs/guide")).unwrap();
        std::fs::write(code.join("docs/guide/index.md"), "").unwrap();
        assert!(music_model::paths::installed_code(&code));
        code
    }

    #[test]
    fn an_installed_app_uses_the_tools_folder_in_the_file() {
        let d = dir("installed_tools");
        let code = install_folder(&d);
        let file = d.join("settings.toml");
        std::fs::write(&file, "tools = \"D:/some where/tools\"
sample_folders = []
").unwrap();
        let s = Settings::load_from(&file, &code).unwrap();
        assert_eq!(s.tools, PathBuf::from("D:/some where/tools"));
        assert_eq!(s.code, code);
        assert!(s.sample_folders.is_empty());
        // adding a sample folder writes to that file and leaves the tools key alone
        write_patch(&file, &code, &serde_json::json!({ "sample_folders": ["E:/My samples"] })).unwrap();
        let s = Settings::load_from(&file, &code).unwrap();
        assert_eq!(s.tools, PathBuf::from("D:/some where/tools"));
        assert_eq!(s.sample_folders, vec![PathBuf::from("E:/My samples")]);
    }

    #[test]
    fn with_no_tools_key_the_tools_folder_is_the_one_in_local_app_data() {
        let d = dir("installed_default");
        let code = install_folder(&d);
        let file = d.join("settings.toml");
        std::fs::write(&file, "sample_folders = [\"E:/My samples\"]
").unwrap();
        let s = Settings::load_from(&file, &code).unwrap();
        if std::env::var("PAPERWING_MUSIC_TOOLS").is_err() {
            assert_eq!(s.tools, PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_default()).join("music-editor").join("tools"));
        }
        // a missing file reads the same way, so an unrelated settings file gives this folder
        let missing = Settings::load_from(&d.join("no such file.toml"), &code).unwrap();
        assert_eq!(missing.tools, s.tools);
    }

    #[test]
    fn storage_reads_its_limits_and_refuses_wrong_ones() {
        let d = dir("storage");
        let f = d.join("settings.toml");
        assert_eq!(load(&f).storage, Storage { cache_gb: 5.0, undo_steps: 200 });
        assert_eq!(load(&f).storage.cache_bytes(), Some(5 * 1024 * 1024 * 1024));
        std::fs::write(&f, "[storage]\ncache_gb = 0.5\nundo_steps = 50\n").unwrap();
        let s = load(&f);
        assert_eq!(s.storage, Storage { cache_gb: 0.5, undo_steps: 50 });
        assert_eq!(s.to_json(&f)["storage"], serde_json::json!({ "cache_gb": 0.5, "undo_steps": 50 }));
        // a whole number of GB, and 0 for no limit
        std::fs::write(&f, "[storage]\ncache_gb = 0\n").unwrap();
        assert_eq!(load(&f).storage.cache_bytes(), None);
        for (text, want) in [
            ("[storage]\ncache_gb = -1\n", "storage.cache_gb must be a number of GB"),
            ("[storage]\ncache_gb = \"5\"\n", "storage.cache_gb must be a number of GB"),
            ("[storage]\nundo_steps = 0\n", "storage.undo_steps must be a number of steps from 1 to 500"),
            ("[storage]\nundo_steps = 501\n", "storage.undo_steps must be a number of steps from 1 to 500"),
            ("[storage]\ndays = 3\n", "unknown setting storage.days"),
        ] {
            std::fs::write(&f, text).unwrap();
            let e = Settings::load_from(&f, Path::new("code")).unwrap_err();
            assert!(e.contains(want), "{text}: {e}");
        }
        // the model's reader takes the table too
        std::fs::write(&f, "[storage]\ncache_gb = 2\n").unwrap();
        assert!(music_model::settings::load(Some(&f)).is_ok());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_missing_file_reads_as_the_defaults() {
        let d = dir("none");
        let s = load(&d.join("settings.toml"));
        assert_eq!(s.mcp_port, MCP_PORT);
        assert!(s.sample_folders.is_empty() && s.plugin_folders.is_empty());
        assert_eq!(s.audio, Audio::default());
        assert_eq!(s.agent, Agent::default());
        assert_eq!(s.versions, Versions { git: None, idle_minutes: 2, backups: 10 });
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_agent_may_play_by_default_and_not_record() {
        let d = dir("transport");
        let f = d.join("settings.toml");
        let s = load(&f);
        assert!(s.agent.play && !s.agent.record);
        let j = s.to_json(&f);
        assert_eq!(j["agent"]["play"], true);
        assert_eq!(j["agent"]["record"], false);
        write_patch(&f, Path::new("C:/code"), &json!({ "agent": { "record": true, "play": false } })).unwrap();
        let s = load(&f);
        assert!(!s.agent.play && s.agent.record);
        // null puts the defaults back and leaves no empty table
        write_patch(&f, Path::new("C:/code"), &json!({ "agent": { "record": null, "play": null } })).unwrap();
        let s = load(&f);
        assert!(s.agent.play && !s.agent.record);
        assert!(!std::fs::read_to_string(&f).unwrap().contains("[agent]"));
        assert!(write_patch(&f, Path::new("C:/code"), &json!({ "agent": { "record": "yes" } })).is_err());
        let _ = std::fs::remove_dir_all(d);
    }

    /// Every key: write it through the settings window's path, read it back with the reader.
    #[test]
    fn every_key_round_trips() {
        let d = dir("round");
        let f = d.join("settings.toml");
        let patch = json!({
            "tools": "D:/Tools/music",
            "projects": "D:/Songs/projects",
            "reports": "D:/Songs/reports",
            "sample_folders": ["E:/Samples", "F:/More samples"],
            "plugin_folders": ["C:/Program Files/Common Files/VST3", "D:/Plugins"],
            "blocked_plugins": ["vst3:AAAA", "clap:com.x.y", "vst3:AAAA"],
            "song_folders": ["D:/Songs/loose"],
            "mcp_port": 7500,
            "audio": { "output": "Speakers (USB DAC)", "buffer": 256 },
            "agent": { "use": "codex", "daily_limit": 2.5, "play": false, "record": true, "claude": { "auth": "key", "model": "claude-sonnet-5-5", "effort": "high" }, "codex": { "auth": "subscription" } },
            "versions": { "git": false, "idle_minutes": 5, "backups": 3 },
        });
        write_patch(&f, Path::new("C:/code"), &patch).unwrap();
        let s = load(&f);
        assert_eq!(s.tools, PathBuf::from("D:/Tools/music"));
        assert_eq!(s.projects, PathBuf::from("D:/Songs/projects"));
        assert_eq!(s.reports, PathBuf::from("D:/Songs/reports"));
        assert_eq!(s.sample_folders, vec![PathBuf::from("E:/Samples"), PathBuf::from("F:/More samples")]);
        assert_eq!(s.plugin_folders, vec![PathBuf::from("C:/Program Files/Common Files/VST3"), PathBuf::from("D:/Plugins")]);
        assert_eq!(s.song_folders, vec![PathBuf::from("D:/Songs/loose")]);
        assert_eq!(s.blocked_plugins, vec!["vst3:AAAA".to_string(), "clap:com.x.y".to_string()], "each id once");
        assert_eq!(s.mcp_port, 7500);
        assert_eq!(s.audio, Audio { output: Some("Speakers (USB DAC)".into()), buffer: Some(256) });
        assert_eq!(
            s.agent,
            Agent {
                use_: Some("codex".into()),
                play: false,
                record: true,
                claude: Auth::Key,
                codex: Auth::Subscription,
                claude_model: Some("claude-sonnet-5-5".into()),
                codex_model: None,
                claude_effort: Some("high".into()),
                codex_effort: None,
                daily_limit: Some(2.5),
                ..Agent::default()
            }
        );
        assert_eq!(s.versions, Versions { git: Some(false), idle_minutes: 5, backups: 3 });
        // the effort sits in the agent's own table, no new top-level key
        let text = std::fs::read_to_string(&f).unwrap();
        let claude = text.split("[agent.claude]").nth(1).expect("[agent.claude]");
        assert!(claude.split("\n[").next().unwrap().contains("effort = \"high\""), "{text}");
        // and the window gets the same values back
        let j = s.to_json(&f);
        assert_eq!(j["plugin_folders"], json!(["C:/Program Files/Common Files/VST3", "D:/Plugins"]));
        assert_eq!(j["blocked_plugins"], json!(["vst3:AAAA", "clap:com.x.y"]));
        assert_eq!(j["audio"], json!({ "output": "Speakers (USB DAC)", "buffer": 256 }));
        assert_eq!(j["agent"]["use"], "codex");
        assert_eq!(j["agent"]["claude"]["auth"], "key");
        assert_eq!(j["agent"]["claude"]["model"], "claude-sonnet-5-5");
        assert_eq!(j["agent"]["codex"]["model"], serde_json::Value::Null);
        assert_eq!(j["agent"]["claude"]["effort"], "high");
        assert_eq!(j["agent"]["codex"]["effort"], serde_json::Value::Null);
        assert_eq!(j["agent"]["daily_limit"], 2.5);
        assert_eq!(j["versions"], json!({ "git": false, "idle_minutes": 5, "backups": 3 }));
        // null takes a setting out again: the default applies
        let clear = json!({
            "sample_folders": null, "plugin_folders": null, "blocked_plugins": null, "mcp_port": null,
            "audio": { "output": null, "buffer": null },
            "agent": { "use": null, "daily_limit": null, "play": null, "record": null, "claude": { "auth": null, "model": null, "effort": null }, "codex": { "auth": null } },
            "versions": { "git": null, "idle_minutes": null, "backups": null },
        });
        write_patch(&f, Path::new("C:/code"), &clear).unwrap();
        let s = load(&f);
        assert!(s.sample_folders.is_empty() && s.plugin_folders.is_empty() && s.blocked_plugins.is_empty());
        assert_eq!((s.mcp_port, s.audio, s.versions), (MCP_PORT, Audio::default(), Versions::default()));
        assert_eq!(s.agent, Agent::default());
        // no model picked: Claude starts on its best model
        assert_eq!(s.agent.model("claude").as_deref(), Some("claude-opus-5-5"));
        assert_eq!(load(&f).to_json(&f)["agent"]["claude"]["model"], "claude-opus-5-5");
        let text = std::fs::read_to_string(&f).unwrap();
        for gone in ["[audio]", "[versions]", "[agent]", "mcp_port"] {
            assert!(!text.contains(gone), "{gone} left in\n{text}");
        }
        let _ = std::fs::remove_dir_all(d);
    }

    /// The plugin folders are read: they are what the scanner gets (this was left out before).
    #[test]
    fn plugin_folders_are_read_and_relative_paths_follow_the_file() {
        let d = dir("plug");
        let f = d.join("settings.toml");
        std::fs::write(&f, "tools = \"D:/t\"\nplugin_folders = [\"C:/VST3\", \"vst\"]\nsample_folders = \"S:/one\"\n").unwrap();
        let s = load(&f);
        assert_eq!(s.plugin_folders, vec![PathBuf::from("C:/VST3"), d.join("vst")]);
        assert_eq!(s.sample_folders, vec![PathBuf::from("S:/one")]);
        let _ = std::fs::remove_dir_all(d);
    }

    /// A bad block list is refused when it is saved and when it is read.
    #[test]
    fn the_block_list_must_be_plugin_ids() {
        let d = dir("block");
        let f = d.join("settings.toml");
        assert!(write_patch(&f, Path::new("C:/code"), &json!({ "blocked_plugins": ["ok", ""] })).is_err());
        assert!(write_patch(&f, Path::new("C:/code"), &json!({ "blocked_plugins": "vst3:AAAA" })).is_err());
        std::fs::write(&f, "blocked_plugins = [1]\n").unwrap();
        let e = Settings::load_from(&f, Path::new("C:/code")).unwrap_err();
        assert!(e.contains("blocked_plugins"), "{e}");
        let _ = std::fs::remove_dir_all(d);
    }

    /// The built-in agent's tables hold only a model, and `use` takes each provider.
    #[test]
    fn builtin_agent_models_round_trip() {
        let d = dir("builtin");
        let f = d.join("settings.toml");
        let patch = json!({ "agent": { "use": "ollama", "openrouter": { "model": "qwen/qwen3-coder" }, "ollama": { "model": "qwen2.5:7b" }, "lmstudio": { "model": "qwen2.5-7b-instruct@q4_k_m" } } });
        write_patch(&f, Path::new("C:/code"), &patch).unwrap();
        let text = std::fs::read_to_string(&f).unwrap();
        assert!(text.contains("[agent.ollama]") && text.contains("[agent.openrouter]") && text.contains("[agent.lmstudio]"), "{text}");
        let s = load(&f);
        assert_eq!(s.agent.use_.as_deref(), Some("ollama"));
        assert_eq!(s.agent.model("ollama").as_deref(), Some("qwen2.5:7b"));
        assert_eq!(s.agent.model("openrouter").as_deref(), Some("qwen/qwen3-coder"));
        assert_eq!(s.agent.model("lmstudio").as_deref(), Some("qwen2.5-7b-instruct@q4_k_m"));
        let j = s.to_json(&f);
        assert_eq!(j["agent"]["ollama"]["model"], "qwen2.5:7b");
        assert_eq!(j["agent"]["use"], "ollama");
        // the empty value takes the model out
        write_patch(&f, Path::new("C:/code"), &json!({ "agent": { "ollama": { "model": null } } })).unwrap();
        assert_eq!(load(&f).agent.model("ollama"), None);
        // no key, auth or effort in their tables
        for bad in [json!({ "agent": { "openrouter": { "key": "sk" } } }), json!({ "agent": { "ollama": { "auth": "key" } } }), json!({ "agent": { "lmstudio": { "effort": "high" } } })] {
            assert!(write_patch(&f, Path::new("C:/code"), &bad).is_err(), "{bad}");
        }
        std::fs::write(&f, "[agent.ollama]
key = \"x\"
").unwrap();
        assert!(Settings::load_from(&f, Path::new("C:/code")).unwrap_err().contains("agent.ollama.key"));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn writing_keeps_comments_and_other_keys() {
        let d = dir("keep");
        let f = d.join("settings.toml");
        std::fs::write(&f, "# my settings\ntools = \"D:/t\" # tools\nsample_folders = []\n\n[audio]\nbuffer = 128\n").unwrap();
        write_patch(&f, Path::new("C:/code"), &json!({ "audio": { "output": "Dev" }, "plugin_folders": ["D:/p"] })).unwrap();
        let text = std::fs::read_to_string(&f).unwrap();
        assert!(text.contains("# my settings") && text.contains("# tools") && text.contains("tools = \"D:/t\""), "{text}");
        let s = load(&f);
        assert_eq!(s.audio, Audio { output: Some("Dev".into()), buffer: Some(128) });
        assert_eq!(s.plugin_folders, vec![PathBuf::from("D:/p")]);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn wrong_values_are_refused_and_the_file_stays() {
        let d = dir("bad");
        let f = d.join("settings.toml");
        std::fs::write(&f, "tools = \"D:/t\"\n").unwrap();
        let before = std::fs::read_to_string(&f).unwrap();
        for patch in [
            json!({ "mcp_port": 70000 }),
            json!({ "audio": { "buffer": 4 } }),
            json!({ "audio": { "output": "" } }),
            json!({ "agent": { "use": "gemini" } }),
            json!({ "agent": { "claude": { "auth": "token" } } }),
            json!({ "agent": { "claude": { "model": "two words" } } }),
            json!({ "agent": { "claude": { "effort": "very high" } } }),
            json!({ "agent": { "codex": { "effort": 3 } } }),
            json!({ "agent": { "daily_limit": 0 } }),
            json!({ "agent": { "daily_limit": -1 } }),
            json!({ "agent": { "daily_limit": "5" } }),
            json!({ "versions": { "idle_minutes": 0 } }),
            json!({ "versions": { "git": "yes" } }),
            json!({ "versions": { "backups": 201 } }),
            json!({ "versions": { "backups": -1 } }),
            json!({ "plugin_folders": ["ok", ""] }),
            json!({ "plugin_folders": "D:/p" }),
            json!({ "update_url": "http://example.com/latest.json" }),
            json!({ "update_url": "ftp://example.com/latest.json" }),
            json!({ "update_url": 5 }),
            json!({ "nope": 1 }),
            json!({ "audio": { "nope": 1 } }),
            json!(["not", "an", "object"]),
        ] {
            assert!(write_patch(&f, Path::new("C:/code"), &patch).is_err(), "{patch}");
        }
        assert_eq!(std::fs::read_to_string(&f).unwrap(), before);
        assert!(!f.with_extension("toml.tmp").exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_reader_names_what_is_wrong() {
        let d = dir("read");
        let f = d.join("settings.toml");
        for (text, want) in [
            ("[audio]\nbuffer = 1\n", "audio.buffer"),
            ("[audio]\nspeed = 1\n", "unknown setting audio.speed"),
            ("audio = 3\n", "audio must be a table"),
            ("[agent]\nuse = \"x\"\n", "agent.use"),
            ("[agent.claude]\nauth = 1\n", "agent.claude.auth"),
            ("[agent.claude]\nmodel = \"a b\"\n", "agent.claude.model"),
            ("[agent]\ndaily_limit = 0\n", "agent.daily_limit"),
            ("[versions]\ngit = 1\n", "versions.git"),
            ("plugin_folders = [1]\n", "plugin_folders must be a list"),
        ] {
            std::fs::write(&f, text).unwrap();
            let e = Settings::load_from(&f, Path::new("C:/code")).unwrap_err();
            assert!(e.contains(want), "{text:?}: {e}");
        }
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_update_address_is_off_by_default_and_only_https_or_this_pc() {
        let d = dir("update");
        let f = d.join("settings.toml");
        let s = Settings::load_from(&f, Path::new("C:/code")).unwrap();
        assert_eq!(s.update_url, None);
        assert_eq!(s.to_json(&f)["update_url"], serde_json::Value::Null);
        for ok in ["https://updates.example.com/music/latest.json", "http://127.0.0.1:8765/latest.json", "http://localhost/latest.json", "http://[::1]:9000/x"] {
            assert!(update_url_ok(ok), "{ok}");
        }
        for bad in ["http://example.com/latest.json", "http://127.0.0.1.example.com/x", "http://127.0.0.1:99999/x", "https://", "https://a b", "file:///C:/x", "https://u@host/x"] {
            assert!(!update_url_ok(bad), "{bad}");
        }
        write_patch(&f, Path::new("C:/code"), &json!({ "update_url": "http://127.0.0.1:8765/latest.json" })).unwrap();
        let s = Settings::load_from(&f, Path::new("C:/code")).unwrap();
        assert_eq!(s.update_url.as_deref(), Some("http://127.0.0.1:8765/latest.json"));
        // an empty address removes the key
        write_patch(&f, Path::new("C:/code"), &json!({ "update_url": "" })).unwrap();
        assert!(!std::fs::read_to_string(&f).unwrap().contains("update_url"));
        std::fs::write(&f, "update_url = \"http://example.com/x\"\n").unwrap();
        assert!(Settings::load_from(&f, Path::new("C:/code")).unwrap_err().contains("update_url"));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn favourite_presets_are_kept_per_plugin() {
        let f = dir("fav").join("settings.toml");
        let code = Path::new("C:/code");
        assert!(favourites(&f, "a").is_empty());
        set_favourite(&f, code, "a", "Pad/Warm", true).unwrap();
        set_favourite(&f, code, "a", "Lead", true).unwrap();
        set_favourite(&f, code, "b", "Bass", true).unwrap();
        assert_eq!(favourites(&f, "a"), ["Pad/Warm", "Lead"]);
        assert_eq!(favourites(&f, "b"), ["Bass"]);
        // starring twice keeps one; the file still loads as settings
        assert_eq!(set_favourite(&f, code, "a", "Lead", true).unwrap(), ["Pad/Warm", "Lead"]);
        Settings::load_from(&f, code).unwrap();
        assert_eq!(set_favourite(&f, code, "a", "Pad/Warm", false).unwrap(), ["Lead"]);
        set_favourite(&f, code, "a", "Lead", false).unwrap();
        set_favourite(&f, code, "b", "Bass", false).unwrap();
        assert!(!std::fs::read_to_string(&f).unwrap().contains("preset_favourites"));
        assert!(set_favourite(&f, code, "a", "", true).is_err());
        // the model and the Python reader accept the key
        std::fs::write(&f, "[preset_favourites]\n\"x\" = [\"y\"]\n").unwrap();
        assert_eq!(favourites(&f, "x"), ["y"]);
        music_model::settings::load(Some(&f)).unwrap();
    }

    #[test]
    fn shortcuts_theme_and_windows_round_trip() {
        let f = dir("ui").join("settings.toml");
        let code = Path::new("C:/code");
        let s = load(&f);
        assert!(s.shortcuts.is_empty());
        assert_eq!(s.theme, Theme::default());
        assert!(s.windows.is_empty());
        write_patch(&f, code, &json!({ "shortcuts": { "playlist.tool.draw": "B", "edit.redo": "" }, "theme": { "mode": "light", "accent": "#AA33CC" } })).unwrap();
        write_patch(&f, code, &json!({ "windows": { "mixer": { "x": -3840, "y": 10, "w": 1200, "h": 700 } } })).unwrap();
        write_patch(&f, code, &json!({ "windows": { "synth": { "x": -3700, "y": 50, "w": 1180, "h": 900 } } })).unwrap();
        let s = load(&f);
        assert_eq!(s.windows["synth"], Place { x: -3700, y: 50, w: 1180, h: 900 });
        assert_eq!(s.shortcuts["playlist.tool.draw"], "B");
        // a key set to empty means no key, and stays in the file
        assert_eq!(s.shortcuts["edit.redo"], "");
        assert_eq!(s.theme, Theme { mode: "light".into(), accent: Some("#aa33cc".into()) });
        assert_eq!(s.windows["mixer"], Place { x: -3840, y: 10, w: 1200, h: 700 });
        let j = s.to_json(&f);
        assert_eq!(j["shortcuts"]["playlist.tool.draw"], "B");
        assert_eq!(j["theme"]["accent"], "#aa33cc");
        assert_eq!(j["windows"]["mixer"]["w"], 1200);
        // the model reader and the Python reader accept the keys
        music_model::settings::load(Some(&f)).unwrap();
        // one key back to its own, then all of them
        write_patch(&f, code, &json!({ "shortcuts": { "edit.redo": null } })).unwrap();
        assert_eq!(load(&f).shortcuts.len(), 1);
        write_patch(&f, code, &json!({ "shortcuts": null, "theme": { "accent": null }, "windows": { "mixer": null, "synth": null } })).unwrap();
        let s = load(&f);
        assert!(s.shortcuts.is_empty() && s.windows.is_empty());
        assert_eq!(s.theme, Theme { mode: "light".into(), accent: None });
        let text = std::fs::read_to_string(&f).unwrap();
        assert!(!text.contains("shortcuts") && !text.contains("windows") && !text.contains("accent"), "{text}");
    }

    #[test]
    fn wrong_shortcuts_theme_and_windows_are_refused() {
        let f = dir("ui-bad").join("settings.toml");
        let code = Path::new("C:/code");
        for bad in [
            json!({ "shortcuts": { "Bad Name": "B" } }),
            json!({ "shortcuts": { "a.b": 5 } }),
            json!({ "shortcuts": { "a.b": " B" } }),
            json!({ "shortcuts": [] }),
            json!({ "theme": { "mode": "blue" } }),
            json!({ "theme": { "accent": "red" } }),
            json!({ "theme": { "accent": "#12345" } }),
            json!({ "theme": { "size": 1 } }),
            json!({ "windows": { "browser": { "x": 0, "y": 0, "w": 400, "h": 300 } } }),
            json!({ "windows": { "mixer": { "x": 0, "y": 0, "w": 10, "h": 300 } } }),
            json!({ "windows": { "mixer": { "x": 0, "y": 0, "w": 400 } } }),
        ] {
            assert!(write_patch(&f, code, &bad).is_err(), "{bad} was accepted");
        }
        assert!(!f.exists(), "a refused change wrote the file");
        // the same mistakes in the file are named when it loads
        for text in ["[shortcuts]\n\"a.b\" = 5\n", "[theme]\nmode = \"blue\"\n", "[theme]\naccent = \"#zzzzzz\"\n", "[windows.mixer]\nx = 0\n"] {
            std::fs::write(&f, text).unwrap();
            assert!(Settings::load_from(&f, code).is_err(), "{text} loaded");
        }
    }
}
