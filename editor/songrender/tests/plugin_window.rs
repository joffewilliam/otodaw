//! A plugin's own window, with the plugin host's built-in test sine (no installed plugins needed;
//! build `music-plughost` first: `cargo build -p music-plughost`). Covers the window parts of
//! src/plugins.rs: the live device of each plugin key (`live`, a new launch number when it is
//! launched again, gone once the engine frees it), the editor call's error for a plugin with no
//! editor, and what was changed in the plugin's window going into the song as one `fx ... set`
//! command (`editor_start`, `editor_changes`): the changed values and the new state file.
//!
//! The test sine has no editor, so its values are changed from the control side, the way the
//! host passes on a knob turned in a plugin's editor.
//!
//! Run: cargo test -p music-songrender --test plugin_window

#![cfg(windows)]

use music_model::commands::{tokenize, Env, Session};
use music_model::seams::Backends;
use music_model::settings::{Settings, MCP_PORT};
use music_model::song::Song;
use plughost::{Format, Kind};
use songrender::plugins::{add_plugins, catalog, editor_changes, editor_start, live, scan_cache_path};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Mutex, Once};

/// The live device list and the registry are process-wide; these tests run one at a time.
static SERIAL: Mutex<()> = Mutex::new(());

fn sine() -> plugdev::PluginEntry {
    plugdev::PluginEntry {
        id: "vst3:internal:sine".into(),
        name: "Test sine".into(),
        vendor: "music-plughost".into(),
        version: "1".into(),
        kind: Kind::Instrument,
        category: String::new(),
        format: Format::Internal,
        path: "internal:sine".into(),
        class_id: "internal.sine".into(),
        inputs: 0,
        outputs: 2,
        aux_input: false,
    }
}

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("music-plugwin-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn setup() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // the parameter lists are cached under LOCALAPPDATA: a scratch one, the plugin list read
        // where it is
        let scan = scan_cache_path();
        std::env::set_var("MUSIC_PLUGIN_SCAN", scan);
        std::env::set_var("LOCALAPPDATA", scratch("cache"));
        music_model::seams::set_plugins(catalog);
        add_plugins(vec![sine()]).unwrap();
    });
}

const SONG: &str = r#"[song]
name = "w"
bpm = 120.0
key = "C minor"
bars = 4

[plugins.s1]
name = "Test sine"
id = "vst3:internal:sine"
format = "vst3"
params = [
  { id = 1, name = "Pitch", value = 0.0 },
]

[[tracks]]
name = "keys"
instrument = "s1"
"#;

fn song_file(name: &str) -> PathBuf {
    let d = scratch(name);
    let p = d.join("w.song.toml");
    std::fs::write(&p, SONG).unwrap();
    p
}

/// The live device of the song's plugin `s1`, as the live player launches it.
fn launch(song: &Song) -> Box<dyn engine::Device> {
    let p = &song.plugins["s1"];
    let (dev, ids, _) = songrender::plugins::device(song, "keys", p, engine::DeviceKind::Instrument, false);
    assert_eq!(ids, vec![0, 1, 2], "the test sine launched: {:?}", songrender::plugins::take_notes());
    dev
}

/// Run a command line on the song file, as the app's `edit` does.
fn run(path: &Path, line: &str) -> Vec<String> {
    let dir = path.parent().unwrap().to_path_buf();
    let st = Settings {
        tools: dir.join("tools"),
        projects: dir.join("projects"),
        sample_folders: vec![],
        plugin_folders: vec![],
        song_folders: vec![dir.clone()],
        reports: dir.join("reports"),
        mcp_port: MCP_PORT,
        file: None,
        code: dir.clone(),
    };
    let mut s = Session::new(path, Some("user"), Rc::new(Env::new(st)), Rc::new(RefCell::new(Backends::none()))).unwrap();
    s.run(&tokenize(line).unwrap()).unwrap_or_else(|e| panic!("'{line}' failed: {e}"))
}

#[test]
fn the_live_device_is_found_by_key_and_follows_a_new_launch() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    setup();
    let song = Song::loads(SONG, None).unwrap();
    let dev = launch(&song);
    let (_, first) = live("s1").expect("the live device is kept by its key");
    assert!(live("nope").is_none());
    let dev2 = launch(&song);
    let (_, second) = live("s1").unwrap();
    assert!(second > first, "a new launch has a new number");
    drop(dev);
    assert_eq!(live("s1").unwrap().1, second, "the old device going leaves the new one");
    drop(dev2);
    assert!(live("s1").is_none(), "a device the engine freed is not offered");
}

#[test]
fn a_plugin_with_no_editor_says_so_and_stays_usable() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    setup();
    let song = Song::loads(SONG, None).unwrap();
    let _dev = launch(&song);
    let (h, _) = live("s1").unwrap();
    let h = h.lock().unwrap();
    let e = h.open_editor(0).expect_err("the test sine has no editor");
    assert!(e.to_string().contains("no editor"), "{e}");
    h.close_editor().unwrap();
    assert!(h.is_alive());
    assert!(h.remote().values().unwrap().len() == 3);
}

#[test]
fn changes_in_the_plugin_window_go_into_the_song_as_one_command() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    setup();
    let path = song_file("changes");
    let song = Song::load(&path).unwrap();
    let _dev = launch(&song);
    let (h, _) = live("s1").unwrap();
    let h = h.lock().unwrap();
    let start = editor_start(&h);
    // nothing changed: no command
    assert_eq!(editor_changes(&song, Some(&path), "s1", &h, &start).unwrap(), None);
    // the gain knob turned in the plugin's window (normalized 0.8 = plain 0.8), the read-only
    // meter left out
    h.remote().set_param(0, 0.8).unwrap();
    let line = editor_changes(&song, Some(&path), "s1", &h, &start).unwrap().expect("a change");
    let state = h.save_state().unwrap();
    let file = music_model::song::state_file_name("s1", &state);
    assert_eq!(line, format!("fx keys set instrument state={file} 0=0.8"));
    assert_eq!(std::fs::read(music_model::song::plugins_dir(&path).join(&file)).unwrap(), state, "the state file is beside the song");
    // one command: one undo step
    run(&path, &line);
    let after = Song::load(&path).unwrap();
    let p = &after.plugins["s1"];
    assert_eq!(p.state, file);
    assert_eq!(p.param(0).map(|q| q.value.v), Some(0.8));
    assert_eq!(p.param(0).map(|q| q.name.as_str()), Some("Gain"));
    assert_eq!(p.param(1).map(|q| q.value.v), Some(0.0), "the song's other values stay");
    run(&path, "undo");
    let back = Song::load(&path).unwrap();
    assert_eq!(back.plugins["s1"].state, "");
    assert!(back.plugins["s1"].param(0).is_none());
}

#[test]
fn a_changed_value_is_written_as_its_plain_value() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    setup();
    let path = song_file("plain");
    let song = Song::load(&path).unwrap();
    let _dev = launch(&song);
    let (h, _) = live("s1").unwrap();
    let h = h.lock().unwrap();
    let start = editor_start(&h);
    // pitch is -12..12 semitones: normalized 0.75 is +6
    h.remote().set_param(1, 0.75).unwrap();
    let line = editor_changes(&song, Some(&path), "s1", &h, &start).unwrap().unwrap();
    assert!(line.ends_with(" 1=6"), "{line}");
    // without a song path the state can't be written; the values still go
    let line = editor_changes(&song, None, "s1", &h, &start).unwrap().unwrap();
    assert_eq!(line, "fx keys set instrument 1=6");
}
