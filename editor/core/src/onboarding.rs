//! Whether the first-run wizard was finished (docs/app_shell.md, part 7). The wizard shows once;
//! `%APPDATA%\music-editor\onboarding.toml` (next to settings.toml) holds `done = true` after it.
//! The steps and their rules are in `editor/src/onboarding/model.ts`.

use std::path::{Path, PathBuf};

pub fn file() -> PathBuf {
    crate::settings::settings_file().with_file_name("onboarding.toml")
}

/// Was the wizard finished? A missing or unreadable file means it was not.
pub fn is_done(file: &Path) -> bool {
    std::fs::read_to_string(file)
        .ok()
        .and_then(|t| t.parse::<toml::Table>().ok())
        .and_then(|t| t.get("done").and_then(|v| v.as_bool()))
        .unwrap_or(false)
}

pub fn set_done(file: &Path, done: bool) -> Result<(), String> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let tmp = file.with_extension("toml.tmp");
    std::fs::write(&tmp, format!("done = {done}\n")).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, file).map_err(|e| format!("{}: {e}", file.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn done_is_kept_between_runs() {
        let d = std::env::temp_dir().join(format!("onboarding-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let f = d.join("onboarding.toml");
        assert!(!is_done(&f), "no file: not done");
        set_done(&f, true).unwrap();
        assert!(is_done(&f));
        set_done(&f, false).unwrap();
        assert!(!is_done(&f));
        std::fs::write(&f, "this is not toml = = =").unwrap();
        assert!(!is_done(&f), "a broken file: not done");
        std::fs::write(&f, "done = \"yes\"\n").unwrap();
        assert!(!is_done(&f), "the wrong type: not done");
        let _ = std::fs::remove_dir_all(d);
    }
}
