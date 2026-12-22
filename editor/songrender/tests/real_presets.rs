//! Preset browsing with the installed Surge XT (opt-in): the plugin's presets are listed, one is
//! loaded with a single `fx ... preset=` command, the song stores its state in a state file beside
//! it, the loaded plugin differs from a fresh one, and undo takes it back. Nothing is played.
//!
//! Build the host first (`cargo build -p music-plughost`), then:
//! `cargo test -p music-songrender --test real_presets -- --ignored`
//!
//! The plugin list, settings and caches are in a scratch folder; the user's files are not read or
//! written.
#![cfg(windows)]

#[path = "../../test_support/tools.rs"]
mod tools;
use music_model::commands::{tokenize, Env, Session};
use music_model::seams::Backends;
use music_model::settings::{Settings, MCP_PORT};
use music_model::song::{plugins_dir, Song};
use plughost::{Deadline, Format, HostOptions, Plugin, PluginRef, ProcessSetup, Status, Transport};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

fn run(path: &Path, line: &str) -> Result<Vec<String>, String> {
    let dir = path.parent().unwrap().to_path_buf();
    let st = Settings {
        tools: dir.join("tools"),
        projects: dir.join("projects"),
        sample_folders: vec![],
        instrument_folders: vec![],
        plugin_folders: vec![],
        song_folders: vec![dir.clone()],
        reports: dir.join("reports"),
        mcp_port: MCP_PORT,
        file: None,
        code: dir.clone(),
    };
    let mut s = Session::new(path, Some("user"), Rc::new(Env::new(st)), Rc::new(RefCell::new(Backends::none()))).map_err(|e| format!("{e:?}"))?;
    s.run(&tokenize(line).map_err(|e| format!("{e:?}"))?).map_err(|e| format!("{e:?}"))
}

fn launch(vst: &str, host: &Path) -> Plugin {
    let mut p = Plugin::launch(HostOptions { exe: host.to_path_buf(), ..Default::default() }, PluginRef::vst3(vst)).unwrap();
    p.prepare(ProcessSetup { sample_rate: 48000.0, max_block: 256, offline: true, sidechain: false, multi_out: false }).unwrap();
    p
}

/// A few silent blocks: Surge applies a loaded patch in its next process calls.
fn run_blocks(p: &mut Plugin) {
    let (_, oc) = p.channels().unwrap();
    let mut bufs = vec![vec![0f32; 256]; oc as usize];
    for _ in 0..20 {
        let mut s: Vec<&mut [f32]> = bufs.iter_mut().map(|b| &mut b[..]).collect();
        assert_eq!(p.process(&[], &mut s, &[], &Transport::default(), Deadline::Offline), Status::Ok);
    }
}

fn values(p: &mut Plugin) -> Vec<(u32, f64)> {
    let ids: Vec<u32> = p.params().unwrap().into_iter().map(|q| q.id).collect();
    ids.into_iter().map(|id| (id, p.get_param(id).unwrap().0)).collect()
}

#[test]
#[ignore = "requires installed Surge XT and music-plughost (cargo build -p music-plughost)"]
fn surge_presets_are_listed_loaded_stored_and_undone() {
    let vst = std::env::var("SURGE_VST3").unwrap_or_else(|_| tools::tools_dir().join(r"surge-xt\Surge Synth Team\Surge XT.vst3").to_string_lossy().into_owned());
    let tools = tools::tools_dir().to_string_lossy().into_owned();
    let host = songrender::plugins::host_exe();
    assert!(host.is_file(), "build the host first: cargo build -p music-plughost ({})", host.display());
    let dir: PathBuf = std::env::temp_dir().join(format!("music-surge-presets-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let project = dir.join("proof");
    std::fs::create_dir_all(&project).unwrap();
    // scratch settings, caches and plugin list; the factory patches are found under `tools`
    let settings = dir.join("settings.toml");
    std::fs::write(&settings, format!("tools = \"{}\"\n", tools.replace('\\', "/"))).unwrap();
    std::env::set_var("MUSIC_SETTINGS", &settings);
    std::env::set_var("LOCALAPPDATA", dir.join("local"));
    let scan_file = dir.join("scan.json");
    std::env::set_var("MUSIC_PLUGIN_SCAN", &scan_file);
    let opts = plughost::scan::ScanOptions { exe: host.clone(), ..Default::default() };
    let scan = plughost::scan::scan_one(&vst, Format::Vst3, 0, 0, &opts);
    assert_eq!(scan.status, plughost::scan::ScanStatus::Ok, "scan: {:?}", scan.error);
    let entry = plugdev::PluginRegistry::from_scan(&[scan.clone()]).entries.into_iter().find(|e| e.name == "Surge XT").expect("Surge XT class");
    let mut cache = plughost::scan::ScanCache::load(&scan_file);
    cache.entries.push(scan);
    cache.save(&scan_file).unwrap();
    music_model::seams::set_plugins(songrender::plugins::catalog);

    // listed
    let mut plugins = music_model::seams::make_plugins();
    let names = plugins.presets(&entry.id).unwrap();
    println!("{} presets, first {:?}", names.len(), &names[..names.len().min(3)]);
    assert!(names.len() > 100, "Surge XT lists its factory patches");
    let name = names.iter().find(|n| n.contains(' ')).unwrap_or(&names[0]).clone();

    // a song with Surge XT on a track
    let song_path = project.join("proof.song.toml");
    let song = format!(
        "[song]\nname = \"proof\"\nbpm = 120.0\nkey = \"C minor\"\nbars = 1\n\n[plugins.s1]\nname = \"Surge XT\"\nid = \"{}\"\nformat = \"vst3\"\n\n[[tracks]]\nname = \"lead\"\ninstrument = \"s1\"\n",
        entry.id
    );
    std::fs::write(&song_path, song).unwrap();
    assert_eq!(Song::load(&song_path).unwrap().plugins["s1"].state, "");

    // one command loads it; the state is stored beside the song
    let line = format!("fx lead set instrument {}", if name.contains(' ') { format!("\"preset={name}\"") } else { format!("preset={name}") });
    let out = run(&song_path, &line).unwrap_or_else(|e| panic!("'{line}' failed: {e}"));
    println!("{out:?}");
    let stored = Song::load(&song_path).unwrap();
    let file = stored.plugins["s1"].state.clone();
    assert!(file.ends_with(".state"), "state file {file:?}");
    let bytes = std::fs::read(plugins_dir(&song_path).join(&file)).unwrap();
    assert_eq!(bytes, plugins.preset_state(&entry.id, &name).unwrap(), "the song holds the preset's state");

    // the loaded plugin differs from a fresh one
    let mut fresh = launch(&vst, &host);
    let before = values(&mut fresh);
    let fresh_state = fresh.save_state().unwrap();
    let mut loaded = launch(&vst, &host);
    loaded.load_state(&bytes).unwrap();
    run_blocks(&mut loaded);
    std::thread::sleep(std::time::Duration::from_millis(500));
    let after = values(&mut loaded);
    let changed = before.iter().zip(&after).filter(|(a, b)| (a.1 - b.1).abs() > 1e-6).count();
    println!("{changed} of {} values differ from a fresh Surge XT", before.len());
    assert!(changed > 0, "the preset changed the plugin's values");
    assert_ne!(loaded.save_state().unwrap(), fresh_state, "the preset changed the plugin's state");

    // one command, one undo step
    run(&song_path, "undo").unwrap();
    assert_eq!(Song::load(&song_path).unwrap().plugins["s1"].state, "");
    run(&song_path, "redo").unwrap();
    assert_eq!(Song::load(&song_path).unwrap().plugins["s1"].state, file);

    // a name the plugin does not have is refused and the song stays
    let e = run(&song_path, "fx lead set instrument preset=No-such-preset-zzz").unwrap_err();
    assert!(e.contains("no preset"), "{e}");
    assert_eq!(Song::load(&song_path).unwrap().plugins["s1"].state, file);
    let _ = std::fs::remove_dir_all(&dir);
}
