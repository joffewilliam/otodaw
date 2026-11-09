//! The plugin block list (Settings > Plugins) in song renders and in the plugin catalog. A blocked
//! plugin is not listed, is named by `blocked()`, and a song that uses it plays silence on that
//! track with a note that says so. One test, in its own process, because it sets environment
//! variables. Needs `cargo build -p music-plughost` for the test plugins.

#![cfg(windows)]

use music_model::song::Song;
use plughost::scan::{ScanCache, ScanEntry, ScanStatus, ScannedClass, CACHE_VERSION};
use plughost::{Format, Kind};
use songrender::plugins::{add_plugins, catalog, reload_registry, take_notes};
use songrender::samples::{Built, SampleSource};
use songrender::{render_song, RenderConfig, RenderRequest};
use std::path::{Path, PathBuf};
use std::sync::Arc;

struct NoSamples;

impl SampleSource for NoSamples {
    fn get(&mut self, _: &Song, name: &str) -> Result<Arc<Built>, String> {
        Err(format!("no sample {name} in this test"))
    }
    fn root(&mut self, _: &Song, _: &str) -> Result<Option<f64>, String> {
        Ok(None)
    }
}

fn internal(name: &str, kind: Kind) -> plugdev::PluginEntry {
    plugdev::PluginEntry {
        id: format!("vst3:internal:{name}"),
        name: format!("Test {name}"),
        vendor: "music-plughost".into(),
        version: "1".into(),
        kind,
        category: String::new(),
        format: Format::Internal,
        path: format!("internal:{name}"),
        class_id: format!("internal.{name}"),
        inputs: if kind == Kind::Instrument { 0 } else { 2 },
        outputs: 2,
        aux_input: false,
    }
}

fn song_text() -> String {
    let mut s = "[song]\nname = \"t\"\nbpm = 120.0\nkey = \"C minor\"\nbars = 4\n\n".to_string();
    s += "[plugins.s1]\nname = \"Test sine\"\nid = \"vst3:internal:sine\"\nformat = \"vst3\"\n\n";
    s += "[[tracks]]\nname = \"lead\"\ninstrument = \"s1\"\n\n";
    s += "[[clips]]\ntrack = \"lead\"\nbars = [1, 4]\nsample = \"\"\nnotes = \"1 . 3 . | 5 . . . | 1' . 5 . | 3 . 1 .\"\n\n";
    s
}

fn rms(x: &[f32]) -> f64 {
    (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len().max(1) as f64).sqrt()
}

fn lead_rms() -> f64 {
    let song = Song::loads(&song_text(), None).unwrap();
    let cfg = RenderConfig::new(Path::new("."));
    let r = render_song(&song, &mut NoSamples, &cfg, &RenderRequest { first: 1, last: 4, stems: true, master: false }).unwrap();
    rms(&r.stems["lead"][0])
}

fn ids(v: &[music_model::seams::PluginDesc]) -> Vec<String> {
    v.iter().map(|d| d.id.clone()).collect()
}

#[test]
fn a_blocked_plugin_is_hidden_and_not_loaded() {
    let dir: PathBuf = std::env::temp_dir().join(format!("plugin_block_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let settings = dir.join("settings.toml");
    let scan = dir.join("plugin-scan.json");
    std::env::set_var("MUSIC_SETTINGS", &settings);
    std::env::set_var("MUSIC_PLUGIN_SCAN", &scan);
    // a scan cache with one installed plugin, so no scan of the machine runs
    let class = ScannedClass {
        class_id: "ABCDEF".into(),
        name: "Scanned".into(),
        vendor: "v".into(),
        version: "1".into(),
        kind: Kind::Effect,
        category: String::new(),
        inputs: vec![],
        outputs: vec![],
        sdk_version: String::new(),
        error: None,
    };
    let entry = ScanEntry { path: "C:/none/Scanned.vst3".into(), format: Format::Vst3, modified: 1, size: 1, status: ScanStatus::Ok, error: None, classes: vec![class], scan_ms: 1 };
    ScanCache { version: CACHE_VERSION, entries: vec![entry] }.save(&scan).unwrap();
    reload_registry();
    add_plugins(vec![internal("sine", Kind::Instrument)]).unwrap();
    let _ = take_notes();

    // nothing blocked: the plugin is listed and plays
    let mut cat = catalog();
    assert!(ids(&cat.list().unwrap()).contains(&"vst3:internal:sine".to_string()));
    assert!(cat.blocked().unwrap().is_empty());
    let open = lead_rms();
    assert!(open > 0.05, "the unblocked plugin plays: rms {open}");
    assert!(take_notes().is_empty());

    // blocked: gone from the list, named by blocked(), and the track says so and plays silence
    std::fs::write(&settings, "blocked_plugins = [\"vst3:internal:sine\"]\n").unwrap();
    assert!(!ids(&cat.list().unwrap()).contains(&"vst3:internal:sine".to_string()));
    assert_eq!(ids(&cat.blocked().unwrap()), vec!["vst3:internal:sine".to_string()]);
    let shut = lead_rms();
    assert_eq!(shut, 0.0, "the blocked plugin's track is silent");
    let notes = take_notes();
    assert!(notes.iter().any(|n| n.contains("Test sine") && n.contains("is blocked") && n.contains("plays silence")), "{notes:?}");
    let err = cat.params("vst3:internal:sine").unwrap_err();
    assert!(format!("{err:?}").contains("blocked"), "{err:?}");

    // unblocked again: the sound comes back, with no restart
    std::fs::write(&settings, "blocked_plugins = []\n").unwrap();
    assert!(ids(&cat.list().unwrap()).contains(&"vst3:internal:sine".to_string()));
    assert!(lead_rms() > 0.05);
    assert!(take_notes().is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}
