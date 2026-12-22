//! The browser's `find` against `library.py`'s: the same queries give the same samples in the
//! same order with the same scores. `tools/music/daw/parity/browser_find.py` writes what Python
//! answers.
//!
//! - `small_index_matches_python` uses the invented index and the answers stored in
//!   `tests/browser/` (rewrite them with `browser_find.py small`).
//! - `real_index_matches_python` runs Python now on the real index (`<tools>/cache/library_index.json`)
//!   and compares. It needs the music tools folder and its Python, and says so when they're missing.

use editor_core::browser::library::{find_command, parse_cli_query, Library, Query};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// An app error as Python words it: the app reads modes too, and its message names one.
fn python_wording(err: &str) -> String {
    err.replace(", D dorian", "")
}

fn tests_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("browser")
}

fn s(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(x) => Some(x.clone()),
        o => Some(o.to_string()),
    }
}

fn f(v: &Value) -> Option<f64> {
    v.as_f64()
}

/// The mismatches between the queries' answers here and in `expected`.
fn compare(lib: &Library, queries: &Value, expected: &Value) -> (usize, Vec<String>) {
    let mut bad = vec![];
    let mut checked = 0usize;
    let exp = expected["results"].as_array().unwrap();
    for (q, e) in queries["queries"].as_array().unwrap().iter().zip(exp) {
        let name = q["name"].as_str().unwrap();
        assert_eq!(e["name"].as_str().unwrap(), name);
        let args: Vec<String> = q["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().to_string()).collect();
        let mut fail = |m: String| bad.push(format!("{name} {args:?}: {m}"));
        checked += 1;
        if q["mode"].as_str() == Some("command") {
            let song_key = q["song_key"].as_str();
            match find_command(lib, &args, song_key, 10) {
                Err(err) => {
                    if e["error"].as_str() != Some(python_wording(&err).as_str()) {
                        fail(format!("error {err:?}, Python {:?}", e["error"]));
                    }
                }
                Ok(r) => {
                    if let Some(pe) = e["error"].as_str() {
                        fail(format!("Python failed with {pe:?}"));
                        continue;
                    }
                    let ids: Vec<&str> = r.hits.iter().map(|h| lib.record(h).id.as_str()).collect();
                    let want: Vec<&str> = e["ids"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
                    if ids != want {
                        fail(format!("ids {ids:?}, Python {want:?}"));
                    }
                    if r.dropped != e["dropped"].as_bool().unwrap() {
                        fail(format!("key dropped {}, Python {}", r.dropped, e["dropped"]));
                    }
                    let unused: Vec<&str> = e["unused"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
                    if r.unused != unused {
                        fail(format!("words left out {:?}, Python {unused:?}", r.unused));
                    }
                    // the command names the next page when samples that fit come after this one
                    let asked = parse_cli_query(&args).unwrap();
                    let (limit, page) = (asked.limit.unwrap_or(10), asked.page.unwrap_or(1));
                    let more = limit > 0 && page * limit < r.total;
                    if more != e["more"].as_bool().unwrap() {
                        fail(format!("more rows {more} ({} fit), Python {}", r.total, e["more"]));
                    }
                }
            }
            continue;
        }
        let q_rust = match parse_cli_query(&args) {
            Err(err) => {
                if e["error"].as_str() != Some(python_wording(&err).as_str()) || !e["kw"].is_null() {
                    fail(format!("parse error {err:?}, Python {:?}", e["error"]));
                }
                continue;
            }
            Ok(q) => q,
        };
        let kw = &e["kw"];
        if kw.is_null() {
            fail(format!("Python failed to parse: {:?}", e["error"]));
            continue;
        }
        let words: Vec<String> = kw["words"].as_array().unwrap().iter().map(|w| w.as_str().unwrap().to_string()).collect();
        let same = q_rust.ty == s(&kw["type"])
            && q_rust.words == words
            && q_rust.key == s(&kw["key"])
            && q_rust.bpm == s(&kw["bpm"])
            && q_rust.kind == s(&kw["kind"])
            && q_rust.pack == s(&kw["pack"])
            && q_rust.bright == s(&kw["bright"])
            && q_rust.length_max == f(&kw["length_max"])
            && q_rust.length_min == f(&kw["length_min"])
            && q_rust.attack_max == f(&kw["attack_max"])
            && q_rust.attack_min == f(&kw["attack_min"])
            && q_rust.tail_max == f(&kw["tail_max"])
            && q_rust.tail_min == f(&kw["tail_min"])
            && q_rust.page.map(|n| n as f64) == f(&kw["page"])
            && q_rust.limit.map(|n| n as f64) == f(&kw["limit"]);
        if !same {
            fail(format!("parsed {q_rust:?}, Python {kw}"));
            continue;
        }
        // library.search stops at 20 rows a page when no limit is given
        let run = Query { limit: q_rust.limit.or(Some(20)), ..q_rust };
        match lib.search(&run) {
            Err(err) => {
                if e["error"].as_str() != Some(python_wording(&err).as_str()) {
                    fail(format!("error {err:?}, Python {:?}", e["error"]));
                }
            }
            Ok(found) => {
                if let Some(pe) = e["error"].as_str() {
                    fail(format!("Python failed with {pe:?}"));
                    continue;
                }
                let unused: Vec<&str> = e["unused"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
                if found.total as u64 != e["total"].as_u64().unwrap() || found.unused != unused {
                    fail(format!("{} fit, left out {:?}; Python {} fit, left out {unused:?}", found.total, found.unused, e["total"]));
                    continue;
                }
                let hits = found.hits;
                let want = e["rows"].as_array().unwrap();
                if hits.len() != want.len() {
                    fail(format!("{} samples, Python {}", hits.len(), want.len()));
                    continue;
                }
                for (i, (h, w)) in hits.iter().zip(want).enumerate() {
                    let r = lib.record(h);
                    let tune = w["tune"].as_i64().map(|t| t as i32);
                    if r.id != w["id"].as_str().unwrap() || h.score != w["score"].as_f64().unwrap() || h.tune != tune || h.note != w["note"].as_str().unwrap() {
                        fail(format!("row {i}: {} {} {:?} {:?}, Python {w}", r.id, h.score, h.tune, h.note));
                        break;
                    }
                }
            }
        }
    }
    (checked, bad)
}

fn queries() -> Value {
    serde_json::from_str(&std::fs::read_to_string(tests_dir().join("queries.json")).unwrap()).unwrap()
}

#[test]
fn small_index_matches_python() {
    let lib = Library::load(&tests_dir().join("small_index.json")).unwrap();
    let expected: Value = serde_json::from_str(&std::fs::read_to_string(tests_dir().join("small_expected.json")).unwrap()).unwrap();
    let (n, bad) = compare(&lib, &queries(), &expected);
    assert!(n >= 20, "only {n} queries");
    assert!(bad.is_empty(), "{} of {n} differ:\n{}", bad.len(), bad.join("\n"));
    // the stored answers must not be all empty
    let full = expected["results"].as_array().unwrap().iter().filter(|r| r["rows"].as_array().map_or(false, |x| x.len() >= 3)).count();
    assert!(full >= 20, "only {full} queries have rows");
}

#[test]
fn real_index_matches_python() {
    let Ok(st) = editor_core::settings::Settings::load() else {
        eprintln!("SKIPPED: no settings file");
        return;
    };
    let index = Library::index_path(&st.tools);
    let script = st.code.join("tools/music/daw/parity/browser_find.py");
    let py = st.python();
    if !index.exists() || !py.exists() || !script.exists() {
        eprintln!("SKIPPED: needs {} , {} and {}", index.display(), py.display(), script.display());
        return;
    }
    let out = std::env::temp_dir().join(format!("browser_real_expected_{}.json", std::process::id()));
    let status = std::process::Command::new(&py)
        .args(["-I"])
        .arg(&script)
        .args(["run", "--index"])
        .arg(&index)
        .arg("--queries")
        .arg(tests_dir().join("queries.json"))
        .arg("--out")
        .arg(&out)
        .status()
        .expect("python starts");
    assert!(status.success(), "browser_find.py failed");
    let expected: Value = serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
    let t = std::time::Instant::now();
    let lib = Library::load(&index).unwrap();
    let load_ms = t.elapsed().as_millis();
    let (n, bad) = compare(&lib, &queries(), &expected);
    let full = expected["results"].as_array().unwrap().iter().filter(|r| r["rows"].as_array().map_or(false, |x| x.len() >= 3) || r["ids"].as_array().map_or(false, |x| x.len() >= 3)).count();
    eprintln!("real index: {} records read in {load_ms} ms; {n} queries compared, {} differ, {full} with 3 or more rows", lib.records.len(), bad.len());
    assert!(bad.is_empty(), "{} of {n} differ:\n{}", bad.len(), bad.join("\n"));
    assert!(full >= 20);
}
