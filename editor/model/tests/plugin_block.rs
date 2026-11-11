//! A blocked plugin (Settings > Plugins) in the agent's commands: `plugins` doesn't list it, and
//! adding it to a song is refused with the reason instead of "not installed". The installed
//! plugins come from `Fake`, which has one plugin the user blocked.

use music_model::commands::{tokenize, Env, Session};
use music_model::seams::*;
use music_model::settings::{self, Settings};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

struct Fake;

fn d(id: &str, name: &str) -> PluginDesc {
    PluginDesc { id: id.into(), name: name.into(), vendor: "Fake Audio".into(), version: "1".into(), format: "vst3".into(), kind: "effect".into(), category: "Fx|Reverb".into() }
}

impl Plugins for Fake {
    fn list(&mut self) -> SR<Vec<PluginDesc>> {
        Ok(vec![d("vst3:AAAA0000", "Open Verb")])
    }
    fn blocked(&mut self) -> SR<Vec<PluginDesc>> {
        Ok(vec![d("vst3:BBBB0000", "Shut Verb")])
    }
    fn params(&mut self, _: &str) -> SR<Vec<PluginParamDesc>> {
        Ok(vec![])
    }
    fn presets(&mut self, _: &str) -> SR<Vec<String>> {
        Ok(vec![])
    }
    fn preset_state(&mut self, _: &str, preset: &str) -> SR<Vec<u8>> {
        Err(SeamError::User(format!("no preset '{preset}'")))
    }
}

fn fake() -> Box<dyn Plugins> {
    Box::new(Fake)
}

fn session(name: &str) -> (PathBuf, Session) {
    set_plugins(fake);
    let dir = std::env::temp_dir().join(format!("daw_rs_block_{}_{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let code = std::fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap();
    let st = Settings {
        tools: dir.join("tools"),
        projects: dir.join("projects"),
        sample_folders: vec![],
        instrument_folders: vec![],
        plugin_folders: vec![],
        song_folders: vec![dir.clone()],
        reports: dir.join("reports"),
        mcp_port: settings::MCP_PORT,
        file: None,
        code,
    };
    let mut env = Env::new(st);
    env.cache = dir.join("cache");
    let s = Session::new(&dir.join("t.song.toml"), Some("agent:claude"), Rc::new(env), Rc::new(RefCell::new(Backends::none()))).unwrap();
    (dir, s)
}

fn run(s: &mut Session, line: &str) -> Result<Vec<String>, String> {
    s.run(&tokenize(line).unwrap())
}

#[test]
fn the_plugins_command_leaves_out_a_blocked_plugin() {
    let (dir, mut s) = session("list");
    let out = run(&mut s, "plugins").unwrap();
    assert_eq!(out[0], "1 plugin: name version | vendor | format kind | id", "{out:?}");
    let all = out.join("\n");
    assert!(all.contains("Open Verb") && !all.contains("Shut Verb") && !all.contains("BBBB0000"), "{all}");
    let found = run(&mut s, "plugins \"Shut Verb\"").unwrap().join("\n");
    assert!(!found.contains("BBBB0000"), "a blocked plugin cannot be looked up: {found}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_blocked_plugin_cannot_be_added_to_a_song() {
    let (dir, mut s) = session("add");
    run(&mut s, "new key=\"C minor\" bpm=120 bars=4").unwrap();
    run(&mut s, "track add lead").unwrap();
    for what in ["\"Shut Verb\"", "vst3:BBBB0000"] {
        let before = std::fs::read_to_string(dir.join("t.song.toml")).unwrap();
        let err = run(&mut s, &format!("fx lead add plugin {what}")).unwrap_err();
        assert!(err.contains("is blocked") && err.contains("Settings > Plugins"), "{err}");
        assert_eq!(std::fs::read_to_string(dir.join("t.song.toml")).unwrap(), before, "a refused command leaves the song alone");
    }
    run(&mut s, "fx lead add plugin \"Open Verb\"").unwrap();
    let _ = std::fs::remove_dir_all(dir);
}
