// File > Open backup... (docs/app_shell.md, "Backups"): the song's backups, newest first. The
// picked one becomes the song as one change; Undo takes it back. Rust does the work
// (src-tauri/src/backups.rs, editor/core/src/backups.rs).
import { invoke } from "@tauri-apps/api/core";
import "../versions/versions.css";
import { openedNote, sizeLabel } from "./model";

/// One backup, as `backups_list` returns it (editor_core::backups::Backup).
export type Backup = { name: string; time: string; bytes: number };

/// What the dialog needs from the shell.
export type Host = {
  dialog: (title: string, body: string, main: string | null, onMain: ((d: HTMLElement) => Promise<string | void>) | null) => void;
  showNote: (text: string) => void;
};

const esc = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

export async function openBackups(host: Host) {
  let list: Backup[] = [];
  try {
    list = await invoke<Backup[]>("backups_list");
  } catch (err) {
    host.dialog("Open backup", `<p>${esc(String(err))}</p>`, null, null);
    return;
  }
  if (!list.length) {
    host.dialog("Open backup", `<p>No backups yet</p>`, null, null);
    return;
  }
  let picked = list[0].name;
  host.dialog("Open backup", `<div class="vlist bklist" tabindex="0"></div>`, "Open", async () => {
    const b = list.find((x) => x.name === picked);
    if (!b) return "Pick a backup.";
    const changed = await invoke<boolean>("backups_open", { name: b.name });
    host.showNote(openedNote(changed, b.time));
  });
  const d = document.getElementById("dialog")!.querySelector(".dlg") as HTMLElement;
  const listEl = d.querySelector(".vlist") as HTMLElement;
  const draw = () => {
    listEl.innerHTML = list
      .map((b) => `<div class="vrow bkrow${b.name === picked ? " on" : ""}" data-n="${esc(b.name)}"><span class="t">${esc(b.time)}</span><span class="m">${esc(sizeLabel(b.bytes))}</span></div>`)
      .join("");
    listEl.querySelector(".on")?.scrollIntoView({ block: "nearest" });
  };
  listEl.addEventListener("click", (e) => {
    const row = (e.target as HTMLElement).closest(".vrow") as HTMLElement | null;
    if (row) {
      picked = row.dataset.n!;
      draw();
    }
  });
  listEl.addEventListener("keydown", (e) => {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    e.preventDefault();
    const i = list.findIndex((b) => b.name === picked);
    picked = list[Math.max(0, Math.min(list.length - 1, i + (e.key === "ArrowDown" ? 1 : -1)))].name;
    draw();
  });
  draw();
  listEl.focus();
}
