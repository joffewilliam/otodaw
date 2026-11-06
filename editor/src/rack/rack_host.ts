// Temporary host for the channel rack: F6 opens it as a drawer over the bottom of the window.
// The panel system (feat/mixer) replaces this with the `rack` panel, View > Channel rack, F6; then
// this file goes and main.ts mounts the rack into the panel with mountRack().
import { mountRack } from "./rack";

export function installRackDrawer() {
  const drawer = document.createElement("div");
  drawer.id = "rack-drawer";
  document.body.append(drawer);
  let mounted = false;
  window.addEventListener("keydown", (e) => {
    if (e.key !== "F6" || e.ctrlKey || e.altKey || e.shiftKey) return;
    e.preventDefault();
    drawer.classList.toggle("open");
    if (drawer.classList.contains("open") && !mounted) {
      mounted = true;
      mountRack(drawer);
    }
  });
}
