// A panel in a window of its own: View > Mixer (and the channel rack, the piano roll) in its own
// window. The window is made by src-tauri/src/panels.rs; the page there shows that panel alone
// (layout.ts) and reads the song from Rust like this window does, so both stay in step with the
// song and with undo.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { canPop, isPopped, setPopped } from "./layout";
import { POP, POPPABLE, type Poppable } from "./popmode";

export { POP, POPPABLE, type Poppable };

/** The panel is in its own window now. */
export const popped = (id: string) => (POPPABLE as readonly string[]).includes(id) && isPopped(id as Poppable);

/** Whether the panel can go to its own window (not while it is the main panel). */
export const poppable = (id: string) => (POPPABLE as readonly string[]).includes(id) && canPop(id as Poppable);

/** Move the panel to its own window. Rejects with the reason when the window doesn't open. */
export async function popOut(id: Poppable) {
  await invoke("panel_pop", { panel: id });
  setPopped(id, true);
}

/** Close the panel's window; the panel is back in this one. */
export async function popBack(id: Poppable) {
  await invoke("panel_back", { panel: id });
  setPopped(id, false);
}

/** The View item for a panel: its own window, or back. */
export async function popToggle(id: Poppable) {
  if (isPopped(id)) await popBack(id);
  else await popOut(id);
}

// closing a panel's window by its own close button puts the panel back
void listen<string>("panel-closed", (e) => setPopped(e.payload as Poppable, false));
