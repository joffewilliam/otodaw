//! Building the on-disk sample index: `build_index` of `tools/music/daw/library.py`.
//!
//! One build discovers the files, drops demos and identical copies, measures what changed (in
//! parallel), works the records out again from the stored measurements, and replaces the index
//! file only after everything succeeded: the new document is written to a temporary file next to it
//! and renamed over it. Setting the cancel flag at any point leaves the old index untouched.
//!
//! The index keeps what this builder does not know: unknown top-level keys, unknown fields of a
//! sample record (matched by file path) and unknown fields of a `files` entry survive a rebuild.
//!
//! Instrument records come from the catalogue (`catalogue.rs`, pure JSON) and are appended last.
//!
//! The hashing and measuring threads run at low priority (`lower_thread_priority`), so a scan
//! leaves the app and the audio thread alone.
use crate::{
    analysis, catalogue,
    discover::{self, file_fingerprint, file_hash, lock_flags, path_key, CANCELLED},
    names::{self, finish_tags},
};
use indexmap::IndexMap;
use serde_json::{Map, Value};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::{Duration, Instant},
};

/// The index file's version (`library.py` INDEX_VERSION).
pub const INDEX_VERSION: i64 = 1;
/// Bump when the measurements change what they measure; older measurements are then redone.
pub const ANALYSIS_VERSION: i64 = 2;

/// What a build reads. No Python or settings file is involved.
#[derive(Clone, Debug, Default)]
pub struct BuildConfig {
    /// The `libs` folder: `edmprod/<pack>` and one folder per library.
    pub libs: PathBuf,
    /// More sample folders (settings); each is one pack named after the folder.
    pub sample_folders: Vec<PathBuf>,
    /// `assets.lock.json`, for `ai_ok`, `redistribute` and `licence`.
    pub lock_file: Option<PathBuf>,
    /// `(instruments.json, instruments.d)`. None: no instrument records.
    pub catalogue: Option<(PathBuf, PathBuf)>,
    /// Measuring threads. 0: the CPU count minus 4 (1 to 14), like the Python build.
    pub workers: usize,
    /// Measure every file again.
    pub full: bool,
}

/// How many files each step touched.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildStats {
    /// Measurements taken from the old index.
    pub reused: usize,
    /// Files measured in this build.
    pub measured: usize,
    /// Files in the old index that are not in the new one (gone, dropped as copies, or in an unreadable pack).
    pub removed: usize,
    /// Files in the new index that were not in the old one.
    pub added: usize,
    /// Files in both whose size or modified time differ.
    pub changed: usize,
    /// Identical copies left out.
    pub dedup_dropped: usize,
    /// Files left out because the name says "demo".
    pub demos_skipped: usize,
}

#[derive(Clone, Debug, Default)]
pub struct BuildReport {
    pub stats: BuildStats,
    /// Files and folders that could not be read: (path, message). Everything else was indexed.
    pub unreadable: Vec<(String, String)>,
    /// Libraries and folders left out, with the reason (`skipped_libs` of the index).
    pub skipped_libs: IndexMap<String, String>,
    /// Things worth telling the user: packs dropped because their folder could not be read, a broken old index, a bad catalogue.
    pub warnings: Vec<String>,
    /// Entries in `files`.
    pub files: usize,
    /// Entries in `samples`, instruments included.
    pub samples: usize,
    pub elapsed: Duration,
}

/// `<tools>/cache/library_index.json`, the same place `Library::index_path` reads.
pub fn default_index_path(tools: &Path) -> PathBuf {
    crate::Library::index_path(tools)
}

const TOP_KEYS: &[&str] = &["version", "analysis_version", "built", "libs", "skipped_libs", "demos_skipped", "errors", "files", "samples"];
const FILE_KEYS: &[&str] = &["size", "mtime_ns", "m", "hash"];
/// Every field this builder writes into a sample record.
const RECORD_KEYS: &[&str] = &[
    "pack", "name", "id", "kind", "kind_source", "type", "type_source", "bpm", "bpm_source", "bpm_conf", "bars", "key", "key_root",
    "key_mode", "key_source", "key_conf", "root_note", "root_midi", "root_source", "length_s", "peak_db", "loudness", "rms_db",
    "centroid_hz", "tail_s", "stereo", "width", "tags", "path", "m", "ai_ok", "redistribute", "licence", "also_at", "bright_pct", "error",
];

type Extras = HashMap<String, Vec<(String, Value)>>;

struct Item {
    pack: String,
    root: PathBuf,
    file: PathBuf,
    key: String,
    size: u64,
    mtime_ns: u64,
}

fn cancelled(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        Err(CANCELLED.into())
    } else {
        Ok(())
    }
}

/// Python's `Path.stem`.
fn stem(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 && i + 1 < name.len() => &name[..i],
        _ => name,
    }
}

/// Python's `json.dumps` writes `NaN` and `Infinity`; read them as `null`.
fn parse_old(bytes: &[u8]) -> Option<Value> {
    if let Ok(v) = serde_json::from_slice(bytes) {
        return Some(v);
    }
    let mut out = Vec::with_capacity(bytes.len());
    let (mut i, mut in_str, mut esc) = (0, false, false);
    while i < bytes.len() {
        let c = bytes[i];
        if in_str {
            out.push(c);
            if esc {
                esc = false;
            } else if c == b'\\' {
                esc = true;
            } else if c == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if c == b'"' {
            in_str = true;
        } else if let Some(n) = [&b"NaN"[..], b"-Infinity", b"Infinity"].iter().find(|t| bytes[i..].starts_with(t)).map(|t| t.len()) {
            out.extend_from_slice(b"null");
            i += n;
            continue;
        }
        out.push(c);
        i += 1;
    }
    serde_json::from_slice(&out).ok()
}

/// Run `f` over `items` on `workers` threads, in order of index. Items not reached (cancelled) stay `None`.
fn par_map<T: Sync, R: Send>(items: &[T], workers: usize, cancel: &AtomicBool, f: &(dyn Fn(&T) -> R + Sync)) -> Vec<Option<R>> {
    let next = AtomicUsize::new(0);
    let n = workers.clamp(1, items.len().max(1));
    let parts: Vec<Vec<(usize, R)>> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..n)
            .map(|_| {
                s.spawn(|| {
                    lower_thread_priority();
                    let mut got = Vec::new();
                    while !cancel.load(Ordering::Relaxed) {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= items.len() {
                            break;
                        }
                        got.push((i, f(&items[i])));
                    }
                    got
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().expect("worker thread")).collect()
    });
    let mut out: Vec<Option<R>> = (0..items.len()).map(|_| None).collect();
    for (i, r) in parts.into_iter().flatten() {
        out[i] = Some(r);
    }
    out
}

/// Run the calling thread below everything else in the process: Windows' lowest thread priority,
/// the same base priority the Python build's below-normal worker processes had. Does nothing on
/// other systems.
pub fn lower_thread_priority() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST};
        // SAFETY: the pseudo handle of the calling thread is always valid; a failure only leaves the priority as it was.
        unsafe {
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
        }
    }
}

fn default_workers() -> usize {
    let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    cpus.saturating_sub(4).clamp(1, 14)
}

/// Build the index at `index_path` from the files on disk. See the module comment.
///
/// `Err` when `cancel` is set (the old index is left as it was) or when the new index can't be written.
/// Unreadable files and folders are in the report, not errors. `progress(done, total)` is called from
/// the measuring threads after each measured file.
pub fn build_index(config: &BuildConfig, index_path: &Path, cancel: &AtomicBool, progress: Option<&(dyn Fn(usize, usize) + Sync)>) -> Result<BuildReport, String> {
    build_index_with(config, index_path, cancel, progress, &analysis::measure_file)
}

/// `build_index` that writes the Python build's progress lines to `log`: what was found, what is
/// left to measure, how far measuring is (at most every half second), and the result.
pub fn build_index_logged(config: &BuildConfig, index_path: &Path, cancel: &AtomicBool, log: &(dyn Fn(&str) + Sync)) -> Result<BuildReport, String> {
    build_inner(config, index_path, cancel, None, &analysis::measure_file, log)
}

/// `build_index` with the measuring step given. `measure` returns the `m` object of one file, or `{"error": ...}`.
pub fn build_index_with(
    config: &BuildConfig,
    index_path: &Path,
    cancel: &AtomicBool,
    progress: Option<&(dyn Fn(usize, usize) + Sync)>,
    measure: &(dyn Fn(&Path) -> Value + Sync),
) -> Result<BuildReport, String> {
    build_inner(config, index_path, cancel, progress, measure, &|_| {})
}

fn build_inner(
    config: &BuildConfig,
    index_path: &Path,
    cancel: &AtomicBool,
    progress: Option<&(dyn Fn(usize, usize) + Sync)>,
    measure: &(dyn Fn(&Path) -> Value + Sync),
    log: &(dyn Fn(&str) + Sync),
) -> Result<BuildReport, String> {
    let t0 = Instant::now();
    cancelled(cancel)?;
    let mut report = BuildReport::default();

    // The old index: what can be reused, and what is kept as it is.
    let old_doc: Option<Value> = match std::fs::read(index_path) {
        Ok(b) => {
            let v = parse_old(&b);
            if v.is_none() {
                report.warnings.push(format!("The old index {} could not be read; it is rebuilt from scratch.", index_path.display()));
            }
            v
        }
        Err(_) => None,
    };
    let old_obj: Option<&Map<String, Value>> = old_doc.as_ref().and_then(Value::as_object).filter(|o| o.get("version").and_then(Value::as_i64) == Some(INDEX_VERSION));
    let reusable = !config.full && old_obj.is_some_and(|o| o.get("analysis_version").and_then(Value::as_i64) == Some(ANALYSIS_VERSION));
    let empty = Map::new();
    let old_files: &Map<String, Value> = old_obj.and_then(|o| o.get("files")).and_then(Value::as_object).unwrap_or(&empty);
    let (top_extras, sample_extras, file_extras) = collect_extras(old_obj);

    let disc = discover::discover(&config.libs, &config.sample_folders, cancel)?;
    let flags = lock_flags(config.lock_file.as_deref());
    report.unreadable.extend(disc.problems.iter().cloned());
    report.skipped_libs = disc.skipped.clone();
    let packs: HashSet<&str> = disc.found.iter().map(|f| f.pack.as_str()).collect();
    let mut skipped: Vec<&str> = disc.skipped.keys().map(String::as_str).collect();
    skipped.sort_unstable();
    log(&format!(
        "found {} audio files in {} packs; skipped libraries: {}",
        disc.found.len(),
        packs.len(),
        if skipped.is_empty() { "none".to_string() } else { skipped.join(", ") }
    ));
    for (name, root) in &disc.unreadable_roots {
        let prefix = format!("{}/", path_key(root));
        let n = old_files.keys().filter(|k| k.starts_with(&prefix)).count();
        if n > 0 {
            report.warnings.push(format!("{n} files of {name} left the index because {} could not be read.", root.display()));
        }
    }

    // Demos are not samples.
    let mut items: Vec<Item> = Vec::new();
    let mut stat_errors: Vec<(String, String)> = Vec::new();
    for f in disc.found {
        cancelled(cancel)?;
        let fname = f.file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if names::is_demo(stem(&fname)) {
            report.stats.demos_skipped += 1;
            continue;
        }
        let key = path_key(&f.file);
        match file_fingerprint(&f.file) {
            Ok((size, mtime_ns)) => items.push(Item { pack: f.pack, root: f.root, file: f.file, key, size, mtime_ns }),
            Err(e) => stat_errors.push((key, e)),
        }
    }
    report.unreadable.extend(stat_errors.iter().cloned());

    // Identical files (a pack that is also inside another): keep one copy. Same size first, then the hash.
    let mut by_size: HashMap<u64, Vec<usize>> = HashMap::new();
    let mut pack_count: HashMap<&str, usize> = HashMap::new();
    for (i, it) in items.iter().enumerate() {
        by_size.entry(it.size).or_default().push(i);
        *pack_count.entry(it.pack.as_str()).or_default() += 1;
    }
    let todo: Vec<usize> = (0..items.len()).filter(|i| by_size[&items[*i].size].len() > 1).collect();
    let hash_of = |i: &usize| -> Option<String> {
        let it = &items[*i];
        if reusable {
            if let Some(o) = old_files.get(&it.key) {
                if o.get("size").and_then(Value::as_u64) == Some(it.size) && o.get("mtime_ns").and_then(Value::as_u64) == Some(it.mtime_ns) {
                    if let Some(h) = o.get("hash").and_then(Value::as_str).filter(|h| !h.is_empty()) {
                        return Some(h.to_string());
                    }
                }
            }
        }
        file_hash(&it.file).ok()
    };
    let hashed = par_map(&todo, 8, cancel, &hash_of);
    cancelled(cancel)?;
    let mut hashes: HashMap<usize, String> = HashMap::new();
    for (i, h) in todo.iter().zip(hashed) {
        if let Some(Some(h)) = h {
            hashes.insert(*i, h);
        }
    }
    let mut groups: HashMap<(u64, &str), Vec<usize>> = HashMap::new();
    for (i, h) in &hashes {
        groups.entry((items[*i].size, h.as_str())).or_default().push(*i);
    }
    let mut dupes: HashMap<String, Vec<String>> = HashMap::new();
    let mut drop: HashSet<usize> = HashSet::new();
    for g in groups.values_mut() {
        if g.len() < 2 {
            continue;
        }
        g.sort_by(|a, b| {
            let (x, y) = (&items[*a], &items[*b]);
            (pack_count[x.pack.as_str()], x.key.chars().count(), &x.key).cmp(&(pack_count[y.pack.as_str()], y.key.chars().count(), &y.key))
        });
        for i in &g[1..] {
            drop.insert(*i);
            dupes.entry(items[g[0]].key.clone()).or_default().push(items[*i].key.clone());
        }
    }
    report.stats.dedup_dropped = drop.len();
    let hashes_by_key: HashMap<String, String> = hashes.iter().filter(|(i, _)| !drop.contains(i)).map(|(i, h)| (items[*i].key.clone(), h.clone())).collect();
    let items: Vec<Item> = items.into_iter().enumerate().filter(|(i, _)| !drop.contains(i)).map(|(_, it)| it).collect();

    // Measure what changed.
    let mut meas: HashMap<String, Value> = HashMap::new();
    let mut need: Vec<usize> = Vec::new();
    for (i, it) in items.iter().enumerate() {
        let o = if reusable { old_files.get(&it.key) } else { None };
        match o {
            Some(o) if o.get("size").and_then(Value::as_u64) == Some(it.size) && o.get("mtime_ns").and_then(Value::as_u64) == Some(it.mtime_ns) && o.get("m").is_some() => {
                meas.insert(it.key.clone(), o["m"].clone());
            }
            _ => need.push(i),
        }
    }
    report.stats.reused = meas.len();
    report.stats.measured = need.len();
    log(&format!("unchanged: {}, to measure: {}, identical copies dropped: {}, demos skipped: {}", meas.len(), need.len(), drop.len(), report.stats.demos_skipped));
    need.sort_by_key(|i| std::cmp::Reverse(items[*i].size)); // big files first balances the threads
    let total = need.len();
    let done = AtomicUsize::new(0);
    let last_line = std::sync::Mutex::new(Instant::now());
    let measure_one = |i: &usize| -> Value {
        let f = &items[*i].file;
        let m = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| measure(f))).unwrap_or_else(|_| serde_json::json!({"error": "the analysis failed on this file"}));
        let d = done.fetch_add(1, Ordering::Relaxed) + 1;
        if let Some(p) = progress {
            p(d, total);
        }
        if let Ok(mut last) = last_line.try_lock() {
            if last.elapsed() >= Duration::from_millis(500) || d == total {
                *last = Instant::now();
                log(&format!("  measured {d}/{total} ({} s)", t0.elapsed().as_secs()));
            }
        }
        m
    };
    let workers = if config.workers == 0 { default_workers() } else { config.workers };
    let measured = par_map(&need, workers, cancel, &measure_one);
    cancelled(cancel)?;
    for (i, m) in need.iter().zip(measured) {
        meas.insert(items[*i].key.clone(), m.expect("every file measured unless cancelled"));
    }

    // Records, worked out again from the measurements.
    let mut files_out = Map::new();
    let mut prepared: Vec<Map<String, Value>> = Vec::with_capacity(items.len());
    let mut collide: HashMap<String, usize> = HashMap::new();
    for it in &items {
        let m = &meas[&it.key];
        let mut rec = names::make_record(&it.pack, &it.root, &it.file, m);
        rec.insert("path".into(), Value::String(it.key.clone()));
        rec.insert("m".into(), m.clone());
        let fl = flags.get(&it.pack);
        let flag = |k: &str, default: Value| fl.and_then(|f| f.get(k)).cloned().unwrap_or(default);
        rec.insert("ai_ok".into(), flag("ai_ok", Value::Bool(true)));
        rec.insert("redistribute".into(), flag("redistribute", Value::Null));
        rec.insert("licence".into(), flag("licence", Value::Null));
        if let Some(d) = dupes.get(&it.key) {
            rec.insert("also_at".into(), Value::Array(d.iter().cloned().map(Value::String).collect()));
        }
        let mut fe = Map::new();
        fe.insert("size".into(), it.size.into());
        fe.insert("mtime_ns".into(), it.mtime_ns.into());
        fe.insert("m".into(), m.clone());
        if let Some(h) = hashes_by_key.get(&it.key) {
            fe.insert("hash".into(), Value::String(h.clone()));
        }
        if let Some(ex) = file_extras.get(&it.key) {
            for (k, v) in ex {
                fe.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
        files_out.insert(it.key.clone(), Value::Object(fe));
        let id = rec.get("id").and_then(Value::as_str).unwrap_or("").to_string();
        *collide.entry(id).or_default() += 1;
        prepared.push(rec);
    }
    let mut errors = Map::new();
    let mut records: IndexMap<String, Value> = IndexMap::new();
    for mut rec in prepared {
        let id = rec["id"].as_str().unwrap_or("").to_string();
        let path = rec["path"].as_str().unwrap_or("").to_string();
        let id = if collide[&id] > 1 { names::id_with_collision(&id, &path) } else { id }; // same readable id: a short hash of the path
        rec.insert("id".into(), Value::String(id.clone()));
        match rec.get("error").filter(|e| !e.is_null() && e.as_str() != Some("")) {
            Some(e) => {
                errors.insert(path, e.clone());
            }
            None => {
                records.insert(id, Value::Object(rec));
            }
        }
    }
    finish_tags(&mut records);
    for r in records.values_mut() {
        let Some(obj) = r.as_object_mut() else { continue };
        let Some(ex) = obj.get("path").and_then(Value::as_str).and_then(|p| sample_extras.get(p)) else { continue };
        for (k, v) in ex {
            obj.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    if let Some((main, group)) = &config.catalogue {
        let (inst, warn) = catalogue::load_instrument_records(main, group);
        report.warnings.extend(warn);
        records.extend(inst);
    }
    for (p, e) in &stat_errors {
        errors.insert(p.clone(), Value::String(e.clone()));
    }
    for (p, e) in &disc.problems {
        errors.entry(p.clone()).or_insert_with(|| Value::String(e.clone()));
    }
    for (p, e) in &errors {
        if !report.unreadable.iter().any(|(q, _)| q == p) {
            report.unreadable.push((p.clone(), e.as_str().unwrap_or("").to_string()));
        }
    }

    let new_keys: HashSet<&String> = files_out.keys().collect();
    report.stats.removed = old_files.keys().filter(|k| !new_keys.contains(k)).count();
    for it in &items {
        match old_files.get(&it.key) {
            None => report.stats.added += 1,
            Some(o) if o.get("size").and_then(Value::as_u64) != Some(it.size) || o.get("mtime_ns").and_then(Value::as_u64) != Some(it.mtime_ns) => report.stats.changed += 1,
            Some(_) => {}
        }
    }
    report.files = files_out.len();
    report.samples = records.len();

    let mut doc = Map::new();
    doc.insert("version".into(), INDEX_VERSION.into());
    doc.insert("analysis_version".into(), ANALYSIS_VERSION.into());
    doc.insert("built".into(), Value::String(chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()));
    doc.insert("libs".into(), Value::String(config.libs.display().to_string()));
    doc.insert("skipped_libs".into(), Value::Object(report.skipped_libs.iter().map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect()));
    doc.insert("demos_skipped".into(), report.stats.demos_skipped.into());
    doc.insert("errors".into(), Value::Object(errors));
    doc.insert("files".into(), Value::Object(files_out));
    doc.insert("samples".into(), Value::Object(records.into_iter().collect()));
    for (k, v) in top_extras {
        doc.entry(k).or_insert(v);
    }
    write_atomic(index_path, &Value::Object(doc), cancel)?;
    report.elapsed = t0.elapsed();
    log(&format!("index written: {} entries, {} unreadable files, {} s -> {}", report.samples, report.unreadable.len(), report.elapsed.as_secs(), index_path.display()));
    Ok(report)
}

/// Fields of the old index this builder doesn't write: top-level, per sample path, per `files` path.
fn collect_extras(old: Option<&Map<String, Value>>) -> (Vec<(String, Value)>, Extras, Extras) {
    let Some(old) = old else { return (vec![], HashMap::new(), HashMap::new()) };
    let top = old.iter().filter(|(k, _)| !TOP_KEYS.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
    let mut samples: Extras = HashMap::new();
    if let Some(s) = old.get("samples").and_then(Value::as_object) {
        for r in s.values().filter_map(Value::as_object) {
            if r.get("kind").and_then(Value::as_str) == Some("instrument") {
                continue;
            }
            let Some(path) = r.get("path").and_then(Value::as_str) else { continue };
            let ex: Vec<(String, Value)> = r.iter().filter(|(k, _)| !RECORD_KEYS.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
            if !ex.is_empty() {
                samples.insert(path.to_string(), ex);
            }
        }
    }
    let mut files: Extras = HashMap::new();
    if let Some(f) = old.get("files").and_then(Value::as_object) {
        for (path, e) in f {
            let ex: Vec<(String, Value)> = e.as_object().into_iter().flatten().filter(|(k, _)| !FILE_KEYS.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
            if !ex.is_empty() {
                files.insert(path.clone(), ex);
            }
        }
    }
    (top, samples, files)
}

/// Replace the index only after the new one is complete on disk. The temporary file sits next to it
/// so the rename stays on one drive; a cancel before the rename leaves the old file as it was.
fn write_atomic(path: &Path, doc: &Value, cancel: &AtomicBool) -> Result<(), String> {
    use std::io::Write;
    use std::sync::atomic::AtomicU64;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    cancelled(cancel)?;
    let dir = match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let tmp = dir.join(format!(".library-index-{}-{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let outcome = (|| {
        let mut f = std::io::BufWriter::new(std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp).map_err(|e| e.to_string())?);
        serde_json::to_writer(&mut f, doc).map_err(|e| e.to_string())?;
        f.flush().map_err(|e| e.to_string())?;
        f.get_ref().sync_all().map_err(|e| e.to_string())?;
        drop(f);
        cancelled(cancel)?;
        std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
    })();
    if outcome.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    outcome
}
