//! The working files a song leaves on disk, kept small (docs/app_shell.md, "Working files"):
//!
//! - The cache folder. `clean_cache` removes the songs' folders nothing needs any more
//!   (`music_model::song_cache`); `clean_cache_soon` runs it once after the app starts, on its own
//!   thread.
//! - A project's undo history. `song_opened` packs the steps an older version wrote as plain
//!   text; `song_closed` also trims the history to the newest `[storage] undo_steps` steps. Both
//!   work on their own thread, a few files at a time under the song lock, so a command on the
//!   song never waits long.

use crate::project::Layout;
use crate::settings::Settings;
use music_model::commands::{pack_steps, trim_steps};
use music_model::song_cache::{self, Cleaned};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long after the start the cache is cleaned: the window is up and the last song is open by
/// then, and its folder is never removed.
const START_DELAY: Duration = Duration::from_secs(20);
/// Steps packed under one hold of the song lock.
const PACK_AT_ONCE: usize = 40;
/// How long a pack or trim waits for a running command before it gives up until the next time.
const LOCK_WAIT: Duration = Duration::from_secs(5);

/// The folder of the running editors' `<pid>.toml` files, beside settings.toml.
pub fn running_folder() -> PathBuf {
    crate::settings::settings_file().parent().map(Path::to_path_buf).unwrap_or_default().join("running")
}

/// Clean the songs' folders in `cache` (`song_cache::clean`): the ones whose song is gone, then
/// the least recently used ones over the `[storage] cache_gb` limit. Songs open in the editors
/// that `running` lists, and songs being rendered, keep theirs.
pub fn clean_cache(settings: &Settings, cache: &Path, running: &Path) -> Cleaned {
    song_cache::clean(cache, &song_cache::open_songs(running), settings.storage.cache_bytes(), std::time::SystemTime::now())
}

/// `clean_cache` on the app's own cache folder, once, `START_DELAY` after the call, on a thread
/// of its own. The start of the app does not wait for it.
pub fn clean_cache_soon(settings: Settings) {
    let run = move || {
        std::thread::sleep(START_DELAY);
        let done = clean_cache(&settings, &crate::settings::cache_folder(), &running_folder());
        if !done.removed.is_empty() {
            eprintln!("cache: removed {} song folder(s), {} MB; {} MB left", done.removed.len(), done.freed / 1_048_576, done.left / 1_048_576);
        }
    };
    let _ = std::thread::Builder::new().name("cache-clean".into()).spawn(run);
}

/// What `tidy_history` did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tidied {
    /// Undo steps removed.
    pub trimmed: usize,
    /// Plain step files packed.
    pub packed: usize,
}

/// Trim the song's undo history to its newest `keep` steps (None: keep them all), then pack the
/// plain step files that are left, in the history and its redo list. Each part holds the song
/// lock, a few files at a time; when a command keeps the lock longer than `LOCK_WAIT` the rest
/// waits for the next call.
pub fn tidy_history(settings: &Settings, song: &Path, keep: Option<usize>) -> Tidied {
    let history = Layout::of(song, settings).history;
    let mut out = Tidied::default();
    if !song.is_file() || !history.is_dir() {
        return out;
    }
    if let Some(keep) = keep {
        match crate::project::wait_lock(song, LOCK_WAIT) {
            Ok(_held) => out.trimmed = trim_steps(&history, keep),
            Err(_) => return out,
        }
    }
    for dir in [history.clone(), history.join("redo")] {
        loop {
            let Ok(_held) = crate::project::wait_lock(song, LOCK_WAIT) else { return out };
            let n = pack_steps(&dir, PACK_AT_ONCE);
            out.packed += n;
            if n == 0 {
                break;
            }
        }
    }
    out
}

/// A song is about to open in the editor: its undo history is trimmed to `[storage] undo_steps`
/// now, before anything lists the steps (an app that was closed with the song open did not get
/// to trim it). It does not wait: when a command holds the song lock, `song_opened` trims.
pub fn song_opening(settings: &Settings, song: &Path) {
    let history = Layout::of(song, settings).history;
    if !song.is_file() || !history.is_dir() {
        return;
    }
    if let Some(_held) = crate::live::ReadLock::try_take(song) {
        trim_steps(&history, settings.storage.undo_steps as usize);
    }
}

/// A song was opened in the editor: its cache folder is marked as used now, and its undo history
/// is packed (and trimmed, when `song_opening` could not). On a thread of its own.
pub fn song_opened(settings: &Settings, song: &Path) {
    let (settings, song) = (settings.clone(), song.to_path_buf());
    let run = move || {
        let lay = Layout::of(&song, &settings);
        if lay.project && lay.outputs.is_dir() {
            song_cache::mark(&lay.outputs, &song);
        }
        tidy_history(&settings, &song, Some(settings.storage.undo_steps as usize));
    };
    let _ = std::thread::Builder::new().name("song-storage".into()).spawn(run);
}

/// A song was closed in the editor: its undo history is trimmed to `[storage] undo_steps` and
/// packed. On a thread of its own.
pub fn song_closed(settings: &Settings, song: &Path) {
    let (settings, song) = (settings.clone(), song.to_path_buf());
    let run = move || {
        tidy_history(&settings, &song, Some(settings.storage.undo_steps as usize));
    };
    let _ = std::thread::Builder::new().name("song-storage".into()).spawn(run);
}
