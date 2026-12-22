//! `edit.resolve_source`: a sample's `from` as a file path (absolute, beside the song file, in
//! the repository or in the tools folder), else as a library id through the library index
//! (`<tools>/cache/library_index.json`, `library.get(id)["path"]`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

type Index = Arc<HashMap<String, String>>;

/// The id -> path table of the index, read again when the file changes.
fn index(path: &Path) -> Result<Option<Index>, String> {
    static CACHE: OnceLock<Mutex<Option<((u64, Option<SystemTime>), Index)>>> = OnceLock::new();
    let Ok(meta) = std::fs::metadata(path) else { return Ok(None) };
    let stamp = (meta.len(), meta.modified().ok());
    let cell = CACHE.get_or_init(|| Mutex::new(None));
    let mut g = cell.lock().unwrap();
    if let Some((s, ix)) = g.as_ref() {
        if *s == stamp {
            return Ok(Some(ix.clone()));
        }
    }
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut m = HashMap::new();
    if let Some(obj) = v.get("samples").and_then(|s| s.as_object()) {
        for (id, rec) in obj {
            if let Some(p) = rec.get("path").and_then(|p| p.as_str()) {
                m.insert(id.clone(), p.to_string());
            }
        }
    }
    let ix = Arc::new(m);
    *g = Some((stamp, ix.clone()));
    Ok(Some(ix))
}

/// The file a sample source names. `repo` holds tools/music; `index_file` is the library index,
/// in `<tools>/cache`.
pub fn resolve_source(src: &str, song_path: Option<&Path>, repo: &Path, index_file: &Path) -> Result<PathBuf, String> {
    let p = music_model::paths::pyp(src);
    let mut cands: Vec<PathBuf> = vec![];
    if p.is_absolute() {
        cands.push(p.clone());
    } else {
        if let Some(sp) = song_path {
            cands.push(sp.parent().unwrap_or(Path::new("")).join(&p));
        }
        cands.push(repo.join(&p));
        // the tools folder, where the sample libraries are: it holds the index's `cache` folder
        if let Some(tools) = index_file.parent().and_then(Path::parent) {
            cands.push(tools.join(&p));
        }
    }
    for c in &cands {
        if c.is_file() {
            return Ok(c.clone());
        }
    }
    if let Some(ix) = index(index_file)? {
        if let Some(path) = ix.get(src) {
            let f = music_model::paths::pyp(path);
            if f.is_file() {
                return Ok(f);
            }
        }
    }
    Err(format!("sample source '{src}' not found (as a path, or as a library id)"))
}
