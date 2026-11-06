// Puts the browser panel in the window: it fills the layout's `browser` panel (src/layout.ts).
// View > Browser shows and hides it; hiding it stops a sample that is playing.
import { mountPanel, onPanelShown } from "../layout";
import { initDrops } from "./drops";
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
  if (mounted) return;
  const root = document.createElement("div");
  mountPanel("browser", root);
  mounted = mountBrowser(root, { song });
  initDrops();
  onPanelShown("browser", (on) => {
    if (!on) mounted?.stop();
  });
}
