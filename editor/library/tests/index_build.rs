//! The Rust index build against synthetic folders (WAVs written here, never played) and against the
//! real library and the index `library.py` wrote (skipped with a message when they are not there).
mod common;

use music_library::index::{build_index, build_index_with, default_index_path, BuildConfig, BuildReport};
use music_library::{Library, Query};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::{Duration, SystemTime},
};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn temp(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("music-index-build-{}-{}-{name}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

/// A quiet sine (amplitude 0.05), 16-bit mono 22.05 kHz.
fn wav(path: &Path, hz: f32, seconds: f32) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let spec = hound::WavSpec { channels: 1, sample_rate: 22050, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for i in 0..(22050.0 * seconds) as usize {
        let v = (i as f32 / 22050.0 * hz * std::f32::consts::TAU).sin() * 0.05;
        w.write_sample((v * i16::MAX as f32) as i16).unwrap();
    }
    w.finalize().unwrap();
}

/// Give the file a modified time later than any it had.
fn touch_later(path: &Path, secs: u64) {
    let f = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    f.set_modified(SystemTime::now() + Duration::from_secs(secs)).unwrap();
}

fn posix(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

struct World {
    dir: PathBuf,
    libs: PathBuf,
    index: PathBuf,
}

impl World {
    fn new(name: &str) -> World {
        let dir = temp(name);
        let libs = dir.join("libs");
        let w = World { index: dir.join("cache").join("library_index.json"), libs, dir };
        let kick = w.libs.join("packa/Kicks/kick_a.wav");
        wav(&kick, 55.0, 0.4);
        wav(&w.libs.join("packa/Loops/drum loop 128 bpm.wav"), 110.0, 1.0);
        wav(&w.libs.join("packa/Showcase demo.wav"), 220.0, 0.3);
        std::fs::write(w.libs.join("packa/corrupt.wav"), (0..2000u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect::<Vec<u8>>()).unwrap();
        std::fs::write(w.libs.join("packa/garbage.mp3"), (0..3000u32).map(|i| (i.wrapping_mul(40503) >> 3) as u8 | 0x01).collect::<Vec<u8>>()).unwrap();
        std::fs::write(w.libs.join("packa/empty.wav"), b"").unwrap();
        wav(&w.libs.join("packb/snare.wav"), 180.0, 0.2);
        std::fs::copy(&kick, w.libs.join("packb/kick_copy.wav")).unwrap(); // identical bytes: a duplicate
        w
    }
    fn config(&self) -> BuildConfig {
        BuildConfig { libs: self.libs.clone(), workers: 2, ..Default::default() }
    }
    fn build(&self) -> BuildReport {
        build_index(&self.config(), &self.index, &AtomicBool::new(false), None).unwrap()
    }
    fn doc(&self) -> Value {
        serde_json::from_slice(&std::fs::read(&self.index).unwrap()).unwrap()
    }
    fn key(&self, rel: &str) -> String {
        posix(&self.libs.join(rel))
    }
    fn no_temp_files(&self) -> bool {
        !self.index.parent().unwrap().read_dir().unwrap().any(|e| e.unwrap().file_name().to_string_lossy().ends_with(".tmp"))
    }
}

fn ids(doc: &Value) -> Vec<String> {
    doc["samples"].as_object().unwrap().keys().cloned().collect()
}

#[test]
fn cold_build_indexes_readable_files_and_reports_the_rest() {
    let w = World::new("cold");
    let r = w.build();
    let doc = w.doc();
    assert_eq!(
        doc.as_object().unwrap().keys().map(String::as_str).collect::<Vec<_>>(),
        ["version", "analysis_version", "built", "libs", "skipped_libs", "demos_skipped", "errors", "files", "samples"]
    );
    assert_eq!((doc["version"].as_i64(), doc["analysis_version"].as_i64(), doc["demos_skipped"].as_u64()), (Some(1), Some(2), Some(1)));
    // files: the kept kick copy, the loop, three unreadable ones and the snare. The demo and the duplicate are left out.
    let mut files: Vec<String> = doc["files"].as_object().unwrap().keys().cloned().collect();
    files.sort();
    let mut want: Vec<String> = ["packa/Loops/drum loop 128 bpm.wav", "packa/corrupt.wav", "packa/empty.wav", "packa/garbage.mp3", "packb/kick_copy.wav", "packb/snare.wav"].iter().map(|p| w.key(p)).collect();
    want.sort();
    assert_eq!(files, want);
    let s = &r.stats;
    assert_eq!((s.measured, s.reused, s.added, s.removed, s.changed, s.dedup_dropped, s.demos_skipped), (6, 0, 6, 0, 0, 1, 1));
    // The pack with fewer files keeps the copy; the other path is listed on it.
    let kept = &doc["samples"]["packb/kick_copy"];
    assert_eq!(kept["path"], w.key("packb/kick_copy.wav"));
    assert_eq!(kept["also_at"], json!([w.key("packa/Kicks/kick_a.wav")]));
    assert!(doc["files"][w.key("packb/kick_copy.wav")]["hash"].as_str().is_some_and(|h| h.len() == 32));
    // Unreadable files are in errors (and the report), not in samples; the rest is indexed.
    let mut bad: Vec<&String> = doc["errors"].as_object().unwrap().keys().collect();
    bad.sort();
    assert_eq!(bad, [&w.key("packa/corrupt.wav"), &w.key("packa/empty.wav"), &w.key("packa/garbage.mp3")]);
    for p in ["packa/corrupt.wav", "packa/empty.wav", "packa/garbage.mp3"] {
        assert!(r.unreadable.iter().any(|(k, _)| *k == w.key(p)), "{p} in the report");
        assert!(doc["files"][w.key(p)]["m"]["error"].is_string(), "{p} keeps its error as a measurement");
    }
    assert_eq!(ids(&doc), ["packa/loops/drum_loop_128_bpm", "packb/kick_copy", "packb/snare"]);
    assert_eq!(doc["samples"]["packa/loops/drum_loop_128_bpm"]["kind"], "loop");
    assert_eq!(doc["samples"]["packa/loops/drum_loop_128_bpm"]["bpm"], 128.0);
    assert_eq!(doc["samples"]["packb/snare"]["type"], "snare");
    assert_eq!((r.files, r.samples), (6, 3));
    assert!(w.no_temp_files());
}

#[test]
fn the_written_index_loads_and_answers_find() {
    let w = World::new("load");
    w.build();
    let lib = Library::load(&w.index).unwrap();
    assert_eq!(lib.records.len(), 3);
    assert!(lib.get("packb/snare").is_some());
    let hits = lib.find(&Query { ty: Some("snare".into()), ..Default::default() }).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(lib.records[hits[0].index].id, "packb/snare");
    assert_eq!(default_index_path(Path::new("T")), Library::index_path(Path::new("T")));
}

#[test]
fn rescan_without_changes_measures_nothing() {
    let w = World::new("rescan");
    w.build();
    let before = ids(&w.doc());
    let r = w.build();
    assert_eq!((r.stats.measured, r.stats.reused, r.stats.added, r.stats.removed, r.stats.changed), (0, 6, 0, 0, 0));
    assert_eq!(ids(&w.doc()), before, "old ids resolve unchanged");
    // The measurement function is not called at all.
    let calls = AtomicUsize::new(0);
    let counting = |p: &Path| {
        calls.fetch_add(1, Ordering::Relaxed);
        music_library::analysis::measure_file(p)
    };
    let r = build_index_with(&w.config(), &w.index, &AtomicBool::new(false), None, &counting).unwrap();
    assert_eq!((calls.load(Ordering::Relaxed), r.stats.measured), (0, 0));
    // A full build measures everything again.
    let full = BuildConfig { full: true, ..w.config() };
    let r = build_index_with(&full, &w.index, &AtomicBool::new(false), None, &counting).unwrap();
    assert_eq!((calls.load(Ordering::Relaxed), r.stats.measured), (6, 6));
}

#[test]
fn changed_added_and_removed_files() {
    let w = World::new("changes");
    w.build();
    let before = ids(&w.doc());
    // changed: different content and a later modified time
    let snare = w.libs.join("packb/snare.wav");
    wav(&snare, 300.0, 0.5);
    touch_later(&snare, 30);
    let r = w.build();
    assert_eq!((r.stats.measured, r.stats.changed, r.stats.reused, r.stats.added), (1, 1, 5, 0));
    let doc = w.doc();
    assert_eq!(doc["files"][w.key("packb/snare.wav")]["size"].as_u64(), Some(std::fs::metadata(&snare).unwrap().len()));
    assert_eq!(ids(&doc), before);
    // added
    wav(&w.libs.join("packb/Hats/closed hat 1.wav"), 8000.0, 0.1);
    let r = w.build();
    assert_eq!((r.stats.measured, r.stats.added), (1, 1));
    let doc = w.doc();
    assert!(doc["samples"].get("packb/hats/closed_hat_1").is_some());
    assert!(doc["files"].get(w.key("packb/Hats/closed hat 1.wav")).is_some());
    for id in &before {
        assert!(doc["samples"].get(id).is_some(), "{id} still resolves");
    }
    // removed
    std::fs::remove_file(w.libs.join("packb/Hats/closed hat 1.wav")).unwrap();
    std::fs::remove_file(&snare).unwrap();
    let r = w.build();
    assert_eq!((r.stats.measured, r.stats.removed), (0, 2));
    let doc = w.doc();
    assert!(doc["samples"].get("packb/snare").is_none() && doc["samples"].get("packb/hats/closed_hat_1").is_none());
    assert!(doc["files"].get(w.key("packb/snare.wav")).is_none());
}

#[test]
fn a_missing_folder_is_reported_and_the_rest_is_kept() {
    let w = World::new("missing");
    let extra = w.dir.join("My Samples");
    wav(&extra.join("pop.wav"), 440.0, 0.2);
    let gone = w.dir.join("not there");
    let cfg = BuildConfig { sample_folders: vec![extra.clone(), gone.clone()], ..w.config() };
    let cancel = AtomicBool::new(false);
    let r = build_index(&cfg, &w.index, &cancel, None).unwrap();
    assert!(r.skipped_libs.contains_key(&posix(&gone)));
    assert!(w.doc()["samples"].get("my_samples/pop").is_some(), "a sample folder is a pack named after it");
    // the sample folder goes away: not fatal, the other packs stay, and the report says what left
    std::fs::remove_dir_all(&extra).unwrap();
    let r = build_index(&cfg, &w.index, &cancel, None).unwrap();
    assert!(r.skipped_libs.contains_key(&posix(&extra)));
    assert!(r.warnings.iter().any(|m| m.contains("1 files")), "{:?}", r.warnings);
    assert_eq!(r.stats.removed, 1);
    let doc = w.doc();
    assert!(doc["samples"].get("my_samples/pop").is_none() && doc["samples"].get("packb/snare").is_some());
    // a whole pack folder deleted between builds: the other packs are kept
    std::fs::remove_dir_all(w.libs.join("packb")).unwrap();
    let r = build_index(&cfg, &w.index, &cancel, None).unwrap();
    assert!(r.stats.removed >= 2);
    assert!(w.doc()["samples"].get("packa/loops/drum_loop_128_bpm").is_some());
    // no libs folder at all, as in an installed app: nothing to report, and a sample folder still indexes
    wav(&extra.join("pop.wav"), 440.0, 0.2);
    std::fs::remove_dir_all(&w.libs).unwrap();
    let r = build_index(&cfg, &w.index, &cancel, None).unwrap();
    assert!(!r.skipped_libs.contains_key(&posix(&w.libs)), "{:?}", r.skipped_libs);
    assert!(!r.unreadable.iter().any(|(p, _)| p == &posix(&w.libs)), "{:?}", r.unreadable);
    assert_eq!(ids(&w.doc()), ["my_samples/pop"]);
}

#[test]
fn cancel_leaves_the_old_index_alone() {
    let w = World::new("cancel");
    w.build();
    let original = std::fs::read(&w.index).unwrap();
    let cancel = AtomicBool::new(true);
    assert!(build_index(&w.config(), &w.index, &cancel, None).is_err());
    assert_eq!(std::fs::read(&w.index).unwrap(), original);
    // cancelled in the middle of measuring
    for n in 0..4 {
        wav(&w.libs.join(format!("packb/new{n}.wav")), 100.0 + n as f32, 0.2);
    }
    let cancel = AtomicBool::new(false);
    let progress = |_done: usize, _total: usize| cancel.store(true, Ordering::Relaxed);
    let cfg = BuildConfig { workers: 1, ..w.config() };
    let e = build_index(&cfg, &w.index, &cancel, Some(&progress)).unwrap_err();
    assert!(e.contains("cancelled"), "{e}");
    assert_eq!(std::fs::read(&w.index).unwrap(), original);
    assert!(w.no_temp_files());
    // and a cold build that is cancelled creates no index file
    let cold = World::new("cancel-cold");
    assert!(build_index(&cold.config(), &cold.index, &AtomicBool::new(true), None).is_err());
    assert!(!cold.index.exists());
}

#[test]
fn progress_counts_the_measured_files() {
    let w = World::new("progress");
    let seen = std::sync::Mutex::new(Vec::new());
    let progress = |d: usize, t: usize| seen.lock().unwrap().push((d, t));
    build_index(&w.config(), &w.index, &AtomicBool::new(false), Some(&progress)).unwrap();
    let mut seen = seen.into_inner().unwrap();
    seen.sort();
    assert_eq!(seen, (1..=6).map(|d| (d, 6)).collect::<Vec<_>>());
}

#[test]
fn unknown_fields_survive_a_rebuild() {
    let w = World::new("unknown");
    w.build();
    let mut doc = w.doc();
    doc["custom"] = json!({"kept": true});
    doc["samples"]["packb/snare"]["external_field"] = json!({"keep": true});
    doc["samples"]["packa/loops/drum_loop_128_bpm"]["user_note"] = json!("mine");
    doc["samples"]["packb/snare"]["type"] = json!("stale value"); // a field the builder owns: worked out again
    doc["files"][w.key("packb/snare.wav")]["tool_state"] = json!(7);
    std::fs::write(&w.index, serde_json::to_vec(&doc).unwrap()).unwrap();
    // one file changes, one does not
    let snare = w.libs.join("packb/snare.wav");
    wav(&snare, 250.0, 0.3);
    touch_later(&snare, 30);
    let r = w.build();
    assert_eq!(r.stats.measured, 1);
    let doc = w.doc();
    assert_eq!(doc["custom"]["kept"], true);
    assert_eq!(doc["samples"]["packb/snare"]["external_field"]["keep"], true);
    assert_eq!(doc["samples"]["packa/loops/drum_loop_128_bpm"]["user_note"], "mine");
    assert_eq!(doc["samples"]["packb/snare"]["type"], "snare");
    assert_eq!(doc["files"][w.key("packb/snare.wav")]["tool_state"], 7);
    let keys: Vec<&str> = doc.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys[..9], ["version", "analysis_version", "built", "libs", "skipped_libs", "demos_skipped", "errors", "files", "samples"]);
    // an index from an older analysis is measured again, but still keeps its extras
    let mut doc = w.doc();
    doc["analysis_version"] = json!(1);
    std::fs::write(&w.index, serde_json::to_vec(&doc).unwrap()).unwrap();
    let r = w.build();
    assert_eq!((r.stats.measured, r.stats.reused), (6, 0));
    assert_eq!(w.doc()["samples"]["packb/snare"]["external_field"]["keep"], true);
    // an index that is not JSON is replaced, with a warning
    std::fs::write(&w.index, b"not json").unwrap();
    let r = w.build();
    assert_eq!(r.stats.measured, 6);
    assert!(!r.warnings.is_empty());
}

#[test]
fn instrument_records_come_from_the_catalogue() {
    let w = World::new("catalogue");
    let main = w.dir.join("instruments.json");
    std::fs::write(
        &main,
        json!({"_doc": "x", "instruments": {
            "drumkit": {"engine": "sfizz", "source": "s", "licence": "l", "use": "drums (GM map: 36 kick)", "range": [36, 82], "test_note": 38, "pitched": false, "gain_db": 0.0},
        }})
        .to_string(),
    )
    .unwrap();
    let group = w.dir.join("instruments.d");
    std::fs::create_dir_all(&group).unwrap();
    std::fs::write(
        group.join("keys.json"),
        json!({"instruments": {
            "grand_piano": {"engine": "sfizz", "source": "s", "licence": "l", "use": "keys (grand piano)", "key_range": [21, 108], "test_note": 60, "pitched": true, "gain_db": 0.0, "library": "salamander"},
        }})
        .to_string(),
    )
    .unwrap();
    let cfg = BuildConfig { catalogue: Some((main.clone(), group.clone())), ..w.config() };
    let r = build_index(&cfg, &w.index, &AtomicBool::new(false), None).unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let doc = w.doc();
    assert_eq!(ids(&doc), ["packa/loops/drum_loop_128_bpm", "packb/kick_copy", "packb/snare", "instrument/drumkit", "instrument/grand_piano"], "instruments come last");
    let d = &doc["samples"]["instrument/drumkit"];
    assert_eq!(d["pack"], "catalogue");
    assert_eq!(d["range"], json!([36, 82]));
    assert_eq!(d["tags"], json!(["drums", "map", "kick", "drumkit"]));
    assert_eq!(doc["samples"]["instrument/grand_piano"]["pack"], "salamander");
    assert_eq!(doc["samples"]["instrument/grand_piano"]["range"], json!([21, 108]));
    assert!(Library::load(&w.index).unwrap().get("instrument/drumkit").is_some());
    // a name in both files: no instruments, a warning, the sample records stay
    std::fs::write(
        group.join("dup.json"),
        json!({"instruments": {"drumkit": {"engine": "e", "source": "s", "licence": "l", "use": "u", "key_range": [1, 2], "test_note": 1, "pitched": false, "gain_db": 0.0}}}).to_string(),
    )
    .unwrap();
    let r = build_index(&cfg, &w.index, &AtomicBool::new(false), None).unwrap();
    assert_eq!(r.warnings.len(), 1);
    assert_eq!(ids(&w.doc()).len(), 3);
}

// ------------------------------------------------------------------------ the real library

const TOOLS: &str = "D:/New folder/tools/music";

fn real() -> Option<(PathBuf, PathBuf)> {
    let (libs, index) = (Path::new(TOOLS).join("libs"), Path::new(TOOLS).join("cache/library_index.json"));
    if libs.is_dir() && index.is_file() {
        Some((libs, index))
    } else {
        eprintln!("skipped: {TOOLS} has no libs folder or no library_index.json");
        None
    }
}

/// Exact equality, floats within 1e-9, integer and float kept apart, object key order compared.
fn same(path: &str, got: &Value, want: &Value, errs: &mut Vec<String>) {
    match (got, want) {
        (Value::Number(a), Value::Number(b)) if a.is_f64() != b.is_f64() => errs.push(format!("{path}: number kind differs: {a} vs {b}")),
        (Value::Number(a), Value::Number(b)) if a.is_f64() => {
            if (a.as_f64().unwrap() - b.as_f64().unwrap()).abs() > 1e-9 {
                errs.push(format!("{path}: {a} vs {b}"));
            }
        }
        (Value::Object(a), Value::Object(b)) => {
            if a.keys().ne(b.keys()) {
                errs.push(format!("{path}: keys {:?} vs {:?}", a.keys().collect::<Vec<_>>(), b.keys().collect::<Vec<_>>()));
            }
            for (k, v) in a {
                if let Some(w) = b.get(k) {
                    same(&format!("{path}/{k}"), v, w, errs);
                }
            }
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => a.iter().zip(b).enumerate().for_each(|(i, (x, y))| same(&format!("{path}[{i}]"), x, y, errs)),
        _ => {
            if got != want {
                errs.push(format!("{path}: {got} vs {want}"));
            }
        }
    }
}

/// Equal lists, with a short message that names the first difference.
fn assert_same_order<'a>(what: &str, a: impl Iterator<Item = &'a String>, b: impl Iterator<Item = &'a String>) {
    let (a, b): (Vec<_>, Vec<_>) = (a.collect(), b.collect());
    let i = a.iter().zip(&b).position(|(x, y)| x != y);
    assert!(a.len() == b.len() && i.is_none(), "{what}: {} vs {}, first difference at {i:?}: {:?} vs {:?}", a.len(), b.len(), i.map(|i| a[i]), i.map(|i| b[i]));
}

#[test]
fn file_times_are_python_st_mtime_ns() {
    let Some((_, index)) = real() else { return };
    let py: Value = serde_json::from_slice(&std::fs::read(index).unwrap()).unwrap();
    let (mut equal, mut differ, mut gone) = (0, 0, 0);
    let mut shown = 0;
    for (k, v) in py["files"].as_object().unwrap() {
        match music_library::discover::file_fingerprint(Path::new(k)) {
            Ok((size, ns)) if size == v["size"].as_u64().unwrap() && ns == v["mtime_ns"].as_u64().unwrap() => equal += 1,
            Ok((size, ns)) => {
                differ += 1;
                if shown < 5 {
                    shown += 1;
                    eprintln!("differs: {k}: rust ({size}, {ns}) python ({}, {})", v["size"], v["mtime_ns"]);
                }
            }
            Err(_) => gone += 1,
        }
    }
    eprintln!("mtime_ns and size equal to Python's for {equal} files, differ {differ}, gone {gone}");
    assert!(equal > 0 && differ == 0, "{differ} files have another size or time than the Python index");
}

#[test]
fn hashes_match_python() {
    let Some((_, index)) = real() else { return };
    let py: Value = serde_json::from_slice(&std::fs::read(index).unwrap()).unwrap();
    let mut n = 0;
    for (k, v) in py["files"].as_object().unwrap() {
        if let Some(h) = v.get("hash").and_then(Value::as_str) {
            assert_eq!(music_library::discover::file_hash(Path::new(k)).unwrap(), h, "{k}");
            n += 1;
            if n == 40 {
                break;
            }
        }
    }
    assert!(n > 0);
}

#[test]
fn real_library_gives_the_python_ids_and_records() {
    let Some((libs, py_index)) = real() else { return };
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/music"); // assets.lock.json and the catalogue
    let py: Value = serde_json::from_slice(&std::fs::read(&py_index).unwrap()).unwrap();
    let out = temp("real");
    let index = out.join("library_index.json");
    std::fs::copy(&py_index, &index).unwrap(); // the old index: stored hashes and measurements are reused
    let py_files = py["files"].as_object().unwrap();
    // Measurements come from the Python index, no audio is decoded.
    let missing = AtomicUsize::new(0);
    let lookup = |p: &Path| {
        py_files.get(&posix(p)).map(|f| f["m"].clone()).unwrap_or_else(|| {
            missing.fetch_add(1, Ordering::Relaxed);
            json!({"error": "not in the Python index"})
        })
    };
    let cfg = BuildConfig {
        sample_folders: common::sample_folders_in(py_files.keys(), &libs),
        libs,
        lock_file: Some(repo.join("assets.lock.json")),
        catalogue: Some((repo.join("instruments.json"), repo.join("instruments.d"))),
        workers: 4,
        ..Default::default()
    };
    let r = build_index_with(&cfg, &index, &AtomicBool::new(false), None, &lookup).unwrap();
    let rs: Value = serde_json::from_slice(&std::fs::read(&index).unwrap()).unwrap();
    eprintln!("report: {:?}, unreadable {}, warnings {:?}, {:.1}s", r.stats, r.unreadable.len(), r.warnings, r.elapsed.as_secs_f64());
    // the same files
    let (rf, pf) = (rs["files"].as_object().unwrap(), py_files);
    let only_rust: Vec<&String> = rf.keys().filter(|k| !pf.contains_key(*k)).collect();
    let only_py: Vec<&String> = pf.keys().filter(|k| !rf.contains_key(*k)).collect();
    eprintln!("files: rust {} python {}; only in Rust {:?}; only in Python {:?}", rf.len(), pf.len(), &only_rust[..only_rust.len().min(5)], &only_py[..only_py.len().min(5)]);
    assert!(only_rust.is_empty() && only_py.is_empty(), "discovery differs from the Python index");
    assert_same_order("files", rf.keys(), pf.keys());
    assert_eq!(missing.load(Ordering::Relaxed), 0);
    for (k, v) in pf {
        assert_eq!(rf[k].get("hash"), v.get("hash"), "{k}: hash");
    }
    // the same top level
    for k in ["version", "analysis_version", "demos_skipped", "skipped_libs", "errors"] {
        assert_eq!(rs[k], py[k], "{k}");
    }
    // the same records, in the same order
    let (rr, pr) = (rs["samples"].as_object().unwrap(), py["samples"].as_object().unwrap());
    assert_same_order("sample ids", rr.keys(), pr.keys());
    let (mut main_ok, mut whole_ok) = (0, 0);
    let mut shown = 0;
    for (id, p) in pr {
        let r = &rr[id];
        let main = ["id", "path", "pack", "kind", "type", "key", "bpm", "tags"].iter().all(|f| r.get(*f) == p.get(*f));
        let mut errs = vec![];
        same(id, r, p, &mut errs);
        main_ok += main as usize;
        whole_ok += errs.is_empty() as usize;
        if !errs.is_empty() && shown < 10 {
            shown += 1;
            eprintln!("record differs: {}", errs.join("; "));
        }
    }
    eprintln!("records: {} of {} equal on id/path/pack/kind/type/key/bpm/tags; {} equal in every field", main_ok, pr.len(), whole_ok);
    assert_eq!(main_ok, pr.len());
    assert_eq!(whole_ok, pr.len());
    let _ = std::fs::remove_dir_all(out);
}

// ------------------------------------------------------- Python's output on a synthetic library

/// Builds the folder `make_index_fixture.py` described, runs the Rust build with the same stored
/// measurements, and compares everything `library.build_index` wrote: files, hashes, records, order.
#[test]
fn matches_python_on_a_synthetic_library() {
    let spec: Value = serde_json::from_str(include_str!("index_expected.json")).unwrap();
    let dir = temp("fixture");
    for (rel, f) in spec["files"].as_object().unwrap() {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, f["content"].as_str().unwrap()).unwrap();
    }
    for d in spec["empty_dirs"].as_array().unwrap() {
        std::fs::create_dir_all(dir.join(d.as_str().unwrap())).unwrap();
    }
    let music = dir.join("music");
    std::fs::create_dir_all(music.join("instruments.d")).unwrap();
    std::fs::write(music.join("assets.lock.json"), spec["lock"].to_string()).unwrap();
    std::fs::write(music.join("instruments.json"), spec["catalogue_main"].to_string()).unwrap();
    for (name, doc) in spec["catalogue_group"].as_object().unwrap() {
        std::fs::write(music.join("instruments.d").join(name), doc.to_string()).unwrap();
    }
    let root = posix(&dir);
    let cfg = BuildConfig {
        libs: dir.join("libs"),
        sample_folders: spec["sample_folders"].as_array().unwrap().iter().map(|p| dir.join(p.as_str().unwrap())).collect(),
        lock_file: Some(music.join("assets.lock.json")),
        catalogue: Some((music.join("instruments.json"), music.join("instruments.d"))),
        workers: 2,
        ..Default::default()
    };
    let lookup = |p: &Path| {
        let rel = posix(p).strip_prefix(&format!("{root}/")).unwrap().to_string();
        spec["files"][&rel]["m"].clone()
    };
    let index = dir.join("cache/library_index.json");
    let r = build_index_with(&cfg, &index, &AtomicBool::new(false), None, &lookup).unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let got: Value = serde_json::from_slice(&std::fs::read(&index).unwrap()).unwrap();
    let mut want: Value = serde_json::from_str(&spec["expected"].to_string().replace("<ROOT>", &root)).unwrap();
    // the 4-hex suffix of a colliding id comes from the path
    for rec in want["samples"].as_array_mut().unwrap() {
        let id = rec["id"].as_str().unwrap().to_string();
        if let Some(base) = id.strip_suffix("_<H>") {
            rec["id"] = json!(music_library::names::id_with_collision(base, rec["path"].as_str().unwrap()));
        }
    }
    let want_samples = want["samples"].as_array().unwrap().clone();
    let mut errs = vec![];
    for k in ["version", "analysis_version", "demos_skipped", "skipped_libs", "errors"] {
        same(k, &got[k], &want[k], &mut errs);
    }
    let mut files = got["files"].clone();
    for f in files.as_object_mut().unwrap().values_mut() {
        let kept: serde_json::Map<String, Value> = f.as_object().unwrap().iter().filter(|(k, _)| *k != "mtime_ns").map(|(k, v)| (k.clone(), v.clone())).collect();
        *f = Value::Object(kept);
    }
    same("files", &files, &want["files"], &mut errs);
    let got_samples: Vec<&Value> = got["samples"].as_object().unwrap().values().collect();
    assert_eq!(got_samples.len(), want_samples.len(), "number of samples");
    assert_eq!(got["samples"].as_object().unwrap().keys().cloned().collect::<Vec<_>>(), want_samples.iter().map(|r| r["id"].as_str().unwrap().to_string()).collect::<Vec<_>>(), "ids in order");
    for (g, w) in got_samples.iter().zip(&want_samples) {
        same(w["id"].as_str().unwrap(), g, w, &mut errs);
    }
    assert!(errs.is_empty(), "{} differences from Python:\n{}", errs.len(), errs.join("\n"));
}
