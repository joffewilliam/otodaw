//! Finding the sample files: `discover`, `lock_flags` and `file_hash` of `tools/music/daw/library.py`.
//!
//! The walk order is Python's `os.walk` with sorted directories and sorted file names: a directory's
//! files first, then its sub-folders in name order. Id collisions and duplicate tie-breaks depend on it.
use blake2::{digest::{Update, VariableOutput}, Blake2bVar};
use indexmap::IndexMap;
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use crate::names::{self, slug};

pub const CANCELLED: &str = "Sample scan cancelled.";
pub const SFZ_REASON: &str = "SFZ instrument (played through the catalogue)";
pub const SAMPLE_FOLDER_MISSING: &str = "sample folder from the settings is not there";
pub const UNREADABLE_PREFIX: &str = "folder could not be read: ";

/// One audio file: its pack, the pack's root folder and the file.
#[derive(Clone, Debug)]
pub struct Found {
    pub pack: String,
    pub root: PathBuf,
    pub file: PathBuf,
}

/// What `discover` found.
#[derive(Debug, Default)]
pub struct Discovery {
    /// Every audio file, in Python's order.
    pub found: Vec<Found>,
    /// Libraries and folders that are not indexed, with the reason (`skipped_libs` of the index).
    pub skipped: IndexMap<String, String>,
    /// Folders and files that could not be read: (path, message). The rest is still indexed.
    pub problems: Vec<(String, String)>,
    /// Pack roots that were wanted but could not be read: (pack or folder name, root).
    pub unreadable_roots: Vec<(String, PathBuf)>,
}

/// `Path.as_posix()`: forward slashes, no trailing slash.
pub fn path_key(p: &Path) -> String {
    let mut s = p.to_string_lossy().replace('\\', "/");
    while s.len() > 1 && s.ends_with('/') && !s.ends_with(":/") {
        s.pop();
    }
    s
}

fn cancelled(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        Err(CANCELLED.into())
    } else {
        Ok(())
    }
}

/// Python's `os.path.splitext(name)[1].lower()`; empty when there is none.
fn py_ext(name: &str) -> String {
    match name.rfind('.') {
        Some(i) if !name[..i].chars().all(|c| c == '.') => name[i..].to_lowercase(),
        _ => String::new(),
    }
}

fn is_audio_ext(ext: &str) -> bool {
    matches!(ext, ".wav" | ".aif" | ".aiff" | ".flac" | ".mp3")
}

/// Sort like Python sorts `Path` objects: case-insensitive on Windows, by code point elsewhere.
fn sort_paths(v: &mut [PathBuf]) {
    if cfg!(windows) {
        v.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    } else {
        v.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
    }
}

struct Walk<'a> {
    only: Option<&'a [&'a str]>,
    cancel: &'a AtomicBool,
    files: Vec<PathBuf>,
    sfz: bool,
    errors: Vec<(PathBuf, String)>,
}

impl Walk<'_> {
    /// One directory of `os.walk`: its files in name order, then its sub-folders in name order.
    fn dir(&mut self, dir: &Path, rel: &mut Vec<String>) -> Result<(), String> {
        cancelled(self.cancel)?;
        let rd = match std::fs::read_dir(dir) {
            Ok(rd) => rd,
            Err(e) => {
                self.errors.push((dir.to_path_buf(), e.to_string()));
                return Ok(());
            }
        };
        let mut dirs: Vec<String> = Vec::new();
        let mut files: Vec<String> = Vec::new();
        let mut symlinked: HashSet<String> = HashSet::new();
        for entry in rd {
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    self.errors.push((dir.to_path_buf(), e.to_string()));
                    continue;
                }
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_link = entry.file_type().map(|t| t.is_symlink()).unwrap_or(false);
            // `DirEntry.is_dir()` follows links; `os.walk` does not descend into linked folders.
            let is_dir = if is_link { std::fs::metadata(entry.path()).map(|m| m.is_dir()).unwrap_or(false) } else { entry.file_type().map(|t| t.is_dir()).unwrap_or(false) };
            if is_dir {
                if is_link {
                    symlinked.insert(name.clone());
                }
                dirs.push(name);
            } else {
                files.push(name);
            }
        }
        dirs.retain(|d| !d.starts_with('.') && d != "__MACOSX");
        dirs.sort();
        files.sort();
        for f in &files {
            let ext = py_ext(f);
            if ext == ".sfz" {
                self.sfz = true;
            } else if is_audio_ext(&ext) && !f.starts_with('.') {
                if let Some(only) = self.only {
                    if !rel.iter().any(|d| only.contains(&d.as_str())) {
                        continue;
                    }
                }
                self.files.push(dir.join(f));
            }
        }
        for d in dirs {
            if symlinked.contains(&d) {
                continue;
            }
            rel.push(d.clone());
            let r = self.dir(&dir.join(&d), rel);
            rel.pop();
            r?;
        }
        Ok(())
    }
}

/// (audio files, has_sfz, read errors) under `root`. Skips hidden folders and `__MACOSX`.
/// `only`: keep files that sit under a folder with one of these names (at any depth).
pub fn walk_audio(root: &Path, only: Option<&[&str]>, cancel: &AtomicBool) -> Result<(Vec<PathBuf>, bool, Vec<(PathBuf, String)>), String> {
    let mut w = Walk { only, cancel, files: vec![], sfz: false, errors: vec![] };
    w.dir(root, &mut Vec::new())?;
    Ok((w.files, w.sfz, w.errors))
}

/// List every sample file, plus the libraries that are skipped. Same rules and order as `library.discover`.
/// `Err` only when `cancel` is set. A folder that cannot be read is reported and the others go on.
pub fn discover(libs: &Path, sample_folders: &[PathBuf], cancel: &AtomicBool) -> Result<Discovery, String> {
    let mut d = Discovery::default();
    let add = |d: &mut Discovery, pack: &str, root: &Path, files: Vec<PathBuf>, errors: Vec<(PathBuf, String)>| -> bool {
        // The root itself failing means nothing under it was read: the pack is skipped, not empty.
        let root_failed = errors.iter().find(|(p, _)| p == root).map(|(_, e)| e.clone());
        if let Some(e) = root_failed {
            d.skipped.insert(pack.to_string(), format!("{UNREADABLE_PREFIX}{e}"));
            d.unreadable_roots.push((pack.to_string(), root.to_path_buf()));
            d.problems.push((path_key(root), e));
            return false;
        }
        for (p, e) in errors {
            d.problems.push((path_key(&p), e));
        }
        d.found.extend(files.into_iter().map(|file| Found { pack: pack.to_string(), root: root.to_path_buf(), file }));
        true
    };
    let subdirs = |dir: &Path| -> Result<Vec<PathBuf>, String> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(dir).map_err(|e| e.to_string())?.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_dir()).collect();
        sort_paths(&mut v);
        Ok(v)
    };
    // No libs folder is the normal case for an installed app: only the sample folders count.
    let lib_dirs = match subdirs(libs) {
        Ok(v) => v,
        Err(_) if !libs.exists() => vec![],
        Err(e) => {
            d.skipped.insert(path_key(libs), format!("{UNREADABLE_PREFIX}{e}"));
            d.unreadable_roots.push((path_key(libs), libs.to_path_buf()));
            d.problems.push((path_key(libs), e));
            vec![]
        }
    };
    let ed = libs.join("edmprod");
    if ed.is_dir() {
        match subdirs(&ed) {
            Ok(subs) => {
                for sub in subs {
                    cancelled(cancel)?;
                    let name = sub.file_name().unwrap().to_string_lossy().into_owned();
                    let (files, _, errors) = walk_audio(&sub, None, cancel)?;
                    add(&mut d, &format!("edmprod_{name}"), &sub, files, errors);
                }
            }
            Err(e) => {
                d.skipped.insert("edmprod".into(), format!("{UNREADABLE_PREFIX}{e}"));
                d.unreadable_roots.push(("edmprod".into(), ed.clone()));
                d.problems.push((path_key(&ed), e));
            }
        }
    }
    for lib in lib_dirs.into_iter().filter(|p| p.file_name().is_some_and(|n| n != "edmprod")) {
        cancelled(cancel)?;
        let name = lib.file_name().unwrap().to_string_lossy().into_owned();
        if let Some((_, why)) = names::EXCLUDED_LIBS.iter().find(|(n, _)| *n == name) {
            d.skipped.insert(name, (*why).to_string());
            continue;
        }
        let (files, sfz, errors) = walk_audio(&lib, names::only_dirs(&name), cancel)?;
        if sfz {
            d.skipped.insert(name, SFZ_REASON.to_string());
            continue;
        }
        add(&mut d, &name, &lib, files, errors);
    }
    // Sample folders from the settings: every audio file, one pack per folder named after it.
    let mut taken: HashSet<String> = d.found.iter().map(|f| f.pack.clone()).collect();
    taken.extend(d.skipped.keys().cloned());
    for folder in sample_folders {
        cancelled(cancel)?;
        if !folder.is_dir() {
            d.skipped.insert(path_key(folder), SAMPLE_FOLDER_MISSING.to_string());
            d.unreadable_roots.push((path_key(folder), folder.clone()));
            continue;
        }
        let base = folder.file_name().map(|n| slug(&n.to_string_lossy())).filter(|s| !s.is_empty()).unwrap_or_else(|| "samples".into());
        let (mut name, mut k) = (base.clone(), 2);
        while taken.contains(&name) {
            name = format!("{base}_{k}");
            k += 1;
        }
        taken.insert(name.clone());
        let (files, _, errors) = walk_audio(folder, None, cancel)?;
        add(&mut d, &name, folder, files, errors);
    }
    Ok(d)
}

/// `{library: {ai_ok, redistribute, licence}}` from `assets.lock.json`; empty when it can't be read.
pub fn lock_flags(lock_file: Option<&Path>) -> IndexMap<String, Value> {
    let read = || -> Option<IndexMap<String, Value>> {
        let text = std::fs::read_to_string(lock_file?).ok()?;
        let doc: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
        let mut out = IndexMap::new();
        for l in doc.get("libraries").map(|v| v.as_array().cloned()).unwrap_or(Some(vec![]))? {
            let name = l.get("name")?.as_str()?.to_string();
            out.insert(name, json!({
                "ai_ok": l.get("ai_ok").cloned().unwrap_or(Value::Bool(true)),
                "redistribute": l.get("redistribute").cloned().unwrap_or(Value::Null),
                "licence": l.get("licence").cloned().unwrap_or(Value::Null),
            }));
        }
        Some(out)
    };
    read().unwrap_or_default()
}

/// `hashlib.blake2b(digest_size=16).hexdigest()` of the file.
pub fn file_hash(path: &Path) -> std::io::Result<String> {
    let mut h = Blake2bVar::new(16).expect("16 is a valid digest size");
    let mut f = std::fs::File::open(path)?;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    let mut out = [0u8; 16];
    h.finalize_variable(&mut out).expect("output size matches");
    Ok(out.iter().map(|b| format!("{b:02x}")).collect())
}

/// `(size, mtime_ns)` exactly as Python's `os.stat` reports `st_size` and `st_mtime_ns`.
pub fn file_fingerprint(path: &Path) -> Result<(u64, u64), String> {
    let md = std::fs::metadata(path).map_err(|e| e.to_string())?;
    let t = md.modified().map_err(|e| e.to_string())?;
    let ns = match t.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => d.as_nanos(),
        Err(_) => return Err("modified time is before 1970".into()),
    };
    Ok((md.len(), ns as u64))
}
