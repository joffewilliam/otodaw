// Which window this page is: the main window, or the window of one panel (`pop-mixer`). The
// window's label is set by src-tauri/src/panels.rs.
import { getCurrentWindow } from "@tauri-apps/api/window";

/** The panels that can have a window of their own. */
export const POPPABLE = ["mixer", "rack", "piano"] as const;
export type Poppable = (typeof POPPABLE)[number];

const label = getCurrentWindow().label;
/** The panel this window shows alone, or null in the main window. */
export const POP: Poppable | null = (POPPABLE as readonly string[]).includes(label.replace(/^pop-/, "")) && label.startsWith("pop-") ? (label.slice(4) as Poppable) : null;
if (POP) document.body.classList.add("pop");
