//! The songs' folders in the cache folder, and their cleaning (docs/songrender.md, "Files a
//! render leaves").
//!
//! `%LOCALAPPDATA%\music-editor\cache` holds one folder per project, `<name>-<8 hex digits>`
//! (`layout::cache_name`), with the files that can be made again from the song: the render the
//! checks read (`measured`) and the last key check. Nothing else of a song is in it, so removing a
//! folder loses nothing but time.
//!
//! - `mark` writes `song.toml` in a song's folder: the song file it belongs to and when it was last
//!   used. A render into the folder and opening the project both mark it.
//! - `busy` holds a folder while a render writes into it: `busy-<pid>-<n>.lock`, removed when the
//!   render ends. A file whose process is gone counts for nothing.
//! - `clean` removes the folders whose song file is gone, the unmarked ones nothing touched for
//!   `UNMARKED_DAYS` days, and then the least recently used ones until the folders are under the
//!   size limit. It never removes a folder that is busy or whose song is open in a running editor,
//!   and never looks inside `peaks`, `plugin-params` or `dictation`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The file in a song's cache folder that says which song it is.
pub const MARK: &str = "song.toml";
/// Folders of the cache folder that are not a song's: never cleaned.
pub const OTHER_FOLDERS: [&str; 3] = ["peaks", "plugin-params", "dictation"];
/// A song folder with no `song.toml` goes when nothing in it changed for this many days.
pub const UNMARKED_DAYS: u64 = 30;
/// The size limit when the settings name none, in GB.
pub const DEFAULT_GB: f64 = 5.0;

fn secs(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Say that `folder` is `song`'s and was used now. A failure to write is not an error: the folder
/// then counts as unmarked.
pub fn mark(folder: &Path, song: &Path) {
    mark_at(folder, song, SystemTime::now());
}

/// `mark` with the time of use.
pub fn mark_at(folder: &Path, song: &Path, used: SystemTime) {
    if std::fs::create_dir_all(folder).is_err() {
        return;
    }
    let mut t = toml::Table::new();
    t.insert("song".into(), toml::Value::String(song.to_string_lossy().to_string()));
    t.insert("used".into(), toml::Value::Integer(secs(used) as i64));
    let _ = crate::durable::write_beside(&folder.join(MARK), toml::to_string(&t).unwrap_or_default().as_bytes());
}

/// The song a folder is marked with, and when it was last used (seconds since 1970).
pub fn marked(folder: &Path) -> Option<(PathBuf, u64)> {
    let t = std::fs::read_to_string(folder.join(MARK)).ok()?.parse::<toml::Table>().ok()?;
    let song = t.get("song")?.as_str().filter(|s| !s.is_empty())?;
    Some((PathBuf::from(song), t.get("used").and_then(|v| v.as_integer()).unwrap_or(0).max(0) as u64))
}

/// A folder held while a render writes into it. Dropping it lets go.
pub struct Busy(PathBuf);

impl Drop for Busy {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Hold `folder` until the result is dropped, so `clean` in another process leaves it alone.
pub fn busy(folder: &Path) -> Busy {
    static N: AtomicU64 = AtomicU64::new(0);
    let _ = std::fs::create_dir_all(folder);
    let f = folder.join(format!("busy-{}-{}.lock", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::write(&f, b"");
    Busy(f)
}

/// Is a running process writing into `folder`?
pub fn is_busy(folder: &Path) -> bool {
    let Ok(rd) = std::fs::read_dir(folder) else { return false };
    rd.flatten().any(|e| {
        let n = e.file_name().to_string_lossy().to_string();
        n.strip_prefix("busy-").and_then(|r| r.strip_suffix(".lock")).and_then(|r| r.split('-').next().and_then(|p| p.parse::<i64>().ok())).is_some_and(crate::lock::pid_alive)
    })
}

/// The songs open in running editors: the `song` of each `<pid>.toml` in `running` (the folder
/// beside settings.toml; docs/app_shell.md, "After a crash") whose process is alive.
pub fn open_songs(running: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(running) else { return vec![] };
    rd.flatten()
        .filter_map(|e| std::fs::read_to_string(e.path()).ok()?.parse::<toml::Table>().ok())
        .filter(|t| t.get("pid").and_then(|p| p.as_integer()).is_some_and(crate::lock::pid_alive))
        .filter_map(|t| t.get("song").and_then(|s| s.as_str()).filter(|s| !s.is_empty()).map(PathBuf::from))
        .collect()
}

/// `<name>-<8 hex digits>`: the name `layout::cache_name` gives a project's folder.
pub fn is_song_folder_name(name: &str) -> bool {
    match name.rsplit_once('-') {
        Some((head, hex)) => !head.is_empty() && hex.len() == 8 && hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        None => false,
    }
}

/// Bytes of every file under `folder`, and the newest change among them.
fn size_and_newest(folder: &Path) -> (u64, SystemTime) {
    let mut size = 0u64;
    let mut newest = std::fs::metadata(folder).and_then(|m| m.modified()).unwrap_or(UNIX_EPOCH);
    let mut todo = vec![folder.to_path_buf()];
    while let Some(d) = todo.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                todo.push(e.path());
            } else {
                size += m.len();
                newest = newest.max(m.modified().unwrap_or(UNIX_EPOCH));
            }
        }
    }
    (size, newest)
}

/// Bytes of every file under `folder`.
pub fn folder_bytes(folder: &Path) -> u64 {
    size_and_newest(folder).0
}

/// Is the drive (or the share) of `p` there? A song on a drive that is unplugged is not gone.
fn root_there(p: &Path) -> bool {
    p.ancestors().last().is_some_and(|r| !r.as_os_str().is_empty() && r.exists())
}

fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let s = p.to_string_lossy().replace('/', "\\");
        let s = s.strip_prefix(r"\\?\").unwrap_or(&s).trim_end_matches('\\').to_string();
        if cfg!(windows) {
            s.to_lowercase()
        } else {
            s
        }
    };
    norm(a) == norm(b)
}

/// Why `clean` removed a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// Its song file is gone.
    SongGone,
    /// No `song.toml`, and nothing in it changed for `UNMARKED_DAYS` days.
    Unmarked,
    /// The folders were over the size limit and this one was the least recently used.
    OverLimit,
}

/// What `clean` did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cleaned {
    pub removed: Vec<(PathBuf, Why)>,
    /// Bytes of the removed folders.
    pub freed: u64,
    /// Bytes of the song folders that stay.
    pub left: u64,
}

/// Clean the cache folder `cache`. `open` is the song files open in running editors (their
/// folders stay whatever their size); `max_bytes` is the size limit for all song folders together
/// (None: no limit); `now` is the time the ages are counted from.
pub fn clean(cache: &Path, open: &[PathBuf], max_bytes: Option<u64>, now: SystemTime) -> Cleaned {
    let mut out = Cleaned::default();
    let Ok(rd) = std::fs::read_dir(cache) else { return out };
    // the folders of the open songs, by the name their path gives
    let open_folders: Vec<PathBuf> = open.iter().filter(|s| crate::layout::is_project(s)).map(|s| crate::layout::of(s, Path::new(""), cache).outputs).collect();
    // a folder that was marked or taken by a render since it was listed is in use: it stays
    let still_free = |p: &Path, mark: &Option<(PathBuf, u64)>| !is_busy(p) && marked(p) == *mark;
    // (folder, bytes, last used, its mark, may be removed)
    let mut kept: Vec<(PathBuf, u64, u64, Option<(PathBuf, u64)>, bool)> = vec![];
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if !p.is_dir() || OTHER_FOLDERS.contains(&name.as_str()) {
            continue;
        }
        let mark = marked(&p);
        // a folder with no mark and another kind of name is not a song's: not ours to remove
        if mark.is_none() && !is_song_folder_name(&name) {
            continue;
        }
        let held = is_busy(&p) || open_folders.iter().any(|f| same_path(f, &p)) || mark.as_ref().is_some_and(|(s, _)| open.iter().any(|o| same_path(o, s)));
        let (bytes, newest) = size_and_newest(&p);
        let why = match &mark {
            Some((song, _)) if !song.exists() && root_there(song) => Some(Why::SongGone),
            Some(_) => None,
            None if now.duration_since(newest).unwrap_or(Duration::ZERO) > Duration::from_secs(UNMARKED_DAYS * 86400) => Some(Why::Unmarked),
            None => None,
        };
        match why {
            Some(w) if !held && still_free(&p, &mark) && std::fs::remove_dir_all(&p).is_ok() => {
                out.freed += bytes;
                out.removed.push((p, w));
            }
            _ => {
                let used = mark.as_ref().map(|m| m.1).filter(|u| *u > 0).unwrap_or_else(|| secs(newest));
                kept.push((p, bytes, used, mark, !held));
            }
        }
    }
    out.left = kept.iter().map(|k| k.1).sum();
    if let Some(max) = max_bytes {
        // the least recently used first; the name settles a tie so the order is always the same
        kept.sort_by(|a, b| a.2.cmp(&b.2).then_with(|| a.0.cmp(&b.0)));
        for (p, bytes, _, mark, free) in kept {
            if out.left <= max {
                break;
            }
            if free && still_free(&p, &mark) && std::fs::remove_dir_all(&p).is_ok() {
                out.left -= bytes;
                out.freed += bytes;
                out.removed.push((p, Why::OverLimit));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("song-cache-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A project with a song file, and its cache folder holding `kb` KB, last used at `used`.
    fn project(d: &Path, name: &str, kb: usize, used: u64) -> (PathBuf, PathBuf) {
        let folder = d.join("projects").join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let song = folder.join(format!("{name}.song.toml"));
        std::fs::write(&song, "").unwrap();
        let cache = crate::layout::of(&song, Path::new(""), &d.join("cache")).outputs;
        std::fs::create_dir_all(cache.join("measured")).unwrap();
        std::fs::write(cache.join("measured").join("mix.wav"), vec![0u8; kb * 1024]).unwrap();
        mark_at(&cache, &song, UNIX_EPOCH + Duration::from_secs(used));
        (song, cache)
    }

    fn now() -> SystemTime {
        SystemTime::now()
    }

    #[test]
    fn a_mark_reads_back_and_names_are_told_apart() {
        let d = temp("mark");
        let f = d.join("a-0123abcd");
        mark_at(&f, Path::new("D:/p/a/a.song.toml"), UNIX_EPOCH + Duration::from_secs(77));
        assert_eq!(marked(&f), Some((PathBuf::from("D:/p/a/a.song.toml"), 77)));
        assert_eq!(marked(&d.join("none")), None);
        assert!(is_song_folder_name("riddim_01-4361b332") && is_song_folder_name("a-b-00000000"));
        for no in ["peaks", "plugin-params", "dictation", "x-4361B332", "x-4361b33", "-4361b332", "x_4361b332"] {
            assert!(!is_song_folder_name(no), "{no}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_folder_whose_song_is_gone_is_removed_and_the_others_stay() {
        let d = temp("orphan");
        let cache = d.join("cache");
        let (gone_song, gone) = project(&d, "gone", 4, 100);
        let (_, here) = project(&d, "here", 4, 100);
        std::fs::remove_dir_all(gone_song.parent().unwrap()).unwrap();
        // the folders that are not a song's, a file in the cache folder, and a folder of another kind
        for other in OTHER_FOLDERS {
            std::fs::create_dir_all(cache.join(other)).unwrap();
            std::fs::write(cache.join(other).join("x.bin"), vec![0u8; 2048]).unwrap();
        }
        std::fs::write(cache.join("master_levels.json"), "{}").unwrap();
        std::fs::create_dir_all(cache.join("something else")).unwrap();
        let c = clean(&cache, &[], None, now());
        assert_eq!(c.removed, vec![(gone.clone(), Why::SongGone)]);
        assert!(c.freed >= 4096 && !gone.exists() && here.join("measured").join("mix.wav").exists());
        for other in OTHER_FOLDERS {
            assert!(cache.join(other).join("x.bin").exists(), "{other}");
        }
        assert!(cache.join("master_levels.json").exists() && cache.join("something else").exists());
        // only the song folder that stays counts
        assert_eq!(c.left, folder_bytes(&here));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_unmarked_folder_goes_only_when_it_is_old() {
        let d = temp("unmarked");
        let cache = d.join("cache");
        for n in ["old-00000001", "new-00000002"] {
            std::fs::create_dir_all(cache.join(n)).unwrap();
            std::fs::write(cache.join(n).join("a.wav"), [0u8; 10]).unwrap();
        }
        // nothing is old today
        assert!(clean(&cache, &[], None, now()).removed.is_empty());
        // 31 days from now both are old; mark one and it stays (its song is there)
        let song = d.join("new").join("new.song.toml");
        std::fs::create_dir_all(song.parent().unwrap()).unwrap();
        std::fs::write(&song, "").unwrap();
        mark(&cache.join("new-00000002"), &song);
        let later = now() + Duration::from_secs(31 * 86400);
        let c = clean(&cache, &[], None, later);
        assert_eq!(c.removed, vec![(cache.join("old-00000001"), Why::Unmarked)]);
        assert!(cache.join("new-00000002").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn over_the_limit_the_least_recently_used_go_first() {
        let d = temp("limit");
        let cache = d.join("cache");
        let (_, a) = project(&d, "a", 100, 300);
        let (_, b) = project(&d, "b", 100, 100);
        let (_, c) = project(&d, "c", 100, 200);
        // under the limit: nothing goes
        assert!(clean(&cache, &[], Some(400 * 1024), now()).removed.is_empty());
        // room for two: the oldest goes
        let r = clean(&cache, &[], Some(250 * 1024), now());
        assert_eq!(r.removed, vec![(b.clone(), Why::OverLimit)]);
        assert!(r.left <= 250 * 1024 && a.exists() && c.exists());
        // room for one: the next oldest goes
        let r = clean(&cache, &[], Some(150 * 1024), now());
        assert_eq!(r.removed, vec![(c.clone(), Why::OverLimit)]);
        assert!(a.exists());
        // no limit: nothing goes
        assert!(clean(&cache, &[], None, now()).removed.is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_open_song_and_a_folder_being_rendered_stay_over_the_limit() {
        let d = temp("held");
        let cache = d.join("cache");
        let (open_song, open) = project(&d, "open", 100, 100);
        let (_, rendering) = project(&d, "rendering", 100, 200);
        let (_, idle) = project(&d, "idle", 100, 300);
        let hold = busy(&rendering);
        assert!(is_busy(&rendering) && !is_busy(&idle));
        // room for nothing: only the folder nobody holds goes, though it is the newest
        let r = clean(&cache, &[open_song.clone()], Some(1), now());
        assert_eq!(r.removed, vec![(idle.clone(), Why::OverLimit)]);
        assert!(open.exists() && rendering.exists());
        // a held folder stays even when its song file is gone
        std::fs::remove_file(d.join("projects").join("rendering").join("rendering.song.toml")).unwrap();
        assert!(clean(&cache, &[open_song.clone()], Some(1), now()).removed.is_empty());
        // the render ends: the folder is no longer held
        drop(hold);
        assert!(!is_busy(&rendering));
        let r = clean(&cache, &[open_song], Some(1), now());
        assert_eq!(r.removed, vec![(rendering, Why::SongGone)]);
        assert!(open.exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_busy_file_of_a_process_that_ended_holds_nothing() {
        let d = temp("stale");
        let f = d.join("x-00000001");
        std::fs::create_dir_all(&f).unwrap();
        // no process has this id
        std::fs::write(f.join("busy-4294967000-0.lock"), "").unwrap();
        assert!(!is_busy(&f));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn open_songs_are_read_from_the_running_files_of_live_processes() {
        let d = temp("running");
        std::fs::write(d.join("1.toml"), format!("pid = {}\nsong = 'D:\\p\\a\\a.song.toml'\nat = 1\n", std::process::id())).unwrap();
        std::fs::write(d.join("2.toml"), "pid = 4294967000\nsong = 'D:\\p\\b\\b.song.toml'\nat = 1\n").unwrap();
        std::fs::write(d.join("3.toml"), format!("pid = {}\nsong = ''\nat = 1\n", std::process::id())).unwrap();
        assert_eq!(open_songs(&d), vec![PathBuf::from("D:\\p\\a\\a.song.toml")]);
        let _ = std::fs::remove_dir_all(&d);
    }
}
