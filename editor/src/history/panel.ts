// The undo history panel (docs/editor.md, "Undo history"): the steps of the open song with the
// name of each, the current one marked, and a click that takes the song to that step as one
// operation (`undo n` or `redo n`). It reads the list again every half second while it is on
// screen, so the agent's edits and the user's show up. The work is in editor/core/src/undo.rs.
import { invoke } from "@tauri-apps/api/core";
import { mountPanel, onPanelShown } from "../layout";
import { showError } from "../shell";
import { rows, sameHistory, stepFrom, type History } from "./model";
import "./history.css";

const POLL_MS = 500;

const root = document.createElement("div");
root.className = "hs";
const list = document.createElement("div");
list.className = "hs-list";
list.tabIndex = 0;
root.append(list);
mountPanel("history", root);

let shown: History | null = null;
let drawn = false;
let timer = 0;
let busy = false;

function draw(h: History | null) {
  if (!h) {
    list.innerHTML = `<div class="hs-none">No project open</div>`;
    return;
  }
  const keepScroll = list.scrollTop;
  const atEnd = list.scrollTop + list.clientHeight >= list.scrollHeight - 4;
  list.replaceChildren(
    ...rows(h).map((r) => {
      const d = document.createElement("div");
      d.className = `hs-row${r.current ? " on" : ""}${r.ahead ? " ahead" : ""}${r.agent ? " agent" : ""}`;
      d.dataset.i = String(r.index);
      d.setAttribute("role", "button");
      d.title = r.current ? "The song is here" : r.ahead ? "Redo to here" : "Undo to here";
      const name = document.createElement("span");
      name.className = "n";
      name.textContent = r.name;
      const by = document.createElement("span");
      by.className = "by";
      by.textContent = r.by;
      const at = document.createElement("span");
      at.className = "at";
      at.textContent = r.at;
      d.append(name, by, at);
      return d;
    }),
  );
  // the current step stays in view; a list scrolled up by hand stays where it is
  if (atEnd || !drawn) list.querySelector<HTMLElement>(".on")?.scrollIntoView({ block: "nearest" });
  else list.scrollTop = keepScroll;
}

async function refresh() {
  if (busy) return;
  let h: History | null = null;
  try {
    h = await invoke<History>("undo_history");
  } catch {
    h = null;
  }
  if (drawn && (h ? sameHistory(h, shown) : shown === null)) return;
  draw(h);
  shown = h;
  drawn = true;
}

async function go(index: number) {
  if (!shown || index === shown.current) return;
  busy = true;
  try {
    const r = await invoke<{ ok: boolean; output: string[] }>("undo_goto", { index });
    if (!r.ok) {
      const err = r.output.find((l) => l.trim().startsWith("error:")) ?? r.output[r.output.length - 1] ?? "";
      showError(err.trim().replace(/^error:\s*/, ""));
    }
  } catch (err) {
    showError(String(err));
  }
  busy = false;
  await refresh();
}

list.addEventListener("click", (e) => {
  const row = (e.target as HTMLElement).closest<HTMLElement>(".hs-row");
  if (row) void go(Number(row.dataset.i));
});
list.addEventListener("keydown", (e) => {
  if (!shown) return;
  if (e.key === "ArrowUp" || e.key === "ArrowDown") {
    e.preventDefault();
    void go(stepFrom(shown, shown.current, e.key === "ArrowDown" ? 1 : -1));
  }
});

onPanelShown("history", (on) => {
  clearInterval(timer);
  if (!on) return;
  drawn = false;
  void refresh();
  timer = window.setInterval(() => void refresh(), POLL_MS);
});
