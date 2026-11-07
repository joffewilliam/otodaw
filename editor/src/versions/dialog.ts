// The Versions dialog (docs/app_shell.md, "Versions"): the song's versions newest first with
// time and message; the picked one shows what it changed; Restore makes it the song. Opened from
// File > Versions... and the top bar's Versions button (shell.ts). Rust does the work
// (src-tauri/src/versions.rs, editor/core/src/versions.rs).
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { keepPicked, restoredNote, rows, step, timeLabel, type Restored, type Version } from "./model";
import "./versions.css";

/// What the dialog needs from the shell.
export type Host = {
  /// shell.ts `dialog`: title, body, main button, and what it runs (an error to show, or nothing to close).
  dialog: (title: string, body: string, main: string | null, onMain: ((d: HTMLElement) => Promise<string | void>) | null) => void;
  showNote: (text: string) => void;
};

const esc = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

/// Versions read again while the dialog is open, for the agent's and the idle timer's versions.
const REFRESH_MS = 5000;

export async function openVersions(host: Host) {
  let list: Version[] = [];
  try {
    list = rows(await invoke<Version[]>("versions_list"));
  } catch (err) {
    host.dialog("Versions", `<p>${esc(String(err))}</p>`, null, null);
    return;
  }
  let picked = keepPicked(list, null);
  let shown = "";
  let timer = 0;
  let unlisten: (() => void) | null = null;

  host.dialog("Versions", `<div class="vers"><div class="vlist" tabindex="0"></div><div class="vinfo"></div></div>`, "Restore", async () => {
    const v = list.find((x) => x.hash === picked);
    if (!v) return "Pick a version.";
    const r = await invoke<Restored>("versions_restore", { hash: v.hash });
    host.showNote(restoredNote(r, timeLabel(v.time, new Date())));
  });
  const box = document.getElementById("dialog")!;
  const d = box.querySelector(".dlg") as HTMLElement;
  d.classList.add("vdlg");
  const listEl = d.querySelector(".vlist") as HTMLElement;
  const infoEl = d.querySelector(".vinfo") as HTMLElement;
  const restoreBtn = d.querySelector('[data-b="main"]') as HTMLButtonElement;

  const drawList = () => {
    const now = new Date();
    listEl.innerHTML = list.length
      ? list.map((v) => `<div class="vrow${v.hash === picked ? " on" : ""}" data-h="${v.hash}">`
        + `<span class="t">${esc(timeLabel(v.time, now))}</span><span class="m">${esc(v.message)}</span></div>`).join("")
      : `<div class="vnone">No versions yet</div>`;
    restoreBtn.disabled = !picked;
    listEl.querySelector(".on")?.scrollIntoView({ block: "nearest" });
  };
  const drawInfo = async () => {
    const h = picked;
    if (!h) {
      infoEl.innerHTML = "";
      shown = "";
      return;
    }
    if (h === shown) return;
    shown = h;
    const v = list.find((x) => x.hash === h)!;
    infoEl.innerHTML = `<div class="vhead">${esc(v.message)}</div><div class="vsub">${esc(v.when)}${v.who ? ` · ${esc(v.who)}` : ""}</div>`;
    try {
      const lines = await invoke<string[]>("versions_changes", { hash: h });
      if (picked !== h) return;
      infoEl.innerHTML += `<ul>${lines.map((l) => `<li>${esc(l)}</li>`).join("")}</ul>`;
    } catch (err) {
      if (picked === h) infoEl.innerHTML += `<div class="err">${esc(String(err))}</div>`;
    }
  };
  const pick = (h: string | null) => {
    picked = h;
    drawList();
    void drawInfo();
  };
  const reread = async () => {
    if (!d.isConnected) return stop();
    try {
      const fresh = rows(await invoke<Version[]>("versions_list"));
      const same = fresh.length === list.length && fresh.every((v, i) => v.hash === list[i].hash);
      if (same || !d.isConnected) return;
      list = fresh;
      pick(keepPicked(list, picked));
    } catch {
      // the project closed or moved: the next read says so
    }
  };
  const stop = () => {
    clearInterval(timer);
    unlisten?.();
    unlisten = null;
  };

  listEl.addEventListener("click", (e) => {
    const row = (e.target as HTMLElement).closest(".vrow") as HTMLElement | null;
    if (row) pick(row.dataset.h!);
  });
  listEl.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      pick(step(list, picked, e.key === "ArrowDown" ? 1 : -1));
    }
  });
  timer = window.setInterval(reread, REFRESH_MS);
  listen("versions", () => void reread()).then((u) => {
    if (d.isConnected) unlisten = u;
    else u();
  });
  pick(picked);
  listEl.focus();
}
