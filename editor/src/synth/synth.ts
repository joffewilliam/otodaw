// The synth window (docs/editor.md, "Synth window"): one built-in synth track's screen, in a window
// of its own (label `synth-<n>`, src/popmode.ts). Every synth parameter has one control on it;
// the screens draw the real oscillators, filters, shaper, envelope, LFOs and output level. A
// change is one command batch through `edit` (one undo step), heard while it is dragged through
// `instrument_preview`. The window follows the song (the agent, undo, other panels) and closes when
// the track stops playing the synth. The logic is in synth_model.ts and wave.ts; the look in
// skin.ts and synth.css.
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { showOnTop } from "../popup";
import { touch, type Touch } from "../mixer/autorec";
import { learnControl } from "../recording/midi";
import { Meter, meterPos } from "../mixer/model";
import { errorLine } from "../browser/drops_model";
import { current, instrumentLane, panelKey, show, valueLine, valueOf, type Current, type Info, type Param } from "../rack/instrument_model";
import {
  ENV, ENV_NAMES, FACE_W, KEY_HI, KEY_LO, O, P, ROWS, amountBar, amountDrag, bendAt, bpmAt, choiceIndex, choiceLabels, choiceValue, ctlOf,
  dragPos, env, envDrag, envGeom, envHandles, envPath, filterCurve, followKey, keyLayout, knobAngle, knobPos, knobValue, labelOf, lfo, lfoCurve,
  lfoHz, lfoValue, mm, osc, path, presetChange, presetList, presetName, presetStep, renamedTo, shaperCurve, subNoisePoints, trackColour, velocityAt,
  wheelAt, wheelValue, xOfFreq, yOfDb, type Block, type Item, type Section, type SynthSong,
} from "./synth_model";
import { loadTables, oscPoints, tableAt, type Tables } from "./wave";
import { applySkin, setTrackColour } from "./skin";
import "./synth.css";

type Levels = { outputs: Record<string, number> };

const FOLLOW_MS = 250;
const LEVEL_MS = 50;
/** Live previews and wheel moves go out at most this often. */
const SEND_MS = 16;
/** A wheel turn is one change once the wheel rests this long. */
const WHEEL_REST_MS = 400;

// ------------------------------------------------------------------ state

let track = "";
let song: SynthSong | null = null;
let version = -1;
let cur: Current = { kind: "samples" };
let info: Info | null = null;
const byId = new Map<number, Param>();
let tables: Tables = [];
let colour = "";
let sr = 48000;
let pos = 0;
let bpm = 120;
let shownKey = "";
/** The envelope the envelope section shows (0 amp, 1, 2). */
let envShown = 0;
/** Values a gesture is making: shown in place of the song's until its change is read back. */
const held = new Map<number, { v: number; token: number }>();
let tokens = 0;

const infoCache = new Map<string, Info>();
async function infoFor(preset: string): Promise<Info> {
  let i = infoCache.get(preset);
  if (!i) {
    i = await invoke<Info>("builtin_instrument", { kind: "synth", preset });
    infoCache.set(preset, i);
  }
  return i;
}

/** The value a parameter shows: a held one, else the song's (set, else the preset's, else its default). */
function val(id: number): number {
  const h = held.get(id);
  if (h) return h.v;
  const p = byId.get(id);
  return p && info ? valueOf(cur, info, p) : 0;
}

// ------------------------------------------------------------------ small helpers

function el<K extends keyof HTMLElementTagNameMap>(tag: K, cls = "", text = ""): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text) e.textContent = text;
  return e;
}

const SVG = "http://www.w3.org/2000/svg";
function svg(viewBox = "0 0 300 100", stretch = true): SVGSVGElement {
  const s = document.createElementNS(SVG, "svg");
  s.setAttribute("viewBox", viewBox);
  if (stretch) s.setAttribute("preserveAspectRatio", "none");
  return s;
}
const f1 = (n: number) => n.toFixed(1);
const GRID = `<path class="sy-gr" d="M0 50H300M75 0V100M150 0V100M225 0V100M0 25H300M0 75H300"/>`;

function closeWindow() {
  void getCurrentWindow().close().catch(() => {});
}

// ------------------------------------------------------------------ the shared readout

let readEl: HTMLElement;
let readName: HTMLSpanElement;
let readValue: HTMLElement;
let readTimer = 0;
/** Show a control's name and value in the head's readout. */
function showRead(p: Param | null, v = 0) {
  clearTimeout(readTimer);
  readEl.title = "";
  readName.textContent = p ? p.name : "";
  readValue.textContent = p ? show(p, v) : "";
}
function showProblem(text: string) {
  showRead(null);
  readName.textContent = text;
  readEl.title = text;
  readTimer = window.setTimeout(() => showRead(null), 6000);
}

// ------------------------------------------------------------------ sending changes

let queue: Promise<unknown> = Promise.resolve();
const songVersion = async () => (await invoke<{ song_version?: number }>("state")).song_version ?? -1;

/** Send one batch (one undo step), wait until the song has it (up to 2 s), and read it. */
function send(lines: string[]): Promise<boolean> {
  if (!lines.length) return Promise.resolve(true);
  const run = queue.then(async () => {
    const before = await songVersion().catch(() => -1);
    let ok = false;
    try {
      const r = await invoke<{ ok: boolean; output: string[] }>("edit", { lines });
      ok = r.ok;
      if (!ok) showProblem(errorLine(r.output));
    } catch (err) {
      showProblem(String(err));
    }
    if (ok && before >= 0) {
      const t0 = performance.now();
      while (performance.now() - t0 < 2000 && (await songVersion().catch(() => before)) === before) await new Promise((r) => setTimeout(r, 40));
    }
    await readSong().catch(() => {});
    return ok;
  });
  queue = run.catch(() => {});
  return run;
}

const lastPreview = new Map<number, { at: number; timer: number }>();
/** Let the engine play `v` for `id` now, before it is in the song (at most every SEND_MS). */
function preview(id: number, v: number) {
  const now = performance.now();
  const l = lastPreview.get(id) ?? { at: 0, timer: 0 };
  clearTimeout(l.timer);
  const go = () => {
    l.at = performance.now();
    void invoke<boolean>("instrument_preview", { track, id, value: v }).catch(() => {});
  };
  if (now - l.at >= SEND_MS) go();
  else l.timer = window.setTimeout(go, SEND_MS - (now - l.at));
  lastPreview.set(id, l);
}

/** Hold `v` for `id` while a gesture makes it; returns the token that lets it go. */
function hold(id: number, v: number, token: number) {
  held.set(id, { v, token });
}
function letGo(ids: number[], token: number) {
  for (const id of ids) if (held.get(id)?.token === token) held.delete(id);
}

/** A gesture is over: send its values as one batch (the ones automation record didn't take),
 * then show the song's values. A failed change plays the song's value again. */
async function commit(changes: { p: Param; v: number | null; rec?: Touch | null }[], token: number) {
  const lines: string[] = [];
  for (const c of changes) {
    const recorded = c.rec ? await c.rec.release() : false;
    if (!recorded) lines.push(valueLine(track, c.p, c.v));
  }
  const ok = await send(lines);
  letGo(changes.map((c) => c.p.id), token);
  if (!ok) for (const c of changes) preview(c.p.id, val(c.p.id));
  applyValues();
}

// ------------------------------------------------------------------ controls

type Control = { p: Param; root: HTMLElement; set(v: number): void };
const controls = new Map<number, Control>();
type Display = { deps: number[] | null; draw(): void };
const displays: Display[] = [];

function redraw(id: number | null) {
  for (const d of displays) if (id == null || d.deps == null || d.deps.includes(id)) d.draw();
  if (id == null || dimDeps.has(id)) dims();
}

/** Every control and screen from the values now. */
function applyValues() {
  for (const c of controls.values()) c.set(val(c.p.id));
  redraw(null);
}

/** A value changed by a gesture: the control, the screens that draw it, the readout, the sound. */
function moved(id: number, v: number, token: number) {
  hold(id, v, token);
  controls.get(id)?.set(v);
  redraw(id);
  const p = byId.get(id);
  if (p) showRead(p, v);
  preview(id, v);
}

/** The common mouse parts of a control: the readout on hover, right-click for MIDI learn. */
function wire(root: HTMLElement, p: Param) {
  root.addEventListener("pointerenter", () => showRead(p, val(p.id)));
  root.addEventListener("pointerleave", () => !root.classList.contains("on") && showRead(null));
  root.addEventListener("contextmenu", (e) => {
    e.preventDefault();
    void learnControl(track, p.name);
  });
}

/** Drag a value: `next` gives the value for the pointer's travel (dx, dy in screen px, fine). */
function dragValue(e: PointerEvent, root: HTMLElement, p: Param, next: (v0: number, dx: number, dy: number, fine: boolean) => number) {
  if (e.button !== 0) return;
  e.preventDefault();
  root.setPointerCapture(e.pointerId);
  root.classList.add("on");
  const token = ++tokens;
  const start = val(p.id);
  // Ctrl pressed or let go in a drag: go on from where the value is, at the new speed
  let anchor = { v: start, x: e.clientX, y: e.clientY, fine: e.ctrlKey };
  let v = start;
  hold(p.id, v, token);
  const rec = touch(instrumentLane(track, p), start, p.min, p.max);
  showRead(p, v);
  const move = (ev: PointerEvent) => {
    if (ev.ctrlKey !== anchor.fine) anchor = { v, x: ev.clientX, y: ev.clientY, fine: ev.ctrlKey };
    const nv = next(anchor.v, ev.clientX - anchor.x, ev.clientY - anchor.y, anchor.fine);
    if (nv === v) return;
    v = nv;
    moved(p.id, v, token);
    rec.move(v);
  };
  const up = () => {
    root.removeEventListener("pointermove", move);
    root.removeEventListener("pointerup", up);
    root.removeEventListener("pointercancel", up);
    root.classList.remove("on");
    if (v === start) {
      void rec.release();
      letGo([p.id], token);
      return;
    }
    void commit([{ p, v, rec }], token);
  };
  root.addEventListener("pointermove", move);
  root.addEventListener("pointerup", up);
  root.addEventListener("pointercancel", up);
}

/** A wheel turn: steps the value now and sends one change once the wheel rests. */
function wheelTurns(root: HTMLElement, p: Param) {
  let rest = 0;
  let token = 0;
  root.addEventListener("wheel", (e) => {
    e.preventDefault();
    if (!e.deltaY) return;
    if (!rest) token = ++tokens;
    const v = wheelValue(p, val(p.id), e.deltaY < 0 ? 1 : -1, e.ctrlKey);
    moved(p.id, v, token);
    clearTimeout(rest);
    const t = token;
    rest = window.setTimeout(() => {
      rest = 0;
      void commit([{ p, v: val(p.id) }], t);
    }, WHEEL_REST_MS);
  }, { passive: false });
}

function knob(p: Param, section: string, size: number): HTMLElement {
  const root = el("div", "sy-k");
  const w = el("div", "sy-kw");
  w.style.width = `${size}px`;
  w.style.height = `${size}px`;
  // the printed scale: 11 ticks from -135 to 135 degrees, every fifth longer
  const s = svg(`0 0 ${size + 10} ${size + 10}`, false);
  const c = size / 2 + 5;
  let ticks = "";
  for (let j = 0; j <= 10; j++) {
    const a = ((-135 + 27 * j) * Math.PI) / 180, r1 = size / 2 + 4.5, r2 = size / 2 + (j % 5 ? 2.5 : 1.5);
    ticks += `<line class="sy-tk" x1="${f1(c + r1 * Math.sin(a))}" y1="${f1(c - r1 * Math.cos(a))}" x2="${f1(c + r2 * Math.sin(a))}" y2="${f1(c - r2 * Math.cos(a))}"/>`;
  }
  s.innerHTML = ticks;
  const body = el("i", "sy-body");
  const ptr = el("i", "sy-ptr");
  ptr.append(el("b"));
  w.append(s, body, ptr);
  root.append(w, el("span", "sy-lab", labelOf(section, p.name)));
  wire(root, p);
  root.addEventListener("pointerdown", (e) => dragValue(e, root, p, (v0, _dx, dy, fine) => knobValue(p, dragPos(knobPos(p, v0), dy, fine))));
  root.addEventListener("dblclick", () => void send([valueLine(track, p, null)]));
  wheelTurns(root, p);
  controls.set(p.id, { p, root, set: (v) => (ptr.style.transform = `rotate(${f1(knobAngle(knobPos(p, v)))}deg)`) });
  return root;
}

function toggle(p: Param, label: string, onClick?: () => void): HTMLElement {
  const root = el("div", "sy-sw");
  root.append(el("i"), el("span", "", label));
  wire(root, p);
  root.addEventListener("click", () => {
    if (onClick) return onClick();
    const token = ++tokens;
    const v = val(p.id) >= 0.5 ? 0 : 1;
    moved(p.id, v, token);
    void commit([{ p, v }], token);
  });
  controls.set(p.id, { p, root, set: (v) => root.classList.toggle("on", v >= 0.5) });
  return root;
}

let openList: { box: HTMLElement; close: () => void } | null = null;

/** A pick list under `anchor`; `pick` gets the index. */
function list(anchor: HTMLElement, items: string[], on: number, pick: (i: number) => void) {
  openList?.close();
  const box = el("div", "menu sy-list");
  items.forEach((t, i) => {
    const it = el("div", `mitem${i === on ? " on" : ""}`, t);
    it.addEventListener("pointerenter", () => it.classList.add("hot"));
    it.addEventListener("pointerleave", () => it.classList.remove("hot"));
    it.addEventListener("click", () => {
      close();
      pick(i);
    });
    box.append(it);
  });
  const away = (e: Event) => !box.contains(e.target as Node) && close();
  const key = (e: KeyboardEvent) => e.key === "Escape" && (e.preventDefault(), close());
  const close = () => {
    box.remove();
    window.removeEventListener("pointerdown", away, true);
    window.removeEventListener("keydown", key, true);
    window.removeEventListener("blur", close);
    if (openList?.box === box) openList = null;
  };
  showOnTop(box);
  const r = anchor.getBoundingClientRect();
  const b = box.getBoundingClientRect();
  box.style.left = `${Math.max(4, Math.min(innerWidth - b.width - 4, r.left))}px`;
  box.style.top = `${r.bottom + 2 + b.height > innerHeight - 4 ? Math.max(4, r.top - 2 - b.height) : r.bottom + 2}px`;
  box.querySelector<HTMLElement>(".mitem.on")?.scrollIntoView({ block: "nearest" });
  window.addEventListener("pointerdown", away, true);
  window.addEventListener("keydown", key, true);
  window.addEventListener("blur", close);
  openList = { box, close };
}

/** A readout window for a choice; `label` "" leaves the printed label out (a section's type, whose
 * title says what it is). */
function choice(p: Param, label: string): HTMLElement {
  const labels = choiceLabels(p) ?? [];
  const win = el("button", "sy-win");
  const text = el("span");
  win.append(text, el("em", "", "▾"));
  win.title = p.name;
  let root: HTMLElement = win;
  if (label) {
    root = el("div", "sy-ch");
    root.append(win, el("span", "sy-lab", label));
  }
  wire(win, p);
  win.addEventListener("click", () => {
    list(win, labels, choiceIndex(p, val(p.id)), (i) => {
      const v = choiceValue(p, i);
      if (v === val(p.id)) return;
      const token = ++tokens;
      moved(p.id, v, token);
      void commit([{ p, v }], token);
    });
  });
  controls.set(p.id, { p, root, set: (v) => (text.textContent = labels[choiceIndex(p, v)] ?? show(p, v)) });
  return root;
}

function amount(p: Param): HTMLElement {
  const root = el("span", "sy-amt");
  const fill = el("i");
  root.append(fill);
  wire(root, p);
  root.addEventListener("pointerdown", (e) => {
    const width = root.getBoundingClientRect().width;
    dragValue(e, root, p, (v0, dx, _dy, fine) => amountDrag(v0, dx, width, fine));
  });
  root.addEventListener("dblclick", () => void send([valueLine(track, p, null)]));
  wheelTurns(root, p);
  controls.set(p.id, {
    p, root,
    set: (v) => {
      const b = amountBar(v);
      fill.style.left = `${b.left}%`;
      fill.style.width = `${b.width}%`;
    },
  });
  return root;
}

/** The control for a parameter, by what it is. */
function control(it: Item, section: string, inHead: boolean): HTMLElement | null {
  const p = byId.get(it.id);
  if (!p) return null;
  const c = ctlOf(p);
  if (c === "switch") return toggle(p, labelOf(section, p.name));
  if (c === "choice") return choice(p, inHead ? "" : labelOf(section, p.name));
  if (c === "amount") return amount(p);
  return knob(p, section, it.size ?? 28);
}

// ------------------------------------------------------------------ dimmed controls

/** Controls that do nothing in the setting now are dimmed: the shape and pulse width in wavetable
 * mode, the table and position in classic mode, the pulse width away from the square, the FM
 * amount with no FM source, a mod slot with no source or no target. */
const dimDeps = new Set<number>();
for (let o = 0; o < 3; o++) for (const k of [O.ON, O.MODE, O.SHAPE, O.FM_FROM]) dimDeps.add(osc(o, k));
for (let s = 0; s < 8; s++) for (const k of [0, 1]) dimDeps.add(mm(s, k));
const mmRows: HTMLElement[][] = [];
const sectionEls = new Map<string, HTMLElement>();

function dims() {
  const dim = (id: number, on: boolean) => controls.get(id)?.root.classList.toggle("idle", on);
  for (let o = 0; o < 3; o++) {
    const wt = Math.round(val(osc(o, O.MODE))) === 1;
    dim(osc(o, O.SHAPE), wt);
    dim(osc(o, O.PW), wt || Math.round(val(osc(o, O.SHAPE))) !== 3);
    dim(osc(o, O.TABLE), !wt);
    dim(osc(o, O.POS), !wt);
    dim(osc(o, O.FM), Math.round(val(osc(o, O.FM_FROM))) === 0);
    sectionEls.get(`osc${o}`)?.classList.toggle("off", val(osc(o, O.ON)) < 0.5);
  }
  mmRows.forEach((cells, s) => {
    const none = Math.round(val(mm(s, 0))) === 0 || Math.round(val(mm(s, 1))) === 0;
    for (const c of cells) c.classList.toggle("none", none);
  });
}

// ------------------------------------------------------------------ screens

function screen(h: number): { box: HTMLElement; s: SVGSVGElement } {
  const box = el("div", "sy-d");
  box.style.height = `${h}px`;
  const s = svg();
  box.append(s);
  return { box, s };
}

function oscScreen(o: number, h: number): HTMLElement {
  const { box, s } = screen(h);
  const k = (x: number) => osc(o, x);
  displays.push({
    deps: [k(O.MODE), k(O.SHAPE), k(O.TABLE), k(O.POS), k(O.PW)],
    draw() {
      const mode = Math.round(val(k(O.MODE)));
      const t = tables[Math.round(val(k(O.TABLE)))];
      if (mode === 1 && t && t.frames.length) {
        s.innerHTML = tableStack(t.frames, val(k(O.POS)));
        return;
      }
      // two cycles of the classic shape (a table that isn't loaded draws a flat line)
      const pts = oscPoints(mode, val(k(O.SHAPE)), val(k(O.TABLE)), val(k(O.POS)), val(k(O.PW)), tables, 150);
      const line: [number, number][] = [];
      for (let i = 0; i <= 300; i++) line.push([i, 50 - pts[i % 150] * 34]);
      const d = path(line);
      s.innerHTML = `${GRID}<path class="sy-fill" d="${d}L300 50L0 50Z"/><path class="sy-tr" d="${d}"/>`;
    },
  });
  return box;
}

/** A wavetable as a stack of its frames, back to front, with the frame at the position lit where it
 * sits in the stack. */
function tableStack(frames: number[][], posn: number): string {
  const F = frames.length;
  const step = F > 1 ? 1 / (F - 1) : 1;
  const at = Math.min(1, Math.max(0, posn)) * Math.max(0, F - 1);
  const frame = (f: number, wave: (q: number) => number, lit: boolean) => {
    const x0 = 24 + f * (90 / Math.max(1, F - 1)), y0 = 84 - f * (58 / Math.max(1, F - 1));
    const pts: [number, number][] = [];
    for (let i = 0; i <= 72; i++) pts.push([x0 + (i / 72) * 170, y0 - wave(i / 72) * 13]);
    const d = path(pts);
    return `<path class="sy-mask" d="${d}L${f1(x0 + 170)} ${f1(y0 + 18)}L${f1(x0)} ${f1(y0 + 18)}Z"/><path class="sy-tr${lit ? "" : " dim"}" d="${d}"/>`;
  };
  let out = "";
  for (let f = F - 1; f >= 0; f--) {
    if (at > f && at < f + 1) out += frame(at, (q) => tableAt(frames, posn, q), true);
    out += frame(f, (q) => tableAt(frames, f * step, q), at === f);
  }
  return out;
}

function subScreen(h: number): HTMLElement {
  const { box, s } = screen(h);
  displays.push({
    deps: [P.SUB_LEVEL, P.SUB_OCT, P.SUB_SHAPE, P.NOISE, P.NOISE_COLOR],
    draw() {
      const pts = subNoisePoints(val(P.SUB_LEVEL), val(P.SUB_OCT), val(P.SUB_SHAPE), val(P.NOISE), val(P.NOISE_COLOR));
      s.innerHTML = `${GRID}<path class="sy-tr" d="${path(pts.map((y, i) => [(i / (pts.length - 1)) * 300, 50 - Math.max(-1.4, Math.min(1.4, y)) * 34]))}"/>`;
    },
  });
  return box;
}

function filterScreen(n: number, h: number): HTMLElement {
  const { box, s } = screen(h);
  const [type, cut, res] = n === 0 ? [P.F1_TYPE, P.F1_CUT, P.F1_RES] : [P.F2_TYPE, P.F2_CUT, P.F2_RES];
  displays.push({
    deps: [type, cut, res],
    draw() {
      const t = Math.round(val(type));
      const c = filterCurve(t, val(cut), val(res), sr);
      // the frequency grid: 100 Hz, 1 kHz, 10 kHz; the 0 dB line
      const grid = [100, 1000, 10000].map((f) => `M${f1(xOfFreq(f) * 300)} 0V100`).join("") + `M0 ${f1(yOfDb(0))}H300`;
      s.innerHTML = `<path class="sy-gr" d="${grid}"/>${t ? `<path class="sy-cut" d="M${f1(c.cut)} 0V100"/>` : ""}<path class="sy-fill" d="${c.d}L300 104L0 104Z"/><path class="sy-tr" d="${c.d}"/>`;
    },
  });
  return box;
}

function shaperScreen(h: number): HTMLElement {
  const { box, s } = screen(h);
  displays.push({
    deps: [P.SHAPER, P.SHAPER_DRIVE, P.SHAPER_MIX],
    draw() {
      s.innerHTML = `${GRID}<path class="sy-gr" d="M0 90L300 10"/><path class="sy-tr" d="${shaperCurve(val(P.SHAPER), val(P.SHAPER_DRIVE), val(P.SHAPER_MIX))}"/>`;
    },
  });
  return box;
}

function voiceScreen(h: number): HTMLElement {
  const { box, s } = screen(h);
  displays.push({
    deps: [P.VOICES, P.MONO],
    draw() {
      const n = val(P.MONO) >= 0.5 ? 1 : Math.round(val(P.VOICES));
      let o = "";
      for (let i = 0; i < 32; i++) o += `<rect class="sy-bar${i < n ? "" : " off"}" x="${f1(6 + i * 9.06)}" y="${i < n ? 22 : 62}" width="6" height="${i < n ? 56 : 16}" rx="1.5"/>`;
      s.innerHTML = o;
    },
  });
  return box;
}

// the output level: the amp screen and the head's meter
const meter = new Meter();
let ampLevel: SVGRectElement | null = null;
let ampHold: SVGLineElement | null = null;
let headMeter: HTMLElement;
let hasLevel = false;

function ampScreen(h: number): HTMLElement {
  const { box, s } = screen(h);
  // a scale in dB along the bottom; the level and the held peak are set by showLevel
  let ticks = "";
  for (const db of [-48, -36, -24, -12, -6, 0]) {
    const x = 10 + meterPos(db) * 280;
    ticks += `<path class="sy-tick" d="M${f1(x)} 70V84"/>`;
  }
  s.innerHTML = `${ticks}<rect class="sy-lvl" x="10" y="34" width="0" height="26" rx="2"/><line class="sy-hold" x1="10" x2="10" y1="30" y2="64"/>`;
  ampLevel = s.querySelector("rect");
  ampHold = s.querySelector("line");
  return box;
}

function showLevel() {
  const lv = hasLevel ? meterPos(meter.db) : 0;
  const hd = hasLevel ? meterPos(meter.hold) : 0;
  ampLevel?.setAttribute("width", f1(lv * 280));
  ampHold?.setAttribute("x1", f1(10 + hd * 280));
  ampHold?.setAttribute("x2", f1(10 + hd * 280));
  if (ampHold) ampHold.style.display = hasLevel && hd > 0 ? "" : "none";
  headMeter.classList.toggle("has", hasLevel && hd > 0);
  (headMeter.firstElementChild as HTMLElement).style.width = `${(lv * 100).toFixed(1)}%`;
  (headMeter.lastElementChild as HTMLElement).style.left = `${(hd * 100).toFixed(1)}%`;
}

// the envelope with its four handles
function envScreen(h: number): HTMLElement {
  const { box, s } = screen(h);
  const handles = [0, 1, 2, 3].map((i) => {
    const d = el("i", "sy-hd");
    box.append(d);
    d.addEventListener("pointerdown", (e) => dragHandle(e, d, i, box));
    d.addEventListener("contextmenu", (e) => e.preventDefault());
    return d;
  });
  const geom = () => {
    const pa = byId.get(env(envShown, 0)), pd = byId.get(env(envShown, 1)), pr = byId.get(env(envShown, 3));
    if (!pa || !pd || !pr) return null;
    return envGeom(knobPos(pa, val(pa.id)), knobPos(pd, val(pd.id)), val(env(envShown, 2)), knobPos(pr, val(pr.id)));
  };
  displays.push({
    deps: null,
    draw() {
      const g = geom();
      if (!g) return;
      const sus = val(env(envShown, 2));
      const d = envPath(g, sus);
      s.innerHTML = `${GRID}<path class="sy-fill" d="${d}L${f1(g.xr)} 100L${ENV.x0} 100Z"/><path class="sy-tr" d="${d}"/>`;
      envHandles(g).forEach(([x, y], i) => {
        handles[i].style.left = `${(x / 300) * 100}%`;
        handles[i].style.top = `${y}%`;
      });
    },
  });
  /** A handle dragged: the stages it moves change together, as one change on release. */
  function dragHandle(e: PointerEvent, d: HTMLElement, i: number, area: HTMLElement) {
    if (e.button !== 0) return;
    e.preventDefault();
    d.setPointerCapture(e.pointerId);
    d.classList.add("on");
    const token = ++tokens;
    const e0 = envShown;
    const which = [[0], [1, 2], [2], [3]][i].map((k) => byId.get(env(e0, k))).filter((p): p is Param => !!p);
    const start = new Map(which.map((p) => [p.id, val(p.id)]));
    const recs = new Map(which.map((p) => [p.id, touch(instrumentLane(track, p), val(p.id), p.min, p.max)]));
    const g0 = geom();
    const move = (ev: PointerEvent) => {
      if (!g0) return;
      const r = area.getBoundingClientRect();
      const x = ((ev.clientX - r.left) / r.width) * 300, y = ((ev.clientY - r.top) / r.height) * 100;
      const n = envDrag(i, g0, x, y);
      // the handle gives knob positions (times) and the sustain level (0..1, a straight scale)
      const set = (k: number, pos: number | undefined) => {
        const p = byId.get(env(e0, k));
        if (!p || pos == null) return;
        const nv = knobValue(p, pos);
        if (nv === val(p.id)) return;
        moved(p.id, nv, token);
        recs.get(p.id)?.move(nv);
      };
      set(0, n.a);
      set(1, n.d);
      set(2, n.s);
      set(3, n.r);
    };
    const up = () => {
      d.removeEventListener("pointermove", move);
      d.removeEventListener("pointerup", up);
      d.removeEventListener("pointercancel", up);
      d.classList.remove("on");
      const changed = which.filter((p) => val(p.id) !== start.get(p.id));
      for (const p of which) if (!changed.includes(p)) void recs.get(p.id)?.release();
      if (!changed.length) return letGo(which.map((p) => p.id), token);
      void commit(changed.map((p) => ({ p, v: val(p.id), rec: recs.get(p.id) })), token);
    };
    d.addEventListener("pointermove", move);
    d.addEventListener("pointerup", up);
    d.addEventListener("pointercancel", up);
  }
  return box;
}

// the LFOs: the shape, and a dot going round at the LFO's rate
const lfoDots: { l: number; dot: HTMLElement; phase: number }[] = [];
function lfoScreen(l: number, h: number): HTMLElement {
  const { box, s } = screen(h);
  const dot = el("i", "sy-dot");
  box.append(dot);
  lfoDots.push({ l, dot, phase: 0 });
  displays.push({
    deps: [lfo(l, 0)],
    draw() {
      const d = lfoCurve(val(lfo(l, 0)));
      s.innerHTML = `${GRID}<path class="sy-fill" d="${d}L300 50L0 50Z"/><path class="sy-tr" d="${d}"/>`;
    },
  });
  return box;
}

let lastFrame = 0;
function animate(t: number) {
  requestAnimationFrame(animate);
  const dt = lastFrame ? Math.min(0.1, (t - lastFrame) / 1000) : 0;
  lastFrame = t;
  if (document.hidden || !info) return;
  for (const d of lfoDots) {
    const sync = byId.get(lfo(d.l, 2));
    const label = sync ? (choiceLabels(sync) ?? [])[choiceIndex(sync, val(sync.id))] ?? "off" : "off";
    d.phase = (d.phase + dt * lfoHz(val(lfo(d.l, 1)), label, bpm)) % 1;
    d.dot.style.left = `${d.phase * 50}%`;
    d.dot.style.top = `${50 - lfoValue(val(lfo(d.l, 0)), d.phase) * 36}%`;
  }
}

// ------------------------------------------------------------------ the face

let face: HTMLElement;
let tape: HTMLElement;
let presetName_: HTMLElement;
const envSets: HTMLElement[] = [];
const envSwitches: HTMLElement[] = [];

function block(b: Block, s: Section): HTMLElement | null {
  if (b.t === "display") {
    switch (b.d) {
      case "osc": return oscScreen(b.n ?? 0, b.h);
      case "sub": return subScreen(b.h);
      case "filter": return filterScreen(b.n ?? 0, b.h);
      case "shaper": return shaperScreen(b.h);
      case "amp": return ampScreen(b.h);
      case "voice": return voiceScreen(b.h);
      case "env": return envScreen(b.h);
      case "lfo": return lfoScreen(b.n ?? 0, b.h);
    }
  }
  if (b.t === "row") {
    const r = el("div", b.cols ? "sy-r" : "sy-r flow");
    for (const it of b.items) {
      const c = control(it, s.key, false);
      if (c) r.append(c);
    }
    return r;
  }
  if (b.t === "env") {
    const wrap = el("div");
    for (let e = 0; e < 3; e++) {
      const r = el("div", "sy-r");
      for (let k = 0; k < 4; k++) {
        const c = control({ id: env(e, k), size: 34 }, s.key, false);
        if (c) r.append(c);
      }
      r.hidden = e !== envShown;
      envSets.push(r);
      wrap.append(r);
    }
    return wrap;
  }
  // the mod matrix
  const g = el("div", "sy-mm");
  g.append(el("u"), el("u", "", "Source"), el("u"), el("u", "", "Target"), el("u", "", "Amount"));
  for (let m = 0; m < 8; m++) {
    const cells: HTMLElement[] = [el("s", "", String(m + 1))];
    const src = byId.get(mm(m, 0)), dst = byId.get(mm(m, 1)), amt = byId.get(mm(m, 2));
    if (src) cells.push(choice(src, ""));
    cells.push(el("s", "", "▶"));
    if (dst) cells.push(choice(dst, ""));
    if (amt) cells.push(amount(amt));
    g.append(...cells);
    mmRows.push(cells);
  }
  return g;
}

function showEnv(e: number) {
  envShown = e;
  envSets.forEach((r, i) => (r.hidden = i !== e));
  envSwitches.forEach((w, i) => w.classList.toggle("on", i === e));
  redraw(null);
}

function sectionEl(s: Section): HTMLElement {
  const box = el("section", "sy-b");
  box.style.flex = `${s.w} 1 0`;
  const head = el("header");
  head.append(el("h4", "", s.title));
  for (const it of s.head) {
    const c = control(it, s.key, true);
    if (c) head.append(c);
  }
  if (s.key === "env") {
    // which envelope the section shows (not a sound setting)
    ENV_NAMES.forEach((n, e) => {
      const w = el("div", `sy-sw${e === envShown ? " on" : ""}`);
      w.append(el("i"), el("span", "", n));
      w.addEventListener("click", () => showEnv(e));
      envSwitches.push(w);
      head.append(w);
    });
  }
  box.append(head);
  for (const b of s.blocks) {
    const c = block(b, s);
    if (c) box.append(c);
  }
  sectionEls.set(s.key, box);
  return box;
}

function headEl(): HTMLElement {
  const head = el("div", "sy-head");
  const id = el("div", "sy-id");
  tape = el("div", "sy-tape");
  id.append(el("em", "sy-brand", "otodaw"), el("span", "sy-model", "Synth"), tape);
  const pre = el("div", "sy-pre");
  const prev = el("button", "sy-arrow", "◀");
  const next = el("button", "sy-arrow", "▶");
  presetName_ = el("button", "sy-name");
  prev.title = "Previous preset";
  next.title = "Next preset";
  const go = (preset: string) => {
    if (cur.kind === "synth" && preset !== cur.preset) void send([presetChange(track, preset)]);
  };
  prev.addEventListener("click", () => info && cur.kind === "synth" && go(presetStep(info.presets, cur.preset, -1)));
  next.addEventListener("click", () => info && cur.kind === "synth" && go(presetStep(info.presets, cur.preset, 1)));
  presetName_.addEventListener("click", () => {
    if (!info || cur.kind !== "synth") return;
    const all = presetList(info.presets);
    list(presetName_, all.map(presetName), all.indexOf(cur.preset), (i) => go(all[i]));
  });
  pre.append(prev, presetName_, next);
  readEl = el("div", "sy-read");
  readName = el("span");
  readValue = el("b");
  readEl.append(readName, readValue);
  headMeter = el("div", "sy-meter");
  headMeter.append(el("i"), el("b"));
  headMeter.title = "Level";
  head.append(id, pre, readEl, el("i", "sy-grow"), headMeter);
  return head;
}

// keyboard and wheels
function keysEl(): HTMLElement {
  const keys = el("div", "sy-keys");
  const { white, black } = keyLayout(KEY_LO, KEY_HI);
  for (const k of white) {
    const i = el("i");
    i.dataset.key = String(k);
    keys.append(i);
  }
  for (const b of black) {
    const u = el("u");
    u.dataset.key = String(b.key);
    u.style.left = `${(b.x * 100 - 0.95).toFixed(2)}%`;
    keys.append(u);
  }
  let down: number | null = null;
  const at = (e: PointerEvent): { key: number; vel: number } | null => {
    const t = (document.elementFromPoint(e.clientX, e.clientY) as HTMLElement | null)?.closest<HTMLElement>("[data-key]");
    if (!t || !keys.contains(t)) return null;
    const r = t.getBoundingClientRect();
    return { key: Number(t.dataset.key), vel: velocityAt((e.clientY - r.top) / r.height) };
  };
  const play = (key: number, vel: number, on: boolean) => {
    keys.querySelector(`[data-key="${key}"]`)?.classList.toggle("on", on);
    void invoke<boolean>("audition_key", { track, key, velocity: vel, on }).catch(() => {});
  };
  keys.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    keys.setPointerCapture(e.pointerId);
    const k = at(e);
    if (!k) return;
    down = k.key;
    play(k.key, k.vel, true);
  });
  keys.addEventListener("pointermove", (e) => {
    if (down == null) return;
    const k = at(e);
    if (!k || k.key === down) return;
    // a drag across the keys plays each key it comes to
    play(down, 0, false);
    down = k.key;
    play(k.key, k.vel, true);
  });
  const up = () => {
    if (down != null) play(down, 0, false);
    down = null;
  };
  keys.addEventListener("pointerup", up);
  keys.addEventListener("pointercancel", up);
  keys.addEventListener("lostpointercapture", up);
  return keys;
}

/** A wheel: the pitch wheel springs back to the middle, the mod wheel stays where it is let go. */
function wheelEl(kind: "bend" | "wheel"): HTMLElement {
  const w = el("div", "sy-wheel");
  const roll = el("i");
  const mark = el("b");
  w.append(roll, mark);
  w.title = kind === "bend" ? "Pitch bend" : "Mod wheel";
  // both start at rest: the engine has no way to tell a new window where the mod wheel was left
  let value = 0;
  let last = 0, timer = 0;
  const show = () => {
    // the mark sits at the value; the ribs roll with it
    const share = kind === "bend" ? 0.5 - value * 0.42 : 0.92 - value * 0.84;
    mark.style.top = `${(share * 100).toFixed(1)}%`;
    roll.style.setProperty("--sy-roll", `${((0.5 - share) * 20).toFixed(1)}px`);
  };
  const out = () => {
    const now = performance.now();
    clearTimeout(timer);
    const go = () => {
      last = performance.now();
      void invoke("audition_control", { track, kind, value }).catch(() => {});
    };
    if (now - last >= SEND_MS) go();
    else timer = window.setTimeout(go, SEND_MS - (now - last));
  };
  w.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    w.setPointerCapture(e.pointerId);
    const y0 = e.clientY, v0 = value, h = w.getBoundingClientRect().height;
    const move = (ev: PointerEvent) => {
      value = kind === "bend" ? bendAt(ev.clientY - y0, h / 2) : wheelAt(v0, ev.clientY - y0, h);
      show();
      out();
    };
    const up = () => {
      w.removeEventListener("pointermove", move);
      w.removeEventListener("pointerup", up);
      w.removeEventListener("pointercancel", up);
      if (kind === "bend") {
        value = 0;
        show();
        out();
      }
    };
    w.addEventListener("pointermove", move);
    w.addEventListener("pointerup", up);
    w.addEventListener("pointercancel", up);
  });
  show();
  return w;
}

function build(stage: HTMLElement) {
  face = el("div", "sy");
  applySkin(face);
  for (let n = 0; n < 4; n++) face.append(el("i", `sy-screw s${n}`));
  face.append(headEl());
  for (const r of ROWS) {
    const row = el("div", "sy-row");
    row.style.height = `${r.h}px`;
    for (const s of r.sections) row.append(sectionEl(s));
    face.append(row);
  }
  const bottom = el("div", "sy-bottom");
  const wheels = el("div", "sy-wheels");
  wheels.append(wheelEl("bend"), wheelEl("wheel"));
  bottom.append(wheels, keysEl());
  face.append(bottom);
  stage.append(face);
  new ResizeObserver(() => fit(stage)).observe(stage);
  fit(stage);
}

/** The face at its drawn size, scaled to fit the window and centred in it. */
function fit(stage: HTMLElement) {
  const w = stage.clientWidth, h = stage.clientHeight, fh = face.offsetHeight;
  if (!w || !h || !fh) return;
  const s = Math.min(w / FACE_W, h / fh);
  face.style.transform = `translate(${((w - FACE_W * s) / 2).toFixed(1)}px, ${((h - fh * s) / 2).toFixed(1)}px) scale(${s.toFixed(4)})`;
}

// ------------------------------------------------------------------ following the song

async function readSong() {
  const r = await invoke<{ version: number; song: SynthSong | null }>("song");
  version = r.version;
  const before = song?.tracks.map((x) => x.name) ?? [];
  song = r.song;
  if (!song) return;
  let t = await invoke<string | null>("synth_window_track").catch(() => track);
  if (!t) return closeWindow();
  // the track was renamed: the window goes on with the new name
  const to = renamedTo(before, song.tracks.map((x) => x.name), t);
  if (to && (await invoke<boolean>("synth_window_retrack", { track: to }).catch(() => false))) t = to;
  track = t;
  const c = current(song, track);
  // the track is gone, or plays something else now
  if (!song.tracks.some((x) => x.name === track) || c.kind !== "synth") return closeWindow();
  cur = c;
  if (!info || infoCache.get(c.preset) !== info) {
    info = await infoFor(c.preset);
    if (!byId.size) for (const p of info.params) byId.set(p.id, p);
  }
  colour = trackColour(song, track);
  bpm = bpmAt(song, pos, sr);
  const key = followKey(panelKey(song, track), colour, 0);
  if (key === shownKey) return;
  shownKey = key;
  if (tape.title !== track) void getCurrentWindow().setTitle(`${track} - Synth`).catch(() => {});
  tape.replaceChildren(el("i"), document.createTextNode(track));
  tape.title = track;
  setTrackColour(face, colour);
  presetName_.textContent = presetName(c.preset);
  applyValues();
}

let following = false;
async function follow() {
  if (following) return;
  following = true;
  try {
    const st = await invoke<{ sr?: number; pos?: number; song_version?: number }>("state");
    if (st.sr) sr = st.sr;
    pos = st.pos ?? pos;
    if (song) bpm = bpmAt(song, pos, sr);
    if (st.song_version != null && st.song_version !== version) await readSong();
  } catch {
    // no engine for a moment: the screen stays as it was
  } finally {
    following = false;
  }
}

let lastLevel = 0;
async function levels() {
  if (!document.hidden) {
    try {
      const lv = await invoke<Levels>("levels");
      const now = performance.now();
      const dt = lastLevel ? Math.min(0.5, (now - lastLevel) / 1000) : LEVEL_MS / 1000;
      lastLevel = now;
      // a track inside a group may have no level of its own: then nothing shows
      const peak = lv.outputs?.[track];
      hasLevel = typeof peak === "number";
      if (hasLevel) meter.update(peak, dt);
      showLevel();
    } catch {
      hasLevel = false;
      showLevel();
    }
  }
  window.setTimeout(levels, LEVEL_MS);
}

/** Start the synth window: called by main.ts in a `synth-<n>` window. */
export async function startSynth() {
  const stage = document.getElementById("synth")!;
  stage.hidden = false;
  const t = await invoke<string | null>("synth_window_track").catch(() => null);
  if (!t) return closeWindow();
  track = t;
  tables = await loadTables();
  // the song first, then the face built from the instrument's parameters
  const r = await invoke<{ version: number; song: SynthSong | null }>("song");
  song = r.song;
  const c = current(song, track);
  if (!song || c.kind !== "synth") return closeWindow();
  cur = c;
  info = await infoFor(c.preset);
  for (const p of info.params) byId.set(p.id, p);
  build(stage);
  version = -1;
  await readSong();
  window.setInterval(() => void follow(), FOLLOW_MS);
  void levels();
  requestAnimationFrame(animate);
}
