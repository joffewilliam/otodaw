// Sample folders and plugin folders: Settings > Sounds, Settings > Plugins and the wizard's Sounds
// step. The index of samples is built by tools/music/daw/library.py (`samples_rescan` in Rust); the
// plugins are found by the scanner in editor/plughost (`browser_plugins`).
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { addFolder, hasSurge, pluginRows, pluginSummary, removeFolder, scanLine, type PluginsInfo } from "./model";
import { pickFolder, saveSettings, settings } from "./store";
import { errText, esc, folderListHtml, guarded, type Mounted } from "./ui";

type Key = "sample_folders" | "plugin_folders";

/// A list of folders with **Add folder**. Returns the pieces so the caller can react to a change.
function folderList(host: HTMLElement, key: Key, locked: string[], onChange: (list: string[]) => void): { err: HTMLElement; redraw(): void } {
  host.innerHTML = `<div class="fl"></div><div class="srow bare"><button class="addf">Add folder</button></div><div class="serr"></div>`;
  const box = host.querySelector<HTMLElement>(".fl")!;
  const err = host.querySelector<HTMLElement>(".serr")!;
  const redraw = () => (box.innerHTML = folderListHtml("", settings()[key], locked));
  const write = async (list: string[]) => {
    if (await guarded(err, () => saveSettings({ [key]: list }))) {
      redraw();
      onChange(settings()[key]);
    }
  };
  host.querySelector(".addf")!.addEventListener("click", async () => {
    const start = settings()[key][0] ?? settings().projects;
    const picked = await pickFolder(start);
    if (!picked) return;
    const next = addFolder(settings()[key], picked);
    if (next !== settings()[key]) await write(next);
  });
  box.addEventListener("click", (e) => {
    const b = (e.target as HTMLElement).closest<HTMLElement>("[data-rm]");
    if (b) write(removeFolder(settings()[key], b.dataset.rm!));
  });
  redraw();
  return { err, redraw };
}

/// The sample folders, how many samples the library holds, and **Rescan**.
export function mountSampleFolders(host: HTMLElement): Mounted {
  host.innerHTML = `<div class="fhost"></div><div class="srow"><label>Library</label><span class="val" id="scount"></span></div>`
    + `<div class="srow bare"><button id="rescan">Rescan</button></div>`
    + `<div class="prog" id="sprog" hidden><div class="bar"><i></i></div><div class="pl"></div></div><div class="serr" id="serr"></div>`;
  const count = host.querySelector<HTMLElement>("#scount")!;
  const rescan = host.querySelector<HTMLButtonElement>("#rescan")!;
  const prog = host.querySelector<HTMLElement>("#sprog")!;
  const pl = prog.querySelector<HTMLElement>(".pl")!;
  const err = host.querySelector<HTMLElement>("#serr")!;
  let running = false;

  async function loadCount() {
    try {
      const r = await invoke<{ samples: number }>("browser_load");
      count.textContent = `${r.samples.toLocaleString("en-US")} samples`;
    } catch {
      count.textContent = "No library yet";
    }
  }

  function start() {
    if (running) return;
    running = true;
    rescan.disabled = true;
    prog.hidden = false;
    pl.textContent = "Starting";
    err.textContent = "";
    invoke("samples_rescan").catch((e) => {
      running = false;
      rescan.disabled = false;
      prog.hidden = true;
      err.textContent = errText(e);
    });
  }

  folderList(host.querySelector<HTMLElement>(".fhost")!, "sample_folders", [], () => start());
  rescan.addEventListener("click", start);
  const un = listen<any>("samples-scan", (e) => {
    const p = e.payload;
    if (p.line) pl.textContent = scanLine(p.line);
    if (p.done) {
      running = false;
      rescan.disabled = false;
      prog.hidden = true;
      if (!p.ok) err.textContent = p.error || "The scan failed.";
      loadCount();
    }
  });
  loadCount();
  return { dispose() { un.then((f) => f()); host.innerHTML = ""; } };
}

/// The plugin folders, **Scan**, and (in Settings) the plugin list with each plugin's state.
export function mountPluginFolders(host: HTMLElement, opts: { list: boolean; scanNow: boolean; surgeLink: boolean }): Mounted {
  host.innerHTML = `<div class="fhost"></div><div class="srow bare"><button id="pscan">Scan</button><span class="val" id="psum"></span></div>`
    + `<div class="prog" id="pprog" hidden><div class="bar"><i></i></div><div class="pl">Scanning plugins</div></div>`
    + `<div class="serr" id="perr"></div>` + (opts.surgeLink ? `<div class="srow bare" id="psurge" hidden><span class="bad">Surge XT isn't installed.</span><button id="getsurge">Get Surge XT</button></div>` : "")
    + (opts.list ? `<div class="plist" id="plist"></div>` : "");
  const sum = host.querySelector<HTMLElement>("#psum")!;
  const scan = host.querySelector<HTMLButtonElement>("#pscan")!;
  const prog = host.querySelector<HTMLElement>("#pprog")!;
  const err = host.querySelector<HTMLElement>("#perr")!;
  const surge = host.querySelector<HTMLElement>("#psurge");
  const plist = host.querySelector<HTMLElement>("#plist");
  let dead = false;

  function show(info: PluginsInfo) {
    if (dead) return;
    prog.hidden = !info.scanning;
    scan.disabled = info.scanning;
    sum.textContent = info.scanning ? "" : pluginSummary(info);
    if (info.error) err.textContent = info.error;
    if (surge) surge.hidden = info.scanning || hasSurge(info);
    if (plist) {
      const rows = pluginRows(info);
      plist.innerHTML = rows.length
        ? rows.map((r) => `<div class="prow2 ${r.state}"><span class="n">${esc(r.name)}</span><span class="v">${esc(r.vendor)}</span><span class="f">${esc(r.format)}</span>`
          + `<span class="s">${r.state === "works" ? "Works" : "Failed"}</span>${r.state === "failed" ? `<span class="why">${esc(r.detail)}</span>` : ""}</div>`).join("")
        : `<div class="frow empty">No plugins found.</div>`;
    }
  }

  function run(rescan: boolean) {
    err.textContent = "";
    if (rescan) {
      prog.hidden = false;
      scan.disabled = true;
    }
    invoke<PluginsInfo>("browser_plugins", { rescan }).then(show, (e) => {
      err.textContent = errText(e);
      prog.hidden = true;
      scan.disabled = false;
    });
  }

  invoke<string[]>("plugin_default_folders").then((defaults) => {
    if (dead) return;
    folderList(host.querySelector<HTMLElement>(".fhost")!, "plugin_folders", defaults, () => run(true));
  });
  scan.addEventListener("click", () => run(true));
  host.querySelector("#getsurge")?.addEventListener("click", () => invoke("open_page", { which: "surge" }));
  const un = listen<PluginsInfo>("browser-plugins", (e) => show(e.payload));
  run(opts.scanNow);
  return { dispose() { dead = true; un.then((f) => f()); host.innerHTML = ""; } };
}

