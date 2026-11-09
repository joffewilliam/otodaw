//! The sample library scan of the app: **Rescan** and the agent's `rescan_samples`. It runs in this
//! process with `music_library::index`, on low-priority threads, and needs no other program. The
//! index is `<tools>/cache/library_index.json`, the file the browser and `find` read.

use crate::settings::Settings;
use music_library::index::{self, BuildConfig, BuildReport};
use music_model::paths::pyp;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// Most files named one by one in the progress lines; the index's `errors` lists them all.
const UNREADABLE_LINES: usize = 50;

/// `Path(text)` as the Python build holds the settings' folders, so paths and ids stay the same.
fn normal(p: &Path) -> PathBuf {
    pyp(&p.to_string_lossy())
}

/// What a scan reads: `<tools>/libs`, the settings' sample folders, and from the code folder the
/// licence flags and the instrument catalogue.
pub fn config(settings: &Settings) -> BuildConfig {
    let music = settings.code.join("tools").join("music");
    BuildConfig {
        libs: normal(&settings.tools.join("libs")),
        sample_folders: settings.sample_folders.iter().map(|p| normal(p)).collect(),
        lock_file: Some(music.join("assets.lock.json")),
        catalogue: Some((music.join("instruments.json"), music.join("instruments.d"))),
        workers: 0,
        full: false,
    }
}

/// Build the index. Each progress line goes to `line`. A file that can't be read is left out and
/// named; `Err` only when the index can't be written. Lowers the calling thread's priority, so
/// call it on a thread of its own.
pub fn run(settings: &Settings, line: &(dyn Fn(&str) + Sync)) -> Result<BuildReport, String> {
    index::lower_thread_priority();
    let path = music_library::Library::index_path(&settings.tools);
    let cancel = AtomicBool::new(false);
    let report = index::build_index_logged(&config(settings), &path, &cancel, line)?;
    for warning in &report.warnings {
        line(warning);
    }
    for (file, why) in report.unreadable.iter().take(UNREADABLE_LINES) {
        line(&format!("could not read {file}: {why}"));
    }
    Ok(report)
}

/// The last line of a scan that found files it could not read, or None.
pub fn unreadable_text(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some("1 file could not be read.".into()),
        n => Some(format!("{n} files could not be read.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("music_samples_scan_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn sine(path: &Path, hz: f32, seconds: f32) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let spec = hound::WavSpec { channels: 1, sample_rate: 44100, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for i in 0..(44100.0 * seconds) as usize {
            let v = (i as f32 / 44100.0 * hz * std::f32::consts::TAU).sin() * 0.1;
            w.write_sample((v * 32767.0) as i16).unwrap();
        }
        w.finalize().unwrap();
    }

    fn settings(dir: &Path, folders: &[PathBuf]) -> Settings {
        let tools = dir.join("tools");
        let list = folders.iter().map(|p| format!("\"{}\"", p.to_string_lossy().replace('\\', "/"))).collect::<Vec<_>>().join(", ");
        let text = format!("tools = \"{}\"\nsample_folders = [{list}]\n", tools.to_string_lossy().replace('\\', "/"));
        // the code folder of an installed app: nothing of Python, a licence file and no catalogue
        let code = dir.join("install");
        std::fs::create_dir_all(code.join("tools").join("music")).unwrap();
        Settings::from_text(Some(&text), &dir.join("settings.toml"), &code).unwrap()
    }

    #[test]
    fn a_scan_with_no_libs_folder_and_no_python_builds_the_index() {
        let d = scratch("install");
        let folder = d.join("My Samples");
        sine(&folder.join("Bass Long C2.wav"), 65.41, 1.0);
        sine(&folder.join("sub/Lead 120 BPM Am.wav"), 440.0, 2.0);
        std::fs::write(folder.join("broken.wav"), b"this is not audio").unwrap();
        let s = settings(&d, &[folder.clone()]);
        assert!(!s.python().exists(), "the test needs a tools folder with no Python");

        let lines = std::sync::Mutex::new(Vec::<String>::new());
        let r = run(&s, &|l| lines.lock().unwrap().push(l.to_string())).unwrap();
        let lines = lines.into_inner().unwrap();

        assert_eq!(r.stats.measured, 3);
        assert_eq!(r.unreadable.len(), 1, "{:?}", r.unreadable);
        assert!(r.unreadable[0].0.ends_with("broken.wav"));
        assert!(lines.iter().any(|l| l.starts_with("found 3 audio files in 1 packs")), "{lines:?}");
        assert!(lines.iter().any(|l| l.starts_with("index written:")), "{lines:?}");
        assert!(lines.iter().any(|l| l.starts_with("could not read") && l.contains("broken.wav")), "{lines:?}");
        assert!(lines.iter().all(|l| !l.to_lowercase().contains("python")), "{lines:?}");

        // the reader the browser and the song commands use
        let index = music_library::Library::index_path(&s.tools);
        let lib = music_library::Library::load(&index).unwrap();
        let bass = lib.get("my_samples/bass_long_c2").expect("the file's id");
        assert_eq!(bass.key.as_deref(), Some("C"));
        assert!(lib.get("my_samples/sub/lead_120_bpm_am").is_some());

        // nothing changed: nothing is measured again
        let again = run(&s, &|_| {}).unwrap();
        assert_eq!(again.stats.measured, 0, "as in the Python build, a broken file is tried again only after it changes");
        assert_eq!(again.stats.reused, 3);
        assert_eq!(again.unreadable.len(), 1, "and it is still reported");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn unreadable_files_are_counted_in_plain_words() {
        assert_eq!(unreadable_text(0), None);
        assert_eq!(unreadable_text(1).unwrap(), "1 file could not be read.");
        assert_eq!(unreadable_text(4).unwrap(), "4 files could not be read.");
    }
}
