// The sample editor (docs/editor.md, "Sample editor"): a window over the playlist that shows one
// song sample as it plays after its edits, zoomable, with a selection. Each button adds one edit
// to the sample (`sample <name> + <edit>`), so the source file is never changed and one Ctrl+Z
// takes the edit back; Apply writes the edits into a new file and points the clip at it. The
// maths and the lines are in sample_editor_model.ts; the song comes from the playlist (setSong).
import { invoke } from "@tauri-apps/api/core";
import { showError } from "./shell";
import { assetOf, onPeaks, peaksFor } from "./waveform";
import { waveColumns } from "./waveform_model";
import { setLine, type Song } from "./playlist/model";
import { baseOf, sliceOf } from "./playlist/clip_menu_model";
import { C, alpha } from "./theme";
import { commandFor } from "./shortcuts";
import "./sample_editor.css";
import {
  NOTES, applyLines, can, edgeAt, editOf, frameAt, keepSel, moveEdge, panBy, sampleLine, select, shown, viewOf, whole, xAt, zoomAt,
  type Op, type Sel, type View,
} from "./sample_editor_model";

const W = 760, H = 220;
const el = <K extends keyof HTMLElementTagNameMap>(tag: K, cls = "", text = ""): HTMLElementTagNameMap[K] => {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text) e.textContent = text;
  return e;
};

let song: Song | null = null;
let win: { root: HTMLElement; clip: number; close: () => void; refresh: () => void } | null = null;

/** The playlist calls this with every new song, so the open editor follows edits and undo. */
export function songChanged(s: Song | null) {
  song = s;
  win?.refresh();
}

/** Show the sample of clip `i` (its index in the song's clips). */
export function openSampleEditor(i: number) {
  const c = song?.clips[i];
  if (!song || !c || c.notes != null) return;
  if (win) win.close();
  win = build(i);
}

function build(clip: number) {
  const root = el("div", "sedit");
  root.setAttribute("role", "dialog");
  root.tabIndex = -1;
  const head = el("div", "se-head");
  const title = el("span", "se-title");
  const x = el("button", "se-x", "×");
  x.title = "Close";
  head.append(title, x);

  const bar = el("div", "se-bar");
  const cv = el("canvas", "se-wave");
  const dpr = window.devicePixelRatio || 1;
  cv.width = W * dpr;
  cv.height = H * dpr;
  cv.style.width = `${W}px`;
  cv.style.height = `${H}px`;
  const info = el("div", "se-info");
  root.append(head, bar, cv, info);

  let sel: Sel | null = null;
  let view: View = whole(1);
  let framesSeen = 0;
  let drag: { kind: "new" | "a" | "b" | "pan"; from: number; x: number; v: View; moved: boolean } | null = null;

  const sample = () => {
    const c = song?.clips[clip];
    return c && c.notes == null ? baseOf(c.sample) : null;
  };
  const asset = () => {
    const n = sample();
    return n ? assetOf(n) : null;
  };

  const send = async (lines: string[]): Promise<boolean> => {
    try {
      const r = await invoke<{ ok: boolean; output: string[] | string }>("edit", { lines });
      if (!r.ok) {
        const out = (Array.isArray(r.output) ? r.output : [r.output]).flatMap((l) => l.split("\n"));
        const e = out.find((l) => l.trim().startsWith("error:"));
        showError((e ? e.trim().slice(6) : out[out.length - 1] || "The edit failed").trim());
      }
      return r.ok;
    } catch (err) {
      showError(String(err));
      return false;
    }
  };

  /** One operation on the selection (or the whole sample). */
  const run = async (op: Op, value?: number | string) => {
    const a = asset(), n = sample();
    if (!a || !n) return;
    const e = editOf(op, sel, a.sr, value);
    if (!e) return;
    await send([sampleLine(n, e)]);
  };

  const button = (label: string, op: Op, key?: string) => {
    const b = el("button", "se-btn", label);
    b.dataset.op = op;
    if (key) b.title = key;
    b.addEventListener("click", () => void run(op));
    bar.append(b);
    return b;
  };
  button("Trim", "trim");
  button("Fade in", "fadein");
  button("Fade out", "fadeout");
  button("Reverse", "reverse");
  button("Normalize", "normalize");
  button("Silence", "silence");
  const gain = el("input", "se-num");
  gain.type = "number";
  gain.min = "-96";
  gain.max = "24";
  gain.step = "0.5";
  gain.value = "-3";
  gain.setAttribute("aria-label", "Gain in dB");
  const gbtn = el("button", "se-btn", "Gain");
  gbtn.dataset.op = "gain";
  gbtn.addEventListener("click", () => void run("gain", Number(gain.value)));
  gain.addEventListener("keydown", (e) => {
    e.stopPropagation();
    if (e.key === "Enter") void run("gain", Number(gain.value));
  });
  const note = el("select", "se-note");
  for (const n of NOTES) note.append(new Option(n, n));
  note.value = "C2";
  note.setAttribute("aria-label", "Note");
  const tbtn = el("button", "se-btn", "Tune");
  tbtn.dataset.op = "tune";
  tbtn.addEventListener("click", () => void run("tune", note.value));
  const grow = el("span", "se-grow");
  const zin = el("button", "se-btn", "+");
  const zout = el("button", "se-btn", "−");
  const fit = el("button", "se-btn", "Fit");
  zin.title = "Zoom in";
  zout.title = "Zoom out";
  const apply = el("button", "se-btn se-apply", "Apply");
  bar.append(gain, gbtn, note, tbtn, grow, zout, zin, fit, apply);

  const frames = () => asset()?.frames ?? 0;
  const setView = (v: View) => {
    view = v;
    draw();
  };
  zin.addEventListener("click", () => setView(zoomAt(view, frames(), W, W / 2, 2)));
  zout.addEventListener("click", () => setView(zoomAt(view, frames(), W, W / 2, 0.5)));
  fit.addEventListener("click", () => setView(viewOf(sel, frames())));

  apply.addEventListener("click", async () => {
    const n = sample(), s = song;
    if (!n || !s) return;
    const c = s.clips[clip];
    const have = s.samples && !Array.isArray(s.samples) ? Object.keys(s.samples) : [];
    const keep = (s.samples && !Array.isArray(s.samples) ? s.samples[n]?.edits ?? [] : []).at(-1)?.startsWith("chop ") ? sliceOf(c.sample) : "";
    const { lines } = applyLines(n, have, (name) => setLine(s, clip, `sample=${name}${keep}`));
    sel = null;
    await send(lines);
  });

  x.addEventListener("click", () => close());
  const key = (e: KeyboardEvent) => {
    const id = commandFor(e, "sample");
    if (!id) return;
    e.preventDefault();
    e.stopPropagation();
    const f = frames();
    if (id === "sample.close") close();
    else if (id === "sample.all") {
      sel = select(0, f, f);
      draw();
    } else if (id === "sample.trim") void run("trim");
    else if (id === "sample.silence") void run("silence");
    else if (id === "sample.reverse") void run("reverse");
    else if (id === "sample.normalize") void run("normalize");
    else if (id === "sample.zoomsel") setView(viewOf(sel, f));
    else if (id === "sample.zoomall") setView(whole(f));
  };
  root.addEventListener("keydown", key);

  // ---- the selection and the view
  const px = (e: MouseEvent) => e.clientX - cv.getBoundingClientRect().left;
  cv.addEventListener("pointerdown", (e) => {
    if (e.button !== 0 && e.button !== 1) return;
    cv.setPointerCapture(e.pointerId);
    root.focus();
    const f = frames();
    if (!f) return;
    const at = frameAt(view, W, px(e));
    const edge = e.button === 0 && sel ? edgeAt(sel, view, W, px(e)) : null;
    drag = { kind: e.button === 1 ? "pan" : edge ?? "new", from: at, x: px(e), v: view, moved: false };
  });
  cv.addEventListener("pointermove", (e) => {
    const f = frames();
    if (!drag || !f) {
      cv.style.cursor = sel && edgeAt(sel, view, W, px(e)) ? "ew-resize" : "crosshair";
      return;
    }
    if (Math.abs(px(e) - drag.x) > 2) drag.moved = true;
    if (drag.kind === "pan") view = panBy(drag.v, f, W, drag.x - px(e));
    else if (drag.kind === "new") sel = select(drag.from, frameAt(view, W, px(e)), f);
    else if (sel) sel = moveEdge(sel, drag.kind, frameAt(view, W, px(e)), f);
    draw();
  });
  const end = () => {
    if (drag && !drag.moved && drag.kind === "new") sel = null;
    drag = null;
    draw();
  };
  cv.addEventListener("pointerup", end);
  cv.addEventListener("pointercancel", end);
  cv.addEventListener(
    "wheel",
    (e) => {
      e.preventDefault();
      const f = frames();
      if (!f) return;
      if (e.shiftKey) setView(panBy(view, f, W, e.deltaY + e.deltaX));
      else setView(zoomAt(view, f, W, px(e), e.deltaY < 0 ? 1.25 : 0.8));
    },
    { passive: false },
  );

  // ---- drawing
  function draw() {
    const ctx = cv.getContext("2d");
    const a = asset(), n = sample();
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, W, H);
    const st = getComputedStyle(root);
    ctx.fillStyle = st.getPropertyValue("--shade").trim() || C.page;
    ctx.fillRect(0, 0, W, H);
    if (!a || !n) return;
    // the sample changed length (a trim, an undo): keep the view and the selection inside it
    if (a.frames !== framesSeen) {
      framesSeen = a.frames;
      view = view.len > a.frames || view.start + view.len > a.frames || view.len === 1 ? whole(a.frames) : view;
      sel = keepSel(sel, a.frames);
    }
    const sec = a.frames / a.sr;
    const spc = view.len / a.sr / W;
    const pk = peaksFor(n, view.len / W);
    const mid = H / 2, half = H / 2 - 2;
    if (pk) {
      const cols = new Float32Array(W * 2);
      waveColumns(pk, { start: 0, loop: false, reverse: false, gainDb: 0, fadeInMs: 0, fadeOutMs: 0 }, sec, view.start / a.sr, spc, W, cols);
      ctx.fillStyle = st.getPropertyValue("--accent-hi").trim() || C.accentHi;
      for (let i = 0; i < W; i++) {
        const lo = cols[2 * i], hi = cols[2 * i + 1];
        const top = mid - Math.min(1, hi) * half, bot = mid - Math.max(-1, lo) * half;
        ctx.fillRect(i, top, 1, Math.max(1, bot - top));
      }
    }
    ctx.fillStyle = alpha(C.onClip, 0.25);
    ctx.fillRect(0, mid, W, 1);
    if (sel) {
      const x0 = Math.max(0, xAt(view, W, sel.a)), x1 = Math.min(W, xAt(view, W, sel.b));
      if (x1 > x0) {
        ctx.fillStyle = alpha(C.hl, 0.22);
        ctx.fillRect(x0, 0, x1 - x0, H);
        ctx.fillStyle = C.hl;
        ctx.fillRect(Math.round(x0), 0, 1, H);
        ctx.fillRect(Math.round(x1) - 1, 0, 1, H);
      }
    }
    info.textContent = sel ? `${shown(sel.a, a.sr)} – ${shown(sel.b, a.sr)}  (${shown(sel.b - sel.a, a.sr)})` : shown(a.frames, a.sr);
    refreshButtons();
  }

  function refreshButtons() {
    const a = asset(), n = sample();
    for (const b of bar.querySelectorAll<HTMLButtonElement>("button[data-op]")) {
      const op = b.dataset.op as Op;
      b.disabled = !a || !can(op, sel);
    }
    const s = song;
    const edits = n && s?.samples && !Array.isArray(s.samples) ? s.samples[n]?.edits ?? [] : [];
    apply.disabled = !a || !edits.length;
    title.textContent = n ?? "";
  }

  // the playlist's song changed (an edit, undo): the clip may play another sample now
  const refresh = () => {
    const c = song?.clips[clip];
    if (!song || !c || c.notes != null) return close();
    sel = null;
    framesSeen = -1;
    draw();
  };
  const unwatch = onPeaks(draw);
  window.addEventListener("themechange", draw);

  function close() {
    unwatch();
    window.removeEventListener("themechange", draw);
    root.remove();
    if (win && win.root === root) win = null;
  }

  document.body.append(root);
  // a start that is a little off the top-left, so the playlist stays in view
  root.style.left = `${Math.max(8, (window.innerWidth - (W + 24)) / 2)}px`;
  root.style.top = `${Math.max(8, window.innerHeight * 0.18)}px`;
  draw();
  root.focus();
  return { root, clip, close, refresh };
}
