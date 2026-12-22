// Where this PC keeps the sample libraries and test plugins, for tests and examples that need
// them: MUSIC_TOOLS_DIR (or PAPERWING_MUSIC_TOOLS), else `tools` in the settings file
// (docs/app_shell.md), else the app's default folder. Included with `#[path]`, so each file that
// uses it needs no new dependency.

use std::path::PathBuf;

#[allow(dead_code)]
pub fn tools_dir() -> PathBuf {
    let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    if let Some(v) = var("MUSIC_TOOLS_DIR").or_else(|| var("PAPERWING_MUSIC_TOOLS")) {
        return PathBuf::from(v);
    }
    let settings = var("MUSIC_SETTINGS").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(var("APPDATA").unwrap_or_default()).join("music-editor").join("settings.toml"));
    for line in std::fs::read_to_string(settings).unwrap_or_default().lines() {
        if let Some(rest) = line.trim().strip_prefix("tools").map(str::trim_start).and_then(|r| r.strip_prefix('=')) {
            return PathBuf::from(rest.trim().trim_matches(['"', '\'']).replace("\\\\", "\\"));
        }
    }
    PathBuf::from(var("LOCALAPPDATA").unwrap_or_default()).join("music-editor").join("tools")
}

/// Say why a test did nothing. Written to stderr itself: libtest hides `eprintln!` of a passing test.
#[allow(dead_code)]
pub fn skip(why: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr(), "SKIPPED {}: {why}", std::thread::current().name().unwrap_or("test"));
}
