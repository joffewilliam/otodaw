//! The incremental and cancellation properties of the index build, with measurements supplied by the
//! test (no audio is decoded): cold build, reuse, changed, removed, per-file errors, unknown fields
//! kept, atomic replace and cancel, and a pack folder that disappears.
use music_library::index::{build_index_with, BuildConfig};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::{Duration, SystemTime},
};

fn dir() -> PathBuf {
    let p = std::env::temp_dir().join(format!("music-library-scan-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

/// What the test measurer reports: a broken file is an error, the rest has a length and a peak.
fn measure(path: &Path) -> Value {
    if path.file_stem().unwrap() == "broken" {
        return json!({"error": "unreadable"});
    }
    let len = std::fs::metadata(path).unwrap().len();
    json!({"sr": 44100, "ch": 1, "frames": len, "length_s": len as f64 / 100.0, "peak_db": -6.0})
}

fn key(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

#[test]
fn cold_incremental_changed_removed_errors_and_atomic_cancel() {
    let d = dir();
    let libs = d.join("libs");
    let root = libs.join("pack");
    std::fs::create_dir_all(&root).unwrap();
    let kick = root.join("kick.wav");
    std::fs::write(&kick, b"one").unwrap();
    std::fs::write(root.join("broken.flac"), b"bad").unwrap();
    let cfg = BuildConfig { libs: libs.clone(), workers: 2, ..Default::default() };
    let index = d.join("cache").join("index.json");
    let cancel = AtomicBool::new(false);
    let calls = AtomicUsize::new(0);
    let counted = |p: &Path| {
        calls.fetch_add(1, Ordering::Relaxed);
        measure(p)
    };
    let read = || -> Value { serde_json::from_slice(&std::fs::read(&index).unwrap()).unwrap() };

    // cold: one sample, one error
    let first = build_index_with(&cfg, &index, &cancel, None, &counted).unwrap();
    assert_eq!((first.stats.measured, first.unreadable.len()), (2, 1));
    let doc = read();
    assert_eq!(doc["samples"].as_object().unwrap().len(), 1);
    assert!(doc["samples"].get("pack/kick").is_some());
    assert_eq!(doc["errors"].as_object().unwrap().len(), 1);
    let original = std::fs::read(&index).unwrap();

    // unchanged: nothing measured, the error stays; top-level and record extras are kept
    let mut edited = doc.clone();
    edited["custom"] = json!({"kept": true});
    edited["samples"]["pack/kick"]["unknown"] = json!("preserved");
    std::fs::write(&index, serde_json::to_vec(&edited).unwrap()).unwrap();
    let before = calls.load(Ordering::Relaxed);
    let second = build_index_with(&cfg, &index, &cancel, None, &counted).unwrap();
    assert_eq!((second.stats.reused, second.stats.measured, second.unreadable.len()), (2, 0, 1));
    assert_eq!(calls.load(Ordering::Relaxed), before);
    let doc = read();
    assert_eq!(doc["custom"]["kept"], true);
    assert_eq!(doc["samples"]["pack/kick"]["unknown"], "preserved");

    // changed content: measured again, extra record fields survive
    std::fs::write(&kick, b"changed length").unwrap();
    std::fs::OpenOptions::new().write(true).open(&kick).unwrap().set_modified(SystemTime::now() + Duration::from_secs(30)).unwrap();
    let mut edited = read();
    edited["samples"]["pack/kick"]["external_field"] = json!({"keep": true});
    std::fs::write(&index, serde_json::to_vec(&edited).unwrap()).unwrap();
    let third = build_index_with(&cfg, &index, &cancel, None, &counted).unwrap();
    assert_eq!((third.stats.measured, third.stats.changed), (1, 1));
    let doc = read();
    assert_eq!(doc["samples"]["pack/kick"]["external_field"]["keep"], true);
    assert_eq!(doc["files"][key(&kick)]["m"]["frames"], 14);

    // removed
    std::fs::remove_file(&kick).unwrap();
    let fourth = build_index_with(&cfg, &index, &cancel, None, &counted).unwrap();
    assert_eq!(fourth.stats.removed, 1);
    let doc = read();
    assert!(doc["samples"].get("pack/kick").is_none() && doc["files"].get(key(&kick)).is_none());
    std::fs::write(&kick, b"one").unwrap();
    build_index_with(&cfg, &index, &cancel, None, &counted).unwrap();

    // cancel: the index file is not touched
    let original = std::fs::read(&index).unwrap_or(original);
    cancel.store(true, Ordering::Relaxed);
    assert!(build_index_with(&cfg, &index, &cancel, None, &counted).is_err());
    assert_eq!(std::fs::read(&index).unwrap(), original);

    // the pack folder disappears: reported, not fatal, the index stays a complete valid file
    cancel.store(false, Ordering::Relaxed);
    std::fs::remove_dir_all(&root).unwrap();
    let sample_folder = d.join("Extra");
    let cfg2 = BuildConfig { sample_folders: vec![sample_folder.clone()], ..cfg.clone() };
    let report = build_index_with(&cfg2, &index, &cancel, None, &counted).unwrap();
    assert!(report.skipped_libs.contains_key(&key(&sample_folder)));
    assert!(read()["samples"].as_object().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(d);
}
