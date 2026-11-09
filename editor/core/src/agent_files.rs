//! Where an AI agent may change files: the projects, song and sample folders and the installed
//! libraries. The permission answers in the app and the `save_file` tool both use these rules.

use crate::settings::Settings;
use std::path::{Component, Path, PathBuf};

/// Names in a path that hold sign-ins, keys or the agents' own settings. Agents never read or
/// change them, so a web page can't talk an agent into sending them anywhere or loosening a limit.
const PRIVATE: [&str; 8] = [".claude", ".claude.json", ".codex", ".agents", ".mcp.json", ".ssh", ".aws", ".gnupg"];

/// The longest text `save_text` takes.
const TEXT_MAX: usize = 4 * 1024 * 1024;

/// The folders an agent may change.
pub fn roots(s: &Settings) -> Vec<PathBuf> {
    let mut v = vec![s.projects.clone(), s.tools.join("libs")];
    v.extend(s.song_folders.iter().cloned());
    v.extend(s.sample_folders.iter().cloned());
    v
}

/// `path` with `.` and `..` worked out and junctions and links followed as far as it exists, in
/// lower case for comparing. None when `..` climbs past the top.
fn resolved(path: &Path) -> Option<PathBuf> {
    let mut plain = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !plain.pop() {
                    return None;
                }
            }
            other => plain.push(other.as_os_str()),
        }
    }
    let mut existing = plain.as_path();
    let mut rest = vec![];
    let real = loop {
        if let Ok(r) = existing.canonicalize() {
            break r;
        }
        rest.push(existing.file_name()?.to_os_string());
        existing = existing.parent()?;
    };
    let full = rest.into_iter().rev().fold(real, |p, part| p.join(part));
    Some(PathBuf::from(full.to_string_lossy().to_lowercase()))
}

pub fn inside(path: &Path, roots: &[PathBuf]) -> bool {
    let Some(p) = resolved(path) else { return false };
    roots.iter().filter_map(|r| resolved(r)).any(|r| p.starts_with(r))
}

pub fn private(path: &str) -> bool {
    path.split(['/', '\\']).any(|part| PRIVATE.contains(&part.to_lowercase().as_str()))
}

/// Write `text` to `raw`, a full path or one relative to `base`, making its folders and replacing
/// a file that's there. Returns the file's path. Refuses anything outside `roots`.
pub fn save_text(roots: &[PathBuf], base: &Path, raw: &str, text: &str) -> Result<PathBuf, String> {
    if text.len() > TEXT_MAX {
        return Err("That text is too long to save.".into());
    }
    let path = base.join(raw.trim());
    if private(raw) || !inside(&path, roots) {
        return Err(format!("{} is outside the projects, song and sample folders.", path.display()));
    }
    if path.is_dir() {
        return Err(format!("{} is a folder.", path.display()));
    }
    let parent = path.parent().ok_or_else(|| format!("{} has no folder.", path.display()))?;
    std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    // a failed write leaves the old file whole
    let name = path.file_name().ok_or_else(|| format!("{} has no file name.", path.display()))?;
    let temp = parent.join(format!("{}.saving", name.to_string_lossy()));
    std::fs::write(&temp, text).map_err(|e| format!("{}: {e}", temp.display()))?;
    if let Err(e) = std::fs::rename(&temp, &path) {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("{}: {e}", path.display()));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("agent_files_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("songs/a")).unwrap();
        std::fs::create_dir_all(d.join("private")).unwrap();
        d
    }

    #[test]
    fn saves_inside_and_makes_folders_and_replaces() {
        let d = scratch("save");
        let (root, base) = (vec![d.join("songs")], d.join("songs/a"));
        let p = save_text(&root, &base, "genres/new/notes.toml", "one").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "one");
        save_text(&root, &base, &p.display().to_string(), "two").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "two");
        let left: Vec<_> = std::fs::read_dir(p.parent().unwrap()).unwrap().collect();
        assert_eq!(left.len(), 1, "the temporary file is gone");
    }

    #[test]
    fn refuses_outside_the_folders() {
        let d = scratch("out");
        let (root, base) = (vec![d.join("songs")], d.join("songs/a"));
        let out = d.join("private/x.txt");
        assert!(save_text(&root, &base, &out.display().to_string(), "x").is_err());
        assert!(save_text(&root, &base, "../../private/x.txt", "x").is_err());
        assert!(save_text(&root, &base, ".codex/config.toml", "x").is_err());
        assert!(!out.exists() && !base.join(".codex").exists());
    }

    #[test]
    fn refuses_a_folder_and_a_huge_text() {
        let d = scratch("odd");
        let (root, base) = (vec![d.join("songs")], d.join("songs"));
        assert!(save_text(&root, &base, "a", "x").is_err());
        assert!(save_text(&root, &base, "big.txt", &"x".repeat(TEXT_MAX + 1)).is_err());
    }
}
