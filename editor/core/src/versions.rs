//! Version history (docs/editor.md part 7, docs/app_shell.md part 1 "What Save means" and
//! "Versions"): the automatic versions, the Versions list, what a version changed, and restore.
//!
//! - Automatic versions: the agent's `done "<summary>"` (the summary is the message) and each pick
//!   (`Picked option 2 "Rolling" for bass`) commit through `install`, which makes the command
//!   layer's commits go through libgit2 here, the same as Save version. After the idle time in
//!   `[versions]` with no commands, `Auto` makes a version `Saved automatically` if anything
//!   changed.
//! - A version holds only the song's own files (song, notes, options); the list shows the commits
//!   that changed one of them, newest first.
//! - Restore first makes a version of the song as it is now, so nothing is lost and restore can
//!   be undone from the list too. Then the chosen song text goes in through the song session as
//!   one change with an undo step (Ctrl+Z takes it back), and the player sees the file change.
//!   The notes and options files stay as they are now. The restored song is a version of its own.
//! - A song outside any Git repository (a plain folder) has no versions: every call here says so,
//!   and `Auto` does nothing.

use crate::project::{commit_paths, rel_path, repo_for, Layout};
use crate::session::Sessions;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// The message of a version made after the idle time.
pub const AUTO_MESSAGE: &str = "Saved automatically";
/// The newest versions the list shows.
pub const LIST_MAX: usize = 500;
/// How often the app's idle timer looks at the song files.
pub const TICK: Duration = Duration::from_secs(1);

const NO_VERSIONS: &str = "This project has no versions.";

/// One version of a song, for the Versions list.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Version {
    /// The commit's short hash (7 digits).
    pub hash: String,
    /// Seconds since 1970.
    pub time: i64,
    /// The time as the list shows it in a message: `7 Nov 2026, 14:02` (the commit's own time zone).
    pub when: String,
    pub message: String,
    /// The commit's author name.
    pub who: String,
}

/// What a restore did.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Restored {
    /// The version made of the song as it was, or None when it matched the last version.
    pub before: Option<String>,
    /// The version the restored song became, or None when the song already was that version.
    pub restored: Option<String>,
    /// Whether the song changed.
    pub changed: bool,
}

/// The song's own files: what a version holds (the song file only decides the layout here).
fn song_files(song: &Path) -> Vec<PathBuf> {
    Layout::with(song, Path::new(""), Path::new("")).song_files()
}

fn repo_of(song: &Path) -> Result<git2::Repository, String> {
    song.parent().and_then(repo_for).ok_or_else(|| NO_VERSIONS.to_string())
}

fn err(e: git2::Error) -> String {
    e.message().to_string()
}

/// `7 Nov 2026, 14:02` for a commit time, in the time zone the commit was made in.
pub fn when(t: git2::Time) -> String {
    let off = chrono::FixedOffset::east_opt(t.offset_minutes() * 60).unwrap_or_else(|| chrono::FixedOffset::east_opt(0).unwrap());
    match chrono::DateTime::from_timestamp(t.seconds(), 0) {
        Some(d) => d.with_timezone(&off).format("%-d %b %Y, %H:%M").to_string(),
        None => String::new(),
    }
}

/// The blob id of `rel` in `tree`, if the file is there.
fn entry(tree: Option<&git2::Tree>, rel: &str) -> Option<git2::Oid> {
    tree?.get_path(Path::new(rel)).ok().map(|e| e.id())
}

/// The files of `rels` that `c` changed against its first parent.
fn touched(c: &git2::Commit, rels: &[String]) -> Vec<String> {
    let tree = c.tree().ok();
    let parent = c.parent(0).ok().and_then(|p| p.tree().ok());
    rels.iter().filter(|r| entry(tree.as_ref(), r) != entry(parent.as_ref(), r)).cloned().collect()
}

fn rels(repo: &git2::Repository, song: &Path) -> Result<Vec<String>, String> {
    song_files(song).iter().map(|f| rel_path(repo, f)).collect()
}

/// The song's versions, newest first: every commit that changed its song, notes or options file.
pub fn list(song: &Path) -> Result<Vec<Version>, String> {
    let repo = repo_of(song)?;
    let rels = rels(&repo, song)?;
    let mut walk = repo.revwalk().map_err(err)?;
    if walk.push_head().is_err() {
        return Ok(vec![]); // no commits yet
    }
    walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::TIME).map_err(err)?;
    let mut out = vec![];
    for id in walk {
        let c = repo.find_commit(id.map_err(err)?).map_err(err)?;
        if touched(&c, &rels).is_empty() {
            continue;
        }
        out.push(Version {
            hash: c.id().to_string()[..7].to_string(),
            time: c.time().seconds(),
            when: when(c.time()),
            message: c.message().unwrap_or("").trim().to_string(),
            who: c.author().name().unwrap_or("").to_string(),
        });
        if out.len() >= LIST_MAX {
            break;
        }
    }
    Ok(out)
}

fn find<'r>(repo: &'r git2::Repository, hash: &str) -> Result<git2::Commit<'r>, String> {
    let ok = !hash.is_empty() && hash.len() <= 40 && hash.bytes().all(|b| b.is_ascii_hexdigit());
    let obj = if ok { repo.revparse_single(hash).ok() } else { None };
    obj.and_then(|o| o.peel_to_commit().ok()).ok_or_else(|| format!("There is no version {hash}."))
}

fn text_at(repo: &git2::Repository, tree: Option<&git2::Tree>, rel: &str) -> Result<Option<String>, String> {
    let Some(id) = entry(tree, rel) else { return Ok(None) };
    let blob = repo.find_blob(id).map_err(err)?;
    String::from_utf8(blob.content().to_vec()).map(Some).map_err(|_| format!("{rel} in that version is not text."))
}

/// What a version changed against the version before it, in plain words: the song's changes as
/// the Changes panel words them (`track kick: vol -3 -> -6`), then a line for the notes and the
/// options files when they changed.
pub fn changes(song: &Path, hash: &str) -> Result<Vec<String>, String> {
    let repo = repo_of(song)?;
    let rels = rels(&repo, song)?;
    let c = find(&repo, hash)?;
    let tree = c.tree().ok();
    let parent = c.parent(0).ok().and_then(|p| p.tree().ok());
    let mut out = vec![];
    let new = text_at(&repo, tree.as_ref(), &rels[0])?;
    let old = text_at(&repo, parent.as_ref(), &rels[0])?;
    if new != old {
        let read = |t: &Option<String>| t.as_deref().and_then(|t| music_model::song::Song::loads(t, None).ok());
        let (a, b) = (read(&old), read(&new));
        if (old.is_some() && a.is_none()) || (new.is_some() && b.is_none()) {
            out.push("The song file changed.".to_string());
        } else {
            let items = music_model::changes::diff(a.as_ref(), b.as_ref());
            if items.is_empty() {
                out.push("The song file changed, not its music.".to_string());
            }
            out.extend(items.into_iter().map(|i| i.text));
        }
    }
    for (rel, what) in rels.iter().zip(["", "The notes changed.", "The sound options changed."]).skip(1) {
        if entry(tree.as_ref(), rel) != entry(parent.as_ref(), rel) {
            out.push(what.to_string());
        }
    }
    if out.is_empty() {
        out.push("No changes to this song.".to_string());
    }
    Ok(out)
}

/// A version of the song files as they are now, with `message`. Ok(None) when they match the last
/// version. Err when the song has no versions (a plain folder).
pub fn snapshot(song: &Path, message: &str) -> Result<Option<String>, String> {
    let repo = repo_of(song)?;
    commit_paths(&repo, &song_files(song), message)
}

/// Restore a version: make a version of the song as it is now, put the chosen version's song in
/// through the session as one change with an undo step, and make that a version too.
pub async fn restore(sessions: &Sessions, song: &Path, hash: &str) -> Result<Restored, String> {
    restore_as(sessions, song, hash, crate::session::USER).await
}

/// `restore` by `who` (`agent:claude`), as the logs show it.
pub async fn restore_as(sessions: &Sessions, song: &Path, hash: &str, who: &str) -> Result<Restored, String> {
    let files = song_files(song);
    // git2 values aren't Send: none of them lives across the await
    let (text, label, short, before) = {
        let repo = repo_of(song)?;
        let rel = rel_path(&repo, &files[0])?;
        let c = find(&repo, hash)?;
        let text = text_at(&repo, c.tree().ok().as_ref(), &rel)?.ok_or("That version has no song file.")?;
        let label = when(c.time());
        let short = c.id().to_string()[..7].to_string();
        // the song as it is now, so the restore loses nothing
        let before = commit_paths(&repo, &files, &format!("Saved before restoring the version from {label}"))?;
        (text, label, short, before)
    };
    let what = ["restore".to_string(), "version".to_string(), short];
    let changed = sessions.replace_as(song, who, &text, &what).await?;
    let restored = if changed {
        let repo = repo_of(song)?;
        commit_paths(&repo, &files[..1], &format!("Restored the version from {label}"))?
    } else {
        None
    };
    Ok(Restored { before, restored, changed })
}

// ------------------------------------------------------------------ the command layer's commits

/// The command layer's commits (`done`, `pick`) through libgit2: no Git needed, no hooks. The
/// result reads as `music_model::git::commit`'s does.
pub fn commit_files(files: &[PathBuf], message: &str) -> (Option<String>, String) {
    let Some(first) = files.first() else { return (None, "no song files to commit".into()) };
    let folder = first.parent().map(Path::to_path_buf).unwrap_or_default();
    let Some(repo) = repo_for(&folder) else {
        return (None, format!("{} is not in a git repository; nothing committed", folder.display()));
    };
    match commit_paths(&repo, files, message) {
        Ok(Some(h)) => {
            let names: Vec<String> = repo
                .head()
                .ok()
                .and_then(|r| r.peel_to_commit().ok())
                .map(|c| {
                    let rels: Vec<String> = files.iter().filter_map(|f| rel_path(&repo, f).ok()).collect();
                    touched(&c, &rels).iter().map(|r| r.rsplit('/').next().unwrap_or(r).to_string()).collect()
                })
                .unwrap_or_default();
            (Some(h.clone()), format!("committed {h} ({})", names.join(", ")))
        }
        Ok(None) => (None, "nothing to commit: the song files match the last commit".into()),
        Err(e) => (None, format!("git commit failed: {e}")),
    }
}

/// Make the command layer commit through `commit_files`. Once at start, before the sessions.
pub fn install() {
    music_model::git::set_committer(commit_files);
}

// ------------------------------------------------------------------ the idle timer

/// What the idle timer watches: the song files' and commands.log's (modified time, size). Every
/// command writes commands.log, so a command that changes nothing still counts as one.
pub type Stamp = Vec<Option<(SystemTime, u64)>>;

pub fn stamp(lay: &Layout) -> Stamp {
    let mut files = lay.song_files();
    files.push(lay.logs.join("commands.log"));
    files
        .iter()
        .map(|f| {
            let m = std::fs::metadata(f).ok()?;
            Some((m.modified().ok()?, m.len()))
        })
        .collect()
}

/// When a version is due after the idle time. It is fed the time and the files' stamp; tests feed
/// made-up times. A song just opened counts as changed, so edits left from a run that closed
/// before its idle version get one (and nothing happens when they were already in a version).
#[derive(Debug)]
pub struct Idle {
    pub idle: Duration,
    last: Option<Stamp>,
    changed_at: Option<Instant>,
}

impl Idle {
    pub fn new(idle: Duration) -> Idle {
        Idle { idle, last: None, changed_at: None }
    }

    /// The files as they are at `now`. True once: when they changed and then stayed the same for
    /// the idle time.
    pub fn tick(&mut self, now: Instant, stamp: Stamp) -> bool {
        if self.last.as_ref() != Some(&stamp) {
            self.last = Some(stamp);
            self.changed_at = Some(now);
            return false;
        }
        match self.changed_at {
            Some(t) if now.saturating_duration_since(t) >= self.idle => {
                self.changed_at = None;
                true
            }
            _ => false,
        }
    }
}

/// The idle versions of one open song.
pub struct Auto {
    pub song: PathBuf,
    /// Where the song's files and commands.log are (`Layout::of`).
    pub layout: Layout,
    pub idle: Idle,
    /// How many backups the song keeps (`[versions] backups`).
    pub backups: u32,
    /// Why the last backup failed, until `take_backup_error` hands it over.
    backup_error: Option<String>,
}

impl Auto {
    pub fn new(layout: Layout, idle_minutes: u32, backups: u32) -> Auto {
        Auto { song: layout.song.clone(), layout, idle: Idle::new(Duration::from_secs(idle_minutes.max(1) as u64 * 60)), backups, backup_error: None }
    }

    /// The error of the last idle backup, once.
    pub fn take_backup_error(&mut self) -> Option<String> {
        self.backup_error.take()
    }

    pub fn set_minutes(&mut self, idle_minutes: u32) {
        self.idle.idle = Duration::from_secs(idle_minutes.max(1) as u64 * 60);
    }

    /// Look at the song at `now`; when the idle time has passed, back the song up (a failed
    /// backup is kept for `take_backup_error` and never stops the version) and make a version
    /// if one is due. -> Some(hash) for a new version. A plain folder never gets a version.
    pub fn step(&mut self, now: Instant) -> Result<Option<String>, String> {
        if !self.idle.tick(now, stamp(&self.layout)) {
            return Ok(None);
        }
        self.backup_error = crate::backups::keep(&self.song, self.backups).err();
        let Some(repo) = self.song.parent().and_then(repo_for) else { return Ok(None) };
        commit_paths(&repo, &song_files(&self.song), AUTO_MESSAGE)
    }
}

#[cfg(test)]
mod tests;
