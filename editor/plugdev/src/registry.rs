//! The plugin list the model and the UI offer: every plugin class the scanner found, as one
//! entry each, with a stable id. Files that failed, crashed or hung during the scan are listed
//! apart, with the reason.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};

use engine::DeviceKind;
use plughost::scan::{self, ScanEntry, ScanOptions, ScanStatus};
use plughost::{Format, Kind, PluginRef};

/// One plugin the user can add.
#[derive(Clone, Debug, PartialEq)]
pub struct PluginEntry {
    /// Stable id for the song file: `vst3:<class id>` or `clap:<plugin id>`.
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub version: String,
    pub kind: Kind,
    /// VST3 sub-categories (`Instrument|Synth`) or CLAP features (`instrument synthesizer`).
    pub category: String,
    pub format: Format,
    /// The bundle folder or file to load.
    pub path: String,
    pub class_id: String,
    /// Main bus channels in and out.
    pub inputs: u32,
    pub outputs: u32,
    /// Has an aux input (a sidechain for effects; Surge XT's audio input for instruments).
    pub aux_input: bool,
}

impl PluginEntry {
    pub fn plugin_ref(&self) -> PluginRef {
        PluginRef { format: self.format, path: self.path.clone(), class_id: Some(self.class_id.clone()) }
    }

    /// The graph slot it goes in: instruments take the node's instrument slot, everything else
    /// is an insert.
    pub fn device_kind(&self) -> DeviceKind {
        if self.kind == Kind::Instrument {
            DeviceKind::Instrument
        } else {
            DeviceKind::Effect
        }
    }
}

/// A file the scanner couldn't use.
#[derive(Clone, Debug, PartialEq)]
pub struct FailedPlugin {
    pub path: String,
    pub format: Format,
    pub status: ScanStatus,
    pub error: Option<String>,
}

/// The folders beyond the standard ones that hold the app's plugins: the settings' `plugin_folders`
/// (VST3 and CLAP) and the copies setup.py installs inside `tools` (Surge XT, Surge XT Effects and
/// sfizz; tools/music/paths.py looks in the same places).
pub fn settings_folders(plugin_folders: &[PathBuf], tools: &Path) -> Vec<(PathBuf, Format)> {
    let mut v = Vec::new();
    for f in plugin_folders {
        v.push((f.clone(), Format::Vst3));
        v.push((f.clone(), Format::Clap));
    }
    let surge = tools.join("surge-xt").join("Surge Synth Team");
    v.push((surge.clone(), Format::Vst3));
    v.push((surge, Format::Clap));
    v.push((tools.join("sfizz_x").join("commoncf").join("VST3"), Format::Vst3));
    v
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PluginRegistry {
    /// Sorted by name, then vendor, then format (CLAP before VST3).
    pub entries: Vec<PluginEntry>,
    pub failed: Vec<FailedPlugin>,
}

impl PluginRegistry {
    /// Scan the default plugin folders (and `extra` files), reusing `cache_path`.
    pub fn scan(cache_path: &Path, extra: &[(String, Format)], opts: &ScanOptions) -> io::Result<PluginRegistry> {
        let report = scan::scan(cache_path, &scan::default_folders(), extra, opts)?;
        Ok(PluginRegistry::from_scan(&report.entries))
    }

    /// Like `scan`, over the standard folders plus `folders`.
    pub fn scan_with(cache_path: &Path, folders: &[(PathBuf, Format)], opts: &ScanOptions) -> io::Result<PluginRegistry> {
        let mut all = scan::default_folders();
        all.extend(folders.iter().cloned());
        let report = scan::scan(cache_path, &all, &[], opts)?;
        Ok(PluginRegistry::from_scan(&report.entries))
    }

    /// `scan_with`, calling `progress` as the scanner finishes each file. `retry_failed` in `opts`
    /// scans the files that failed before once more.
    pub fn scan_with_progress(
        cache_path: &Path,
        folders: &[(PathBuf, Format)],
        opts: &ScanOptions,
        progress: &(dyn Fn(&scan::ScanProgress) + Sync),
    ) -> io::Result<PluginRegistry> {
        let mut all = scan::default_folders();
        all.extend(folders.iter().cloned());
        let report = scan::scan_with_progress(cache_path, &all, &[], opts, progress)?;
        Ok(PluginRegistry::from_scan(&report.entries))
    }

    /// The entries that are not in `blocked` (plugin ids), and the ones that are. A blocked
    /// plugin is not offered to the user or the agent and is not loaded in a song.
    pub fn split_blocked(&self, blocked: &[String]) -> (PluginRegistry, Vec<PluginEntry>) {
        let (keep, out): (Vec<PluginEntry>, Vec<PluginEntry>) = self.entries.iter().cloned().partition(|e| !blocked.contains(&e.id));
        (PluginRegistry { entries: keep, failed: self.failed.clone() }, out)
    }

    /// From the scanner's entries (a `ScanReport` or a `ScanCache`).
    pub fn from_scan(entries: &[ScanEntry]) -> PluginRegistry {
        let mut out = vec![];
        let mut failed = vec![];
        let mut seen = HashSet::new();
        for e in entries {
            if e.status != ScanStatus::Ok {
                failed.push(FailedPlugin { path: e.path.clone(), format: e.format, status: e.status, error: e.error.clone() });
                continue;
            }
            for c in &e.classes {
                if c.error.is_some() {
                    continue;
                }
                let id = format!("{}:{}", e.format.as_str(), c.class_id);
                // the same plugin installed twice: the first path (scanner order) wins
                if !seen.insert(id.clone()) {
                    continue;
                }
                let (inputs, outputs) = c.channels();
                out.push(PluginEntry {
                    id,
                    name: c.name.clone(),
                    vendor: c.vendor.clone(),
                    version: c.version.clone(),
                    kind: c.kind,
                    category: c.category.clone(),
                    format: e.format,
                    path: e.path.clone(),
                    class_id: c.class_id.clone(),
                    inputs,
                    outputs,
                    aux_input: c.inputs.iter().any(|b| !b.main),
                });
            }
        }
        let rank = |f: Format| match f {
            Format::Clap => 0,
            Format::Vst3 => 1,
            Format::Internal => 2,
        };
        out.sort_by(|a, b| {
            a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.vendor.to_lowercase().cmp(&b.vendor.to_lowercase())).then_with(|| rank(a.format).cmp(&rank(b.format)))
        });
        PluginRegistry { entries: out, failed }
    }

    pub fn find(&self, id: &str) -> Option<&PluginEntry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// Instruments with audio out.
    pub fn instruments(&self) -> impl Iterator<Item = &PluginEntry> {
        self.entries.iter().filter(|e| e.kind == Kind::Instrument && e.outputs > 0)
    }

    /// Effects (everything else with audio in and out).
    pub fn effects(&self) -> impl Iterator<Item = &PluginEntry> {
        self.entries.iter().filter(|e| e.kind != Kind::Instrument && e.outputs > 0 && e.inputs > 0)
    }

    /// Entries whose name, vendor or category contains every word of `text` (any case).
    pub fn search(&self, text: &str) -> Vec<&PluginEntry> {
        let words: Vec<String> = text.split_whitespace().map(|w| w.to_lowercase()).collect();
        self.entries
            .iter()
            .filter(|e| {
                let hay = format!("{} {} {}", e.name, e.vendor, e.category).to_lowercase();
                words.iter().all(|w| hay.contains(w))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plughost::scan::ScannedClass;
    use plughost::BusInfo;

    fn class(id: &str, name: &str, kind: Kind, ins: u32, aux: bool) -> ScannedClass {
        let mut inputs = vec![];
        if ins > 0 {
            inputs.push(BusInfo { name: "In".into(), channels: ins, main: true });
        }
        if aux {
            inputs.push(BusInfo { name: "Side".into(), channels: 2, main: false });
        }
        ScannedClass {
            class_id: id.into(),
            name: name.into(),
            vendor: "Vendor".into(),
            version: "1.0".into(),
            kind,
            category: if kind == Kind::Instrument { "Instrument|Synth".into() } else { "Fx|Dynamics".into() },
            inputs,
            outputs: vec![BusInfo { name: "Out".into(), channels: 2, main: true }],
            sdk_version: String::new(),
            error: None,
        }
    }

    fn entry(path: &str, format: Format, status: ScanStatus, classes: Vec<ScannedClass>) -> ScanEntry {
        ScanEntry { path: path.into(), format, modified: 0, size: 0, status, error: (status != ScanStatus::Ok).then(|| "boom".to_string()), classes, scan_ms: 1 }
    }

    #[test]
    fn the_settings_folders_are_the_plugin_folders_and_the_copies_inside_tools() {
        let f = settings_folders(&[PathBuf::from("E:/vst")], Path::new("D:/tools"));
        let at = |p: &str, fmt: Format| f.contains(&(PathBuf::from(p), fmt));
        assert!(at("E:/vst", Format::Vst3) && at("E:/vst", Format::Clap));
        assert!(at("D:/tools/surge-xt/Surge Synth Team", Format::Vst3) && at("D:/tools/surge-xt/Surge Synth Team", Format::Clap));
        assert!(at("D:/tools/sfizz_x/commoncf/VST3", Format::Vst3));
        assert_eq!(f.len(), 5);
    }

    #[test]
    fn blocked_plugins_are_split_off_by_id() {
        let entries = vec![
            entry("C:/a/Synth.vst3", Format::Vst3, ScanStatus::Ok, vec![class("AAA", "Synth", Kind::Instrument, 0, true)]),
            entry("C:/a/Synth.clap", Format::Clap, ScanStatus::Ok, vec![class("com.v.synth", "Synth", Kind::Instrument, 0, true)]),
            entry("C:/a/Broken.vst3", Format::Vst3, ScanStatus::Crashed, vec![]),
        ];
        let r = PluginRegistry::from_scan(&entries);
        let (open, blocked) = r.split_blocked(&["vst3:AAA".to_string(), "vst3:not-installed".to_string()]);
        assert_eq!(open.entries.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["clap:com.v.synth"]);
        assert_eq!(blocked.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["vst3:AAA"]);
        assert_eq!(open.failed.len(), 1, "the failed files stay listed");
        assert!(open.find("vst3:AAA").is_none());
        let (all, none) = r.split_blocked(&[]);
        assert_eq!(all, r);
        assert!(none.is_empty());
    }

    #[test]
    fn scan_entries_become_a_sorted_list() {
        let entries = vec![
            entry("C:/a/Synth.vst3", Format::Vst3, ScanStatus::Ok, vec![class("AAA", "Synth", Kind::Instrument, 0, true)]),
            entry("C:/a/Synth.clap", Format::Clap, ScanStatus::Ok, vec![class("com.v.synth", "Synth", Kind::Instrument, 0, true)]),
            entry("C:/a/Comp.vst3", Format::Vst3, ScanStatus::Ok, vec![class("BBB", "Comp", Kind::Effect, 2, true)]),
            // the same class again from another folder
            entry("C:/b/Comp.vst3", Format::Vst3, ScanStatus::Ok, vec![class("BBB", "Comp", Kind::Effect, 2, true)]),
            entry("C:/a/Broken.vst3", Format::Vst3, ScanStatus::Crashed, vec![]),
        ];
        let r = PluginRegistry::from_scan(&entries);
        let ids: Vec<&str> = r.entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["vst3:BBB", "clap:com.v.synth", "vst3:AAA"]);
        assert_eq!(r.find("vst3:BBB").unwrap().path, "C:/a/Comp.vst3");
        assert_eq!(r.failed.len(), 1);
        assert_eq!(r.failed[0].status, ScanStatus::Crashed);
        assert_eq!(r.instruments().count(), 2);
        assert_eq!(r.effects().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["Comp"]);
        let c = r.find("vst3:BBB").unwrap();
        assert_eq!((c.inputs, c.outputs, c.aux_input), (2, 2, true));
        assert_eq!(c.device_kind(), DeviceKind::Effect);
        assert_eq!(c.plugin_ref(), PluginRef { format: Format::Vst3, path: "C:/a/Comp.vst3".into(), class_id: Some("BBB".into()) });
        assert_eq!(r.search("vendor synth").len(), 2);
        assert_eq!(r.search("dynamics").len(), 1);
    }
}
