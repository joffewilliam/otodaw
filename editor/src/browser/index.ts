// Puts the browser panel in the window. When the layout has a `browser` panel
// (`[data-panel="browser"]`, from the mixer work), it fills that panel's body. Until then a dock
// over the right edge holds it, and Alt+F8 shows and hides it. (The mixer work adds the real
// panel and View > Browser; then this file mounts there and the dock goes.)
import { mountBrowser, type Mounted } from "./panel";

export { timings } from "./panel";
export * from "./model";

let mounted: Mounted | null = null;

function song() {
  return {
    bpm: (document.getElementById("bpm") as HTMLInputElement | null)?.value ?? "",
    key: (document.getElementById("key") as HTMLSelectElement | null)?.value ?? "",
  };
}

export function initBrowser() {
  const own = document.querySelector<HTMLElement>('#workspace [data-panel="browser"] .pbody');
  if (own) {
    mounted = mountBrowser(own, { song });
    return;
  }
  const ws = document.getElementById("workspace")!;
  const dock = document.createElement("div");
  dock.id = "browser-dock";
  ws.append(dock);
  const toggle = (on = !dock.classList.contains("on")) => {
    dock.classList.toggle("on", on);
    if (on) {
      mounted ??= mountBrowser(dock, { song });
      mounted.focusSearch();
    } else {
      mounted?.stop();
    }
  };
  document.addEventListener("keydown", (e) => {
    if (e.altKey && e.code === "F8") {
      e.preventDefault();
      toggle();
    }
  });
}
