// The free instruments rows: Settings > Plugins and the first-launch dialog in shell.ts. Rust owns
// the downloads (editor/core/src/free_instruments.rs); this file only draws the rows it reports.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { errText, esc, type Mounted } from "./ui";

export type FreeRow = { id: string; name: string; size: string; status: "missing" | "queued" | "running" | "installed" | "failed"; percent: number; line: string; error: string | null; partial: boolean };
export type FreeState = { groups: FreeRow[]; offer: boolean };

export const wantsDownload = (r: FreeRow) => r.status === "missing" || r.status === "failed";
export const isActive = (r: FreeRow) => r.status === "running" || r.status === "queued";

/// The title bar's line while a row downloads.
export function runningLine(rows: FreeRow[]): string | null {
  const r = rows.find((x) => x.status === "running");
  return r ? `${r.name} ${Math.round(r.percent * 100)}%` : null;
}

function rowHtml(r: FreeRow, dialog: boolean, picked: Set<string>): string {
  const pct = Math.round(r.percent * 100);
  const check = dialog && wantsDownload(r) ? `<input type="checkbox" data-pick="${r.id}"${picked.has(r.id) ? " checked" : ""}>` : "";
  let right = "";
  if (r.status === "running") right = `<button data-cancel="${r.id}">Cancel</button>`;
  else if (r.status === "queued") right = `<span class="val">Waiting</span><button data-cancel="${r.id}">Cancel</button>`;
  else if (r.status === "installed") right = `<span class="val">Installed</span>`;
  else if (!dialog) right = `<button data-go="${r.id}">${r.status === "failed" ? "Try again" : r.partial ? "Resume" : "Download"}</button>`;
  const prog = r.status === "running" ? `<div class="prog fiprog"><div class="bar det"><i style="width:${pct}%"></i></div><div class="pl">${esc(r.line)} ${pct}%</div></div>` : "";
  const err = r.status === "failed" && r.error ? `<div class="serr">${esc(r.error)}</div>` : "";
  return `<div class="firow">${check}<span class="n">${esc(r.name)}</span><span class="v">${esc(r.size)}</span><span class="r">${right}</span></div>${prog}${err}`;
}

export type FreeHost = Mounted & { selected(): string[]; rows(): FreeRow[] };

export function mountFreeInstruments(host: HTMLElement, opts: { dialog: boolean; onChange?: (rows: FreeRow[]) => void }): FreeHost {
  host.innerHTML = `<div class="firows"></div><div class="serr"></div>`;
  const box = host.querySelector<HTMLElement>(".firows")!;
  const err = host.querySelector<HTMLElement>(":scope > .serr")!;
  let rows: FreeRow[] = [];
  const picked = new Set<string>();
  let first = true;

  function draw() {
    box.innerHTML = rows.map((r) => rowHtml(r, opts.dialog, picked)).join("");
    opts.onChange?.(rows);
  }

  function show(groups: FreeRow[]) {
    rows = groups;
    if (first) {
      rows.filter(wantsDownload).forEach((r) => picked.add(r.id));
      first = false;
    }
    draw();
  }

  const refresh = () => invoke<FreeState>("free_instruments_state").then((s) => show(s.groups), (e) => (err.textContent = errText(e)));

  box.addEventListener("click", (e) => {
    const b = (e.target as HTMLElement).closest<HTMLElement>("[data-cancel],[data-go]");
    if (!b) return;
    err.textContent = "";
    if (b.dataset.cancel) invoke("free_instruments_cancel", { id: b.dataset.cancel }).catch((x) => (err.textContent = errText(x)));
    else invoke<FreeState>("free_instruments_download", { ids: [b.dataset.go] }).then((s) => show(s.groups), (x) => (err.textContent = errText(x)));
  });
  box.addEventListener("change", (e) => {
    const c = e.target as HTMLInputElement;
    if (!c.dataset.pick) return;
    if (c.checked) picked.add(c.dataset.pick);
    else picked.delete(c.dataset.pick);
  });

  const un = listen<FreeState>("free-instruments", (e) => show(e.payload.groups));
  refresh();
  return {
    selected: () => rows.filter((r) => picked.has(r.id) && wantsDownload(r)).map((r) => r.id),
    rows: () => rows,
    dispose() { un.then((f) => f()); host.innerHTML = ""; },
  };
}
