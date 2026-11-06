// The panel layout file (docs/app_shell.md part 6): %APPDATA%\music-editor\layout.toml, next to
// settings.toml, one per Windows user. This side reads and writes the TOML; the web side
// (src/layout_model.ts) checks that every panel is in it and falls back to the default if not.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The file's version. A file with another version reads as no file, so the default layout shows.
pub const VERSION: u32 = 1;

/// A hidden panel and where it goes back to.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct HiddenPanel {
    pub panel: String,
    pub row: String,
    pub i: u32,
    pub share: f64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LayoutFile {
    pub version: u32,
    pub main: String,
    pub bottom: Vec<String>,
    pub right: Vec<String>,
    pub bottom_widths: Vec<f64>,
    pub right_heights: Vec<f64>,
    pub bottom_height: f64,
    pub right_width: f64,
    /// The hidden panels. Files from before panels could hide have none and still read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden: Vec<HiddenPanel>,
}

impl LayoutFile {
    fn usable(&self) -> bool {
        self.version == VERSION
            && self.bottom_widths.iter().chain(&self.right_heights).chain([&self.bottom_height, &self.right_width]).all(|v| v.is_finite())
            && self.hidden.iter().all(|h| h.share.is_finite())
    }
}

pub fn layout_file() -> PathBuf {
    editor_core::settings::settings_file().with_file_name("layout.toml")
}

/// The layout in `text`, or None when it isn't TOML, has other fields, or is another version.
pub fn parse(text: &str) -> Option<LayoutFile> {
    let f: LayoutFile = toml::from_str(text).ok()?;
    f.usable().then_some(f)
}

pub fn read(path: &Path) -> Option<LayoutFile> {
    let text = std::fs::read_to_string(path).ok()?;
    let f = parse(&text);
    if f.is_none() {
        eprintln!("layout: {} is not a layout file this version reads; using the default", path.display());
    }
    f
}

/// Writes through a temporary file, so a crash mid-write leaves the old layout.
pub fn write(path: &Path, f: &LayoutFile) -> Result<(), String> {
    if !f.usable() {
        return Err("layout: not a layout this version writes".into());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("layout: {e}"))?;
    }
    let text = toml::to_string(f).map_err(|e| format!("layout: {e}"))?;
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("layout: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("layout: {e}"))
}

#[tauri::command]
pub fn layout_load() -> Option<LayoutFile> {
    read(&layout_file())
}

#[tauri::command]
pub fn layout_save(layout: LayoutFile) -> Result<(), String> {
    write(&layout_file(), &layout)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> LayoutFile {
        LayoutFile {
            version: VERSION,
            main: "chat".into(),
            bottom: vec!["piano".into(), "changes".into(), "timeline".into()],
            right: vec!["options".into()],
            bottom_widths: vec![0.26, 0.3, 0.44],
            right_heights: vec![1.0],
            bottom_height: 290.0,
            right_width: 330.0,
            hidden: vec![],
        }
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("music-editor-layout-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d.join("layout.toml")
    }

    #[test]
    fn writes_toml_and_reads_it_back() {
        let p = temp("roundtrip");
        write(&p, &sample()).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.contains("main = \"chat\""), "{text}");
        assert!(text.contains("bottom_height = 290.0"), "{text}");
        assert_eq!(read(&p), Some(sample()));
        // a second write replaces the first and leaves no temporary file
        let mut s = sample();
        s.main = "timeline".into();
        s.bottom[2] = "chat".into();
        write(&p, &s).unwrap();
        assert_eq!(read(&p), Some(s));
        assert!(!p.with_extension("toml.tmp").exists());
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn hidden_panels_round_trip_and_old_files_without_them_still_read() {
        let p = temp("hidden");
        let mut s = sample();
        s.hidden = vec![
            HiddenPanel { panel: "mixer".into(), row: "bottom".into(), i: 0, share: 0.5 },
            HiddenPanel { panel: "browser".into(), row: "right".into(), i: 0, share: 0.6 },
        ];
        write(&p, &s).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.contains("[[hidden]]") && text.contains("panel = \"mixer\""), "{text}");
        assert_eq!(read(&p), Some(s));
        // a file written before panels could hide has no hidden table
        write(&p, &sample()).unwrap();
        let old = std::fs::read_to_string(&p).unwrap();
        assert!(!old.contains("hidden"), "{old}");
        assert_eq!(parse(&old).unwrap().hidden, vec![]);
        let bad = format!("{old}[[hidden]]
panel = \"mixer\"
row = \"bottom\"
i = 0
share = nan
");
        assert_eq!(parse(&bad), None);
        let extra = format!("{old}[[hidden]]
panel = \"mixer\"
row = \"bottom\"
i = 0
share = 0.5
size = 3
");
        assert_eq!(parse(&extra), None);
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn missing_file_reads_as_none() {
        assert_eq!(read(&temp("missing")), None);
    }

    #[test]
    fn corrupt_or_old_files_read_as_none() {
        let good = toml::to_string(&sample()).unwrap();
        assert!(parse(&good).is_some());
        let bad = [
            String::new(),
            "not toml [[[".into(),
            "\u{0}\u{1}binary".into(),
            good.replace("version = 1", "version = 0"),
            good.replace("version = 1\n", ""),
            good.replace("right_width = 330.0\n", ""),
            good.replace("bottom_height = 290.0", "bottom_height = nan"),
            good.replace("bottom_height = 290.0", "bottom_height = \"tall\""),
            format!("{good}notes = [\"notes\"]\n"),
        ];
        for b in &bad {
            assert_eq!(parse(b), None, "{b:?}");
        }
    }

    #[test]
    fn refuses_to_write_numbers_toml_cannot_read_back() {
        let mut s = sample();
        s.right_width = f64::INFINITY;
        assert!(write(&temp("inf"), &s).is_err());
    }
}
