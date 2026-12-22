//! Measures a sample of the real sample library in Rust and compares it with the Python index
//! (`<tools>/cache/library_index.json`). Skipped, with a message, when the tools folder is missing.
//! Tolerances and required agreement rates: docs/library.md. Nothing here is played; files are only read.
mod common;

use music_library::{analysis::measure_file, discover::discover, names};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path, sync::atomic::AtomicBool};

#[path = "../../test_support/tools.rs"]
mod tools;
fn tools_folder() -> String {
    tools::tools_dir().to_string_lossy().replace('\\', "/")
}

fn tol(key: &str, how: &str, mp3: bool) -> f64 {
    match key {
        "peak_db" | "rms_db" | "loudness" => if mp3 { 0.1 } else { 0.02 },
        "width" => 0.002,
        "attack_s" | "tail_s" => if mp3 { 0.02 } else { 0.005 },
        "centroid_hz" => 0.5,
        "low_frac" | "hi_frac" | "flatness" => 0.002,
        "f0_midi" => 0.05,
        "f0_conf" | "bpm_conf" => 0.02,
        "chroma_conf" => 0.01,
        "bpm" => if how == "bars+onset" { 0.01 } else { 0.25 },
        "frames" => if mp3 { 2304.0 } else { 0.0 },
        "length_s" | "analysed_s" => if mp3 { 0.06 } else { 0.0 },
        _ => 0.0,
    }
}

#[test]
fn real_library_sample_agrees_with_the_python_index() {
    let folder = tools_folder();
    let tools = Path::new(&folder);
    let index = tools.join("cache/library_index.json");
    if !index.is_file() || !tools.join("libs").is_dir() { eprintln!("SKIPPED: no tools folder at {folder}"); return; }
    let doc: Value = serde_json::from_slice(&std::fs::read(&index).unwrap()).unwrap();
    let files = doc["files"].as_object().unwrap();
    let samples = doc["samples"].as_object().unwrap();
    let by_path: BTreeMap<&str, &Value> = samples.values().filter_map(|r| r["path"].as_str().map(|p| (p, r))).collect();
    let sample_folders = common::sample_folders_in(files.keys(), &tools.join("libs"));
    let found = discover(&tools.join("libs"), &sample_folders, &AtomicBool::new(false)).unwrap().found;
    let roots: BTreeMap<String, (String, std::path::PathBuf)> = found.iter().map(|f| (music_library::discover::path_key(&f.file), (f.pack.clone(), f.root.clone()))).collect();
    // every 20th file, plus every MP3 and AIFF file
    let picks: Vec<&String> = files.keys().enumerate().filter(|(i, k)| i % 20 == 0 || k.ends_with(".mp3") || k.ends_with(".aif")).map(|(_, k)| k).collect();
    eprintln!("sampled {} of {} files", picks.len(), files.len());
    let (mut n, mut n_wav) = (0usize, 0usize);
    let mut key_diffs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let (mut type_ok, mut kind_ok, mut key_n, mut key_ok, mut bpm_n, mut bpm_ok, mut loud_ok, mut id_ok, mut recs) = (0, 0, 0, 0, 0, 0, 0, 0, 0);
    for p in picks {
        let want = &files[p]["m"];
        if want.get("error").is_some() { continue; }
        let mp3 = p.ends_with(".mp3");
        let got = measure_file(Path::new(p));
        n += 1;
        if !mp3 { n_wav += 1; }
        let how = want.get("bpm_how").and_then(Value::as_str).unwrap_or("");
        // An MP3 loop tempo fitted to whole bars follows the file length, so its tolerance is the frame tolerance as a share of the length.
        let bars_bpm_extra = if mp3 && how == "bars+onset" { want["bpm"].as_f64().unwrap_or(0.0) * 2304.0 / want["frames"].as_f64().unwrap_or(1.0) } else { 0.0 };
        for (k, w) in want.as_object().unwrap() {
            let g = &got[k];
            let ok = match (w, g) {
                (Value::Number(a), Value::Number(b)) => { let (a, b) = (a.as_f64().unwrap(), b.as_f64().unwrap()); (a - b).abs() <= if k == "rise" { 0.001f64.max(0.01 * a.abs()) } else { tol(k, how, mp3) + if k == "bpm" { bars_bpm_extra } else { 0.0 } } + 1e-9 }
                _ => w == g,
            };
            if !ok { key_diffs.entry(k.clone()).or_default().push(format!("{p}: python {w} rust {g}")); }
        }
        if !mp3 && (want["loudness"].as_f64().zip(got["loudness"].as_f64()).is_some_and(|(a, b)| (a - b).abs() <= 0.02) || want.get("loudness") == got.get("loudness")) { loud_ok += 1; }
        // records: names with the Rust measurements against the Python record
        let (pack, root) = &roots[p.as_str()];
        let rec = names::make_record(pack, root, Path::new(p), &got);
        let py = by_path[p.as_str()];
        recs += 1;
        if rec.get("id") == py.get("id") { id_ok += 1; }
        if rec.get("type") == py.get("type") { type_ok += 1; }
        if rec.get("kind") == py.get("kind") { kind_ok += 1; }
        if !rec["key"].is_null() && !py["key"].is_null() { key_n += 1; if rec["key"] == py["key"] { key_ok += 1; } }
        if let (Some(a), Some(b)) = (rec["bpm"].as_f64(), py["bpm"].as_f64()) { bpm_n += 1; if (a - b).abs() <= 0.5 { bpm_ok += 1; } }
    }
    let pct = |a: usize, b: usize| if b == 0 { 100.0 } else { 100.0 * a as f64 / b as f64 };
    eprintln!("files {n} (non-MP3 {n_wav}); id {:.1}%  type {:.1}%  kind {:.1}%  key {:.1}% of {key_n}  bpm {:.1}% of {bpm_n}  loudness {:.1}%", pct(id_ok, recs), pct(type_ok, recs), pct(kind_ok, recs), pct(key_ok, key_n), pct(bpm_ok, bpm_n), pct(loud_ok, n_wav));
    for (k, v) in &key_diffs { eprintln!("  {k}: {} differences", v.len()); for d in v.iter().take(8) { eprintln!("    {d}"); } }
    assert_eq!(id_ok, recs, "ids must be identical");
    assert!(pct(type_ok, recs) >= 99.0 && pct(kind_ok, recs) >= 99.0, "type/kind agreement");
    assert!(pct(key_ok, key_n) >= 97.0, "key agreement");
    assert!(pct(bpm_ok, bpm_n) >= 97.0, "bpm agreement");
    assert!(pct(loud_ok, n_wav) >= 99.0, "loudness agreement");
}
