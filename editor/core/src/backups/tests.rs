//! Rolling backups: the copies, the limit, the names, the cases that make no copy, errors that
//! name the file, and opening a backup through the session with an undo step. Each test makes
//! its own folder.

use super::*;
use crate::session::tests::{slow_sessions, Scratch};
use crate::session::USER;
use std::time::Duration;

fn block<T>(f: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(f)
}

/// The backups folder of the scratch song.
fn bdir(s: &Scratch) -> PathBuf {
    s.song.parent().unwrap().join("backups")
}

fn names(song: &Path) -> Vec<String> {
    list(song).into_iter().map(|b| b.name).collect()
}

/// Change the song file to text `n` (any text: a backup copies bytes).
fn write(song: &Path, n: usize) {
    std::fs::write(song, format!("# version {n}\n")).unwrap();
}

#[test]
fn a_save_copies_the_song_into_the_backups_folder_beside_it() {
    let s = Scratch::new("bk_copy", "daw_test_riddim", "bk_copy");
    let made = keep(&s.song, 10).unwrap().unwrap();
    assert_eq!(made.parent().unwrap(), bdir(&s));
    assert_eq!(std::fs::read(&made).unwrap(), std::fs::read(&s.song).unwrap());
    let stem = s.song.file_stem().unwrap().to_string_lossy().into_owned();
    let n = made.file_name().unwrap().to_string_lossy().into_owned();
    assert!(n.starts_with(&format!("{stem}_")) && n.ends_with(".toml") && stamp_of(&s.song, &n).is_some(), "{n}");
    let l = list(&s.song);
    assert_eq!(l.len(), 1);
    assert_eq!(l[0].bytes, std::fs::metadata(&s.song).unwrap().len());
    assert!(l[0].time.contains("202"), "{}", l[0].time);
    // no temp file stays
    assert_eq!(std::fs::read_dir(bdir(&s)).unwrap().count(), 1);
}

#[test]
fn only_the_last_n_stay_and_the_oldest_go_first() {
    let s = Scratch::new("bk_roll", "daw_test_riddim", "bk_roll");
    let mut kept = vec![];
    for i in 0..7 {
        write(&s.song, i);
        let p = keep(&s.song, 3).unwrap().unwrap();
        kept.push(p.file_name().unwrap().to_string_lossy().into_owned());
    }
    let have = names(&s.song);
    assert_eq!(have.len(), 3);
    // the three newest, newest first
    let want: Vec<String> = kept[4..].iter().rev().cloned().collect();
    assert_eq!(have, want);
    let texts: Vec<String> = have.iter().map(|n| read(&s.song, n).unwrap()).collect();
    assert_eq!(texts, ["# version 6\n", "# version 5\n", "# version 4\n"]);
    // lowering N removes more at the next save
    write(&s.song, 7);
    keep(&s.song, 1).unwrap().unwrap();
    assert_eq!(read(&s.song, &names(&s.song)[0]).unwrap(), "# version 7\n");
    assert_eq!(names(&s.song).len(), 1);
}

#[test]
fn no_copy_when_nothing_changed_when_n_is_0_or_without_a_song_file() {
    let s = Scratch::new("bk_none", "daw_test_riddim", "bk_none");
    assert!(keep(&s.song, 0).unwrap().is_none());
    assert!(!bdir(&s).exists());
    assert!(keep(&s.song, 5).unwrap().is_some());
    assert!(keep(&s.song, 5).unwrap().is_none(), "the song is the newest copy");
    assert_eq!(names(&s.song).len(), 1);
    write(&s.song, 1);
    assert!(keep(&s.song, 5).unwrap().is_some());
    assert_eq!(names(&s.song).len(), 2);
    std::fs::remove_file(&s.song).unwrap();
    assert!(keep(&s.song, 5).unwrap().is_none());
}

#[test]
fn two_saves_in_one_second_make_two_copies_in_order() {
    let s = Scratch::new("bk_same", "daw_test_riddim", "bk_same");
    let mut made = vec![];
    for i in 0..4 {
        write(&s.song, i);
        made.push(keep(&s.song, 50).unwrap().unwrap());
    }
    let l = names(&s.song);
    assert_eq!(l.len(), 4);
    let texts: Vec<String> = l.iter().map(|n| read(&s.song, n).unwrap()).collect();
    assert_eq!(texts, ["# version 3\n", "# version 2\n", "# version 1\n", "# version 0\n"]);
}

#[test]
fn other_files_in_the_folder_are_not_backups_and_are_never_removed() {
    let s = Scratch::new("bk_other", "daw_test_riddim", "bk_other");
    let dir = bdir(&s);
    std::fs::create_dir_all(&dir).unwrap();
    for f in ["notes.txt", "other_2026-01-01_00-00-00.toml", "bk_other.song_2026-13.toml", "bk_other.song_2026-01-01_00-00-00x.toml"] {
        std::fs::write(dir.join(f), "mine").unwrap();
    }
    for i in 0..4 {
        write(&s.song, i);
        keep(&s.song, 1).unwrap();
    }
    assert_eq!(names(&s.song).len(), 1);
    for f in ["notes.txt", "other_2026-01-01_00-00-00.toml", "bk_other.song_2026-13.toml", "bk_other.song_2026-01-01_00-00-00x.toml"] {
        assert_eq!(std::fs::read_to_string(dir.join(f)).unwrap(), "mine", "{f}");
    }
    assert!(read(&s.song, "notes.txt").unwrap_err().contains("not a backup"));
    assert!(read(&s.song, "../bk_other.song.toml").unwrap_err().contains("not a backup"));
}

#[test]
fn a_backup_that_fails_is_an_error_naming_the_place_and_the_song_is_untouched() {
    let s = Scratch::new("bk_fail", "daw_test_riddim", "bk_fail");
    let before = std::fs::read(&s.song).unwrap();
    // a file where the folder must be
    std::fs::write(bdir(&s), "in the way").unwrap();
    let e = keep(&s.song, 5).unwrap_err();
    assert!(e.starts_with("Backup: can't make ") && e.contains("backups"), "{e}");
    assert_eq!(std::fs::read(&s.song).unwrap(), before);
}

#[test]
fn opening_a_backup_puts_it_in_as_one_change_and_undo_takes_it_back() {
    let s = Scratch::new("bk_open", "daw_test_riddim", "bk_open");
    let ss = slow_sessions(&s, Duration::ZERO);
    let first = s.text();
    keep(&s.song, 10).unwrap().unwrap();
    let name = names(&s.song)[0].clone();
    ss.batch(&s.song, USER, "track add bk_a").wait();
    let edited = s.text();
    assert!(edited.contains("bk_a"));
    assert!(block(open(&ss, &s.song, &name, 10)).unwrap());
    assert_eq!(s.text(), first);
    // the song as it was before the open is a backup too
    let l = names(&s.song);
    assert_eq!(l.len(), 2);
    assert_eq!(read(&s.song, &l[0]).unwrap(), edited);
    let (out, ok) = ss.batch(&s.song, USER, "undo").wait();
    assert!(ok, "{out:?}");
    assert_eq!(s.text(), edited);
    assert!(block(open(&ss, &s.song, "nothing.toml", 10)).unwrap_err().contains("not a backup"));
}
