//! A render made for the checks (`render <bars> nomp3 stems check`, what `levels` and the check
//! after a batch send) keeps the stems' figures and no stem WAVs, and `levels` reads the same text
//! from it as from a render with stem WAVs. `render <bars> stems` still writes the WAVs.
mod common;
use common::live::{folder, repo, song_text};
use editor_core::mcp::levels;
use editor_core::session::{Audio, Sessions};
use editor_core::settings::Settings;
use std::fs;
use std::path::Path;

fn names(p: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(p).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
    v.sort();
    v
}

fn bytes(p: &Path) -> u64 {
    fs::read_dir(p).unwrap().flatten().map(|e| if e.path().is_dir() { bytes(&e.path()) } else { e.metadata().unwrap().len() }).sum()
}

#[test]
fn a_check_render_leaves_no_stem_wavs_and_levels_reads_the_same() {
    let dir = folder("check_render");
    let path = dir.join("live.song.toml");
    fs::write(&path, song_text(7, "", 0.0)).unwrap();
    let mut settings = Settings::from_text(None, &dir.join("settings.toml"), &repo()).unwrap();
    settings.tools = dir.join("no-python-tools");
    settings.reports = dir.join("reports");
    settings.projects = dir.join("projects");
    let sessions = Sessions::start(editor_core::session::model_settings(&settings, &dir.join("settings.toml")), Audio::rust(&settings), None).unwrap();
    let measured = editor_core::project::Layout::of(&path, &settings).outputs.join(music_model::layout::MEASURED_RENDERS);
    let stems = measured.join("live_all_stems");

    // a render with stems, as the user types it: a WAV per track, group and return
    let (lines, ok) = sessions.batch(&path, "user", "render all nomp3 stems").wait();
    assert!(ok, "{lines:?}");
    assert_eq!(names(&stems), ["drums.wav", "hat.wav", "kick.wav", "lead.wav", "verb.wav"]);
    let with_wavs = (levels::last_render_text(&path, &settings).unwrap(), levels::last_render_problems(&path, &settings).unwrap(), bytes(&measured));
    assert!(with_wavs.0.contains("\nkick: peak ") && with_wavs.0.contains("\nverb: peak "), "{}", with_wavs.0);

    // the same bars rendered for the checks: the figures only, and the same text
    let (lines, ok) = sessions.batch(&path, "user", "render all nomp3 stems check").wait();
    assert!(ok, "{lines:?}");
    assert_eq!(names(&measured), ["live_all.wav", "live_all_stems"]);
    assert_eq!(names(&stems), ["figures.bin"]);
    let with_figures = (levels::last_render_text(&path, &settings).unwrap(), levels::last_render_problems(&path, &settings).unwrap(), bytes(&measured));
    assert_eq!(with_wavs.0, with_figures.0);
    assert_eq!(with_wavs.1, with_figures.1);
    println!("render of 8 bars, 5 stems: {} bytes with stem WAVs, {} bytes for the checks", with_wavs.2, with_figures.2);
    assert!(with_figures.2 * 3 < with_wavs.2, "{} against {}", with_figures.2, with_wavs.2);

    // a render of other bars for the checks replaces it, and stems the user asks for are WAVs again
    let (lines, ok) = sessions.batch(&path, "user", "render 1-2 nomp3 stems check").wait();
    assert!(ok, "{lines:?}");
    assert_eq!(names(&measured), ["live_b1-2.wav", "live_b1-2_stems"]);
    let (lines, ok) = sessions.batch(&path, "user", "render 1-2 nomp3 stems").wait();
    assert!(ok, "{lines:?}");
    assert_eq!(names(&measured.join("live_b1-2_stems")), ["drums.wav", "hat.wav", "kick.wav", "lead.wav", "verb.wav"]);
    drop(sessions);
    fs::remove_dir_all(dir).unwrap();
}

/// The sizes of a whole-song render of the 6-track, 64-bar house song (4 tracks and 2 returns)
/// with stem WAVs and for the checks, and that `levels` reads the same from both. Needs the
/// instrument recordings (`MUSIC_INSTRUMENTS` or the repository's instruments/). Prints the sizes:
/// `cargo test -p music-editor-core --test check_render -- --ignored --nocapture`.
#[test]
#[ignore = "renders a 64-bar song with the instrument recordings"]
fn sizes_of_a_whole_song_render() {
    let dir = folder("check_render_sizes");
    let folder = std::env::var("MUSIC_INSTRUMENTS").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../instruments").into());
    assert!(Path::new(&folder).is_dir(), "no instrument folder at {folder}");
    let file = dir.join("settings.toml");
    fs::write(&file, format!("instrument_folders = ['{folder}']\n")).unwrap();
    let mut settings = Settings::load_from(&file, &repo()).unwrap();
    settings.tools = dir.join("no-python-tools");
    settings.reports = dir.join("reports");
    settings.projects = dir.join("projects");
    let path = dir.join("house.song.toml");
    let song = fs::read_to_string(repo().join("editor/core/tests/data/house_6_tracks.song.toml")).unwrap().replacen("name = \"untitled_1\"", "name = \"house\"", 1);
    fs::write(&path, song).unwrap();
    let sessions = Sessions::start(editor_core::session::model_settings(&settings, &file), Audio::rust(&settings), None).unwrap();
    let measured = editor_core::project::Layout::of(&path, &settings).outputs.join(music_model::layout::MEASURED_RENDERS);

    let (lines, ok) = sessions.batch(&path, "user", "render all nomp3 stems").wait();
    assert!(ok, "{lines:?}");
    let with_wavs = (levels::last_render_text(&path, &settings).unwrap(), levels::last_render_problems(&path, &settings).unwrap(), bytes(&measured), names(&measured.join("house_all_stems")).len());
    let (lines, ok) = sessions.batch(&path, "user", "render all nomp3 stems check").wait();
    assert!(ok, "{lines:?}");
    let with_figures = (levels::last_render_text(&path, &settings).unwrap(), levels::last_render_problems(&path, &settings).unwrap(), bytes(&measured));
    println!("whole-song render, {} stems: {:.1} MB with stem WAVs, {:.1} MB for the checks ({:.2} MB of it the stems' figures)", with_wavs.3, with_wavs.2 as f64 / 1_048_576.0, with_figures.2 as f64 / 1_048_576.0, bytes(&measured.join("house_all_stems")) as f64 / 1_048_576.0);
    assert_eq!(names(&measured.join("house_all_stems")), ["figures.bin"]);
    assert_eq!(with_wavs.0, with_figures.0);
    assert_eq!(with_wavs.1, with_figures.1);
    drop(sessions);
    fs::remove_dir_all(dir).unwrap();
}
