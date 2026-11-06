// The panels in #workspace (docs/app_shell.md part 6): swap a panel by dragging its title onto
// another, the timeline by its grip; resize by the dividers. The layout logic is in
// layout_model.ts; the file is %APPDATA%\music-editor\layout.toml (src-tauri/src/layout.rs).
import { invoke } from "@tauri-apps/api/core";
import {
  PANELS, defaultLayout, dragDivider, fromFile, geometry, swap, toFile,
  type DividerKind, type Geometry, type Layout, type LayoutFile, type PanelId,
} from "./layout_model";

const ws = document.getElementById("workspace")!;
const panel = Object.fromEntries(PANELS.map((id) => [id, ws.querySelector(`[data-panel="${id}"]`) as HTMLElement])) as Record<PanelId, HTMLElement>;
const drop = document.createElement("div");
drop.id = "drop";
const ghost = document.createElement("div");
ghost.id = "ghost";
ws.append(drop);
document.body.append(ghost);

let L: Layout = defaultLayout();
let g: Geometry;
const dividers = new Map<string, HTMLElement>();

function apply() {
  g = geometry(L, ws.clientWidth, ws.clientHeight);
  for (const id of PANELS) {
    const r = g.rects[id];
    Object.assign(panel[id].style, { left: `${r.x}px`, top: `${r.y}px`, width: `${r.w}px`, height: `${r.h}px` });
  }
  const keep = new Set<string>();
  for (const d of g.dividers) {
    const key = `${d.kind}${d.i}`;
    keep.add(key);
    let e = dividers.get(key);
    if (!e) {
      e = document.createElement("div");
      e.className = `divider ${d.dir}`;
      e.dataset.kind = d.kind;
      e.dataset.i = String(d.i);
      e.addEventListener("pointerdown", (ev) => startResize(ev, e!, d.kind, d.i, d.dir));
      ws.append(e);
      dividers.set(key, e);
    }
    Object.assign(e.style, { left: `${d.rect.x}px`, top: `${d.rect.y}px`, width: `${d.rect.w}px`, height: `${d.rect.h}px` });
  }
  for (const [key, e] of dividers) if (!keep.has(key)) (e.remove(), dividers.delete(key));
}

function save() {
  invoke("layout_save", { layout: toFile(L) }).catch((err) => console.error(err));
}

function startResize(e: PointerEvent, d: HTMLElement, kind: DividerKind, i: number, dir: "v" | "h") {
  if (e.button !== 0) return;
  e.preventDefault();
  d.setPointerCapture(e.pointerId);
  d.classList.add("on");
  document.body.classList.add(dir === "v" ? "sizing-v" : "sizing-h");
  const sx = e.clientX, sy = e.clientY, start = L, startG = g;
  const move = (ev: PointerEvent) => {
    L = dragDivider(start, startG, ws.clientWidth, ws.clientHeight, kind, i, ev.clientX - sx, ev.clientY - sy);
    apply();
  };
  const up = () => {
    d.removeEventListener("pointermove", move);
    d.removeEventListener("pointerup", up);
    d.removeEventListener("pointercancel", up);
    d.classList.remove("on");
    document.body.classList.remove("sizing-v", "sizing-h");
    if (L !== start) save();
  };
  d.addEventListener("pointermove", move);
  d.addEventListener("pointerup", up);
  d.addEventListener("pointercancel", up);
}

function title(id: PanelId): string {
  if (id === "timeline") return "Timeline";
  if (id === "chat") {
    const s = panel.chat.querySelector("select") as HTMLSelectElement | null;
    return s?.selectedOptions[0]?.text || "Chat";
  }
  return panel[id].querySelector(".ptitle")?.textContent?.trim() || id;
}

function panelAt(x: number, y: number): PanelId | null {
  for (const id of PANELS) {
    const r = panel[id].getBoundingClientRect();
    if (x >= r.left && x < r.right && y >= r.top && y < r.bottom) return id;
  }
  return null;
}

function startPanelDrag(e: PointerEvent, id: PanelId, handle: HTMLElement) {
  if (e.button !== 0 || (e.target as HTMLElement).closest("button, select, input, textarea")) return;
  e.preventDefault();
  handle.setPointerCapture(e.pointerId);
  const sx = e.clientX, sy = e.clientY;
  let on = false;
  let target: PanelId | null = null;
  const move = (ev: PointerEvent) => {
    if (!on && Math.hypot(ev.clientX - sx, ev.clientY - sy) < 5) return;
    if (!on) {
      on = true;
      document.body.classList.add("dragging");
      ghost.textContent = title(id);
      ghost.style.display = "block";
    }
    ghost.style.left = `${ev.clientX + 12}px`;
    ghost.style.top = `${ev.clientY + 10}px`;
    target = panelAt(ev.clientX, ev.clientY);
    if (target && target !== id) {
      const r = g.rects[target];
      Object.assign(drop.style, { display: "block", left: `${r.x}px`, top: `${r.y}px`, width: `${r.w}px`, height: `${r.h}px` });
    } else {
      drop.style.display = "none";
    }
  };
  const up = () => {
    handle.removeEventListener("pointermove", move);
    handle.removeEventListener("pointerup", up);
    handle.removeEventListener("pointercancel", up);
    document.body.classList.remove("dragging");
    ghost.style.display = "none";
    drop.style.display = "none";
    if (on && target && target !== id) {
      L = swap(L, id, target);
      apply();
      save();
    }
  };
  handle.addEventListener("pointermove", move);
  handle.addEventListener("pointerup", up);
  handle.addEventListener("pointercancel", up);
}

for (const id of PANELS) {
  const handle = panel[id].querySelector(id === "timeline" ? ".grip" : ".ptitle") as HTMLElement;
  handle.addEventListener("pointerdown", (e) => startPanelDrag(e, id, handle));
}

/** View > Reset layout: every panel back where it starts. */
export function resetLayout() {
  L = defaultLayout();
  apply();
  save();
}

// The View menu's Reset layout item (built by the menus in #titlebar).
document.addEventListener("click", (e) => {
  if ((e.target as HTMLElement).closest?.("#menu-reset-layout")) resetLayout();
});

new ResizeObserver(() => apply()).observe(ws);
apply();

/** Resolves once the saved layout (or the default) is on screen. */
export const layoutReady: Promise<void> = invoke<LayoutFile | null>("layout_load")
  .then((f) => {
    const saved = f && fromFile(f);
    if (saved) L = saved;
  })
  .catch((err) => console.error(err))
  .then(() => {
    apply();
    ws.classList.add("ready");
  });
