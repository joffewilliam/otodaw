// Which window this page is: the main window, the window of one panel (`pop-mixer`), or the window
// of one synth track (`synth-1`). The window's label is set by src-tauri/src/panels.rs and
// src-tauri/src/synthwin.rs.
import { getCurrentWindow } from "@tauri-apps/api/window";

/** The panels that can have a window of their own. */
export const POPPABLE = ["mixer", "rack", "piano"] as const;
export type Poppable = (typeof POPPABLE)[number];

const label = getCurrentWindow().label;
/** True in a synth window: it shows one synth track's screen (src/synth/synth.ts) and no panels. */
export const SYNTH = /^synth-\d+$/.test(label);
/** The panel this window shows alone, "synth" in a synth window, or null in the main window. The
 * main window's own things (title, start screen, wizard, panel layout) check this. */
export const POP: Poppable | "synth" | null = SYNTH
  ? "synth"
  : (POPPABLE as readonly string[]).includes(label.replace(/^pop-/, "")) && label.startsWith("pop-")
    ? (label.slice(4) as Poppable)
    : null;
if (POP) document.body.classList.add("pop");
if (SYNTH) document.body.classList.add("synth");
