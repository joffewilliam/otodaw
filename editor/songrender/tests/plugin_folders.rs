//! The plugin folder list in the settings file is what the scanner searches: the folders come out
//! of `plugin_folders`, a plugin file in one is found (here a file that isn't a plugin, listed as
//! failed with its reason), and a folder that isn't in the list is not searched. The standard
//! folders are left out so the test never loads a plugin installed on the machine.

#![cfg(windows)]

use plugdev::registry::{settings_folders, PluginRegistry};
use plughost::scan::{scan, ScanOptions, ScanStatus};
use std::time::Duration;

#[test]
fn a_folder_in_the_list_is_scanned_and_one_outside_it_is_not() {
    let dir = std::env::temp_dir().join(format!("plugin_folders_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let listed = dir.join("listed");
    let other = dir.join("other");
    std::fs::create_dir_all(&listed).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(listed.join("Fake Listed.vst3"), b"not a plugin").unwrap();
    std::fs::write(other.join("Fake Other.vst3"), b"not a plugin").unwrap();
    // the settings file as the page saves it
    let file = dir.join("settings.toml");
    std::fs::write(&file, format!("plugin_folders = [\"{}\"]\n", listed.display().to_string().replace('\\', "/"))).unwrap();

    let st = music_model::settings::load(Some(&file)).unwrap();
    assert_eq!(st.plugin_folders, vec![listed.clone()]);
    let folders = settings_folders(&st.plugin_folders, &st.tools);
    let opts = ScanOptions { exe: songrender::edits::surge::host_exe(), timeout: Duration::from_secs(30), parallel: 2, retry_failed: false };
    let report = scan(&dir.join("scan.json"), &folders, &[], &opts).unwrap();
    let reg = PluginRegistry::from_scan(&report.entries);

    assert_eq!(reg.failed.len(), 1, "{:?}", reg.failed);
    let f = &reg.failed[0];
    assert!(f.path.ends_with("Fake Listed.vst3"), "{f:?}");
    assert_ne!(f.status, ScanStatus::Ok);
    assert!(f.error.as_deref().is_some_and(|e| !e.is_empty()), "the failure has a reason: {f:?}");
    assert!(reg.failed.iter().all(|f| !f.path.contains("Fake Other")), "a folder outside the list is not scanned");
    let _ = std::fs::remove_dir_all(&dir);
}
