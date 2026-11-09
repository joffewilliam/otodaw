//! The word bank: vocals cut into one file per word, for the `words` command (a private experiment;
//! nothing shows without `<tools>/word_bank_venv`).
//!
//! Each source is a folder `<tools>/word_bank/<source>/` (or under `MUSIC_WORD_BANK`):
//! `status.json`, the source audio, `vocals.wav` when it was separated, `transcript.json`,
//! `words.json` and `words/<id>.wav`.
//!
//! A job runs through the stages downloading (links only), separating, transcribing, cutting. Each
//! finished stage is noted in `status.json`, so a restart resumes after the last one. Jobs run one
//! at a time in a background process (`worker_main`) with no console window at below-normal
//! priority, so neither the app nor an agent's turn waits; the process ends when the queue is empty.

pub mod cut;
mod jobs;
pub mod link;
pub mod measure;
mod runner;

pub use jobs::{run_queue, run_queue_locked, source_order, status_of};
pub use runner::{find_ffmpeg, Fetched, PythonRunner, Runner, CREATE_NO_WINDOW_BELOW_NORMAL};

use music_model::seams::{SeamError, WordBank, WordMeasure, WordSource, WordTake, SR};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const STATUS: &str = "status.json";
pub(crate) const WORDS_JSON: &str = "words.json";
pub(crate) const TRANSCRIPT: &str = "transcript.json";
pub(crate) const VOCALS: &str = "vocals.wav";
pub(crate) const REST: &str = "no_vocals.wav";
const WORKER_ARG: &str = "--word-bank-worker";

/// Files the bank takes.
pub const AUDIO_EXT: &[&str] = &["mp3", "wav"];

/// The folder that holds every source.
pub fn bank_root(tools: &Path) -> PathBuf {
    match std::env::var("MUSIC_WORD_BANK") {
        Ok(p) if !p.is_empty() => PathBuf::from(p),
        _ => tools.join("word_bank"),
    }
}

/// A source's status file as a JSON object (empty when it can't be read).
pub(crate) fn read_status(dir: &Path) -> Value {
    std::fs::read_to_string(dir.join(STATUS)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| json!({}))
}

pub(crate) fn write_status(dir: &Path, v: &Value) -> Result<(), String> {
    let text = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    let tmp = dir.join("status.json.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, dir.join(STATUS)).map_err(|e| format!("{}: {e}", dir.display()))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// The source folders in the bank.
pub(crate) fn source_dirs(bank: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(bank) else { return vec![] };
    let mut out: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir() && p.join(STATUS).is_file()).collect();
    out.sort();
    out
}

pub(crate) fn user(m: impl Into<String>) -> SeamError {
    SeamError::User(m.into())
}

/// The bank on disk.
pub struct Bank {
    pub root: PathBuf,
    tools: PathBuf,
    /// Start the background process when there's work (off in tests).
    spawn: bool,
}

/// The seam for `music_model::seams::set_word_bank`.
pub fn catalog(tools: &Path) -> Box<dyn WordBank> {
    Box::new(Bank::new(tools))
}

impl Bank {
    pub fn new(tools: &Path) -> Bank {
        Bank { root: bank_root(tools), tools: tools.to_path_buf(), spawn: true }
    }

    /// A bank in `root` that never starts a process.
    pub fn quiet(root: &Path) -> Bank {
        Bank { root: root.to_path_buf(), tools: PathBuf::new(), spawn: false }
    }

    /// Queue files, a folder or a YouTube link. Returns one line for each.
    pub fn add_target(&self, target: &str, raw: bool) -> Result<Vec<String>, String> {
        let t = target.trim().trim_matches('"');
        if t.is_empty() {
            return Err("Give a file, a folder or a YouTube link.".into());
        }
        let lower = t.to_ascii_lowercase();
        let p = PathBuf::from(t);
        if lower.starts_with("http://") || lower.starts_with("https://") || (!p.exists() && (lower.contains("youtube.com") || lower.contains("youtu.be"))) {
            return Ok(vec![self.add_link(t, raw)?]);
        }
        let files: Vec<PathBuf> = if p.is_dir() {
            let mut v: Vec<PathBuf> = std::fs::read_dir(&p).map_err(|e| format!("{}: {e}", p.display()))?.flatten().map(|e| e.path()).filter(|f| f.is_file() && audio_ok(f)).collect();
            v.sort();
            if v.is_empty() {
                return Err(format!("No MP3 or WAV files in {}.", p.display()));
            }
            v
        } else if p.is_file() {
            if !audio_ok(&p) {
                return Err(format!("{} is not an MP3 or WAV file.", name_of(&p)));
            }
            vec![p]
        } else {
            return Err(format!("No such file or folder: {t}"));
        };
        files.iter().map(|f| self.add_file(f, raw)).collect()
    }

    /// Queue several files at once (the File menu's picker).
    pub fn add_files(&self, files: &[PathBuf], raw: bool) -> Result<Vec<String>, String> {
        for f in files {
            if !audio_ok(f) {
                return Err(format!("{} is not an MP3 or WAV file.", name_of(f)));
            }
        }
        files.iter().map(|f| self.add_file(f, raw)).collect()
    }

    fn free_name(&self, base: &str) -> String {
        let base = if base.is_empty() { "vocals" } else { base };
        if !self.root.join(base).exists() {
            return base.to_string();
        }
        (2..).map(|k| format!("{base}_{k}")).find(|n| !self.root.join(n).exists()).unwrap()
    }

    fn add_file(&self, file: &Path, raw: bool) -> Result<String, String> {
        let size = std::fs::metadata(file).map_err(|e| format!("{}: {e}", file.display()))?.len();
        let original = name_of(file);
        for dir in source_dirs(&self.root) {
            let st = read_status(&dir);
            if st["original"].as_str() == Some(original.as_str()) && st["size"].as_u64() == Some(size) {
                return self.again(&dir, st, raw);
            }
        }
        let name = self.free_name(&link::slug(&file.file_stem().unwrap_or_default().to_string_lossy()));
        let dir = self.root.join(&name);
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let ext = file.extension().unwrap_or_default().to_string_lossy().to_lowercase();
        let audio = format!("source.{ext}");
        std::fs::copy(file, dir.join(&audio)).map_err(|e| format!("{}: {e}", file.display()))?;
        write_status(&dir, &json!({"state": "queued", "original": original, "size": size, "audio": audio, "raw": raw, "added": now_ms(), "done": ["downloading"]}))?;
        Ok(format!("queued {name}"))
    }

    fn add_link(&self, url: &str, raw: bool) -> Result<String, String> {
        let id = link::video_id(url)?;
        for dir in source_dirs(&self.root) {
            let st = read_status(&dir);
            if st["video_id"].as_str() == Some(id.as_str()) {
                return self.again(&dir, st, raw);
            }
        }
        let name = self.free_name(&format!("yt_{}", id.to_ascii_lowercase()));
        let dir = self.root.join(&name);
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        write_status(&dir, &json!({"state": "queued", "url": url.trim(), "video_id": id, "raw": raw, "added": now_ms(), "done": []}))?;
        Ok(format!("queued {name}"))
    }

    /// The same file or video again: a failed one goes back in the queue, from its last finished
    /// stage; anything else is left as it is.
    fn again(&self, dir: &Path, mut st: Value, raw: bool) -> Result<String, String> {
        let name = name_of(dir);
        if st["state"].as_str() == Some("failed") {
            st["state"] = json!("queued");
            st["error"] = json!("");
            st["tries"] = json!(0);
            st["raw"] = json!(raw || st["raw"].as_bool().unwrap_or(false));
            write_status(dir, &st)?;
            return Ok(format!("queued {name} again"));
        }
        Ok(format!("already added: {name}"))
    }

    /// Start the background process when work waits and none is running.
    pub fn kick(&self) {
        if !self.spawn || !jobs::has_work(&self.root) || jobs::worker_running(&self.root) {
            return;
        }
        let _ = spawn_worker(&self.root, &self.tools);
    }

    pub fn sources_now(&self) -> Vec<WordSource> {
        source_order(&self.root).iter().map(|d| status_of(d)).collect()
    }
}

fn audio_ok(f: &Path) -> bool {
    f.extension().map(|e| AUDIO_EXT.contains(&e.to_string_lossy().to_lowercase().as_str())).unwrap_or(false)
}

fn name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

/// Stop this program's standard handles passing to programs it starts. Windows gives a child every
/// inheritable handle, even with its own output sent elsewhere, so whoever reads this program's
/// output through a pipe would otherwise wait for the whole queue to finish. Programs that are
/// meant to share them still can: Rust makes its own inheritable copy for those.
#[cfg(windows)]
fn keep_standard_handles() {
    use std::ffi::c_void;
    extern "system" {
        fn GetStdHandle(which: u32) -> *mut c_void;
        fn SetHandleInformation(handle: *mut c_void, mask: u32, flags: u32) -> i32;
    }
    const HANDLE_FLAG_INHERIT: u32 = 1;
    // STD_INPUT_HANDLE, STD_OUTPUT_HANDLE and STD_ERROR_HANDLE
    for which in [-10i32, -11, -12] {
        // SAFETY: both calls only read or set a flag on a handle this process owns; a missing
        // standard handle comes back null or invalid and is skipped.
        unsafe {
            let handle = GetStdHandle(which as u32);
            if !handle.is_null() && handle as isize != -1 {
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

/// Start `<this program> --word-bank-worker <bank> <tools>`: no window, below normal
/// priority, and no pipe shared with whoever ran this command.
fn spawn_worker(bank: &Path, tools: &Path) -> Result<(), String> {
    use std::process::{Command, Stdio};
    std::fs::create_dir_all(bank).map_err(|e| e.to_string())?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut c = Command::new(exe);
    c.arg(WORKER_ARG).arg(bank).arg(tools).current_dir(bank).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        keep_standard_handles();
        c.creation_flags(CREATE_NO_WINDOW_BELOW_NORMAL);
    }
    c.spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// In a program's `main`: when this process was started as the word bank's background process, run
/// the queue and return true.
pub fn worker_main(args: &[String]) -> bool {
    let [_, flag, bank, tools] = args else { return false };
    if flag != WORKER_ARG {
        return false;
    }
    let runner = PythonRunner::new(Path::new(tools));
    run_queue_locked(Path::new(bank), &runner);
    true
}

impl WordBank for Bank {
    fn add(&mut self, target: &str, raw: bool) -> SR<Vec<String>> {
        let lines = self.add_target(target, raw).map_err(user)?;
        self.kick();
        Ok(lines)
    }

    fn remove(&mut self, source: &str) -> SR<()> {
        let Some(dir) = source_dirs(&self.root).into_iter().find(|d| name_of(d) == source) else {
            return Err(user(format!("no source '{source}' (words lists them)")));
        };
        let st = read_status(&dir);
        let state = st["state"].as_str().unwrap_or("");
        if !matches!(state, "queued" | "ready" | "failed") && jobs::worker_running(&self.root) {
            return Err(user(format!("{source} is {state}: remove it when it has finished")));
        }
        std::fs::remove_dir_all(&dir).map_err(|e| user(format!("{}: {e}", dir.display())))
    }

    fn sources(&mut self) -> SR<Vec<WordSource>> {
        // a job left behind by a closed program carries on from its last finished stage
        self.kick();
        Ok(self.sources_now())
    }

    fn takes(&mut self, source: Option<&str>) -> SR<Vec<WordTake>> {
        let mut out = vec![];
        for dir in source_dirs(&self.root) {
            if source.is_some_and(|s| s != name_of(&dir)) {
                continue;
            }
            if read_status(&dir)["state"].as_str() != Some("ready") {
                continue;
            }
            let text = std::fs::read_to_string(dir.join(WORDS_JSON)).map_err(|e| SeamError::Internal(format!("OSError: {e} (at {})", dir.display())))?;
            out.extend(jobs::parse_words(&text).map_err(|e| SeamError::Internal(format!("ValueError: {e} (at {})", dir.display())))?);
        }
        Ok(out)
    }

    fn wav(&mut self, take: &WordTake) -> SR<PathBuf> {
        let f = self.root.join(&take.source).join("words").join(format!("{}.wav", take.id));
        if !f.is_file() {
            return Err(user(format!("{} is missing from the word bank", take.id)));
        }
        Ok(f)
    }

    fn measure(&mut self, take: &WordTake) -> SR<Option<WordMeasure>> {
        let f = self.wav(take)?;
        let Ok(audio) = crate::samples::load_audio(&f) else { return Ok(None) };
        Ok(measure::measure([audio.left(), audio.right()], crate::samples::SR as f64))
    }
}
