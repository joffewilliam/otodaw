//! Incremental, cancellation-safe construction of the on-disk library index.
//!
//! Scans build a new document in memory. No existing index is modified until a complete
//! scan succeeds and `write_index` replaces it. Unknown top-level and record fields survive.
use serde_json::{json, Value};
use std::{collections::{BTreeMap, HashMap, HashSet}, path::{Path, PathBuf}, sync::atomic::{AtomicBool, Ordering}, time::UNIX_EPOCH};

pub const ANALYSIS_VERSION: i64 = 2;
#[derive(Clone, Debug)]
pub struct Pack { pub name: String, pub root: PathBuf }
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ScanStats { pub reused: usize, pub analysed: usize, pub removed: usize, pub errors: usize }
#[derive(Debug)]
pub struct ScanResult { pub document: Value, pub stats: ScanStats }

fn cancelled(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) { Err("Sample scan cancelled.".into()) } else { Ok(()) }
}
fn path_key(p: &Path) -> String { p.to_string_lossy().replace('\\', "/") }
fn is_audio(p: &Path) -> bool {
    p.extension().and_then(|x| x.to_str()).is_some_and(|s| ["wav","aif","aiff","flac","mp3"].iter().any(|x| s.eq_ignore_ascii_case(x)))
}
fn walk(root: &Path, cancel: &AtomicBool, out: &mut Vec<PathBuf>) -> Result<(), String> {
    cancelled(cancel)?;
    let mut entries = std::fs::read_dir(root).map_err(|e|format!("{}: {e}", root.display()))?.collect::<Result<Vec<_>,_>>().map_err(|e|format!("{}: {e}",root.display()))?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        cancelled(cancel)?;
        let ty = e.file_type().map_err(|e|e.to_string())?;
        if ty.is_dir() { walk(&e.path(), cancel, out)?; }
        else if ty.is_file() && is_audio(&e.path()) { out.push(e.path()); }
    }
    Ok(())
}
fn fingerprint(p: &Path) -> Result<(u64,u128), String> {
    let m=std::fs::metadata(p).map_err(|e|format!("{}: {e}",p.display()))?;
    let t=m.modified().map_err(|e|format!("{}: {e}",p.display()))?.duration_since(UNIX_EPOCH).map_err(|e|e.to_string())?.as_nanos();
    Ok((m.len(),t))
}

/// Incrementally scan explicitly configured pack roots. `analyse` produces a full Python-format
/// record and its measurement object; failure is recorded per file and does not hide other files.
/// A missing/unreadable root aborts the scan so its previously indexed samples are not lost.
pub fn scan<F>(old: Option<&Value>, packs: &[Pack], cancel: &AtomicBool, mut analyse: F) -> Result<ScanResult, String>
where F: FnMut(&Pack, &Path) -> Result<(Value,Value), String> {
    cancelled(cancel)?;
    let mut doc=old.cloned().unwrap_or_else(||json!({"version":1,"analysis_version":ANALYSIS_VERSION,"files":{},"samples":{},"errors":{}}));
    let obj=doc.as_object_mut().ok_or("Index must be an object")?;
    if obj.get("version").and_then(Value::as_i64).unwrap_or(1)!=1 { return Err("Unsupported sample index version".into()); }
    let valid=obj.get("analysis_version").and_then(Value::as_i64)==Some(ANALYSIS_VERSION);
    let old_files=obj.get("files").and_then(Value::as_object).cloned().unwrap_or_default();
    let mut samples=obj.get("samples").and_then(Value::as_object).cloned().unwrap_or_default();
    let mut files=old_files.clone();
    let mut errors=obj.get("errors").and_then(Value::as_object).cloned().unwrap_or_default();
    let mut found=BTreeMap::new();
    for pack in packs {
        let mut paths=vec![];
        walk(&pack.root,cancel,&mut paths)?;
        for path in paths { found.insert(path_key(&path),(pack,path)); }
    }
    let scoped: HashSet<String>=old_files.keys().chain(errors.keys()).filter(|key| packs.iter().any(|p| Path::new(key.as_str()).starts_with(&p.root))).cloned().collect();
    let present: HashSet<String>=found.keys().cloned().collect();
    let removed: HashSet<String>=scoped.difference(&present).cloned().collect();
    for path in &removed { files.remove(path); errors.remove(path); }
    samples.retain(|_,v| !v.get("path").and_then(Value::as_str).is_some_and(|p| removed.contains(p)));
    let mut ids_by_path: HashMap<String,String> = samples.iter().filter_map(|(id,v)| v.get("path").and_then(Value::as_str).map(|p| (p.to_owned(),id.clone()))).collect();
    let mut stats=ScanStats { removed:removed.len(), ..Default::default() };
    for (key,(pack,path)) in found {
        cancelled(cancel)?;
        let (size,mtime)=fingerprint(&path)?;
        let prev=old_files.get(&key);
        let same=valid && ids_by_path.contains_key(&key) && prev.is_some_and(|v| v["size"].as_u64()==Some(size) && v["mtime_ns"].as_u64().map(u128::from)==Some(mtime) && v.get("m").is_some());
        if same { stats.reused+=1; continue; }
        let prior=ids_by_path.remove(&key).and_then(|id|samples.remove(&id));
        errors.remove(&key);
        match analyse(pack,&path) {
            Ok((mut rec,m)) => {
                let rec=rec.as_object_mut().ok_or("Analyser returned a non-object record")?;
                if let Some(Value::Object(old))=prior { for (k,v) in old { rec.entry(k).or_insert(v); } }
                let id=rec.get("id").and_then(Value::as_str).ok_or("Analyser omitted record id")?.to_owned();
                if samples.contains_key(&id) { return Err(format!("Duplicate sample id: {id}")); }
                rec.insert("path".into(),Value::String(key.clone()));
                rec.insert("m".into(),m.clone());
                samples.insert(id,Value::Object(rec.clone()));
                ids_by_path.insert(key.clone(),rec["id"].as_str().unwrap().to_owned());
                files.insert(key,json!({"size":size,"mtime_ns":mtime as u64,"m":m}));
                stats.analysed+=1;
            }
            Err(e) => { errors.insert(key.clone(),Value::String(e)); files.remove(&key); stats.errors+=1; }
        }
    }
    cancelled(cancel)?;
    obj.insert("version".into(),json!(1));
    // A partial scan cannot claim that unvisited files were re-analysed with new rules.
    if valid || old_files.keys().all(|p| scoped.contains(p)) { obj.insert("analysis_version".into(),json!(ANALYSIS_VERSION)); }
    obj.insert("files".into(),Value::Object(files)); obj.insert("samples".into(),Value::Object(samples)); obj.insert("errors".into(),Value::Object(errors));
    Ok(ScanResult { document:doc, stats })
}

/// Replace the index only after serialization and flush succeed. Cancellation before rename leaves
/// the original index intact; temporary files are adjacent to ensure same-filesystem replacement.
pub fn write_index(path: &Path, result: &ScanResult, cancel: &AtomicBool) -> Result<(), String> {
    use std::io::Write;
    use std::sync::atomic::AtomicU64;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    cancelled(cancel)?;
    let dir=path.parent().ok_or("Index has no parent directory")?;
    std::fs::create_dir_all(dir).map_err(|e|e.to_string())?;
    let tmp=dir.join(format!(".library-index-{}-{}.tmp",std::process::id(),NEXT.fetch_add(1,Ordering::Relaxed)));
    let outcome=(|| {
        let mut f=std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp).map_err(|e|e.to_string())?;
        serde_json::to_writer(&mut f,&result.document).map_err(|e|e.to_string())?;
        f.flush().map_err(|e|e.to_string())?;
        f.sync_all().map_err(|e|e.to_string())?;
        cancelled(cancel)?;
        std::fs::rename(&tmp,path).map_err(|e|e.to_string())
    })();
    if outcome.is_err() { let _=std::fs::remove_file(&tmp); }
    outcome
}
