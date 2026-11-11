// The synth windows as the main window sees them: which tracks have one, and whether they are shown
// or all hidden. Rust makes the windows (`synth_window`, `synth_windows`, `synth_windows_show`, event
// `synth-windows`); the mixer's instrument slots, the channel rack's "Open synth" and View > Synth
// windows use this.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

let open: string[] = [];
/** Whether the windows are shown. Rust says so when they are hidden or shown; with no window left,
 *  the next one opens shown. */
let shown = true;
const watchers = new Set<() => void>();
const changed = () => watchers.forEach((f) => f());

function setOpen(list: string[]) {
  open = Array.isArray(list) ? list.filter((x) => typeof x === "string") : [];
  if (!open.length) shown = true;
  changed();
}

/** The tracks whose synth window exists (shown or hidden). */
export const synthWindows = (): readonly string[] => open;

/** Whether the synth windows are shown (not hidden with View > Synth windows). */
export const synthWindowsShown = () => shown;

/** Call `f` after the list or the shown state changes. */
export function onSynthWindows(f: () => void) {
  watchers.add(f);
}

/** Open the synth window of `track`, or bring it up. Rejects with the reason (the track doesn't
 *  play the synth). */
export async function openSynthWindow(track: string) {
  await invoke("synth_window", { track });
  // a window brought up is on screen
  if (!shown) {
    shown = true;
    changed();
  }
}

/** Hide every synth window, or show them all again. */
export async function toggleSynthWindows() {
  shown = await invoke<boolean>("synth_windows_show", { show: null });
  changed();
}

/** Ask Rust whether the windows are shown: another window can hide or show them too. */
async function readShown() {
  try {
    const s = await invoke<boolean>("synth_windows_shown");
    if (s !== shown) {
      shown = s;
      changed();
    }
  } catch {
    // no answer: keep what we have
  }
}

// the list at start; an event that comes first is newer. The event also comes when the windows are
// hidden or shown, so the shown state is read again each time.
let heard = false;
void listen<string[]>("synth-windows", (e) => {
  heard = true;
  setOpen(e.payload);
  void readShown();
}).catch(() => {});
void invoke<string[]>("synth_windows").then((l) => heard || setOpen(l)).catch(() => {});
void readShown();
