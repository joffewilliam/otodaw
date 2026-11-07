// The settings as the page holds them: read from settings.toml through Rust, written back one
// change at a time. The settings window and the wizard share this, so a change in one shows in the
// other.
import { invoke } from "@tauri-apps/api/core";
import type { Settings } from "./model";

let current: Settings | null = null;
const listeners = new Set<(s: Settings) => void>();

export async function loadSettings(): Promise<Settings> {
  current = await invoke<Settings>("settings_get");
  return current;
}

export const settings = (): Settings => {
  if (!current) throw new Error("The settings are not loaded.");
  return current;
};

export function onSettings(cb: (s: Settings) => void): () => void {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

/// Write `patch` (any of the settings; `null` removes one). Resolves with the settings as the file
/// has them now and the names of the changes that need the app to start again. Rejects with the
/// error to show; the file is unchanged then.
export async function saveSettings(patch: Record<string, unknown>): Promise<{ settings: Settings; restart: string[] }> {
  const r = await invoke<{ settings: Settings; restart: string[] }>("settings_set", { patch });
  current = r.settings;
  listeners.forEach((cb) => cb(r.settings));
  return r;
}

/// A folder picker; null when cancelled.
export async function pickFolder(start: string): Promise<string | null> {
  return invoke<string | null>("pick_folder", { start }).catch(() => null);
}
