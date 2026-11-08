//! The editor engine with the live player (playback = "rust"): a song that doesn't read when it
//! opens starts playing live once a version of it reads.
//!
//! Run: cargo test -p music-editor-core --test live_open

mod common;
use common::live::*;
use editor_core::engine::Engine;
use editor_core::settings::Settings;
use std::time::{Duration, Instant};

#[test]
fn a_song_that_did_not_read_at_open_plays_once_it_reads() {
    let dir = folder("open_bad");
    let settings_path = dir.join("settings.toml");
    let posix = |p: &std::path::Path| p.to_string_lossy().replace('\\', "/");
    let text = format!(
        "tools = \"{}\"\nprojects = \"{}\"\nsong_folders = [\"{}\"]\nreports = \"{}\"\nplayback = \"rust\"\n",
        posix(&tools(&dir)),
        posix(&dir.join("projects")),
        posix(&dir),
        posix(&dir.join("reports"))
    );
    std::fs::write(&settings_path, &text).unwrap();
    // the engine reads the model settings from MUSIC_SETTINGS: never the user's own file
    unsafe { std::env::set_var("MUSIC_SETTINGS", &settings_path) };
    let settings = Settings::from_text(Some(&text), &settings_path, &repo().canonicalize().unwrap()).unwrap();
    let (engine, _port) = Engine::start(settings, None).unwrap();
    let player = engine.player_live.clone().expect("playback = rust starts the live player");

    let song = dir.join("live.song.toml");
    let good = song_text(7, "", 0.0);
    // the song model refuses an unknown key; the editor's own reader lets it by
    std::fs::write(&song, good.replace("bars = 8\n", "bars = 8\nnot_a_key = 1\n")).unwrap();
    engine.open(&song);
    let t0 = Instant::now();
    while !engine.view().error.starts_with("live: ") {
        assert!(t0.elapsed() < Duration::from_secs(30), "the bad song gave no error: {:?}", engine.view().error);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(player.node_ids().is_empty(), "nothing plays while the song doesn't read");

    // the file is fixed: the live player opens it and maps its tracks
    std::thread::sleep(Duration::from_millis(1100)); // a newer modified time than the bad file
    std::fs::write(&song, &good).unwrap();
    let t0 = Instant::now();
    while !player.node_ids().contains_key("kick") {
        assert!(t0.elapsed() < Duration::from_secs(60), "the fixed song never reached the live player: {:?}", engine.view().error);
        std::thread::sleep(Duration::from_millis(20));
    }
    engine.close();
    let _ = std::fs::remove_dir_all(&dir);
}
