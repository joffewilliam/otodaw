//! Version history: the idle timer on made-up times (no sleeps), the command layer's commits at
//! `done` and pick, the list, what a version changed, restore with the song saved first, the
//! no-change cases and plain folders. Each test makes its own folder, repository and sessions.

use super::*;
use crate::project::init_repo;
use crate::session::tests::{slow_sessions, Scratch};
use crate::session::USER;
use std::time::Duration;

fn block<T>(f: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(f)
}

/// A scratch song in a Git repository with a first version.
fn in_repo(tag: &str) -> Scratch {
    let s = Scratch::new(tag, "daw_test_riddim", &format!("ver_{tag}"));
    init_repo(&s.dir).unwrap();
    let repo = repo_for(&s.dir).unwrap();
    commit_paths(&repo, &song_files(&s.song), "New project").unwrap().unwrap();
    s
}

fn messages(song: &Path) -> Vec<String> {
    list(song).unwrap().into_iter().map(|v| v.message).collect()
}

/// Where the scratch song's files and commands.log are.
fn lay(s: &Scratch) -> Layout {
    Layout::with(&s.song, &s.dir.join("reports"), &s.dir.join("cache"))
}

fn stamp_of(n: u64) -> Stamp {
    vec![Some((SystemTime::UNIX_EPOCH + Duration::from_secs(n), n))]
}

#[test]
fn the_idle_timer_fires_once_after_the_quiet_time() {
    let t0 = Instant::now();
    let at = |s: u64| t0 + Duration::from_secs(s);
    let mut idle = Idle::new(Duration::from_secs(120));
    // a song just opened counts as changed
    assert!(!idle.tick(at(0), stamp_of(1)));
    assert!(!idle.tick(at(60), stamp_of(1)));
    assert!(!idle.tick(at(119), stamp_of(1)));
    assert!(idle.tick(at(120), stamp_of(1)));
    // once: nothing more until the files change again
    assert!(!idle.tick(at(500), stamp_of(1)));
    assert!(!idle.tick(at(5000), stamp_of(1)));
    // each change starts the quiet time again
    assert!(!idle.tick(at(6000), stamp_of(2)));
    assert!(!idle.tick(at(6100), stamp_of(3)));
    assert!(!idle.tick(at(6200), stamp_of(3)), "100 s since the last change");
    assert!(idle.tick(at(6220), stamp_of(3)));
}

#[test]
fn an_idle_version_comes_after_the_set_minutes_and_only_when_something_changed() {
    let s = in_repo("idle");
    let ss = slow_sessions(&s, Duration::ZERO);
    let t0 = Instant::now();
    let at = |secs: u64| t0 + Duration::from_secs(secs);
    let mut auto = Auto::new(lay(&s), 2, 0);
    // opened with nothing changed since the last version: no version
    assert_eq!(auto.step(at(0)).unwrap(), None);
    assert_eq!(auto.step(at(121)).unwrap(), None);
    assert_eq!(messages(&s.song), ["New project"]);
    // a hand edit, then quiet
    let (out, ok) = ss.batch(&s.song, USER, "track add idle_a").wait();
    assert!(ok, "{out:?}");
    assert_eq!(auto.step(at(200)).unwrap(), None);
    assert_eq!(auto.step(at(319)).unwrap(), None);
    let h = auto.step(at(320)).unwrap().expect("a version after 2 minutes");
    assert_eq!(messages(&s.song), [AUTO_MESSAGE, "New project"]);
    assert_eq!(list(&s.song).unwrap()[0].hash, h);
    // a command that changes nothing resets the timer but makes no version
    let (_, ok) = ss.batch(&s.song, USER, "show").wait();
    assert!(ok);
    assert_eq!(auto.step(at(400)).unwrap(), None);
    assert_eq!(auto.step(at(600)).unwrap(), None);
    assert_eq!(messages(&s.song), [AUTO_MESSAGE, "New project"]);
    // the settings' minutes apply
    auto.set_minutes(5);
    ss.batch(&s.song, USER, "track add idle_b").wait();
    assert_eq!(auto.step(at(700)).unwrap(), None);
    assert_eq!(auto.step(at(700 + 299)).unwrap(), None);
    assert!(auto.step(at(1000)).unwrap().is_some());
}

#[test]
fn done_and_picks_make_versions_through_libgit2() {
    install();
    let s = in_repo("done");
    let ss = slow_sessions(&s, Duration::ZERO);
    let (out, ok) = ss.batch(&s.song, "agent:claude", "track add done_a\ndone \"added done_a for the drop\"").wait();
    assert!(ok, "{out:?}");
    assert!(out.iter().any(|l| l.contains("turn done: committed") && l.contains(".song.toml")), "{out:?}");
    assert_eq!(messages(&s.song), ["added done_a for the drop", "New project"]);
    // a second done with nothing new
    let (out, _) = ss.batch(&s.song, "agent:claude", "done \"nothing new\"").wait();
    assert!(out.iter().any(|l| l.contains("nothing to commit")), "{out:?}");
    assert_eq!(list(&s.song).unwrap().len(), 2);
    // an offer from the agent, picked in the window
    let (out, ok) = ss.batch(&s.song, "agent:claude", "offer kicks \"Kick level\" 9-10\noption 1 \"Quieter\" track set kick vol=-9\noption 2 \"As it is\" current\noffer end").wait();
    assert!(ok, "{out:?}");
    let (out, ok) = ss.batch(&s.song, USER, "pick kicks 1").wait();
    assert!(ok, "{out:?}");
    assert!(out.iter().any(|l| l.contains("committed ")), "{out:?}");
    assert_eq!(messages(&s.song)[0], "Picked option 1 \"Quieter\" for kicks");
    assert!(changes(&s.song, &list(&s.song).unwrap()[0].hash).unwrap().iter().any(|l| l.contains("kick")));
}

#[test]
fn the_list_and_what_each_version_changed() {
    let s = in_repo("list");
    let ss = slow_sessions(&s, Duration::ZERO);
    let repo = repo_for(&s.dir).unwrap();
    ss.batch(&s.song, USER, "track add list_a").wait();
    commit_paths(&repo, &song_files(&s.song), "Saved").unwrap().unwrap();
    // another song in the same repository: not in this song's list
    let other = s.dir.join("songs").join("other.song.toml");
    std::fs::write(&other, "[song]\nname = \"other\"\nbars = 8\n").unwrap();
    commit_paths(&repo, &song_files(&other), "New project").unwrap().unwrap();
    // only the notes file
    std::fs::write(&song_files(&s.song)[1], "[notes]\n").unwrap();
    commit_paths(&repo, &song_files(&s.song), "Saved").unwrap().unwrap();
    let v = list(&s.song).unwrap();
    assert_eq!(v.iter().map(|x| x.message.as_str()).collect::<Vec<_>>(), ["Saved", "Saved", "New project"]);
    assert!(v.windows(2).all(|w| w[0].time >= w[1].time), "newest first");
    assert!(v.iter().all(|x| x.hash.len() == 7 && !x.when.is_empty() && !x.who.is_empty()));
    assert_eq!(changes(&s.song, &v[0].hash).unwrap(), ["The notes changed."]);
    let c = changes(&s.song, &v[1].hash).unwrap();
    assert!(c.iter().any(|l| l.contains("list_a")), "{c:?}");
    assert!(changes(&s.song, &v[2].hash).unwrap()[0].starts_with("new song"));
    assert_eq!(list(&other).unwrap().len(), 1);
    assert!(changes(&s.song, "zzzz").unwrap_err().contains("no version"));
    assert!(changes(&s.song, "0000000").unwrap_err().contains("no version"));
}

#[test]
fn restore_saves_the_song_first_loads_through_the_session_and_undoes() {
    let s = in_repo("restore");
    let ss = slow_sessions(&s, Duration::ZERO);
    let repo = repo_for(&s.dir).unwrap();
    let first = s.text();
    let v1 = list(&s.song).unwrap()[0].hash.clone();
    ss.batch(&s.song, USER, "track add rest_a").wait();
    commit_paths(&repo, &song_files(&s.song), "Saved").unwrap().unwrap();
    // an edit not in any version yet
    ss.batch(&s.song, USER, "track add rest_b").wait();
    let edited = s.text();
    assert!(edited.contains("rest_b"));
    let r = block(restore(&ss, &s.song, &v1)).unwrap();
    assert!(r.changed && r.before.is_some() && r.restored.is_some(), "{r:?}");
    assert_eq!(s.text(), first, "the song is the first version again");
    let m = messages(&s.song);
    assert!(m[0].starts_with("Restored the version from ") && m[1].starts_with("Saved before restoring the version from "), "{m:?}");
    assert_eq!(&m[2..], ["Saved", "New project"]);
    // the edit that wasn't in a version is in the one made before the restore
    let before = list(&s.song).unwrap()[1].hash.clone();
    let c = repo.revparse_single(&before).unwrap().peel_to_commit().unwrap();
    let rel = rel_path(&repo, &s.song).unwrap();
    assert_eq!(text_at(&repo, c.tree().ok().as_ref(), &rel).unwrap().unwrap(), edited);
    // one change in the song's history: the session reads it, undo takes it back, redo again
    let (out, ok) = ss.batch(&s.song, USER, "show").wait();
    assert!(ok && !out.join("\n").contains("rest_a"), "{out:?}");
    let (out, ok) = ss.batch(&s.song, USER, "undo").wait();
    assert!(ok, "{out:?}");
    assert_eq!(s.text(), edited);
    ss.batch(&s.song, USER, "redo").wait();
    assert_eq!(s.text(), first);
    let log = s.log("ver_restore");
    assert!(log.iter().any(|r| r[1] == "user" && r[2] == "ok" && r[3] == format!("restore version {v1}")), "{log:?}");
    // restoring the version the song already is: nothing to save, nothing changes
    let now = list(&s.song).unwrap()[0].hash.clone();
    let r = block(restore(&ss, &s.song, &now)).unwrap();
    assert_eq!(r, Restored { before: None, restored: None, changed: false });
    assert_eq!(list(&s.song).unwrap().len(), 4);
    // the history is on disk: new sessions (an app restart) list the same versions
    drop(ss);
    let ss2 = slow_sessions(&s, Duration::ZERO);
    assert_eq!(messages(&s.song), m);
    let r = block(restore(&ss2, &s.song, &before)).unwrap();
    assert!(r.changed && r.before.is_none());
    assert_eq!(s.text(), edited);
    assert!(block(restore(&ss2, &s.song, "abcdef9")).unwrap_err().contains("no version"));
}

#[test]
fn a_plain_folder_has_no_versions_and_nothing_breaks() {
    let s = Scratch::new("plain", "daw_test_riddim", "ver_plain");
    if git2::Repository::discover(&s.dir).is_ok() {
        eprintln!("the temp folder is inside a repository: skipped");
        return;
    }
    let ss = slow_sessions(&s, Duration::ZERO);
    install();
    assert_eq!(list(&s.song).unwrap_err(), NO_VERSIONS);
    assert_eq!(changes(&s.song, "abcdef1").unwrap_err(), NO_VERSIONS);
    assert_eq!(block(restore(&ss, &s.song, "abcdef1")).unwrap_err(), NO_VERSIONS);
    let (out, ok) = ss.batch(&s.song, "agent:claude", "track add plain_a\ndone \"plain\"").wait();
    assert!(ok && out.iter().any(|l| l.contains("not in a git repository; nothing committed")), "{out:?}");
    let t0 = Instant::now();
    let mut auto = Auto::new(lay(&s), 2, 0);
    assert_eq!(auto.step(t0).unwrap(), None);
    assert_eq!(auto.step(t0 + Duration::from_secs(200)).unwrap(), None);
    assert!(!s.dir.join(".git").exists());
}

#[test]
fn the_idle_save_backs_the_song_up_in_a_repository_and_in_a_plain_folder() {
    // a project in a repository
    let s = in_repo("idle_bk");
    let ss = slow_sessions(&s, Duration::ZERO);
    let t0 = Instant::now();
    let at = |secs: u64| t0 + Duration::from_secs(secs);
    let mut auto = Auto::new(lay(&s), 2, 10);
    // just opened: the song is backed up once, after the quiet time
    assert_eq!(auto.step(at(0)).unwrap(), None);
    assert!(crate::backups::list(&s.song).is_empty());
    assert_eq!(auto.step(at(121)).unwrap(), None);
    assert_eq!(crate::backups::list(&s.song).len(), 1);
    assert_eq!(auto.take_backup_error(), None);
    ss.batch(&s.song, USER, "track add idle_bk_a").wait();
    assert_eq!(auto.step(at(200)).unwrap(), None);
    assert!(auto.step(at(320)).unwrap().is_some());
    assert_eq!(crate::backups::list(&s.song).len(), 2);
    drop(ss);
    // a plain folder has no versions and still gets its backups
    let p = Scratch::new("idle_bk_plain", "daw_test_riddim", "ver_idle_bk_plain");
    if git2::Repository::discover(&p.dir).is_ok() {
        return;
    }
    let mut auto = Auto::new(lay(&p), 2, 10);
    assert_eq!(auto.step(at(0)).unwrap(), None);
    assert_eq!(auto.step(at(121)).unwrap(), None);
    assert_eq!(crate::backups::list(&p.song).len(), 1);
    // a failed backup is kept to show, and the step still works
    std::fs::remove_dir_all(p.song.parent().unwrap().join("backups")).unwrap();
    std::fs::write(p.song.parent().unwrap().join("backups"), "in the way").unwrap();
    std::fs::write(&p.song, format!("{}\n# changed\n", p.text())).unwrap();
    assert_eq!(auto.step(at(122)).unwrap(), None);
    assert_eq!(auto.step(at(300)).unwrap(), None);
    let e = auto.take_backup_error().expect("an error to show");
    assert!(e.starts_with("Backup: can't make "), "{e}");
    assert_eq!(auto.take_backup_error(), None);
}
