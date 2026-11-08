// The keyboard shortcuts on the page. Every key the app answers goes through `commandFor` and the
// table in shortcuts_model.ts; the keys the user changed are kept in settings.toml ([shortcuts]).
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Keymap, comboOf, isTextBox, isTyping, type Scope } from "./shortcuts_model";

export const keymap = new Keymap();

let saved: Record<string, string> = {};
let capturing = false;

/** The Shortcuts page is waiting for a key: nothing else answers. */
export const setCapturing = (on: boolean) => (capturing = on);

/** Read the keys from settings.toml. */
export async function loadKeys() {
  try {
    const s = await invoke<{ shortcuts?: Record<string, string> }>("settings_get");
    saved = s.shortcuts ?? {};
    keymap.load(saved);
    changed();
  } catch {
    // the settings file can't be read: the keys stay what they are
  }
}

/** Keep the changed keys in settings.toml. A key put back to its own is removed from the file. */
export async function saveKeys() {
  const now = keymap.changed();
  const patch: Record<string, string | null> = { ...now };
  for (const id of Object.keys(saved)) if (!(id in now)) patch[id] = null;
  if (!Object.keys(patch).length) return;
  await invoke("settings_set", { patch: { shortcuts: patch } });
  saved = now;
}

const shown = (id: string) => {
  const e = document.getElementById(id);
  return !!e && !e.hidden;
};

/** The command a key press asks for where `scope` has the keyboard, or null. Nothing answers while
 * the settings window, the first-run wizard or the Shortcuts page's key capture has the keys, nor
 * when the key is typing into a text box. */
export function commandFor(e: KeyboardEvent, scope: Scope): string | null {
  if (capturing || shown("settings") || shown("wizard")) return null;
  if (scope !== "app" && shown("dialog")) return null;
  const combo = comboOf(e);
  if (!combo) return null;
  // a panel's keys never act from a text box; the app's act from it unless the key is typing
  if (isTextBox(e.target) && (scope !== "app" || isTyping(combo))) return null;
  return keymap.match(combo, scope);
}

/** The key a command has now, as a menu shows it. */
export const keyOf = (id: string) => keymap.keyOf(id);

/** A tooltip: the name and the command's key now, `Draw (P)`. */
export const tipOf = (name: string, id: string) => (keyOf(id) ? `${name} (${keyOf(id)})` : name);

const watchers = new Set<() => void>();
/** Call `f` after the keys change (here or in another window). */
export function onKeys(f: () => void) {
  watchers.add(f);
}
const changed = () => watchers.forEach((f) => f());
keymap.onChange = changed;

void loadKeys();
void listen("ui-changed", () => void loadKeys());
