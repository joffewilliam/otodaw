//! The instrument catalogue as index records: `catalogue.load_catalogue` and
//! `library.instrument_records` of `tools/music`. Pure JSON: `instruments.json` plus every
//! `instruments.d/*.json`, merged into one `{name: spec}`.
use indexmap::IndexMap;
use serde_json::{json, Map, Value};
use std::path::Path;

use crate::names::{norm, type_from_text};

const REQUIRED: &[&str] = &["engine", "source", "licence", "use", "test_note", "pitched", "gain_db"];

fn check_entry(name: &str, spec: &Value, wh: &str) -> Result<(), String> {
    let obj = spec.as_object().ok_or_else(|| format!("{wh}: instrument '{name}' is not an object"))?;
    let missing: Vec<&str> = REQUIRED.iter().copied().filter(|k| !obj.contains_key(*k)).collect();
    if !missing.is_empty() {
        return Err(format!("{wh}: instrument '{name}' lacks {}", missing.join(", ")));
    }
    if !obj.contains_key("range") && !obj.contains_key("key_range") {
        return Err(format!("{wh}: instrument '{name}' needs range or key_range"));
    }
    for f in ["vel_range", "key_range", "range"] {
        if let Some(r) = obj.get(f).filter(|v| !v.is_null()) {
            let ok = r.as_array().is_some_and(|a| a.len() == 2 && matches!((a[0].as_f64(), a[1].as_f64()), (Some(lo), Some(hi)) if 0.0 <= lo && lo <= hi && hi <= 127.0));
            if !ok {
                return Err(format!("{wh}: instrument '{name}' {f} must be [low, high] within 0-127, got {r}"));
            }
        }
    }
    if let Some(lo) = obj.get("vel_range").and_then(|r| r.get(0)).and_then(Value::as_f64) {
        if lo < 1.0 {
            return Err(format!("{wh}: instrument '{name}' vel_range starts at 1 or more"));
        }
    }
    if let Some(trim) = obj.get("trim_db").and_then(Value::as_object) {
        if let Some(k) = trim.keys().find(|k| k.is_empty() || !k.chars().all(|c| c.is_ascii_digit())) {
            return Err(format!("{wh}: instrument '{name}' trim_db keys are MIDI note numbers, got '{k}'"));
        }
    }
    Ok(())
}

/// `instruments.json` plus `<group_dir>/*.json` (sorted by name) merged into one `{name: spec}`.
/// A name may exist only once across all files; group entries get the defaults `catalogue.py` adds.
pub fn load_catalogue(main: &Path, group_dir: &Path) -> Result<IndexMap<String, Value>, String> {
    let read = |p: &Path| -> Result<Value, String> {
        let t = std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?;
        serde_json::from_str(t.trim_start_matches('\u{feff}')).map_err(|e| format!("{}: not valid JSON ({e})", p.display()))
    };
    let main_name = main.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let doc = read(main)?;
    let mut cat: IndexMap<String, Value> = doc.get("instruments").and_then(Value::as_object).ok_or_else(|| format!("{}: no \"instruments\"", main.display()))?.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    let mut origin: IndexMap<String, String> = cat.keys().map(|k| (k.clone(), main_name.clone())).collect();
    let mut files: Vec<std::path::PathBuf> = match std::fs::read_dir(group_dir) {
        Ok(rd) => rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect(),
        Err(_) => vec![],
    };
    if cfg!(windows) {
        files.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    } else {
        files.sort();
    }
    for f in files {
        let fname = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let entries = read(&f)?.get("instruments").and_then(Value::as_object).cloned().unwrap_or_default();
        for (name, spec) in entries {
            if let Some(o) = origin.get(&name) {
                return Err(format!("instrument '{name}' is in both {o} and instruments.d/{fname}; names must be unique"));
            }
            check_entry(&name, &spec, &format!("instruments.d/{fname}"))?;
            let mut s: Map<String, Value> = spec.as_object().cloned().unwrap_or_default();
            let key_range = s.get("key_range").cloned().unwrap_or(Value::Null);
            s.entry("range").or_insert(key_range);
            s.entry("transpose").or_insert(json!(0));
            s.entry("fine_tune_cents").or_insert(json!(0.0));
            s.insert("group_file".into(), Value::String(fname.clone()));
            origin.insert(name.clone(), format!("instruments.d/{fname}"));
            cat.insert(name, Value::Object(s));
        }
    }
    Ok(cat)
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Catalogue instruments as index records (kind "instrument"), keyed `instrument/<name>`.
pub fn instrument_records(cat: &IndexMap<String, Value>) -> IndexMap<String, Value> {
    let mut out = IndexMap::new();
    for (name, s) in cat {
        let get = |k: &str| s.get(k).cloned().unwrap_or(Value::Null);
        let use_ = s.get("use").and_then(Value::as_str).unwrap_or("");
        let before_paren = use_.split('(').next().unwrap_or("");
        let ty = type_from_text(&format!("{before_paren} {name}"));
        let rng = if truthy(&get("range")) { get("range") } else { get("key_range") };
        let pack = match s.get("library") {
            Some(Value::String(p)) if !p.is_empty() => p.clone(),
            _ => "catalogue".to_string(),
        };
        let tags: Vec<Value> = norm(&format!("{use_} {name}")).split_whitespace().filter(|w| w.chars().count() > 2 && !w.chars().all(|c| c.is_ascii_digit())).take(12).map(|w| Value::String(w.to_string())).collect();
        let id = format!("instrument/{name}");
        let mut r = Map::new();
        r.insert("id".into(), json!(id));
        r.insert("name".into(), json!(name));
        r.insert("pack".into(), json!(pack));
        r.insert("kind".into(), json!("instrument"));
        r.insert("type".into(), ty.map_or(Value::Null, |t| json!(t)));
        r.insert("type_source".into(), json!("catalogue"));
        r.insert("engine".into(), get("engine"));
        r.insert("pitched".into(), get("pitched"));
        r.insert("range".into(), rng);
        r.insert("use".into(), json!(use_));
        r.insert("tags".into(), Value::Array(tags));
        for k in ["path", "bpm", "key", "length_s"] {
            r.insert(k.into(), Value::Null);
        }
        r.insert("ai_ok".into(), json!(true));
        out.insert(id, Value::Object(r));
    }
    out
}

/// Load the catalogue and turn it into records. On any error returns no records and the message
/// (the Python build prints a warning and goes on without instruments).
pub fn load_instrument_records(main: &Path, group_dir: &Path) -> (IndexMap<String, Value>, Option<String>) {
    match load_catalogue(main, group_dir) {
        Ok(cat) => (instrument_records(&cat), None),
        Err(e) => (IndexMap::new(), Some(format!("instrument catalogue not read: {e}"))),
    }
}
