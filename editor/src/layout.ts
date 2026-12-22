// The panels in #workspace (docs/app_shell.md part 6): swap a panel by dragging its title onto
// another, the timeline by its grip; resize by the dividers; show and hide panels from the View
// menu. The layout logic is in layout_model.ts; the file is %APPDATA%\music-editor\layout.toml
// (src-tauri/src/layout.rs).
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { POP } from "./popmode";
import {
  PANELS, defaultLayout, dragDivider, fromFile, geometry, hide, show, shown, swap, toFile, toggle,
  type DividerKind, type Geometry, type Layout, type LayoutFile, type PanelId,
} from "./layout_model";
export type { PanelId } from "./layout_model";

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
const closeButtons = new Map<PanelId, HTMLButtonElement>();

/** Who wants to know when a panel appears or goes (a panel that polls only while it is on screen). */
const watchers = new Map<PanelId, Set<(on: boolean) => void>>();
let wasShown = new Set<PanelId>();

/** The panels that are in a window of their own now. The layout keeps their place for when they come back. */
const popped = new Set<PanelId>();

/** The layout as it is on screen: without the panels that are in their own windows. */
function visible(): Layout {
  let e = L;
  for (const id of popped) if (shown(e, id)) e = hide(e, id);
  return e;
}

function apply() {
  if (POP) {
    // a panel's own window: that panel alone, as big as the window (a synth window shows no panel)
    const rects = POP === "synth" ? {} : { [POP]: { x: 0, y: 0, w: ws.clientWidth, h: ws.clientHeight } };
    g = { leftW: ws.clientWidth, mainH: ws.clientHeight, bottomH: 0, rightW: 0, bottomSizes: [], rightSizes: [], rects, dividers: [] };
  } else {
    g = geometry(visible(), ws.clientWidth, ws.clientHeight);
  }
  const now = new Set<PanelId>();
  for (const id of PANELS) {
    const r = g.rects[id];
    panel[id].hidden = !r;
    const close = closeButtons.get(id);
    if (close) close.disabled = !POP && id === L.main && ![...L.bottom, ...L.right].some((other) => !popped.has(other));
    if (!r) continue;
    now.add(id);
    Object.assign(panel[id].style, { left: `${r.x}px`, top: `${r.y}px`, width: `${r.w}px`, height: `${r.h}px` });
  }
  for (const id of PANELS) {
    if (now.has(id) !== wasShown.has(id)) watchers.get(id)?.forEach((f) => f(now.has(id)));
  }
  wasShown = now;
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
    if (panel[id].hidden) continue;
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
      const r = g.rects[target]!;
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
  const close = document.createElement("button");
  close.type = "button";
  close.className = "panel-close";
  close.textContent = "×";
  close.title = "Hide panel";
  close.setAttribute("aria-label", "Hide " + title(id));
  close.addEventListener("click", () => {
    if (POP) {
      void getCurrentWindow().close();
      return;
    }
    if (L.main === id) {
      const replacement = [...L.bottom, ...L.right].find((other) => !popped.has(other));
      if (!replacement) return;
      L = swap(L, id, replacement);
    }
    togglePanel(id);
  });
  closeButtons.set(id, close);
  panel[id].append(close);
}

/** Put `el` in the panel `id` (`.pbody`), in place of what is there. This is how a feature fills
 * its panel: the channel rack mounts into "rack", the browser into "browser", the mixer into
 * "mixer". The panel may be hidden; `el` stays in the page and is laid out when the panel shows. */
export function mountPanel(id: PanelId, el: HTMLElement) {
  const body = panel[id].querySelector(".pbody") as HTMLElement | null;
  if (!body) throw new Error(`panel ${id} has no body to mount into`);
  body.replaceChildren(el);
}

/** Whether the panel is on screen in this window now. */
export function panelShown(id: PanelId): boolean {
  return POP ? id === POP : shown(L, id) && !popped.has(id);
}

/** The panel goes to its own window (`on`) or back to the layout. */
export function setPopped(id: PanelId, on: boolean) {
  if (POP || popped.has(id) === on) return;
  if (on) {
    // it comes back where the layout has it, so the layout has it shown
    if (!shown(L, id)) {
      L = show(L, id);
      save();
    }
    popped.add(id);
  } else {
    popped.delete(id);
  }
  apply();
}

export const isPopped = (id: PanelId) => popped.has(id);

/** Whether the panel can go to its own window: not while it is the main panel. */
export const canPop = (id: PanelId) => POP == null && (popped.has(id) || L.main !== id);

/** Call `f` with the panel's state now, and again whenever the panel appears (true) or goes
 * (false). Returns a function that stops it. */
export function onPanelShown(id: PanelId, f: (on: boolean) => void): () => void {
  const set = watchers.get(id) ?? new Set();
  set.add(f);
  watchers.set(id, set);
  f(panelShown(id));
  return () => set.delete(f);
}

/** View menu: show a hidden panel, hide a shown one. The panel in the main area stays. */
export function togglePanel(id: PanelId) {
  if (POP || popped.has(id)) return;
  const next = toggle(L, id);
  if (next === L) return;
  L = next;
  apply();
  save();
}

/** Whether the View menu can hide the panel (it can show any hidden one, but not hide the main area's). */
export function canHide(id: PanelId): boolean {
  return !POP && (!shown(L, id) || L.main !== id);
}

/** View > Reset layout: every panel back where it starts. */
export function resetLayout() {
  if (POP) return;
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
    // Older releases showed Changes by default. Apply the new default once for existing layouts.
    const key = "layout.changes-default-off";
    if (!POP && !localStorage.getItem(key)) {
      const next = hide(L, "changes");
      if (next !== L) {
        L = next;
        save();
      }
      localStorage.setItem(key, "1");
    }
  })
  .catch((err) => console.error(err))
  .then(() => {
    apply();
    ws.classList.add("ready");
  });
