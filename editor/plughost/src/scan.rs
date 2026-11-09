//! The plugin scanner: finds VST3 and CLAP files in folders, scans each one in its own short-lived
//! host process with a time limit, and keeps the results in a JSON cache. A rescan only scans
//! files that are new or changed (modified time or size). Files that failed, crashed or hung
//! stay on the failed list and aren't tried again until they change (or `retry_failed`).

use std::collections::HashMap;
use std::io;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::protocol::{BusInfo, Format, Kind, PluginInfo};
use crate::win;

pub const CACHE_VERSION: u32 = 1;

/// One plugin class found in a file (a VST3 file can hold several).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ScannedClass {
    pub class_id: String,
    pub name: String,
    pub vendor: String,
    pub version: String,
    pub kind: Kind,
    /// VST3 sub-categories (`Instrument|Synth`) or CLAP features (`instrument synthesizer`).
    pub category: String,
    pub inputs: Vec<BusInfo>,
    pub outputs: Vec<BusInfo>,
    #[serde(default)]
    pub sdk_version: String,
    /// Set when the file loaded but this class couldn't be created.
    #[serde(default)]
    pub error: Option<String>,
}

impl ScannedClass {
    pub fn from_info(i: &PluginInfo, category: &str) -> ScannedClass {
        ScannedClass {
            class_id: i.class_id.clone(),
            name: i.name.clone(),
            vendor: i.vendor.clone(),
            version: i.version.clone(),
            kind: i.kind,
            category: category.to_string(),
            inputs: i.inputs.clone(),
            outputs: i.outputs.clone(),
            sdk_version: String::new(),
            error: None,
        }
    }

    /// Main bus channel counts (inputs, outputs).
    pub fn channels(&self) -> (u32, u32) {
        let main = |b: &[BusInfo]| b.iter().find(|b| b.main).or(b.first()).map(|b| b.channels).unwrap_or(0);
        (main(&self.inputs), main(&self.outputs))
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ScanStatus {
    Ok,
    /// The file loaded in the scan process but reported an error (not a plugin, no classes).
    Failed,
    /// The scan process crashed.
    Crashed,
    /// The scan process didn't finish within the time limit and was killed.
    TimedOut,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ScanEntry {
    /// The bundle folder or file as found (what `PluginRef` loads).
    pub path: String,
    pub format: Format,
    /// Modified time of the plugin binary, milliseconds since 1970.
    pub modified: u64,
    pub size: u64,
    pub status: ScanStatus,
    pub error: Option<String>,
    pub classes: Vec<ScannedClass>,
    pub scan_ms: u64,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct ScanCache {
    pub version: u32,
    pub entries: Vec<ScanEntry>,
}

impl ScanCache {
    pub fn load(path: &Path) -> ScanCache {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice::<ScanCache>(&b).ok())
            .filter(|c| c.version == CACHE_VERSION)
            .unwrap_or(ScanCache { version: CACHE_VERSION, entries: Vec::new() })
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).map_err(io::Error::other)?)?;
        std::fs::rename(&tmp, path)
    }
}

#[derive(Debug, Clone)]
pub struct ScanOptions {
    /// `music-plughost.exe`.
    pub exe: PathBuf,
    /// Time limit per file.
    pub timeout: Duration,
    /// Scan processes run at once.
    pub parallel: usize,
    /// Scan files on the failed list again even when they haven't changed.
    pub retry_failed: bool,
}

impl Default for ScanOptions {
    fn default() -> Self {
        ScanOptions { exe: crate::client::HostOptions::default().exe, timeout: Duration::from_secs(60), parallel: 4, retry_failed: false }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ScanReport {
    /// Every file found, from this scan or the cache, sorted by path.
    pub entries: Vec<ScanEntry>,
    /// Files scanned this time (new, changed, or retried).
    pub scanned: Vec<String>,
    /// Files taken from the cache unchanged.
    pub reused: usize,
    /// Cache entries dropped because the file is gone.
    pub removed: usize,
}

impl ScanReport {
    pub fn ok(&self) -> impl Iterator<Item = &ScanEntry> {
        self.entries.iter().filter(|e| e.status == ScanStatus::Ok)
    }
    pub fn failed(&self) -> impl Iterator<Item = &ScanEntry> {
        self.entries.iter().filter(|e| e.status != ScanStatus::Ok)
    }
}

/// The standard plugin folders on Windows.
pub fn default_folders() -> Vec<(PathBuf, Format)> {
    let mut v = Vec::new();
    if let Some(c) = std::env::var_os("CommonProgramFiles") {
        let c = PathBuf::from(c);
        v.push((c.join("VST3"), Format::Vst3));
        v.push((c.join("CLAP"), Format::Clap));
    }
    if let Some(l) = std::env::var_os("LOCALAPPDATA") {
        let l = PathBuf::from(l).join("Programs").join("Common");
        v.push((l.join("VST3"), Format::Vst3));
        v.push((l.join("CLAP"), Format::Clap));
    }
    v
}

fn has_ext(p: &Path, ext: &str) -> bool {
    p.extension().map(|e| e.eq_ignore_ascii_case(ext)).unwrap_or(false)
}

/// Plugin files under the folders: VST3 bundle folders and single .vst3 files, .clap files.
pub fn find_files(folders: &[(PathBuf, Format)]) -> Vec<(PathBuf, Format)> {
    fn walk(dir: &Path, f: Format, depth: u32, out: &mut Vec<(PathBuf, Format)>) {
        if depth > 8 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        // the listing already says what is a folder: no extra file-system call per entry
        // (links and junctions are followed with one more call)
        let mut items: Vec<(PathBuf, bool)> = rd
            .flatten()
            .map(|e| {
                let p = e.path();
                let dir = match e.file_type() {
                    Ok(t) if t.is_symlink() => p.is_dir(),
                    Ok(t) => t.is_dir(),
                    Err(_) => false,
                };
                (p, dir)
            })
            .collect();
        items.sort();
        for (p, is_dir) in items {
            match f {
                Format::Vst3 if has_ext(&p, "vst3") => out.push((p, f)),
                Format::Clap if has_ext(&p, "clap") && !is_dir => out.push((p, f)),
                _ if is_dir => walk(&p, f, depth + 1, out),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for (d, f) in folders {
        walk(d, *f, 0, &mut out);
    }
    out
}

/// The binary inside a VST3 bundle folder, or the path itself.
pub fn vst3_binary(path: &Path) -> Option<PathBuf> {
    if path.is_file() {
        return Some(path.to_path_buf());
    }
    let arch = path.join("Contents").join("x86_64-win");
    let same = arch.join(path.file_name()?);
    if same.is_file() {
        return Some(same);
    }
    std::fs::read_dir(&arch).ok()?.flatten().map(|e| e.path()).find(|p| has_ext(p, "vst3") && p.is_file())
}

fn stamp(path: &str, format: Format) -> Option<(u64, u64)> {
    if format == Format::Internal {
        return Some((0, 0));
    }
    let p = Path::new(path);
    let bin = if format == Format::Vst3 { vst3_binary(p)? } else { p.to_path_buf() };
    let md = std::fs::metadata(bin).ok()?;
    let modified = md.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_millis() as u64;
    Some((modified, md.len()))
}

/// One step of a scan, for a progress display: `done` of `total` files that needed a scan are
/// finished. The first call has `done` 0 and no file. Each later call names the file that just
/// finished and how it went; a file that failed, crashed or timed out has `error` set.
#[derive(Debug, Clone, PartialEq)]
pub struct ScanProgress {
    pub done: usize,
    pub total: usize,
    pub path: Option<String>,
    pub status: Option<ScanStatus>,
    pub error: Option<String>,
}

/// Scans the folders plus `extra` files, reusing cache entries for unchanged files, and writes
/// the cache back.
pub fn scan(cache_path: &Path, folders: &[(PathBuf, Format)], extra: &[(String, Format)], opts: &ScanOptions) -> io::Result<ScanReport> {
    scan_with_progress(cache_path, folders, extra, opts, &|_| {})
}

/// `scan`, calling `progress` before the first file and after each one. A file whose scan
/// crashes, hangs or panics is listed as failed and the scan goes on with the next one.
pub fn scan_with_progress(
    cache_path: &Path,
    folders: &[(PathBuf, Format)],
    extra: &[(String, Format)],
    opts: &ScanOptions,
    progress: &(dyn Fn(&ScanProgress) + Sync),
) -> io::Result<ScanReport> {
    let cache = ScanCache::load(cache_path);
    let mut old: HashMap<(String, Format), ScanEntry> = cache.entries.into_iter().map(|e| ((e.path.clone(), e.format), e)).collect();
    let mut found: Vec<(String, Format)> = find_files(folders).into_iter().map(|(p, f)| (p.to_string_lossy().into_owned(), f)).collect();
    for e in extra {
        if !found.contains(e) {
            found.push(e.clone());
        }
    }
    let mut report = ScanReport::default();
    let mut todo: Vec<(String, Format, u64, u64)> = Vec::new();
    for (path, format) in found {
        let Some((modified, size)) = stamp(&path, format) else { continue };
        match old.remove(&(path.clone(), format)) {
            Some(e) if e.modified == modified && e.size == size && (e.status == ScanStatus::Ok || !opts.retry_failed) => {
                report.reused += 1;
                report.entries.push(e);
            }
            _ => todo.push((path, format, modified, size)),
        }
    }
    report.removed = old.len();
    report.scanned = todo.iter().map(|t| t.0.clone()).collect();

    let total = todo.len();
    progress(&ScanProgress { done: 0, total, path: None, status: None, error: None });
    let queue = Mutex::new(todo);
    let results = Mutex::new(Vec::new());
    let done = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|sc| {
        for _ in 0..opts.parallel.max(1) {
            sc.spawn(|| loop {
                let Some((path, format, modified, size)) = lock(&queue).pop() else { break };
                let e = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| scan_one(&path, format, modified, size, opts))).unwrap_or_else(|_| ScanEntry {
                    path: path.clone(),
                    format,
                    modified,
                    size,
                    status: ScanStatus::Failed,
                    error: Some("the scan stopped unexpectedly".into()),
                    classes: Vec::new(),
                    scan_ms: 0,
                });
                let n = done.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                progress(&ScanProgress { done: n, total, path: Some(e.path.clone()), status: Some(e.status), error: e.error.clone() });
                lock(&results).push(e);
            });
        }
    });
    report.entries.extend(results.into_inner().unwrap_or_else(|p| p.into_inner()));
    report.entries.sort_by(|a, b| a.path.to_lowercase().cmp(&b.path.to_lowercase()));
    ScanCache { version: CACHE_VERSION, entries: report.entries.clone() }.save(cache_path)?;
    Ok(report)
}

/// A lock that a panicking worker can't poison for the others.
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

#[derive(Deserialize)]
struct ScanOutput {
    ok: bool,
    #[serde(default)]
    classes: Vec<ScannedClass>,
    #[serde(default)]
    error: Option<String>,
}

/// Scans one file in a new process.
pub fn scan_one(path: &str, format: Format, modified: u64, size: u64, opts: &ScanOptions) -> ScanEntry {
    use std::os::windows::process::CommandExt;
    let t0 = Instant::now();
    let out = std::env::temp_dir().join(format!("{}.json", win::unique_name("scan")));
    let mut entry = ScanEntry { path: path.to_string(), format, modified, size, status: ScanStatus::Failed, error: None, classes: Vec::new(), scan_ms: 0 };
    let child = Command::new(&opts.exe)
        .arg("--scan")
        .arg(path)
        .arg("--format")
        .arg(format.as_str())
        .arg("--out")
        .arg(&out)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000) // no console window
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            entry.error = Some(format!("can't start the scanner: {e}"));
            return entry;
        }
    };
    let h = child.as_raw_handle() as windows_sys::Win32::Foundation::HANDLE;
    if win::wait_any(&[h], Some(opts.timeout)).is_none() {
        let _ = child.kill();
        let _ = child.wait();
        entry.status = ScanStatus::TimedOut;
        entry.error = Some(format!("no answer within {} s", opts.timeout.as_secs()));
    } else {
        let code = child.wait().ok().and_then(|s| s.code()).unwrap_or(-1) as u32;
        match std::fs::read(&out).ok().and_then(|b| serde_json::from_slice::<ScanOutput>(&b).ok()) {
            Some(o) if o.ok => {
                entry.status = ScanStatus::Ok;
                entry.classes = o.classes;
            }
            Some(o) => entry.error = o.error.or(Some("scan failed".into())),
            None => {
                entry.status = ScanStatus::Crashed;
                entry.error = Some(format!("the scan process crashed (exit code 0x{code:08x})"));
            }
        }
    }
    let _ = std::fs::remove_file(&out);
    entry.scan_ms = t0.elapsed().as_millis() as u64;
    entry
}
