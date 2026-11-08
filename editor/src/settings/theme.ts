// The Theme page of the settings window: dark or light, and the accent colour.
import { applyTheme, currentTheme, setTheme } from "../theme";
import { MODES, baseVars, isAccent, type Mode } from "../theme_model";
import { errText, esc, type Mounted } from "./ui";

export function mountTheme(host: HTMLElement): Mounted {
  let error = "";
  function draw() {
    const { mode, accent } = currentTheme();
    const shown = accent ?? baseVars(mode)["accent"];
    host.innerHTML = `<div class="srow"><label>Theme</label><div class="seg">${MODES.map((m) => `<button data-mode="${m}"${m === mode ? ' class="on"' : ""}>${m === "dark" ? "Dark" : "Light"}</button>`).join("")}</div></div>`
      + `<div class="srow"><label for="accent">Accent</label><div class="pair"><input type="color" id="accent" value="${esc(shown)}"><button data-act="reset-accent"${accent ? "" : " disabled"}>Reset</button></div></div>`
      + `<div class="serr">${esc(error)}</div>`;
  }
  async function choose(m: Mode, a: string | null) {
    error = "";
    const before = currentTheme();
    applyTheme(m, a);
    draw();
    try {
      await setTheme(m, a);
    } catch (e) {
      error = errText(e);
      applyTheme(before.mode, before.accent);
    }
    draw();
  }
  host.addEventListener("click", (e) => {
    const t = e.target as HTMLElement;
    const m = t.closest<HTMLElement>("[data-mode]")?.dataset.mode as Mode | undefined;
    if (m) void choose(m, currentTheme().accent);
    else if (t.closest("[data-act]")) void choose(currentTheme().mode, null);
  });
  // the colour picker changes the page as it moves, and keeps the colour when it closes
  host.addEventListener("input", (e) => {
    const t = e.target as HTMLInputElement;
    if (t.id === "accent" && isAccent(t.value)) applyTheme(currentTheme().mode, t.value);
  });
  host.addEventListener("change", (e) => {
    const t = e.target as HTMLInputElement;
    if (t.id === "accent" && isAccent(t.value)) void choose(currentTheme().mode, t.value);
  });
  draw();
  return { dispose() { host.innerHTML = ""; } };
}
