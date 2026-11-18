//! The working files a song leaves (src/storage.rs; docs/app_shell.md, "Working files"): the
//! cache folder follows a rename, a copy starts with none, cleaning keeps the open song's folder,
//! and the undo history is trimmed and packed.
//!
//! One test: it points the cache folder and the settings file at a temp folder through the
//! environment, which every thread of this test program shares.
mod common;
use common::live::repo;
use editor_core::live::ReadLock;
use editor_core::project::{self, Layout};
use editor_core::settings::Settings;
use editor_core::storage::{self, Tidied};
use music_model::song_cache::{self, Why};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

fn names(p: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(p).map(|rd| rd.flatten().filter(|e| e.path().is_file()).map(|e| e.file_name().to_string_lossy().to_string()).collect()).unwrap_or_default();
    v.sort();
    v
}

fn song(projects: &Path, name: &str) -> PathBuf {
    let folder = projects.join(name);
    fs::create_dir_all(&folder).unwrap();
    let p = folder.join(format!("{name}.song.toml"));
    fs::write(&p, format!("[song]\nname = \"{name}\"\nbars = 4\n")).unwrap();
    p
}

/// A render of `kb` KB in the song's cache folder, last used at second `used`.
fn render(s: &Settings, song: &Path, kb: usize, used: u64) -> PathBuf {
    let folder = Layout::of(song, s).outputs;
    fs::create_dir_all(folder.join("measured")).unwrap();
    fs::write(folder.join("measured").join("mix.wav"), vec![0u8; kb * 1024]).unwrap();
    song_cache::mark_at(&folder, song, UNIX_EPOCH + Duration::from_secs(used));
    folder
}

#[test]
fn working_files_follow_the_project_and_stay_small() {
    let d = std::env::temp_dir().join(format!("me_storage_{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    let file = d.join("roaming").join("music-editor").join("settings.toml");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::env::set_var("LOCALAPPDATA", d.join("local"));
    std::env::set_var("MUSIC_SETTINGS", &file);
    // 0.0002 GB is about 214 KB
    fs::write(&file, format!("projects = '{}'\n[storage]\ncache_gb = 0.0002\nundo_steps = 3\n", d.join("projects").display())).unwrap();
    let s = Settings::load_from(&file, &repo()).unwrap();
    let cache = editor_core::settings::cache_folder();
    assert!(cache.starts_with(&d), "the test's own cache folder: {}", cache.display());
    let running = storage::running_folder();
    assert_eq!(running, file.parent().unwrap().join("running"));

    // ---- rename: the cache folder moves with the project and names the new song file
    let a = song(&s.projects, "a");
    let a_cache = render(&s, &a, 100, 100);
    let b = project::rename(&s, &a, "b").unwrap();
    let b_cache = Layout::of(&b, &s).outputs;
    assert!(!a_cache.exists() && b_cache.join("measured").join("mix.wav").is_file());
    assert_eq!(song_cache::marked(&b_cache).map(|m| m.0), Some(b.clone()));
    assert!(storage::clean_cache(&s, &cache, &running).removed.is_empty(), "the renamed project keeps its render");

    // ---- save as: the copy starts with no working files, whatever was left at its place
    let stale = Layout::of(&s.projects.join("c").join("c.song.toml"), &s).outputs;
    fs::create_dir_all(stale.join("measured")).unwrap();
    fs::write(stale.join("measured").join("old.wav"), b"RIFF").unwrap();
    let c = project::save_as(&s, &b, &s.projects, "c").unwrap();
    assert!(!stale.exists(), "a removed project's files are not the copy's");
    assert!(b_cache.join("measured").join("mix.wav").is_file());

    // ---- the size limit: the least recently used folder goes, the open song's folder never
    fs::create_dir_all(cache.join("peaks")).unwrap();
    fs::write(cache.join("peaks").join("big.bin"), vec![0u8; 400 * 1024]).unwrap();
    let b_cache = render(&s, &b, 100, 100);
    let c_cache = render(&s, &c, 150, 200);
    fs::create_dir_all(&running).unwrap();
    let mine = running.join(format!("{}.toml", std::process::id()));
    fs::write(&mine, format!("pid = {}\nsong = '{}'\nat = 1\n", std::process::id(), b.display())).unwrap();
    let done = storage::clean_cache(&s, &cache, &running);
    assert_eq!(done.removed, vec![(c_cache.clone(), Why::OverLimit)], "b is older, but it is open");
    assert!(b_cache.exists() && cache.join("peaks").join("big.bin").is_file());
    // with no song open the older one goes first
    let c_cache = render(&s, &c, 150, 200);
    fs::remove_file(&mine).unwrap();
    let done = storage::clean_cache(&s, &cache, &running);
    assert_eq!(done.removed, vec![(b_cache.clone(), Why::OverLimit)]);
    assert!(c_cache.exists());

    // ---- a project removed in Explorer: its folder goes at the next clean
    fs::remove_dir_all(c.parent().unwrap()).unwrap();
    let done = storage::clean_cache(&s, &cache, &running);
    assert_eq!(done.removed, vec![(c_cache, Why::SongGone)]);
    assert!(cache.join("peaks").join("big.bin").is_file());

    // ---- the undo history: six plain steps of an older version, trimmed to three and packed
    let h = song(&s.projects, "h");
    let hist = h.parent().unwrap().join(".history");
    fs::create_dir_all(hist.join("labels")).unwrap();
    let step = |n: usize| {
        fs::write(hist.join(format!("{n:06}.toml")), format!("[song]\nname = \"h\"\nbars = {n}\n")).unwrap();
        fs::write(hist.join("labels").join(format!("{n:06}.txt")), format!("user\t2026-01-01 00:00:0{n}\tsong bars={n}\n")).unwrap();
    };
    (1..=6).for_each(step);
    // a command holds the song: opening does not wait for it, and nothing is trimmed yet
    let held = ReadLock::try_take(&h).unwrap();
    storage::song_opening(&s, &h);
    assert_eq!(names(&hist).len(), 6);
    drop(held);
    storage::song_opening(&s, &h);
    assert_eq!(names(&hist), ["000004.toml", "000005.toml", "000006.toml"]);
    assert_eq!(names(&hist.join("labels")), ["000004.txt", "000005.txt", "000006.txt"]);
    assert_eq!(storage::tidy_history(&s, &h, Some(3)), Tidied { trimmed: 0, packed: 3 });
    assert_eq!(names(&hist), ["000004.toml.gz", "000005.toml.gz", "000006.toml.gz"]);
    assert!(!PathBuf::from(format!("{}.lock", h.display())).exists(), "the song lock is let go");
    // the steps read as before
    let steps = music_model::commands::step_files(&hist);
    assert_eq!(music_model::commands::step_text(&steps[2]).unwrap().unwrap(), "[song]\nname = \"h\"\nbars = 6\n");
    // nothing left to do
    assert_eq!(storage::tidy_history(&s, &h, Some(3)), Tidied::default());
    let _ = fs::remove_dir_all(&d);
}

/// The size of a copy of a real undo history before and after packing, and after trimming to 200
/// steps. `MEASURE_HISTORY` is the `.history` folder to copy; it is only read. Prints the sizes:
/// `MEASURE_HISTORY=<folder> cargo test -p music-editor-core --test storage -- --ignored --nocapture`.
#[test]
#[ignore = "measures a history folder named by MEASURE_HISTORY"]
fn sizes_of_a_history_copy() {
    let from = PathBuf::from(std::env::var("MEASURE_HISTORY").expect("MEASURE_HISTORY names a .history folder"));
    let d = std::env::temp_dir().join(format!("me_history_size_{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    let hist = d.join(".history");
    fn copy(from: &Path, to: &Path) {
        fs::create_dir_all(to).unwrap();
        for e in fs::read_dir(from).unwrap().flatten() {
            if e.path().is_dir() {
                copy(&e.path(), &to.join(e.file_name()));
            } else {
                fs::copy(e.path(), to.join(e.file_name())).unwrap();
            }
        }
    }
    copy(&from, &hist);
    let mb = |p: &Path| song_cache::folder_bytes(p) as f64 / 1_048_576.0;
    let steps = |p: &Path| music_model::commands::step_files(p).len();
    let texts = |p: &Path| music_model::commands::step_files(p).iter().map(|f| music_model::commands::step_text(f).unwrap()).collect::<Vec<_>>();
    let before = texts(&hist);
    println!("as it is: {} steps, {:.2} MB", steps(&hist), mb(&hist));
    let at = std::time::Instant::now();
    let mut packed = 0;
    loop {
        let n = music_model::commands::pack_steps(&hist, 40);
        packed += n;
        if n == 0 {
            break;
        }
    }
    println!("packed {packed} steps in {:.2} s: {} steps, {:.2} MB", at.elapsed().as_secs_f64(), steps(&hist), mb(&hist));
    assert!(texts(&hist) == before, "every step reads as before");
    let gone = music_model::commands::trim_steps(&hist, 200);
    println!("trimmed to 200 ({gone} steps removed): {} steps, {:.2} MB", steps(&hist), mb(&hist));
    assert!(texts(&hist)[..] == before[before.len() - steps(&hist)..]);
    let _ = fs::remove_dir_all(&d);
}
