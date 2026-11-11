// Sample folders, instrument folders and plugin folders: Settings > Sounds, Settings > Plugins and
// the wizard's Sounds step. The index of samples is built in Rust (`samples_rescan`, editor/core/src/samples_scan.rs); the
// plugins are found by the scanner in editor/plughost (`browser_plugins`).
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { addFolder, hasSurge, pluginRows, pluginSummary, removeFolder, scanFailures, scanLine, scanProgressLine, scanShare, type PluginsInfo, type ScanStep } from "./model";
import { pickFolder, saveSettings, settings } from "./store";
import { errText, esc, folderListHtml, guarded, type Mounted } from "./ui";

type Key = "sample_folders" | "instrument_folders" | "plugin_folders";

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
      err.textContent = p.ok ? (p.note ?? "") : p.error || "The scan failed.";
      loadCount();
    }
  });
  loadCount();
  return { dispose() { un.then((f) => f()); host.innerHTML = ""; } };
}

/// More folders of instrument files (docs/instrument_files.md), beside the ones that come with the
/// app. The instrument lists read the folders again on their own.
export function mountInstrumentFolders(host: HTMLElement): Mounted {
  folderList(host, "instrument_folders", [], () => {});
  return { dispose() { host.innerHTML = ""; } };
}

/// The plugin folders (the standard ones shown first, which can't be removed), **Rescan**, and in
/// Settings the plugin list: a search box, the format and state of each plugin, **Block** and
/// **Unblock**, and the files that failed with the reason. A scan shows how far it is and lists
/// the failed files as they come; a file that crashes the scan doesn't stop it.
export function mountPluginFolders(host: HTMLElement, opts: { list: boolean; scanNow: boolean; surgeLink: boolean }): Mounted {
  host.innerHTML = `<div class="fhost"></div><div class="srow bare"><button id="pscan">${opts.list ? "Rescan" : "Scan"}</button><span class="val" id="psum"></span></div>`
    + `<div class="prog" id="pprog" hidden><div class="bar"><i></i></div><div class="pl">Scanning plugins</div></div>`
    + `<div class="pfails" id="pfails" hidden></div>`
    + `<div class="serr" id="perr"></div>` + (opts.surgeLink ? `<div class="srow bare" id="psurge" hidden><span class="bad">Surge XT isn't installed.</span><button id="getsurge">Get Surge XT</button></div>` : "")
    + (opts.list ? `<div class="srow bare"><input id="psearch" type="search" placeholder="Search" spellcheck="false" autocomplete="off"></div><div class="plist" id="plist"></div>` : "");
  const sum = host.querySelector<HTMLElement>("#psum")!;
  const scan = host.querySelector<HTMLButtonElement>("#pscan")!;
  const prog = host.querySelector<HTMLElement>("#pprog")!;
  const bar = prog.querySelector<HTMLElement>(".bar")!;
  const barFill = bar.querySelector<HTMLElement>("i")!;
  const progLine = prog.querySelector<HTMLElement>(".pl")!;
  const fails = host.querySelector<HTMLElement>("#pfails")!;
  const err = host.querySelector<HTMLElement>("#perr")!;
  const surge = host.querySelector<HTMLElement>("#psurge");
  const plist = host.querySelector<HTMLElement>("#plist");
  const search = host.querySelector<HTMLInputElement>("#psearch");
  let dead = false;
  let last: PluginsInfo | null = null;
  let failures: { path: string; name: string; error: string }[] = [];

  function drawProgress(step: ScanStep | null) {
    progLine.textContent = scanProgressLine(step);
    const share = scanShare(step);
    bar.classList.toggle("det", share != null);
    barFill.style.width = share == null ? "" : `${Math.round(share * 100)}%`;
    fails.hidden = failures.length === 0;
    fails.innerHTML = failures.map((f) => `<div class="pfail"><span class="n">${esc(f.name)}</span><span class="why">${esc(f.error)}</span></div>`).join("");
  }

  function drawList() {
    if (!plist || !last) return;
    const rows = pluginRows(last, search?.value ?? "");
    plist.innerHTML = rows.length
      ? rows.map((r) => `<div class="prow2 ${r.state}"><span class="n">${esc(r.name)}</span><span class="v">${esc(r.vendor)}</span><span class="f">${esc(r.format)}</span>`
        + `<span class="s">${r.state === "works" ? "Works" : r.state === "blocked" ? "Blocked" : "Failed"}</span>`
        + (r.state === "failed" ? `<span class="b"></span><span class="why">${esc(r.detail)}</span>`
          : `<button class="blk" data-id="${esc(r.id)}" data-block="${r.state === "works"}">${r.state === "works" ? "Block" : "Unblock"}</button>`)
        + `</div>`).join("")
      : `<div class="frow empty">${search?.value.trim() ? "No match." : "No plugins found."}</div>`;
  }

  function show(info: PluginsInfo) {
    if (dead) return;
    last = info;
    prog.hidden = !info.scanning;
    scan.disabled = info.scanning;
    sum.textContent = info.scanning ? "" : pluginSummary(info);
    if (info.error) err.textContent = info.error;
    if (!info.scanning) {
      // the list has the failed files now, with the reasons
      failures = [];
      fails.hidden = true;
    }
    if (surge) surge.hidden = info.scanning || hasSurge(info);
    drawList();
  }

  function run(rescan: boolean, retry = false) {
    err.textContent = "";
    if (rescan) {
      failures = [];
      drawProgress(null);
      prog.hidden = false;
      scan.disabled = true;
    }
    invoke<PluginsInfo>("browser_plugins", { rescan, retry }).then(show, (e) => {
      err.textContent = errText(e);
      prog.hidden = true;
      scan.disabled = false;
    });
  }

  invoke<string[]>("plugin_default_folders").then((defaults) => {
    if (dead) return;
    folderList(host.querySelector<HTMLElement>(".fhost")!, "plugin_folders", defaults, () => run(true));
  });
  scan.addEventListener("click", () => run(true, true));
  search?.addEventListener("input", drawList);
  plist?.addEventListener("click", (e) => {
    const b = (e.target as HTMLElement).closest<HTMLButtonElement>("button.blk");
    if (!b) return;
    b.disabled = true;
    err.textContent = "";
    invoke<PluginsInfo>("plugin_block", { id: b.dataset.id, blocked: b.dataset.block === "true" }).then(show, (x) => {
      err.textContent = errText(x);
      b.disabled = false;
    });
  });
  host.querySelector("#getsurge")?.addEventListener("click", () => invoke("open_page", { which: "surge" }));
  const un = listen<PluginsInfo>("browser-plugins", (e) => show(e.payload));
  const unStep = listen<ScanStep>("plugin-scan", (e) => {
    if (dead) return;
    failures = scanFailures(failures, e.payload);
    prog.hidden = false;
    scan.disabled = true;
    drawProgress(e.payload);
  });
  run(opts.scanNow);
  return { dispose() { dead = true; un.then((f) => f()); unStep.then((f) => f()); host.innerHTML = ""; } };
}
