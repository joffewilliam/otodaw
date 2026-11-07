//! Rust command backends work with generated audio and no Python installation.
mod common;
use common::live::{folder, repo, song_text};
use editor_core::session::Audio;
use editor_core::settings::Settings;
use music_model::song::Song;
use std::fs;

#[test]
fn rust_backends_render_and_report_missing_index_without_python() {
    let dir = folder("rust_backends");
    let path = dir.join("live.song.toml");
    let text = song_text(7, "", 0.0);
    fs::write(&path, &text).unwrap();
    let song = Song::loads(&text, Some(&path)).unwrap();
    let mut settings = Settings::from_text(None, &dir.join("settings.toml"), &repo()).unwrap();
    settings.tools = dir.join("no-python-tools");
    settings.reports = dir.join("reports");
    settings.projects = dir.join("projects");
    let mut audio = Audio::rust(&settings)();
    let out = dir.join("render.wav");
    let report = audio.backends.render.render(&song, 1, 1, &out, false, false).unwrap();
    assert!(report.audio_s > 1.9 && out.metadata().unwrap().len() > 1000);
    assert!(audio.backends.render.sounding(&song, 1, 1, -60.0).unwrap().get("kick").unwrap()[0]);
    assert!(!audio.backends.render.measure(&song, 1, 1).unwrap().is_empty());
    let session_settings = editor_core::session::model_settings(&settings, &dir.join("settings.toml"));
    let sessions = editor_core::session::Sessions::start(session_settings, Audio::rust(&settings), None).unwrap();
    let (lines, ok) = sessions.batch(&path, "user", "measure 1\nrender 1 nomp3").wait();
    assert!(ok, "{lines:?}");
    drop(sessions);
    let err = audio.backends.library.ids().unwrap_err();
    assert!(format!("{err:?}").contains("index"));
    fs::remove_dir_all(dir).unwrap();
}
