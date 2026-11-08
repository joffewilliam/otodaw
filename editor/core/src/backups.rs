//! Rolling backups (docs/app_shell.md, "Backups"): a copy of the song file in the `backups`
//! folder beside it each time the song is saved (Save version, and the idle save). The last
//! `[versions] backups` copies stay (default 10); older ones are removed. A backup that fails
//! never stops the save: the caller shows its error.

use crate::session::Sessions;
use std::path::{Path, PathBuf};

pub const FOLDER: &str = "backups";

/// One copy in the backups folder.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Backup {
    /// The file name; the key to open it by.
    pub name: String,
    /// `8 Nov 2026, 14:02:31`.
    pub time: String,
    pub bytes: u64,
}

pub fn folder(song: &Path) -> PathBuf {
    song.parent().unwrap_or(Path::new("")).join(FOLDER)
}

fn stem_and_ext(song: &Path) -> (String, String) {
    let name = song.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match name.rsplit_once('.') {
        Some((s, e)) => (s.to_string(), format!(".{e}")),
        None => (name, String::new()),
    }
}

/// The time part of a backup name of this song (`2026-11-08_14-02-31`, or with `_2` after it
/// when two were made in one second), or None for any other file.
fn stamp_of<'a>(song: &Path, name: &'a str) -> Option<&'a str> {
    let (stem, ext) = stem_and_ext(song);
    let mid = name.strip_prefix(&format!("{stem}_"))?.strip_suffix(ext.as_str())?;
    let b = mid.as_bytes();
    let shape = b"dddd-dd-dd_dd-dd-dd";
    if b.len() < shape.len() || !shape.iter().zip(b).all(|(s, c)| if *s == b'd' { c.is_ascii_digit() } else { s == c }) {
        return None;
    }
    let rest = &mid[shape.len()..];
    if rest.is_empty() || (rest.starts_with('_') && rest.len() > 1 && rest[1..].bytes().all(|c| c.is_ascii_digit())) {
        Some(mid)
    } else {
        None
    }
}

fn shown(stamp: &str) -> String {
    chrono::NaiveDateTime::parse_from_str(&stamp[..19], "%Y-%m-%d_%H-%M-%S").map(|d| d.format("%-d %b %Y, %H:%M:%S").to_string()).unwrap_or_default()
}

/// The song's backups, newest first.
pub fn list(song: &Path) -> Vec<Backup> {
    let mut v: Vec<(String, u64)> = match std::fs::read_dir(folder(song)) {
        Ok(d) => d.flatten().filter_map(|e| Some((e.file_name().to_string_lossy().into_owned(), e.metadata().ok()?.len()))).filter(|(n, _)| stamp_of(song, n).is_some()).collect(),
        Err(_) => vec![],
    };
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v.into_iter().map(|(name, bytes)| Backup { time: shown(stamp_of(song, &name).unwrap_or_default()), name, bytes }).collect()
}

/// Copy the song file into the backups folder and remove the oldest copies past `keep`.
/// -> the new copy, or None when `keep` is 0, the song file isn't there, or the newest copy is
/// the same as the song. An error names the file or folder it happened on; a copy that was made
/// stays even when removing an old one failed.
pub fn keep(song: &Path, keep: u32) -> Result<Option<PathBuf>, String> {
    if keep == 0 {
        return Ok(None);
    }
    let bytes = match std::fs::read(song) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("Backup: can't read {}: {e}", song.display())),
    };
    let dir = folder(song);
    if let Some(newest) = list(song).first() {
        if std::fs::read(dir.join(&newest.name)).is_ok_and(|b| b == bytes) {
            return Ok(None);
        }
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("Backup: can't make {}: {e}", dir.display()))?;
    let (stem, ext) = stem_and_ext(song);
    let now = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S").to_string();
    // Copies made in the same second are told apart by a number that only grows, so a name freed
    // by pruning is never used again and the order by name stays the order of making.
    let same: Vec<String> = list(song).into_iter().map(|b| b.name).filter(|n| n.starts_with(&format!("{stem}_{now}"))).collect();
    let top = same
        .iter()
        .map(|n| {
            let tail = n.strip_suffix(ext.as_str()).unwrap_or(n).strip_prefix(&format!("{stem}_{now}")).unwrap_or("");
            tail.strip_prefix('_').and_then(|v| v.parse::<u32>().ok()).unwrap_or(1)
        })
        .max();
    let path = match top {
        None => dir.join(format!("{stem}_{now}{ext}")),
        Some(n) => dir.join(format!("{stem}_{now}_{}{ext}", n + 1)),
    };
    music_model::durable::write_beside(&path, &bytes).map_err(|e| format!("Backup: {e}"))?;
    let mut failed = None;
    for old in list(song).into_iter().skip(keep as usize) {
        if let Err(e) = std::fs::remove_file(dir.join(&old.name)) {
            failed.get_or_insert(format!("Backup: can't remove {}: {e}", old.name));
        }
    }
    match failed {
        Some(e) => Err(e),
        None => Ok(Some(path)),
    }
}

/// The text of a backup of this song. `name` is a name from `list`.
pub fn read(song: &Path, name: &str) -> Result<String, String> {
    if stamp_of(song, name).is_none() {
        return Err("That is not a backup of this song.".into());
    }
    let f = folder(song).join(name);
    std::fs::read_to_string(&f).map_err(|e| format!("Can't read {}: {e}", f.display()))
}

/// Open a backup: the song becomes the backup's song as one change with an undo step. The song
/// as it is now is backed up first (when `keep` allows), so opening a backup loses nothing.
/// -> whether the song changed.
pub async fn open(sessions: &Sessions, song: &Path, name: &str, keep_n: u32) -> Result<bool, String> {
    open_as(sessions, song, name, keep_n, crate::session::USER).await
}

/// `open` by `who` (`agent:claude`), as the logs show it.
pub async fn open_as(sessions: &Sessions, song: &Path, name: &str, keep_n: u32, who: &str) -> Result<bool, String> {
    let text = read(song, name)?;
    let _ = keep(song, keep_n.max(1)).map_err(|e| format!("The song wasn't changed. {e}"))?;
    let what = ["open".to_string(), "backup".to_string(), name.to_string()];
    sessions.replace_as(song, who, &text, &what).await
}

/// Open a backup the way the agent does: first a version of the song as it is now (so the song can
/// always be gone back to from the Versions list), then `open`, which is one undo step. A song with
/// no versions (a plain folder) is refused, since nothing but the rolling backup would hold it.
/// -> the version made (None: the song matched the last version) and whether the song changed.
pub async fn open_after_version(sessions: &Sessions, song: &Path, name: &str, keep_n: u32, who: &str) -> Result<(Option<String>, bool), String> {
    read(song, name)?;
    let before = crate::versions::snapshot(song, &format!("Saved before opening the backup {name}"))?;
    let changed = open_as(sessions, song, name, keep_n, who).await?;
    Ok((before, changed))
}

#[cfg(test)]
mod tests;
