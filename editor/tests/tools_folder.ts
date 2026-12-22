// Where this PC keeps the sample libraries: MUSIC_TOOLS_DIR, else `tools` in the settings file
// (docs/app_shell.md), else the app's default. Tests that need the libraries skip without them.
import fs from "node:fs";
import path from "node:path";

function fromSettings(): string | null {
  const file = process.env.MUSIC_SETTINGS || path.join(process.env.APPDATA ?? "", "music-editor", "settings.toml");
  try {
    const m = /^\s*tools\s*=\s*(?:"((?:[^"\\]|\\.)*)"|'([^']*)')/m.exec(fs.readFileSync(file, "utf8"));
    return m ? (m[2] ?? (JSON.parse(`"${m[1]}"`) as string)) : null;
  } catch {
    return null;
  }
}

export const TOOLS = (process.env.MUSIC_TOOLS_DIR || fromSettings() || path.join(process.env.LOCALAPPDATA ?? "", "music-editor", "tools")).replace(/\\/g, "/");

/// Why a test that needs the indexed sample libraries can't run here, or false when it can.
export const NO_LIBRARY = !fs.existsSync(path.join(TOOLS, "cache", "library_index.json")) && `no sample library index in ${TOOLS}/cache (set MUSIC_TOOLS_DIR)`;
