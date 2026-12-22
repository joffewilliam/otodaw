//! Opt-in installed-plugin proof; no GUI or Python is used.
#![cfg(windows)]
#[path = "../../test_support/tools.rs"]
mod tools;
use plughost::{Format, HostOptions, Plugin, PluginRef, ProcessSetup};
use std::path::PathBuf;

#[test]
#[ignore = "requires installed Surge XT and MUSIC_PLUGHOST_EXE"]
fn surge_song_scan_state_and_cli_export() {
    let host = PathBuf::from(std::env::var_os("MUSIC_PLUGHOST_EXE").expect("MUSIC_PLUGHOST_EXE"));
    let vst = std::env::var("SURGE_VST3").unwrap_or_else(|_| tools::tools_dir().join(r"surge-xt\Surge Synth Team\Surge XT.vst3").to_string_lossy().into_owned());
    let dir = std::env::temp_dir().join(format!("music-surge-proof-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("proof")).unwrap();
    let project = dir.join("proof");
    let opts = plughost::scan::ScanOptions { exe: host.clone(), ..Default::default() };
    let scan = plughost::scan::scan_one(&vst, Format::Vst3, 0, 0, &opts);
    assert_eq!(scan.status, plughost::scan::ScanStatus::Ok, "scan: {:?}", scan.error);
    let entry = plugdev::PluginRegistry::from_scan(&[scan.clone()]).entries.into_iter().find(|e| e.name == "Surge XT").expect("Surge XT class");
    let cache_file = dir.join("scan.json");
    let mut cache = plughost::scan::ScanCache::load(&cache_file);
    cache.entries.push(scan);
    cache.save(&cache_file).unwrap();
    let mut plugin = Plugin::launch(HostOptions { exe: host.clone(), ..Default::default() }, PluginRef::vst3(&vst)).unwrap();
    plugin.prepare(ProcessSetup { sample_rate: 48000.0, max_block: 256, offline: true, sidechain: false, multi_out: false }).unwrap();
    let octave = plugin.params().unwrap().into_iter().find(|p| p.name == "A Osc 1 Octave").unwrap().id;
    plugin.set_param(octave, 2.0 / 6.0).unwrap();
    let state = plugin.save_state().unwrap();
    assert!(!state.is_empty());
    drop(plugin);
    let song_path = project.join("proof.song.toml");
    let state_name = music_model::song::write_state(&song_path, "s1", &state).unwrap();
    let song = format!("[song]\nname = \"proof\"\nbpm = 120.0\nkey = \"C minor\"\nbars = 1\n\n[plugins.s1]\nname = \"Surge XT\"\nid = \"{}\"\nformat = \"vst3\"\nstate = \"{}\"\n\n[[tracks]]\nname = \"lead\"\ninstrument = \"s1\"\n\n[[clips]]\ntrack = \"lead\"\nbars = [1, 1]\nsample = \"\"\nnotes = \"1 . 3 . | 5 . . .\"\n", entry.id, state_name);
    std::fs::write(&song_path, song).unwrap();
    let settings = dir.join("settings.toml");
    std::fs::write(&settings, "").unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_daw-rs-rust"))
        .arg(&song_path).arg("render").arg("all")
        .env("MUSIC_SETTINGS", &settings).env("MUSIC_PLUGIN_SCAN", &cache_file).env("MUSIC_PLUGHOST_EXE", &host)
        .env("PATH", "").output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    println!("fixture: {}\nstdout: {}\nstderr: {}", song_path.display(), stdout, stderr);
    assert!(output.status.success(), "CLI failed");
    assert!(!stdout.contains("plays silence") && !stdout.contains("crashed") && !stdout.contains("missed"), "plugin diagnostic: {stdout}");
    let wav = std::fs::read_dir(project.join("renders")).unwrap().map(|e| e.unwrap().path()).find(|p| p.extension().is_some_and(|e| e == "wav")).expect("exported wav");
    let mut reader = hound::WavReader::open(&wav).unwrap();
    let peak = reader.samples::<i32>().map(|s| s.unwrap().unsigned_abs()).max().unwrap_or(0);
    println!("export: {} peak={peak}", wav.display());
    assert!(peak > 1000, "silent export");
}
