//! Whole-file writes that survive a forced kill or a power cut: the bytes go to a temp file beside
//! the target, are flushed to the disk (`sync_all`), and only then replace the target by a rename.
//! A reader sees the old file or the new file, never a part of one. A temp file left by a kill is
//! overwritten by the next write.

use std::io::Write;
use std::path::Path;

/// Write `bytes` to `path` through `tmp` (a file in the same folder). -> the error as text, naming
/// the file it happened on.
pub fn write(path: &Path, tmp: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut f = std::fs::File::create(tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    f.write_all(bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
    f.sync_all().map_err(|e| format!("{}: {e}", tmp.display()))?;
    drop(f);
    std::fs::rename(tmp, path).map_err(|e| format!("{}: {e}", path.display()))?;
    sync_dir(path);
    Ok(())
}

/// `write` with the temp file `<name>.tmp` beside `path`.
pub fn write_beside(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    write(path, &path.with_file_name(format!("{name}.tmp")), bytes)
}

/// Flush the folder entry of a rename. Windows journals the rename itself (NTFS), so there is
/// nothing to flush there.
#[cfg(unix)]
fn sync_dir(path: &Path) {
    if let Some(d) = path.parent() {
        if let Ok(f) = std::fs::File::open(d) {
            let _ = f.sync_all();
        }
    }
}

#[cfg(not(unix))]
fn sync_dir(_: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_the_file_and_leaves_no_temp() {
        let d = std::env::temp_dir().join(format!("durable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("a.song.toml");
        std::fs::write(&f, "old").unwrap();
        write(&f, &d.join("a.song.tmp"), b"new").unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "new");
        assert!(!d.join("a.song.tmp").exists());
        // a temp file left by a kill is overwritten
        std::fs::write(d.join("a.song.toml.tmp"), "half").unwrap();
        write_beside(&f, b"newer").unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "newer");
        assert!(!d.join("a.song.toml.tmp").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
