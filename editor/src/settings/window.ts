// The settings window (docs/app_shell.md, part 8): **Edit > Settings...** or Ctrl+,. A section list
// on the left, the section on the right. Every control reads and writes settings.toml through
// Rust (store.ts); nothing is kept in the page.
import { mountAgents } from "./agents";
import { mountAudio, mountMidi } from "./devices";
import { mountInstrumentFolders, mountPluginFolders, mountSampleFolders } from "./folders";
import { mountFreeInstruments } from "./instruments";
import { SECTIONS, wholeNumber, type SectionId } from "./model";
import { mountGeneral, mountGit } from "./projects";
import { mountShortcuts } from "./shortcuts";
import { mountTheme } from "./theme";
import { loadSettings, saveSettings, settings } from "./store";
import { errText, none, type Mounted } from "./ui";
import "./settings.css";

const el = (id: string) => document.getElementById(id)!;

let root: HTMLElement | null = null;
let nav: HTMLElement, content: HTMLElement, title: HTMLElement;
let current: SectionId = "general";
let mounted: Mounted = none;

export const settingsOpen = () => !!root && !root.hidden;

function build() {
  root = el("settings");
  root.innerHTML = `<div class="snav"></div><div class="sbody"><div class="shead"><h2></h2><button id="sclose">Close</button></div><div class="scontent"></div></div>`;
  nav = root.querySelector(".snav")!;
  content = root.querySelector(".scontent")!;
  title = root.querySelector("h2")!;
  nav.innerHTML = SECTIONS.map((s) => `<button class="navi" data-s="${s.id}">${s.label}</button>`).join("");
  nav.addEventListener("click", (e) => {
    const b = (e.target as HTMLElement).closest<HTMLElement>("[data-s]");
    if (b) show(b.dataset.s as SectionId);
  });
  root.querySelector("#sclose")!.addEventListener("click", closeSettings);
  root.addEventListener("keydown", (e) => {
    // the sign-in terminal gets every key, Escape too
    if (e.key === "Escape" && !(e.target as HTMLElement).closest?.("#term")) {
      e.preventDefault();
      closeSettings();
    }
  });
}

function show(id: SectionId) {
  mounted.dispose();
  current = id;
  nav.querySelectorAll<HTMLElement>("[data-s]").forEach((b) => b.classList.toggle("on", b.dataset.s === id));
  title.textContent = SECTIONS.find((s) => s.id === id)!.label;
  content.innerHTML = "";
  const host = document.createElement("div");
  host.className = "sec";
  content.append(host);
  switch (id) {
    case "general": mounted = mountGeneral(host); break;
    case "audio": mounted = mountAudio(host, { detailed: true }); break;
    case "midi": mounted = mountMidi(host); break;
    case "sounds": {
      host.innerHTML = `<h3>Sample folders</h3><div class="a"></div><h3>Instrument folders</h3><div class="b"></div>`;
      const a = mountSampleFolders(host.querySelector<HTMLElement>(".a")!);
      const b = mountInstrumentFolders(host.querySelector<HTMLElement>(".b")!);
      mounted = { dispose() { a.dispose(); b.dispose(); host.innerHTML = ""; } };
      break;
    }
    case "plugins": {
      host.innerHTML = `<h3>Free instruments</h3><div class="a"></div><div class="b"></div>`;
      const a = mountFreeInstruments(host.querySelector<HTMLElement>(".a")!, { dialog: false });
      const b = mountPluginFolders(host.querySelector<HTMLElement>(".b")!, { list: true, scanNow: false, surgeLink: false });
      mounted = { dispose() { a.dispose(); b.dispose(); host.innerHTML = ""; } };
      break;
    }
    case "agent": mounted = agentSection(host); break;
    case "versions": mounted = mountGit(host, { idle: true }); break;
    case "shortcuts": mounted = mountShortcuts(host); break;
    case "theme": mounted = mountTheme(host); break;
  }
}

/// The agent setup screen, and the port the editor's MCP server listens on.
function agentSection(host: HTMLElement): Mounted {
  host.innerHTML = `<div class="agenthost"></div><div class="srow portrow"><label for="mport">MCP port</label><input class="text num" id="mport" inputmode="numeric"><span class="serr inline" id="mporterr"></span></div>`;
  const agents = mountAgents(host.querySelector<HTMLElement>(".agenthost")!);
  const port = host.querySelector<HTMLInputElement>("#mport")!;
  const err = host.querySelector<HTMLElement>("#mporterr")!;
  port.value = String(settings().mcp_port);
  port.addEventListener("change", async () => {
    err.textContent = "";
    const n = wholeNumber(port.value, 1024, 65535);
    if ("error" in n) {
      err.textContent = n.error;
      port.value = String(settings().mcp_port);
      return;
    }
    try {
      const r = await saveSettings({ mcp_port: n.value });
      port.value = String(r.settings.mcp_port);
      if (r.restart.includes("mcp_port")) err.textContent = "Restart the app to use it.";
    } catch (e) {
      err.textContent = errText(e);
      port.value = String(settings().mcp_port);
    }
  });
  return { dispose() { agents.dispose(); host.innerHTML = ""; } };
}

export async function openSettings(section?: SectionId) {
  if (!root) build();
  root!.hidden = false;
  try {
    await loadSettings();
  } catch (e) {
    // the settings file can't be read: say so, and let the window close
    mounted.dispose();
    mounted = none;
    title.textContent = "Settings";
    content.innerHTML = `<div class="serr">${errText(e).replace(/&/g, "&amp;").replace(/</g, "&lt;")}</div>`;
    return;
  }
  show(section ?? current);
  (nav.querySelector(".on") as HTMLElement | null)?.focus();
}

export function closeSettings() {
  if (!root || root.hidden) return;
  mounted.dispose();
  mounted = none;
  root.hidden = true;
}
