//! The command layer (port of tools/music/daw/commands.py): the same command syntax, output text
//! and errors as `daw.py`. See docs/guide for the commands and docs/model.md for the
//! port.
//!
//! `Session::run(tokens)` runs one command under the song lock, saves the song when it changed
//! (with an undo snapshot), and appends to commands.log and changes.jsonl. `run_batch` runs many
//! lines and stops at the first failing one.

mod cmds;
mod plugins;
mod controls;
mod instruments;
pub use instruments::not_a_sound;
mod patterns;
mod bend;
mod lanes;
mod roll;
mod samplemarks;
mod slice;
mod time;
mod freeze;
mod layer;
mod autoclip;
mod apply;
mod consolidate;
mod harmony;
pub(crate) mod repeats;
mod copychange;
mod warp;
mod steps;
mod words;
pub mod templates;

pub use cmds::{lookup, split_edits, Cmd, OptionSong, ALIASES, COMMANDS};
pub use plugins::{lane_params, LaneParam};
pub use time::loop_song;
pub use steps::{pack_steps, step_files, step_text, trim_steps, undo_list, StepLabel, UndoList, UndoStep};
use steps::{move_label, prune_labels, read_label, step_stem, write_label};

use crate::changes::{self, ChangesLog};
use crate::layout::{self, Layout};
use crate::lock::SongLock;
use crate::paths;
use crate::py;
use crate::seams::{Backends, SeamError};
use crate::settings::Settings;
use crate::sidefiles::{NotesFile, Offer, OptionsFile};
use crate::song::{with_suffix_tmp, Song};
use regex::Regex;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::OnceLock;

pub const HISTORY_KEEP: usize = 500;
/// Who the editor's commands run as.
pub const USER: &str = "user";
pub use crate::theory::DRUM_WORDS;

// ---------------------------------------------------------------- errors
/// A failed command, before the session adds the usage line.
#[derive(Clone, Debug, PartialEq)]
pub enum CmdError {
    /// A bad command or a value the song refuses (commands.py CommandError, SongError,
    /// ValueError, KeyError): the message, then the usage.
    Bad(String),
    /// A fault, not a bad command: `<Type>: <message> (at <file>:<line>)`.
    Internal(String),
}

impl From<String> for CmdError {
    fn from(s: String) -> CmdError {
        CmdError::Bad(s)
    }
}

impl From<SeamError> for CmdError {
    fn from(e: SeamError) -> CmdError {
        match e {
            SeamError::User(m) => CmdError::Bad(m),
            SeamError::Internal(m) => CmdError::Internal(m),
        }
    }
}

pub type CR<T> = Result<T, CmdError>;

pub(crate) fn bad<T>(m: impl Into<String>) -> CR<T> {
    Err(CmdError::Bad(m.into()))
}

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).unwrap())
}

macro_rules! rx {
    ($pat:expr) => {{
        static R: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        crate::commands::re_get(&R, $pat)
    }};
}
pub(crate) use rx;

pub(crate) fn re_get(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    re(cell, pat)
}

// ---------------------------------------------------------------- where things live
/// The folders the commands use: song folders, projects, reports, the player cache, the genre
/// files and the code folder.
#[derive(Clone, Debug)]
pub struct Env {
    pub settings: Settings,
    /// The repository folder (holds tools/music and docs).
    pub repo: PathBuf,
    /// The player's output files of projects (settings::cache_folder).
    pub cache: PathBuf,
    /// The folder of the user's own files beside the settings file (the starred and tagged
    /// samples, `userlib`).
    pub user_data: PathBuf,
}

impl Env {
    pub fn new(settings: Settings) -> Env {
        let repo = settings.code.clone();
        let user_data = settings.file.as_ref().and_then(|f| f.parent().map(|p| p.to_path_buf())).or_else(|| crate::settings::settings_file().parent().map(|p| p.to_path_buf())).unwrap_or_default();
        Env { settings, repo, cache: crate::settings::cache_folder(), user_data }
    }
    /// Read the settings file (MUSIC_SETTINGS or %APPDATA%\music-editor\settings.toml).
    pub fn load() -> Result<Env, String> {
        Ok(Env::new(crate::settings::load(None)?))
    }
    /// The file of the user's starred and tagged samples.
    pub fn user_lib_file(&self) -> PathBuf {
        crate::userlib::file_in(&self.user_data)
    }
    pub fn music(&self) -> PathBuf {
        self.repo.join("tools").join("music")
    }
    pub fn reports(&self) -> &Path {
        &self.settings.reports
    }
    pub fn projects(&self) -> &Path {
        &self.settings.projects
    }
    /// Where a song's history, logs and renders go (a project folder, or a flat song).
    pub fn layout(&self, song: &Path) -> Layout {
        layout::of(song, self.reports(), &self.cache)
    }
    pub fn genres(&self) -> PathBuf {
        self.repo.join("docs").join("music_research").join("genres")
    }
    pub fn songs(&self) -> &Path {
        &self.settings.song_folders[0]
    }

    /// A song name is looked up as a project in the projects folder, then in each song folder,
    /// first match wins; a new song goes in the first song folder. A path is used as it is.
    pub fn song_path(&self, arg: &str) -> PathBuf {
        let p = paths::pyp(arg);
        let suffix_toml = p.extension().map(|e| e == "toml").unwrap_or(false);
        if suffix_toml || arg.contains('/') || arg.contains('\\') || p.exists() {
            return if p.is_absolute() { p } else { paths::resolve(&std::env::current_dir().unwrap_or_default().join(&p)) };
        }
        let proj = self.projects().join(arg).join(format!("{arg}.song.toml"));
        if !self.projects().as_os_str().is_empty() && proj.exists() {
            return proj;
        }
        for d in &self.settings.song_folders {
            let f = d.join(format!("{arg}.song.toml"));
            if f.exists() {
                return f;
            }
        }
        self.songs().join(format!("{arg}.song.toml"))
    }
}

// ---------------------------------------------------------------- small parsers
/// Split a command line on spaces. "..." or '...' keep spaces (quotes can sit inside a token:
/// key="D# minor"). An unquoted token that starts with # starts a comment.
pub fn tokenize(line: &str) -> CR<Vec<String>> {
    let mut toks = vec![];
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut quoted = false;
    for ch in line.chars() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                cur.push(ch);
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
            quoted = true;
        } else if py::is_space(ch) {
            if !cur.is_empty() || quoted {
                toks.push(std::mem::take(&mut cur));
            }
            cur.clear();
            quoted = false;
        } else if ch == '#' && cur.is_empty() && !quoted {
            break;
        } else {
            cur.push(ch);
        }
    }
    if quote.is_some() {
        return bad("a quote is not closed");
    }
    if !cur.is_empty() || quoted {
        toks.push(cur);
    }
    Ok(toks)
}

/// '-3', '-3dB', '120ms' -> float. units: allowed unit words (lower case); '' always allowed.
pub fn num(text: &str, what: &str, units: &[&str], lo: Option<f64>, hi: Option<f64>) -> CR<f64> {
    let r = rx!(r"\A([+-]?(?:\d+\.?\d*|\.\d+))\s*([a-zA-Z%]*)\z");
    let t = py::strip(text);
    let caps = r.captures(t);
    let ok = match &caps {
        Some(c) => {
            let u = c.get(2).unwrap().as_str();
            u.is_empty() || units.contains(&u.to_ascii_lowercase().as_str())
        }
        None => false,
    };
    let parsed = caps.as_ref().and_then(|c| py::parse_float(c.get(1).unwrap().as_str()));
    if !ok || parsed.is_none() {
        let u = if units.is_empty() { String::new() } else { format!(" (units: {})", units.join(", ")) };
        return bad(format!("{what}: '{text}' is not a number{u}"));
    }
    let c = caps.unwrap();
    let mut v = parsed.unwrap();
    if c.get(2).unwrap().as_str().to_ascii_lowercase() == "s" && units.contains(&"ms") {
        v *= 1000.0;
    }
    if lo.map(|l| v < l).unwrap_or(false) || hi.map(|h| v > h).unwrap_or(false) {
        return match (lo, hi) {
            (Some(l), Some(h)) => bad(format!("{what}: {} is outside {} .. {}", py::g(v), py::g(l), py::g(h))),
            // commands.py formats a missing bound with :g, which raises TypeError (a bug kept as it is)
            _ => Err(CmdError::Internal("TypeError: unsupported format string passed to NoneType.__format__ (at commands.py:108)".into())),
        };
    }
    Ok(v)
}

/// num() with the default units (dB).
pub fn num_db(text: &str, what: &str) -> CR<f64> {
    num(text, what, &["db"], None, None)
}

/// '0.5', '0.5s', '200ms' -> seconds.
pub fn seconds(text: &str, what: &str) -> CR<f64> {
    let r = rx!(r"\A([+-]?(?:\d+\.?\d*|\.\d+))\s*([a-zA-Z%]*)\z");
    let t = py::strip(text);
    if let Some(c) = r.captures(t) {
        let u = c.get(2).unwrap().as_str().to_ascii_lowercase();
        if ["", "s", "ms"].contains(&u.as_str()) {
            if let Some(v) = py::parse_float(c.get(1).unwrap().as_str()) {
                return Ok(v / if u == "ms" { 1000.0 } else { 1.0 });
            }
        }
    }
    bad(format!("{what}: '{text}' is not a time in seconds (0.5, 0.5s or 200ms)"))
}

/// key=value tokens, flag words and the rest, as commands.split_args.
pub struct Args {
    pub kv: indexmap::IndexMap<String, String>,
    pub fl: BTreeSet<String>,
    pub pos: Vec<String>,
}

/// -> (kv, flags, positional). key=value tokens go to kv; listed flag words go to flags.
/// keys: allowed kv keys (None = any).
pub fn split_args(args: &[String], flags: &[&str], keys: Option<&[&str]>) -> CR<Args> {
    split_args_at(args, 0, flags, keys)
}

/// `split_args` where the first `lead` words are always positional: a track or pattern named like
/// a flag (`loop`, `mute`) in the place of a name is the name.
pub fn split_args_at(args: &[String], lead: usize, flags: &[&str], keys: Option<&[&str]>) -> CR<Args> {
    let r = rx!(r"(?s)\A([A-Za-z_][A-Za-z0-9_]*)=(.*)\z");
    let mut out = Args { kv: indexmap::IndexMap::new(), fl: BTreeSet::new(), pos: vec![] };
    for a in args {
        if out.pos.len() < lead && !r.is_match(a) {
            out.pos.push(a.clone());
            continue;
        }
        if let Some(c) = r.captures(a) {
            let k = c.get(1).unwrap().as_str().to_ascii_lowercase();
            if let Some(ks) = keys {
                if !ks.contains(&k.as_str()) {
                    let mut s: Vec<&str> = ks.to_vec();
                    s.sort();
                    return bad(format!("unknown option '{k}='; options: {}", if s.is_empty() { "none".into() } else { s.join(", ") }));
                }
            }
            out.kv.insert(k, c.get(2).unwrap().as_str().to_string());
        } else if flags.contains(&py::lower(a).as_str()) {
            out.fl.insert(py::lower(a));
        } else {
            out.pos.push(a.clone());
        }
    }
    Ok(out)
}

/// A name holds a drum word as a whole word (`theory::names_drum`).
pub fn looks_drum(names: &[&str]) -> bool {
    crate::theory::names_drum(names)
}

/// '9-16' | '9' | '9:2.5' (bar 9, beat 2.5) | section name | 'all' -> (first, last, beat).
pub fn parse_where(text: &str, song: &Song) -> CR<(i64, i64, f64)> {
    let t = py::strip(text);
    if t == "all" {
        return Ok((1, song.info.bars, 1.0));
    }
    let r = rx!(r"\A(\d+)(?::(\d+(?:\.\d+)?))?(?:-(\d+))?\z");
    if let Some(m) = r.captures(t) {
        let int = |s: &str| -> CR<i64> { s.parse::<i64>().map_err(|_| CmdError::Bad(format!("'{text}' is too large a bar number"))) };
        let a = int(m.get(1).unwrap().as_str())?;
        let b = match m.get(3) {
            Some(x) => int(x.as_str())?,
            None => a,
        };
        let beat = m.get(2).and_then(|x| py::parse_float(x.as_str())).unwrap_or(1.0);
        return Ok((a, b, beat));
    }
    for s in &song.info.sections {
        if s.name == t {
            return Ok((s.bars[0], s.bars[1], 1.0));
        }
    }
    let secs: Vec<&str> = song.info.sections.iter().map(|s| s.name.as_str()).collect();
    bad(format!(
        "'{text}' is not bars (9-16, 9, 9:2.5, all) or a section (sections: {})",
        if secs.is_empty() { "none yet".into() } else { secs.join(", ") }
    ))
}

pub fn parse_range(args: &[String], song: &Song) -> CR<(i64, i64)> {
    let t = args.first().map(|s| s.as_str()).unwrap_or("all");
    let (a, b, _) = parse_where(t, song)?;
    if !(1 <= a && a <= b && b <= song.info.bars) {
        return bad(format!("bars {a}-{b}: the song has bars 1-{} (song bars=<n> makes it longer)", song.info.bars));
    }
    Ok((a, b))
}

pub fn song_name_of(path: &Path) -> String {
    let n = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    for suf in [".song.toml", ".toml"] {
        if n.ends_with(suf) {
            return n[..n.len() - suf.len()].to_string();
        }
    }
    path.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

/// shlex.quote for a token that holds both quote kinds.
fn shlex_quote(t: &str) -> String {
    if t.is_empty() {
        return "''".into();
    }
    let safe = t.chars().all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c));
    if safe {
        return t.to_string();
    }
    format!("'{}'", t.replace('\'', "'\"'\"'"))
}

/// Tokens back to one command line that tokenize() reads the same way (quotes where needed).
pub fn join_tokens(toks: &[String]) -> String {
    let ws = rx!(r#"[\s"']"#);
    let kvr = rx!(r"(?s)\A([A-Za-z_][A-Za-z0-9_]*)=(.*)\z");
    let mut out = vec![];
    for t in toks {
        if !t.is_empty() && !ws.is_match(t) && !t.starts_with('#') {
            out.push(t.clone());
            continue;
        }
        let m = kvr.captures(t);
        if !t.contains('"') {
            out.push(match &m {
                Some(c) => format!("{}=\"{}\"", &c[1], &c[2]),
                None => format!("\"{t}\""),
            });
        } else if !t.contains('\'') {
            out.push(match &m {
                Some(c) => format!("{}='{}'", &c[1], &c[2]),
                None => format!("'{t}'"),
            });
        } else {
            out.push(shlex_quote(t));
        }
    }
    out.join(" ")
}

pub fn default_who() -> String {
    let w = std::env::var("DAW_WHO").unwrap_or_default();
    let w = py::strip(&w);
    if !w.is_empty() {
        return w.to_string();
    }
    if std::env::var("CLAUDECODE").map(|v| !v.is_empty()).unwrap_or(false) {
        return "claude".into();
    }
    if std::env::vars_os().any(|(k, _)| k.to_string_lossy().starts_with("CODEX_")) {
        return "codex".into();
    }
    "agent".into()
}

pub fn who_ok(who: &str) -> bool {
    rx!(r"\A[A-Za-z0-9_\-]+(?::[A-Za-z0-9_\-]+)?\z").is_match(who)
}

fn hide(p: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let w: Vec<u16> = p.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        unsafe {
            windows_sys::Win32::Storage::FileSystem::SetFileAttributesW(w.as_ptr(), 0x02);
        }
    }
    #[cfg(not(windows))]
    let _ = p;
}

/// Files in a folder whose names hold a dot (`glob("*.*")`), sorted.
/// The options files kept with pick undo steps: `<history>/picks/<step>.toml` holds the options
/// file as it was before the pick that made step `<step>` (`<history>/redo/picks` for redo steps).
pub(crate) fn picks_dir(d: &Path) -> PathBuf {
    d.join("picks")
}

/// The options file kept with the undo (or redo) step `step`, in `picks_dir`.
pub(crate) fn pick_side(step: &Path) -> PathBuf {
    let stem = step_stem(step);
    picks_dir(step.parent().unwrap_or(Path::new("."))).join(format!("{stem}.toml"))
}

/// Keep `text` (an options file) with the step `step` in `dir`, and drop kept files whose steps
/// are gone (the history keeps only the newest steps).
pub(crate) fn keep_options(dir: &Path, step: &Path, text: &str) -> std::io::Result<()> {
    let pd = picks_dir(dir);
    std::fs::create_dir_all(&pd)?;
    std::fs::write(pick_side(step), text)?;
    let steps: BTreeSet<String> = dotted(dir).iter().map(|f| step_stem(f)).collect();
    for f in dotted(&pd) {
        let stem = f.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        if !steps.contains(&stem) {
            let _ = std::fs::remove_file(f);
        }
    }
    Ok(())
}

fn dotted(d: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(d) else { return vec![] };
    let mut v: Vec<PathBuf> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            let n = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            // `<n>.toml.tmp`: a step whose write was cut off, not a step
            !n.starts_with('.') && n.contains('.') && !n.ends_with(".tmp")
        })
        .collect();
    v.sort();
    // `<n>.toml` beside `<n>.toml.gz`: a step whose packing was cut off before the plain file
    // went. The two hold the same text, and the step counts once.
    let packed: BTreeSet<PathBuf> = v.iter().filter(|p| steps::is_packed(p)).cloned().collect();
    v.retain(|p| steps::is_packed(p) || !packed.contains(&steps::packed_name(p)));
    v
}

/// The number in a history file's name (`000123.toml.gz` is 123).
fn snapshot_number(f: &PathBuf) -> u64 {
    step_stem(f).parse::<u64>().unwrap_or(0)
}

fn version_text(f: &Path) -> std::io::Result<Option<String>> {
    step_text(f)
}

// ---------------------------------------------------------------- the session
/// Run after a successful save (pick commits the song's files).
pub(crate) enum Post {
    /// `before`: the options file before the pick, kept with the pick's undo step so undo
    /// opens the offer again.
    Pick { of: OptionsFile, msg: String, before: String },
}

/// One song file and the commands run on it.
///
/// who: `user` for the editor, else the agent's name. dry: a scratch copy that never writes
/// (offer checks); it shares the backends with the session it came from.
pub struct Session {
    pub path: PathBuf,
    pub name: String,
    pub who: String,
    pub dry: bool,
    pub song: Option<Song>,
    text: Option<String>,
    pub lock: SongLock,
    /// An offer block being written (offer ... offer end).
    pub offer: Option<Offer>,
    pub(crate) offer_current: BTreeSet<i64>,
    pub(crate) offer_lines: HashMap<(i64, usize), Option<usize>>,
    /// The batch line being run (offer errors name it).
    pub batch_line: Option<usize>,
    pub(crate) post: Vec<Post>,
    pub env: Rc<Env>,
    pub backends: Rc<RefCell<Backends>>,
    /// The installed plugins (`seams::set_plugins`; `NoPlugins` in programs that host none).
    pub plugins: Rc<RefCell<Box<dyn crate::seams::Plugins>>>,
    /// A renderer was made in this session (commands.Session._mem is set).
    pub(crate) rendered: std::cell::Cell<bool>,
    /// The text this session last wrote to the song file (to skip a dumps of the old song).
    last_dump: Option<String>,
    /// The song file's (modified time, size) when `text` was last read or written.
    stamp: Option<(std::time::SystemTime, u64)>,
    /// The program's own tools that also answer as commands in a batch (the editor's `levels`
    /// and `guide`): asked when a line names one of `AGENT_TOOLS` that is no command.
    pub host_tools: Option<HostTools>,
    /// The waiting line this session last gave (`waiting_line`): the same line is not given again.
    told_waiting: RefCell<Option<String>>,
    /// The lines about others' changes this session has already given (`record`): each is said once.
    told_changes: RefCell<BTreeSet<String>>,
}

/// A program's tools for a batch line that names one: None when it has no such tool here (the
/// error then says how to call it), else the tool's lines or its error.
pub type HostTools = std::sync::Arc<dyn Fn(&mut Session, &[String]) -> Option<Result<Vec<String>, String>> + Send + Sync>;

/// A file's (modified time, size), or None when it isn't there.
fn file_stamp(p: &Path) -> Option<(std::time::SystemTime, u64)> {
    let m = std::fs::metadata(p).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// Seconds to wait for the song lock.
pub const LOCK_TIMEOUT: f64 = 600.0;

/// The AI agent's tools that sit beside `run` and aren't commands inside a batch
/// (core/src/mcp). A name that is also a command runs as the command.
const AGENT_TOOLS: [&str; 23] = [
    "backups", "changes", "guide", "import_audio", "import_midi", "levels", "loop", "open_backup", "open_song", "picks", "play",
    "plugin_favourite", "plugin_presets", "record", "rename_project", "rescan_samples", "restore_version", "save_as", "save_file", "seek",
    "status", "stop", "versions",
];

/// The error for a batch line that names one of the agent's other tools: the tool call to make.
pub fn tool_call(name: &str, args: &[String]) -> String {
    let q = |v: &str| serde_json::Value::String(v.to_string()).to_string();
    let value = |k: &str| args.iter().find_map(|a| a.strip_prefix(&format!("{k}=")).map(str::to_string));
    let first = args.iter().find(|a| !a.contains('=')).cloned();
    let with = match name {
        "guide" => first.map(|t| format!("{{\"topic\": {}}}", q(&t))),
        "levels" => {
            let live = value("source").as_deref() == Some("live") || first.as_deref() == Some("live");
            match (live, value("render").or(first)) {
                (true, _) => Some("{\"source\": \"live\"}".to_string()),
                (false, Some(r)) => Some(format!("{{\"render\": {}}}", q(&r))),
                (false, None) => None,
            }
        }
        "open_song" => value("name").or(first).map(|n| format!("{{\"name\": {}}}", q(&n))),
        "play" => value("from").or(first).map(|n| format!("{{\"from\": {}}}", q(&n))),
        "seek" => value("to").or(first).map(|n| format!("{{\"to\": {}}}", q(&n))),
        "status" | "stop" | "backups" | "versions" | "rescan_samples" => None,
        _ => Some("its own arguments (its description lists them)".to_string()),
    };
    let how = match with {
        Some(w) => format!("with {w}"),
        None => "with no arguments".to_string(),
    };
    format!("{name} is its own tool, not a command for run. Take this line out of the batch and call the {name} tool {how}.")
}

impl Session {
    pub fn new(path: &Path, who: Option<&str>, env: Rc<Env>, backends: Rc<RefCell<Backends>>) -> Result<Session, String> {
        let who = who.map(|w| w.to_string()).filter(|w| !w.is_empty()).unwrap_or_else(default_who);
        if !who_ok(&who) {
            return Err(format!("who '{who}': use letters, digits, '_' and '-', and one ':' after a kind (agent:claude)"));
        }
        let text = if path.exists() { Some(py::read_text(path).map_err(|e| format!("{}: {e}", path.display()))?) } else { None };
        let song = match &text {
            Some(t) => Some(Song::loads(t, Some(path))?),
            None => None,
        };
        Ok(Session {
            path: path.to_path_buf(),
            name: song_name_of(path),
            lock: SongLock::new(path, &who, LOCK_TIMEOUT),
            who,
            dry: false,
            song,
            text,
            offer: None,
            offer_current: BTreeSet::new(),
            offer_lines: HashMap::new(),
            batch_line: None,
            post: vec![],
            env,
            backends,
            plugins: Rc::new(RefCell::new(crate::seams::make_plugins())),
            rendered: std::cell::Cell::new(false),
            last_dump: None,
            stamp: None,
            host_tools: None,
            told_waiting: RefCell::new(None),
            told_changes: RefCell::new(BTreeSet::new()),
        })
    }

    // ------------------------------------------------ files beside the song
    pub fn notes_path(&self) -> PathBuf {
        self.path.with_file_name(format!("{}.notes.toml", self.name))
    }
    pub fn options_path(&self) -> PathBuf {
        self.path.with_file_name(format!("{}.options.toml", self.name))
    }
    /// Where this song's history, logs and renders go (a project folder, or a flat song).
    pub fn layout(&self) -> Layout {
        self.env.layout(&self.path)
    }
    pub fn changes_log(&self) -> ChangesLog {
        ChangesLog::new(&self.layout().logs)
    }
    /// The song's own files: what a song commit holds.
    pub fn song_files(&self) -> Vec<PathBuf> {
        vec![self.path.clone(), self.notes_path(), self.options_path()]
    }

    /// A dry copy of this session's song (nothing it runs is saved or logged).
    pub fn scratch(&self) -> Session {
        let mut song = self.song.clone();
        if let Some(s) = song.as_mut() {
            s.path = Some(self.path.clone());
        }
        Session {
            path: self.path.clone(),
            name: self.name.clone(),
            who: self.who.clone(),
            dry: true,
            text: song.as_ref().map(|s| s.dumps()),
            song,
            lock: SongLock::new(&self.path, &self.who, LOCK_TIMEOUT),
            offer: None,
            offer_current: BTreeSet::new(),
            offer_lines: HashMap::new(),
            batch_line: None,
            post: vec![],
            env: self.env.clone(),
            backends: self.backends.clone(),
            plugins: self.plugins.clone(),
            rendered: std::cell::Cell::new(self.rendered.get()),
            last_dump: None,
            stamp: None,
            host_tools: self.host_tools.clone(),
            told_waiting: RefCell::new(None),
            told_changes: RefCell::new(BTreeSet::new()),
        }
    }

    /// Start a new run on a session kept between runs (the app keeps one per song): forget what
    /// one `daw.py` process keeps between its own commands, so each batch behaves as a new
    /// `daw.py` run. The song itself is read again by the next command when its file changed.
    pub fn new_run(&mut self) {
        self.offer = None;
        self.offer_current.clear();
        self.offer_lines.clear();
        self.batch_line = None;
        self.post.clear();
        self.rendered.set(false);
    }

    /// Read the song again if its file changed since this session last read or wrote it.
    pub fn refresh(&mut self) -> CR<()> {
        if self.dry {
            return Ok(());
        }
        // the file's time and size as when this session last read or wrote it: unchanged means
        // the same text, and the read is skipped (a session kept between runs, as the app does)
        let stamp = file_stamp(&self.path);
        if stamp.is_some() && stamp == self.stamp && self.text.is_some() {
            return Ok(());
        }
        let text = if self.path.exists() { Some(py::read_text(&self.path).map_err(|e| CmdError::Bad(e.to_string()))?) } else { None };
        self.stamp = stamp;
        if text != self.text {
            self.song = match &text {
                Some(t) => Some(Song::loads(t, Some(&self.path)).map_err(|e| {
                    CmdError::Bad(format!("{} was changed outside the commands and does not read: {e}", crate::song::file_name(&self.path)))
                })?),
                None => None,
            };
            self.text = text;
        }
        Ok(())
    }

    pub fn need(&self) -> CR<&Song> {
        match &self.song {
            Some(s) => Ok(s),
            None => bad(self.no_song()),
        }
    }
    /// commands.Session.renderer: making a renderer needs the song, and its own tempo when it has
    /// clips. Call it where commands.py makes one, before the audio seams.
    pub(crate) fn renderer(&self) -> CR<()> {
        self.need()?.need_tempo()?;
        self.rendered.set(true);
        Ok(())
    }
    pub fn need_mut(&mut self) -> CR<&mut Song> {
        let e = self.no_song();
        self.song.as_mut().ok_or(CmdError::Bad(e))
    }
    fn no_song(&self) -> String {
        format!("no song file {} yet; start it with: new key=\"F minor\" bpm=140 bars=8", crate::song::file_name(&self.path))
    }
    /// The song text as last read or written.
    pub fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }

    // ------------------------------------------------ undo history
    pub fn history_dir(&self) -> PathBuf {
        self.layout().history
    }
    pub(crate) fn numbered(&self, d: &Path, text: Option<&str>, keep: usize) -> CR<()> {
        std::fs::create_dir_all(d).map_err(|e| CmdError::Bad(e.to_string()))?;
        let have = dotted(d);
        let n = match have.last() {
            Some(f) => step_stem(f).parse::<i64>().unwrap_or(0) + 1,
            None => 1,
        };
        let f = d.join(if text.is_some() { format!("{n:06}.{}", steps::PACKED) } else { format!("{n:06}.none") });
        // an undo step is whole or absent: a kill mid-write leaves only `<n>.<ext>.tmp`, which
        // `dotted` doesn't list
        let bytes = text.map(|t| steps::pack(t.as_bytes())).unwrap_or_default();
        crate::durable::write_beside(&f, &bytes).map_err(CmdError::Bad)?;
        let all = dotted(d);
        if all.len() > keep {
            for old in &all[..all.len() - keep] {
                let _ = steps::remove_step(old);
            }
            prune_labels(d);
        }
        Ok(())
    }
    /// Keep the song as it was before a change (None: there was no file), for undo.
    pub fn snapshot(&self, text: Option<&str>) -> CR<()> {
        let lay = self.layout();
        // the .history folder: the history itself in a project, its parent for a flat song
        let hidden = if lay.project { lay.history.clone() } else { lay.history.parent().unwrap().to_path_buf() };
        let new_dir = !hidden.exists();
        self.numbered(&lay.history, text, HISTORY_KEEP)?;
        if new_dir {
            hide(&hidden);
        }
        Ok(())
    }
    pub fn history(&self) -> Vec<PathBuf> {
        dotted(&self.history_dir())
    }
    /// The number of the newest undo snapshot (0 when there is none). Pass it to
    /// `merge_history_since` after a group of changes.
    pub fn history_mark(&self) -> u64 {
        self.history().last().map(snapshot_number).unwrap_or(0)
    }
    /// Make every change since `mark` (from `history_mark`) one undo step: the first snapshot made
    /// since then holds the song as it was before the group, so it stays and the later ones go.
    /// -> how many steps the group had.
    pub fn merge_history_since(&self, mark: u64) -> CR<usize> {
        let newer: Vec<PathBuf> = self.history().into_iter().filter(|f| snapshot_number(f) > mark).collect();
        for f in newer.iter().skip(1) {
            steps::remove_step(f).map_err(|e| CmdError::Bad(e.to_string()))?;
        }
        // the step is named after the group's first change, and says how many more it holds
        if newer.len() > 1 {
            if let Some(mut l) = read_label(&newer[0]) {
                l.what = format!("{} and {} more", l.what, newer.len() - 1);
                write_label(&newer[0], &l);
            }
            prune_labels(&self.history_dir());
        }
        Ok(newer.len())
    }
    pub fn redo_dir(&self) -> PathBuf {
        self.history_dir().join("redo")
    }
    pub fn redo_list(&self) -> Vec<PathBuf> {
        dotted(&self.redo_dir())
    }
    fn clear_redo(&self) {
        for f in self.redo_list() {
            let _ = steps::remove_step(&f);
        }
        let _ = std::fs::remove_dir_all(picks_dir(&self.redo_dir()));
        let _ = std::fs::remove_dir_all(steps::labels_dir(&self.redo_dir()));
    }
    /// Make the song file `text` (None: no file) and read it.
    pub(crate) fn restore(&mut self, text: Option<String>) -> CR<()> {
        match &text {
            None => {
                if self.path.exists() {
                    std::fs::remove_file(&self.path).map_err(|e| CmdError::Bad(e.to_string()))?;
                }
                self.song = None;
            }
            Some(t) => {
                let song = Song::loads(t, Some(&self.path))?;
                crate::durable::write(&self.path, &with_suffix_tmp(&self.path), t.as_bytes()).map_err(CmdError::Bad)?;
                self.song = Some(song);
            }
        }
        self.text = text;
        Ok(())
    }

    /// Make the song file `text` as one change, the way a command makes one: under the song lock,
    /// with an undo step (so undo takes it back), the redo list cleared, and the change in
    /// commands.log and the changes log as `what` (`restore version 1a2b3c4`). The editor's
    /// version restore runs this. -> Ok(false) when the song already is `text`.
    pub fn replace_text(&mut self, text: &str, what: &[String]) -> Result<bool, String> {
        if self.dry {
            return Err("a dry session can't change the song".into());
        }
        let msg = |e: CmdError| match e {
            CmdError::Bad(m) | CmdError::Internal(m) => m,
        };
        self.lock.what = join_tokens(what);
        self.lock.acquire()?;
        let r = (|| -> Result<bool, String> {
            self.refresh().map_err(msg)?;
            Song::loads(text, Some(&self.path)).map_err(|e| format!("the version does not read: {e}"))?;
            if self.text.as_deref() == Some(text) {
                return Ok(false);
            }
            let before = self.text.clone();
            let old_song = self.song.clone();
            self.restore(Some(text.to_string())).map_err(msg)?;
            self.stamp = file_stamp(&self.path);
            self.last_dump = None;
            self.snapshot_as(before.as_deref(), &join_tokens(what)).map_err(msg)?;
            self.clear_redo();
            let _ = self.record(what, old_song.as_ref());
            Ok(true)
        })();
        let _ = self.lock.release();
        match &r {
            Ok(_) => self.log(what, "ok"),
            Err(e) => self.log(what, &format!("error: {}", py::splitlines(e).first().copied().unwrap_or(""))),
        }
        r
    }

    // ------------------------------------------------ run
    /// Run one command under the song lock and append it to reports/daw/<song>/commands.log as
    /// `time <tab> who <tab> result <tab> command`. Err is the full error text.
    pub fn run(&mut self, toks: &[String]) -> Result<Vec<String>, String> {
        if toks.is_empty() {
            return Ok(vec![]);
        }
        let cmd = lookup(&toks[0]).or_else(|| words::command(&self.env, toks));
        let mut locked = false;
        let res: Result<Vec<String>, String> = (|| {
            if !self.dry {
                self.lock.what = join_tokens(toks);
                self.lock.acquire()?;
                locked = true;
            }
            let r = (|| {
                self.refresh().map_err(|e| match e {
                    CmdError::Bad(m) | CmdError::Internal(m) => m,
                })?;
                if locked && !cmd.map(|c| c.mutates || c.writes).unwrap_or(false) {
                    let _ = self.lock.release();
                    locked = false;
                }
                let old_text = self.text.clone();
                let old_song = self.song.clone();
                let mut out = self.run_inner(toks)?;
                if !self.dry && self.text != old_text {
                    out.extend(self.record(toks, old_song.as_ref()));
                }
                Ok(out)
            })();
            if locked {
                let _ = self.lock.release();
            }
            r
        })();
        match res {
            Err(e) => {
                self.log(toks, &format!("error: {}", py::splitlines(&e).first().copied().unwrap_or("")));
                Err(e)
            }
            Ok(out) => {
                self.log(toks, "ok");
                Ok(out)
            }
        }
    }

    fn log(&self, toks: &[String], result: &str) {
        if self.dry {
            return;
        }
        let lay = self.layout();
        if lay.project && !lay.folder.is_dir() {
            return; // the project moved or was renamed: don't make its folder again
        }
        let d = lay.logs;
        if std::fs::create_dir_all(&d).is_err() {
            return;
        }
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(d.join("commands.log")) {
            // text mode in commands.py: the platform's line ending (CRLF on Windows)
            let nl = if cfg!(windows) { "\r\n" } else { "\n" };
            let _ = f.write_all(format!("{}\t{}\t{}\t{}{nl}", changes::now(), self.who, result, join_tokens(toks)).as_bytes());
        }
    }

    /// Log what the command changed, and tell an agent when it touched what someone else changed
    /// since the agent's last turn (`done`). Each such line is said once in a session.
    fn record(&self, toks: &[String], old_song: Option<&Song>) -> Vec<String> {
        let items = changes::diff(old_song, self.song.as_ref());
        if items.is_empty() {
            return vec![];
        }
        let log = self.changes_log();
        if self.who == USER {
            // the rows before this one only matter for an agent's "you changed" lines
            log.add(&self.who, &join_tokens(toks), &items);
            return vec![];
        }
        let rows = log.entries();
        log.add(&self.who, &join_tokens(toks), &items);
        let touched: BTreeSet<&String> = items.iter().flat_map(|c| c.touched.iter()).collect();
        let mut lines: Vec<String> = vec![];
        for r in log.since_mark(&self.who, "done", Some(rows)) {
            for c in &r.changed {
                if c.touched.iter().any(|t| touched.contains(t)) {
                    let who = if r.who == USER { "you".to_string() } else { r.who.clone() };
                    let ln = format!("{who} changed {} at {} ({})", c.subject, py::slice(&r.time, 11, 16), c.detail);
                    // once is enough: the next command that touches it is not told again
                    if !lines.contains(&ln) && self.told_changes.borrow_mut().insert(ln.clone()) {
                        lines.push(ln);
                    }
                }
            }
        }
        lines
    }

    /// Run a command without the lock or the log (commands._run).
    ///
    /// An agent's batch often names one of its other tools by mistake, so that error says so.
    pub fn run_inner(&mut self, toks: &[String]) -> Result<Vec<String>, String> {
        let Some(cmd) = lookup(&toks[0]).or_else(|| words::command(&self.env, toks)) else {
            let name = py::lower(&toks[0]);
            if AGENT_TOOLS.contains(&name.as_str()) {
                if let Some(tools) = self.host_tools.clone() {
                    if let Some(r) = tools(self, toks) {
                        return r;
                    }
                }
                return Err(tool_call(&name, &toks[1..]));
            }
            let mut all: Vec<&str> = COMMANDS.iter().map(|c| c.name).collect();
            all.extend(ALIASES.iter().map(|(a, _)| *a));
            let close = crate::difflib::get_close_matches(&name, &all, 3, 0.6);
            let hint = if close.is_empty() { String::new() } else { format!("; did you mean {}?", close.join(" or ")) };
            return Err(format!("unknown command '{}'{} (help lists the commands)", toks[0], hint));
        };
        // the usage line of the form that was typed (`track set ...`), else the command's first
        let typed = toks.get(1).map(|sub| format!("{} {} ", cmd.name, py::lower(sub)));
        let line = typed.and_then(|t| cmd.usage.iter().find(|u| u.starts_with(&t) || **u == t.trim_end())).unwrap_or(&cmd.usage[0]);
        let usage = |m: &str, full: bool| -> String {
            format!("{m}\n  usage: {line}{}", if !full || cmd.usage.len() == 1 { String::new() } else { format!("  (help {})", cmd.name) })
        };
        let before_text = self.text.clone();
        let old = self.song.clone();
        self.post.clear();
        if cmd.mutates {
            if let Some(s) = self.song.as_mut() {
                s.path = Some(self.path.clone());
            }
        }
        // A panic in the command (a bug, often in the audio side) fails the line as an internal
        // error does. Unwinding further, it would end the thread that runs every song command,
        // and the editor would take no command until it restarts.
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (cmd.f)(self, &toks[1..])))
            .unwrap_or_else(|p| Err(CmdError::Internal(format!("in {}: {}", cmd.name, panic_text(p.as_ref())))));
        let mut out = match ran {
            Ok(o) => o,
            Err(CmdError::Bad(m)) => {
                self.song = old;
                self.post.clear();
                return Err(usage(&m, true));
            }
            Err(CmdError::Internal(m)) => {
                self.song = old;
                self.post.clear();
                return Err(format!("internal error {m}; the song is unchanged"));
            }
        };
        let mut snapped = false;
        if let (true, false, Some(o), Some(n)) = (cmd.mutates, ["new", "undo", "redo"].contains(&cmd.name), old.as_ref(), self.song.as_ref()) {
            if let Err(m) = freeze::guard(o, n) {
                self.song = old;
                self.post.clear();
                return Err(m);
            }
        }
        if cmd.mutates && self.song.is_some() {
            // one dumps of the new song; the old one is the text this session last wrote when
            // the file still holds it (a song reads back to the same text: tests/song_files.rs)
            let new_text = self.song.as_ref().unwrap().dumps();
            let changed = match (&old, &before_text) {
                (Some(o), Some(bt)) => {
                    if self.last_dump.as_ref() == Some(bt) {
                        new_text != *bt
                    } else {
                        new_text != o.dumps()
                    }
                }
                _ => true,
            };
            if changed && self.dry {
                let s = self.song.as_ref().unwrap();
                if let Err(e) = s.validate().and_then(|_| Song::loads(&new_text, None).map(|_| ())) {
                    self.song = old;
                    return Err(usage(&e, false));
                }
            } else if changed {
                let path = self.path.clone();
                match self.song.as_mut().unwrap().save_text(&path, new_text) {
                    // the file now holds exactly this text (dumps writes no bare \r, so reading
                    // it back with read_text gives the same string)
                    Ok(t) => {
                        self.text = Some(t.clone());
                        self.last_dump = Some(t);
                        // written under the song lock, so no other command wrote since
                        self.stamp = file_stamp(&self.path);
                    }
                    Err(e) => {
                        self.song = old;
                        return Err(usage(&e, false));
                    }
                }
                self.snapshot_as(before_text.as_deref(), &join_tokens(toks)).map_err(|e| match e {
                    CmdError::Bad(m) | CmdError::Internal(m) => m,
                })?;
                self.clear_redo();
                snapped = true;
            }
        }
        for p in std::mem::take(&mut self.post) {
            match p {
                Post::Pick { of, msg, before } => {
                    if !self.dry {
                        // a pick is one undo step even when the song stays as it is (an option
                        // that is the current song, or none); the step keeps the options file
                        if !snapped {
                            let cur = self.text.clone();
                            self.snapshot_as(cur.as_deref(), &join_tokens(toks)).map_err(|e| match e {
                                CmdError::Bad(m) | CmdError::Internal(m) => m,
                            })?;
                            self.clear_redo();
                        }
                        if let Some(last) = self.history().last() {
                            keep_options(&self.history_dir(), last, &before).map_err(|e| e.to_string())?;
                        }
                    }
                    of.save()?;
                    let (_, what) = crate::git::commit(&self.song_files(), &msg);
                    out.push(what);
                }
            }
        }
        Ok(out)
    }
}

/// What a panic said: its message, or a plain line when it carries none.
pub fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        s.to_string()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "a panic with no message".to_string()
    }
}

// ---------------------------------------------------------------- batches
/// Run many command lines. Stops at the first failing line. -> (output lines, ok).
/// For an agent, the last line says when notes, picks or changes by others wait.
pub fn run_batch(s: &mut Session, text: &str) -> (Vec<String>, bool) {
    Batch::new(text).finish(s)
}

fn plural(n: usize) -> &'static str {
    if n != 1 {
        "s"
    } else {
        ""
    }
}

fn stop_line(done: usize, i: usize) -> String {
    format!(
        "stopped: {done} command{} before line {i} are saved; line {i} and after were not run (the song is as it was before line {i})",
        plural(done)
    )
}

/// A batch run one command at a time, so a caller can show its output as it comes, run other
/// commands between two of its lines, or stop it. `run_batch` is `step` until it returns false,
/// then `finish`; the output is the same.
pub struct Batch {
    lines: Vec<String>,
    /// Index of the next line to look at.
    next: usize,
    done: usize,
    out: Vec<String>,
    ok: Option<bool>,
}

impl Batch {
    pub fn new(text: &str) -> Batch {
        Batch { lines: py::splitlines(text).iter().map(|l| l.to_string()).collect(), next: 0, done: 0, out: vec![], ok: None }
    }

    /// Lines in the batch, blank lines and comments included.
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// The output so far.
    pub fn out(&self) -> &[String] {
        &self.out
    }

    /// Commands run so far without an error.
    pub fn done(&self) -> usize {
        self.done
    }

    /// The batch has ended: every line ran, a line failed, or it was stopped.
    pub fn over(&self) -> bool {
        self.ok.is_some()
    }

    /// The next line to run as (line number from 1, its text), past blank lines and comments.
    /// None when the batch is over or nothing is left.
    pub fn upcoming(&self) -> Option<(usize, &str)> {
        if self.over() {
            return None;
        }
        for (k, line) in self.lines.iter().enumerate().skip(self.next) {
            if !matches!(tokenize(line), Ok(t) if t.is_empty()) {
                return Some((k + 1, py::strip(line)));
            }
        }
        None
    }

    /// Run the next command, past blank lines and comments. False once the batch is over.
    pub fn step(&mut self, s: &mut Session) -> bool {
        if self.over() {
            return false;
        }
        while self.next < self.lines.len() {
            let i = self.next + 1;
            let line = std::mem::take(&mut self.lines[self.next]);
            self.next += 1;
            let toks = match tokenize(&line) {
                Ok(t) => t,
                Err(CmdError::Bad(e)) | Err(CmdError::Internal(e)) => {
                    self.out.push(format!("line {i} failed: {}", py::strip(&line)));
                    self.out.push(format!("  error: {e}"));
                    self.out.push(stop_line(self.done, i));
                    self.ok = Some(false);
                    return false;
                }
            };
            if toks.is_empty() {
                continue;
            }
            s.batch_line = Some(i);
            let r = s.run(&toks);
            s.batch_line = None;
            match r {
                Ok(res) => {
                    self.done += 1;
                    self.out.extend(res.into_iter().map(|r| format!("{i}: {r}")));
                }
                Err(e) => {
                    let msg: Vec<&str> = e.split('\n').collect();
                    self.out.push(format!("line {i} failed: {}", py::strip(&line)));
                    self.out.push(format!("  error: {}", msg[0]));
                    self.out.extend(msg[1..].iter().map(|m| m.to_string()));
                    self.out.push(stop_line(self.done, i));
                    self.ok = Some(false);
                    return false;
                }
            }
            if self.upcoming().is_none() {
                self.end_ok();
                return false;
            }
            return true;
        }
        self.end_ok();
        false
    }

    fn end_ok(&mut self) {
        if self.ok.is_none() {
            self.out.push(format!("ok: {} command{}", self.done, plural(self.done)));
            self.ok = Some(true);
        }
    }

    /// End the batch before its next command. The commands run so far stay saved.
    pub fn stop(&mut self, why: &str) {
        let Some((i, _)) = self.upcoming() else {
            if !self.over() {
                self.end_ok();
            }
            return;
        };
        self.out.push(format!(
            "stopped ({why}): {} command{} before line {i} are saved; line {i} and after were not run",
            self.done,
            plural(self.done)
        ));
        self.next = self.lines.len();
        self.ok = Some(false);
    }

    /// Run what is left, then -> (the whole output, ok), with the lines `run_batch` adds at the
    /// end: an offer block left open, and what waits for an agent.
    pub fn finish(mut self, s: &mut Session) -> (Vec<String>, bool) {
        while self.step(s) {}
        if let Some(o) = s.offer.take() {
            self.out.push(format!("offer {} was not saved: an offer block ends with offer end", o.name));
        }
        if let Some(w) = waiting_line(s) {
            self.out.push(w);
        }
        (self.out, self.ok.unwrap_or(true))
    }
}

/// '2 new notes, 1 pick: run notes, picks' when something new waits for an agent; None for the
/// editor or when nothing waits. A session kept between batches gives each line once: the next
/// batch stays quiet until what waits changes.
pub fn waiting_line(s: &Session) -> Option<String> {
    if s.who == USER || s.dry {
        return None;
    }
    let mut parts: Vec<String> = vec![];
    let mut cmds: Vec<&str> = vec![];
    let counts = (|| -> Result<(usize, usize), String> {
        let n = if s.notes_path().exists() { NotesFile::open(&s.notes_path())?.unread().len() } else { 0 };
        let p = if s.options_path().exists() { OptionsFile::open(&s.options_path())?.unread_picks().len() } else { 0 };
        Ok((n, p))
    })();
    let (n, p) = match counts {
        Ok(x) => x,
        Err(e) => return Some(format!("the notes or options file does not read: {e}")),
    };
    let rows = s.changes_log().since_mark(&s.who, "changes", None);
    if n > 0 {
        parts.push(format!("{n} new note{}", plural(n)));
        cmds.push("notes");
    }
    if p > 0 {
        parts.push(format!("{p} pick{}", plural(p)));
        cmds.push("picks");
    }
    if !rows.is_empty() {
        let k = rows.len();
        let users = rows.iter().all(|r| r.who == USER);
        parts.push(if users { format!("{k} hand edit{}", plural(k)) } else { format!("{k} change{} by others", plural(k)) });
        cmds.push("changes");
    }
    // said once: the same line comes again only after what waits has changed
    let line = (!parts.is_empty()).then(|| format!("{}: run {}", parts.join(", "), cmds.join(", ")));
    let mut told = s.told_waiting.borrow_mut();
    if *told == line {
        return None;
    }
    *told = line.clone();
    line
}

/// The help text (commands.c_help): every command, or one in full.
pub fn help(args: &[String]) -> Result<Vec<String>, String> {
    cmds::help_lines(args)
}
