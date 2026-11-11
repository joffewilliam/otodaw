// The mixer panel (docs/editor.md, the mixer view): a strip per track, group and return, and the
// master. Every change is a command line sent through `edit` (one batch, one undo step); a fader
// or pan drag is heard at once through `preview` and sent when the mouse is released. The logic
// that needs no page is in model.ts.
import { invoke } from "@tauri-apps/api/core";
import { everyTrack, keepSolo, onSolo, setPlayback, soloed, toggleSolo } from "../solo";
import { mountPanel, onPanelShown } from "../layout";
import { showError } from "../shell";
import { showOnTop } from "../popup";
import { learnControl } from "../recording/midi";
import { touch, type Touch } from "./autorec";
import { onWindowDone, openKnobs, openWindow } from "./knobs";
import { onSynthWindows, openSynthWindow, synthWindows } from "./synthwins";
import { openInstrument } from "../rack/instrument";
import { current, type Info, type InstSong } from "../rack/instrument_model";
import { loadTables, oscPoints, type Tables } from "../synth/wave";
import { VOLUME_SWEEP, panLane, volumeLane } from "./autorec_model";
import {
  DUCK_VALUES, LISTEN_KEY, Meter, cmd, commitDb, parseListen, commitPan, dbText, dbToPos, dragPos, duckText, duckToPos, duckValue, freeTargets, effectKeys, stereoText, stereoToPos, posToStereo, keys,
  lufsText, meterPos, moveTarget, oscA, panText, posToDb, posToDuck, routes, slotAction, slotSpace, strips, wavePath, type InstSlot, type Sidechain, type SongFile,
  type Strip,
} from "./model";
import "./mixer.css";
import { C } from "../theme";

type Levels = { set: number; outputs: Record<string, number>; master: number; lufs: number | null };

const NEW_SEND_DB = -10;
const POLL_MS = 50;

const root = div("mx");
const scroller = div("mx-scroll");
const masterSlot = div("mx-master");
root.append(scroller, masterSlot);
mountPanel("mixer", root);
// the playlist's track names solo too: keep the S buttons in step
onSolo(() => root.querySelectorAll<HTMLElement>("[data-solo]").forEach((b) => b.classList.toggle("on", soloed(b.dataset.solo!))));
// a synth window opened or closed (here, from the rack or by its own close button): light its slot
onSynthWindows(() => root.querySelectorAll<HTMLElement>("[data-synth]").forEach((b) => b.classList.toggle("on", synthWindows().includes(b.dataset.synth!))));

let song: SongFile | null = null;
let songVersion = -1;
let list: Strip[] = [];
let effects: string[] = [];
const meters = new Map<string, Meter>();
const canvases = new Map<string, HTMLCanvasElement>();
let lufs: number | null = null;
let masterText: HTMLElement | null = null;
/** The master volume slider: how loud the speakers play, in dB. Kept on this PC; the song doesn't have it. */
let listenDb = parseListen(localStorage.getItem(LISTEN_KEY));
if (listenDb !== 0) void invoke("listen_volume", { db: listenDb });
/** Drags going on: the strips are not rebuilt under the pointer. */
let busy = 0;
let stale = false;
let timer = 0;
let last = 0;

// ------------------------------------------------------------------ small helpers

function div(cls: string, text?: string): HTMLDivElement {
  const d = document.createElement("div");
  d.className = cls;
  if (text != null) d.textContent = text;
  return d;
}

function btn(cls: string, text: string, title: string): HTMLButtonElement {
  const b = document.createElement("button");
  b.className = cls;
  b.textContent = text;
  b.title = title;
  return b;
}

/** The first `error:` line without its prefix, or the last line (what the status line shows). */
function errorLine(out: string[]): string {
  const e = out.map((l) => l.trim()).find((l) => l.startsWith("error:"));
  return e ? e.slice(6).trim() : out[out.length - 1] ?? "The change failed";
}

/** Send command lines as one batch (one undo step). Returns whether they worked. */
async function edit(lines: string[]): Promise<boolean> {
  let ok = false;
  try {
    const r = await invoke<{ ok: boolean; output: string[] }>("edit", { lines });
    ok = r.ok;
    if (!ok) showError(errorLine(r.output));
  } catch (err) {
    showError(String(err));
  }
  await refresh();
  return ok;
}

// ------------------------------------------------------------------ menus

let menu: HTMLElement | null = null;

function closeMenu() {
  menu?.remove();
  menu = null;
}

/** A pick list at the pointer. */
function pick(e: MouseEvent, items: string[], done: (item: string) => void) {
  closeMenu();
  const m = div("mx-menu");
  for (const it of items) {
    const b = document.createElement("button");
    b.textContent = it;
    b.addEventListener("click", () => {
      closeMenu();
      done(it);
    });
    m.append(b);
  }
  showOnTop(m);
  const r = m.getBoundingClientRect();
  m.style.left = `${Math.max(4, Math.min(e.clientX, innerWidth - r.width - 4))}px`;
  m.style.top = `${Math.max(4, Math.min(e.clientY, innerHeight - r.height - 4))}px`;
  menu = m;
}

window.addEventListener("pointerdown", (e) => {
  if (menu && !menu.contains(e.target as Node)) closeMenu();
}, true);
window.addEventListener("keydown", (e) => e.key === "Escape" && closeMenu());
window.addEventListener("blur", closeMenu);
onWindowDone(() => void refresh());

// ------------------------------------------------------------------ dragging a fader, a pan or a send

type Drag = {
  /** The part that moves under the pointer and the rail it moves on. */
  rail: HTMLElement;
  axis: "x" | "y";
  /** The position now, 0 to 1 along the rail (bottom or left is 0). */
  start: () => number;
  /** The position while dragging; the page shows it and the player previews it. */
  move: (pos: number, fine: boolean) => void;
  /** The mouse is up: the final position, and whether it moved. */
  end: (pos: number, moved: boolean, fine: boolean) => void;
  reset: () => void;
};

function drag(target: HTMLElement, d: Drag) {
  target.addEventListener("dblclick", (e) => {
    e.preventDefault();
    d.reset();
  });
  target.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    target.setPointerCapture(e.pointerId);
    busy++;
    const rect = d.rail.getBoundingClientRect();
    const size = d.axis === "y" ? rect.height : rect.width;
    const at = (ev: PointerEvent) => (d.axis === "y" ? rect.bottom - ev.clientY : ev.clientX - rect.left) / size;
    let pos = d.start();
    let moved = false;
    let fine = e.ctrlKey;
    let prev = d.axis === "y" ? e.clientY : e.clientX;
    // a press on the rail away from the handle jumps there; a press on the handle holds its place
    const handle = (e.target as HTMLElement).closest(".mx-thumb");
    if (!handle) {
      pos = Math.min(1, Math.max(0, at(e)));
      d.move(pos, fine);
      moved = true;
    }
    const onMove = (ev: PointerEvent) => {
      const cur = d.axis === "y" ? ev.clientY : ev.clientX;
      const delta = (d.axis === "y" ? prev - cur : cur - prev) / size;
      prev = cur;
      if (delta === 0) return;
      fine = ev.ctrlKey;
      pos = dragPos(pos, delta, fine);
      moved = true;
      d.move(pos, fine);
    };
    const onUp = () => {
      target.removeEventListener("pointermove", onMove);
      target.removeEventListener("pointerup", onUp);
      target.removeEventListener("pointercancel", onUp);
      busy--;
      d.end(pos, moved, fine);
    };
    target.addEventListener("pointermove", onMove);
    target.addEventListener("pointerup", onUp);
    target.addEventListener("pointercancel", onUp);
  });
}

/** Hear a fader or pan value before it is in the song. */
function preview(name: string, volumeDb?: number, pan?: number) {
  invoke("preview", { name, volumeDb: volumeDb ?? null, pan: pan ?? null }).catch(() => {});
}

/** Commit what a drag left, then stop previewing. */
async function commit(lines: string[]) {
  if (lines.length && !(await edit(lines))) render();
  await invoke("preview_clear").catch(() => {});
  if (stale && !busy) render();
}

// ------------------------------------------------------------------ one strip

function render() {
  stale = false;
  closeMenu();
  list = strips(song);
  canvases.clear();
  masterText = null;
  scroller.replaceChildren();
  masterSlot.replaceChildren();
  const space = slotSpace(list);
  for (const s of list) {
    const el = s.kind === "master" ? masterStrip(s) : strip(s, space);
    (s.kind === "master" ? masterSlot : scroller).append(el);
  }
  keepSolo((n) => list.some((s) => s.name === n && metered(s)));
}

/// Whether a strip has a meter and solo: every strip with the live engine, else outputs only.
const metered = (s: Strip) => !!s.output || everyTrack();

function strip(s: Strip, space: ReturnType<typeof slotSpace>): HTMLElement {
  const el = div(`mx-strip ${s.kind}${s.depth ? " nested" : ""}${s.mute || s.frozen ? " muted" : ""}`);
  const bar = div("mx-bar");
  bar.style.background = s.color;
  const name = div("mx-name", s.name);
  name.title = s.name;
  el.append(bar, name);
  // every strip keeps the same room for it, so the parts below line up
  if (space !== "none") el.append(instPart(s, space));
  const slots = div("mx-slots");
  slots.append(inserts(s), sends(s));
  el.append(slots);
  if (s.kind !== "return") el.append(routing(s));
  const keyed = keyInputs(s);
  if (keyed) el.append(keyed);
  el.append(panner(s), stereo(s), faderRow(s), buttons(s));
  return el;
}

// ------------------------------------------------------------------ the instrument slot

const SVG = "http://www.w3.org/2000/svg";
/** The wave picture's drawing box; the picture stretches to the slot. */
const WAVE_W = 120;
const WAVE_H = 30;
/** Values of one cycle of oscillator A in the picture. */
const WAVE_POINTS = 96;

/** The synth's parameters and preset values, by preset ("" = the defaults). */
const synthInfo = new Map<string, Info>();
let tables: Tables | null = null;
let tablesLoad: Promise<Tables> | null = null;

/** The instrument the track plays: a picture of oscillator A's wave and the preset for the synth,
 *  a row with the name for the others. Empty room for a strip with no instrument. */
function instPart(s: Strip, space: "wave" | "row"): HTMLElement {
  const box = div(`mx-inst-box ${space}`);
  const inst = s.inst;
  if (!inst) return box;
  const slot = div("mx-inst");
  if (inst.kind === "synth") {
    slot.dataset.synth = s.name;
    slot.classList.toggle("on", synthWindows().includes(s.name));
    slot.append(wavePicture(s));
  }
  const row = div("mx-inst-row");
  const mark = div("mx-inst-mark");
  mark.style.background = s.color;
  row.append(mark, div("mx-inst-name", inst.name));
  if (inst.detail) row.append(div("mx-inst-detail", inst.detail));
  slot.append(row);
  slot.title = inst.detail ? `${inst.name}: ${inst.detail}` : inst.name;
  slot.addEventListener("click", () => void openSlot(slot, s.name, inst));
  box.append(slot);
  return box;
}

async function openSlot(anchor: HTMLElement, track: string, inst: InstSlot) {
  const a = slotAction(inst);
  if (a === "synth window") {
    try {
      await openSynthWindow(track);
    } catch (err) {
      showError(String(err));
    }
  } else if (a === "plugin window") {
    await openWindow(track, "instrument");
  } else {
    await openInstrument(anchor, track, edit);
  }
}

/** Oscillator A's wave in the track's colour, with the values the track plays now. */
function wavePicture(s: Strip): HTMLElement {
  const pic = div("mx-inst-pic");
  const svg = document.createElementNS(SVG, "svg");
  svg.setAttribute("viewBox", `0 0 ${WAVE_W} ${WAVE_H}`);
  svg.setAttribute("preserveAspectRatio", "none");
  const grid = document.createElementNS(SVG, "path");
  grid.setAttribute("class", "mx-inst-grid");
  grid.setAttribute("d", `M0 ${WAVE_H / 2}H${WAVE_W}M${WAVE_W / 4} 0V${WAVE_H}M${WAVE_W / 2} 0V${WAVE_H}M${(WAVE_W * 3) / 4} 0V${WAVE_H}`);
  const wave = document.createElementNS(SVG, "path");
  wave.setAttribute("class", "mx-inst-wave");
  wave.style.stroke = s.color;
  svg.append(grid, wave);
  pic.append(svg);
  const at = song;
  const cur = current(at as InstSong | null, s.name);
  const preset = "preset" in cur ? cur.preset : "";
  const draw = () => {
    const info = synthInfo.get(preset);
    if (!info || !tables) return;
    const o = oscA(at, s.name, info);
    if (o) wave.setAttribute("d", wavePath(oscPoints(o.mode, o.shape, o.table, o.pos, o.pw, tables, WAVE_POINTS), WAVE_W, WAVE_H));
  };
  // the values and the wavetables are read once; after that the picture draws with the strip
  if (synthInfo.has(preset) && tables) draw();
  else void loadWaveData(preset).then(() => wave.isConnected && draw()).catch(() => {});
  return pic;
}

async function loadWaveData(preset: string) {
  if (!tables) {
    tablesLoad ??= loadTables();
    try {
      tables = await tablesLoad;
    } catch (err) {
      tablesLoad = null;
      throw err;
    }
  }
  if (!synthInfo.has(preset)) synthInfo.set(preset, await invoke<Info>("builtin_instrument", { kind: "synth", preset }));
}

function inserts(s: Strip): HTMLElement {
  const box = div("mx-ins");
  const rows: HTMLElement[] = [];
  s.inserts.forEach((ins, i) => {
    const row = div(`mx-slot${ins.bypass ? " off" : ""}`);
    // the effect's values as knobs (a plugin's also open its window from there)
    const more = btn("mx-more", "▾", "Values");
    more.addEventListener("pointerdown", (e) => e.stopPropagation());
    more.addEventListener("contextmenu", (e) => e.stopPropagation());
    more.addEventListener("click", (e) => {
      e.stopPropagation();
      void openKnobs(row, s.name, i + 1, edit);
    });
    row.append(div("mx-dot"), div("mx-slot-name", ins.name), more);
    row.title = ins.text;
    rows.push(row);
    box.append(row);
    slotGestures(box, rows, row, s, i);
  });
  const add = btn("mx-add", "+", "Add an effect");
  add.addEventListener("click", (e) => {
    if (!effects.length) return;
    pick(e, effects, (name) => void edit([cmd.fxAdd(s.name, name)]));
  });
  box.append(add);
  return box;
}

/** Click bypasses, right-click removes, a drag moves the effect to another place in the chain. */
function slotGestures(box: HTMLElement, rows: HTMLElement[], row: HTMLElement, s: Strip, i: number) {
  row.addEventListener("contextmenu", (e) => {
    e.preventDefault();
    void edit([cmd.fxRemove(s.name, i + 1)]);
  });
  row.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    row.setPointerCapture(e.pointerId);
    busy++;
    const y0 = e.clientY;
    let dragging = false;
    let gap = i;
    const line = div("mx-gap");
    const gapAt = (y: number) => {
      let g = 0;
      for (const r of rows) {
        const b = r.getBoundingClientRect();
        if (y > b.top + b.height / 2) g++;
      }
      return g;
    };
    const onMove = (ev: PointerEvent) => {
      if (!dragging && Math.abs(ev.clientY - y0) < 4) return;
      if (!dragging) {
        dragging = true;
        row.classList.add("lifted");
        box.append(line);
      }
      gap = gapAt(ev.clientY);
      const rect = box.getBoundingClientRect();
      const ref = rows[Math.min(gap, rows.length - 1)].getBoundingClientRect();
      line.style.top = `${(gap < rows.length ? ref.top : ref.bottom) - rect.top - 1}px`;
    };
    const onUp = () => {
      row.removeEventListener("pointermove", onMove);
      row.removeEventListener("pointerup", onUp);
      row.removeEventListener("pointercancel", onUp);
      busy--;
      line.remove();
      row.classList.remove("lifted");
      if (!dragging) {
        void edit([cmd.fxBypass(s.name, i + 1, !s.inserts[i].bypass)]);
        return;
      }
      const to = moveTarget(i, gap, s.inserts.length);
      if (to == null) {
        if (stale && !busy) render();
        return;
      }
      void edit([cmd.fxMove(s.name, i + 1, to)]);
    };
    row.addEventListener("pointermove", onMove);
    row.addEventListener("pointerup", onUp);
    row.addEventListener("pointercancel", onUp);
  });
}

function sends(s: Strip): HTMLElement {
  const box = div("mx-sends");
  for (const sd of s.sends) {
    const row = div("mx-send");
    const name = div("mx-send-name", sd.to);
    name.title = sd.to;
    const rail = div("mx-send-rail");
    const fill = div("mx-send-fill");
    const thumb = div("mx-thumb");
    const val = div("mx-send-val", dbText(sd.db));
    rail.append(fill, thumb);
    const pre = btn("mx-send-pre" + (sd.pre ? " on" : ""), "Pre", sd.pre ? "Before the fader. Click for after." : "After the fader. Click for before.");
    pre.addEventListener("pointerdown", (e) => e.stopPropagation());
    pre.addEventListener("dblclick", (e) => e.stopPropagation());
    pre.addEventListener("click", () => void edit([cmd.sendMode(s.name, sd.to, !sd.pre)]));
    row.append(name, pre, rail, val);
    row.title = `Send to ${sd.to}`;
    const show = (p: number) => {
      fill.style.width = thumb.style.left = `${p * 100}%`;
    };
    show(dbToPos(sd.db));
    drag(row, {
      rail,
      axis: "x",
      start: () => dbToPos(sd.db),
      move: (p) => {
        show(p);
        val.textContent = dbText(commitDb(posToDb(p)));
      },
      end: (p, moved) => {
        const db = commitDb(posToDb(p));
        void commit(moved && db !== sd.db ? [cmd.send(s.name, sd.to, db)] : []);
        if (!moved || db === sd.db) {
          show(dbToPos(sd.db));
          val.textContent = dbText(sd.db);
        }
      },
      reset: () => void commit([cmd.send(s.name, sd.to, NEW_SEND_DB)]),
    });
    row.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      void edit([cmd.send(s.name, sd.to, null)]);
    });
    box.append(row);
  }
  const free = freeTargets(list, s.name);
  if (free.length) {
    const add = btn("mx-add", "+", "Add a send");
    add.addEventListener("click", (e) => pick(e, free, (to) => void edit([cmd.send(s.name, to, NEW_SEND_DB)])));
    box.append(add);
  }
  return box;
}

/** Stereo separation: drag; double-click for 0. One `track set` line on release. */
function stereo(s: Strip): HTMLElement {
  const box = div("mx-sends mx-duck");
  const row = div("mx-send");
  const rail = div("mx-send-rail");
  const fill = div("mx-send-fill");
  const thumb = div("mx-thumb");
  const val = div("mx-send-val", stereoText(s.stereo_sep));
  rail.append(fill, thumb);
  row.append(div("mx-send-name", "Stereo"), rail, val);
  row.title = "Stereo separation";
  const show = (p: number) => {
    fill.style.width = thumb.style.left = `${p * 100}%`;
  };
  show(stereoToPos(s.stereo_sep));
  drag(row, {
    rail,
    axis: "x",
    start: () => stereoToPos(s.stereo_sep),
    move: (p) => {
      show(p);
      val.textContent = stereoText(posToStereo(p));
    },
    end: (p, moved) => {
      const v = posToStereo(p);
      void commit(moved && v !== s.stereo_sep ? [cmd.stereo(s.name, v)] : []);
      if (!moved || v === s.stereo_sep) {
        show(stereoToPos(s.stereo_sep));
        val.textContent = stereoText(s.stereo_sep);
      }
    },
    reset: () => void commit(s.stereo_sep === 0 ? [] : [cmd.stereo(s.name, 0)]),
  });
  box.append(row);
  return box;
}

/** A key track for each comp, gate and plugin on the strip, and each plugin's extra outputs. */
function keyInputs(s: Strip): HTMLElement | null {
  const box = div("mx-route");
  const choose = (label: string, title: string, now: string, at: string | number) => {
    const sel = document.createElement("select");
    sel.title = title;
    sel.append(new Option(`${label}: no key`, ""));
    for (const k of effectKeys(list, s.name)) sel.append(new Option(`${label}: ${k}`, k));
    sel.value = now;
    sel.addEventListener("change", () => void edit([cmd.fxKey(s.name, at, sel.value || null)]));
    box.append(sel);
  };
  s.inserts.forEach((ins, i) => {
    if (ins.name === "comp" || ins.name === "gate") choose(`${i + 1} ${ins.name}`, "Key", ins.key ?? "", i + 1);
  });
  for (const p of s.plugins) {
    if (p.keyable) choose(p.name, "Key", p.keyFrom, p.at);
    const out = btn(`mx-outs${p.multi ? " on" : ""}`, "Outputs", `Extra outputs of ${p.name}`);
    out.addEventListener("click", () => void edit([cmd.outputs(s.name, p.at, !p.multi)]));
    box.append(out);
  }
  return box.childElementCount ? box : null;
}

function routing(s: Strip): HTMLElement {
  const box = div("mx-route");
  const to = document.createElement("select");
  to.title = "Output";
  to.append(new Option("Master", ""));
  for (const g of routes(list, s.name)) to.append(new Option(g, g));
  to.value = s.group;
  to.addEventListener("change", () => void edit([cmd.route(s.name, to.value)]));
  const sc = document.createElement("select");
  sc.title = "Sidechain";
  sc.append(new Option("No sidechain", ""));
  for (const k of keys(list, s.name)) sc.append(new Option(`Sidechain: ${k}`, k));
  sc.value = s.sidechain?.from ?? "";
  sc.addEventListener("change", () => void edit([cmd.sidechain(s.name, sc.value || null, s.sidechain)]));
  box.append(to, sc);
  if (s.sidechain) box.append(duckValues(s, s.sidechain));
  return box;
}

/** Depth, attack and release of the strip's sidechain: drag; double-click for the default. One
 *  `sidechain` line on release, so one undo step. */
function duckValues(s: Strip, sc: Sidechain): HTMLElement {
  const box = div("mx-sends mx-duck");
  for (const v of DUCK_VALUES) {
    const now = duckValue(sc, v);
    const row = div("mx-send");
    const rail = div("mx-send-rail");
    const fill = div("mx-send-fill");
    const thumb = div("mx-thumb");
    const val = div("mx-send-val", duckText(v, now));
    rail.append(fill, thumb);
    row.append(div("mx-send-name", v.label), rail, val);
    const show = (p: number) => {
      fill.style.width = thumb.style.left = `${p * 100}%`;
    };
    show(duckToPos(v, now));
    drag(row, {
      rail,
      axis: "x",
      start: () => duckToPos(v, now),
      move: (p) => {
        show(p);
        val.textContent = duckText(v, posToDuck(v, p));
      },
      end: (p, moved) => {
        const x = posToDuck(v, p);
        void commit(moved && x !== now ? [cmd.sidechainValue(s.name, sc, v.key, x)] : []);
        if (!moved || x === now) {
          show(duckToPos(v, now));
          val.textContent = duckText(v, now);
        }
      },
      reset: () => void commit(now === v.def ? [] : [cmd.sidechainValue(s.name, sc, v.key, v.def)]),
    });
    box.append(row);
  }
  return box;
}

function panner(s: Strip): HTMLElement {
  const box = div("mx-pan");
  const rail = div("mx-pan-rail");
  const mid = div("mx-pan-mid");
  const thumb = div("mx-thumb");
  const val = div("mx-pan-val", panText(s.pan));
  rail.append(mid, thumb);
  box.append(rail, val);
  const show = (pan: number) => {
    thumb.style.left = `${((pan + 1) / 2) * 100}%`;
    val.textContent = panText(pan);
  };
  show(s.pan);
  const panOf = (p: number, fine: boolean) => commitPan(p * 2 - 1, fine);
  let rec: Touch | null = null;
  box.addEventListener("contextmenu", (e) => {
    e.preventDefault();
    void learnControl(s.name, "pan");
  });
  drag(box, {
    rail,
    axis: "x",
    start: () => {
      rec = touch(panLane(s.name), s.pan, -1, 1);
      return (s.pan + 1) / 2;
    },
    move: (p, fine) => {
      const pan = panOf(p, fine);
      show(pan);
      preview(s.name, undefined, pan);
      rec?.move(pan);
    },
    end: (p, moved, fine) => {
      const pan = panOf(p, fine);
      const r = rec;
      rec = null;
      void (r ? r.release() : Promise.resolve(false)).then((wrote) => {
        if (wrote) return commit([]);
        if (!moved || pan === s.pan) show(s.pan);
        return commit(moved && pan !== s.pan ? [cmd.pan(s.name, pan)] : []);
      });
    },
    reset: () => void commit([cmd.pan(s.name, 0)]),
  });
  return box;
}

const MARKS = [6, 0, -6, -12, -24, -48];

function faderRow(s: Strip): HTMLElement {
  const row = div("mx-fm");
  const fader = div("mx-fader");
  const rail = div("mx-rail");
  const thumb = div("mx-thumb");
  for (const m of MARKS) {
    const tick = div("mx-tick", m > 0 ? `+${m}` : String(m));
    tick.style.bottom = `${dbToPos(m) * 100}%`;
    rail.append(tick);
  }
  rail.append(thumb);
  fader.append(rail);
  const val = div("mx-val");
  const show = (db: number) => {
    thumb.style.bottom = `${dbToPos(db) * 100}%`;
    val.textContent = dbText(db);
  };
  show(s.volume_db);
  let rec: Touch | null = null;
  fader.addEventListener("contextmenu", (e) => {
    e.preventDefault();
    void learnControl(s.name, "volume");
  });
  drag(fader, {
    rail,
    axis: "y",
    start: () => {
      rec = touch(volumeLane(s.name), s.volume_db, VOLUME_SWEEP[0], VOLUME_SWEEP[1]);
      return dbToPos(s.volume_db);
    },
    move: (p) => {
      const db = commitDb(posToDb(p));
      show(db);
      preview(s.name, db);
      rec?.move(db);
    },
    end: (p, moved) => {
      const db = commitDb(posToDb(p));
      const r = rec;
      rec = null;
      void (r ? r.release() : Promise.resolve(false)).then((wrote) => {
        if (wrote) return commit([]);
        if (!moved || db === s.volume_db) show(s.volume_db);
        return commit(moved && db !== s.volume_db ? [cmd.volume(s.name, db)] : []);
      });
    },
    reset: () => void commit(s.volume_db === 0 ? [] : [cmd.volume(s.name, 0)]),
  });
  row.append(fader);
  if (metered(s)) {
    const cv = document.createElement("canvas");
    cv.className = "mx-meter";
    cv.title = "Peak";
    cv.addEventListener("click", () => meters.get(s.name)?.reset());
    canvases.set(s.name, cv);
    row.append(cv);
  }
  const box = div("mx-fm-box");
  box.append(row, val);
  return box;
}

function buttons(s: Strip): HTMLElement {
  const box = div("mx-btns");
  const m = btn(`mx-m${s.mute ? " on" : ""}`, "M", "Mute");
  m.addEventListener("click", () => void edit([cmd.mute(s.name, !s.mute)]));
  const so = btn(`mx-s${soloed(s.name) ? " on" : ""}`, "S", metered(s) ? "Solo" : "Solo works on groups, returns and tracks outside a group");
  so.disabled = !metered(s);
  so.dataset.solo = s.name;
  so.addEventListener("click", () => toggleSolo(s.name));
  const flip = btn(`mx-flip${s.polarity ? " on" : ""}`, "Ø", "Flip polarity");
  flip.addEventListener("click", () => void edit([cmd.polarity(s.name, !s.polarity)]));
  box.append(m, so, flip);
  return box;
}

function masterStrip(s: Strip): HTMLElement {
  const el = div("mx-strip master");
  const bar = div("mx-bar");
  bar.style.background = s.color;
  el.append(bar, div("mx-name", s.name));
  const row = div("mx-fm");
  const cv = document.createElement("canvas");
  cv.className = "mx-meter wide";
  cv.title = "Peak";
  cv.addEventListener("click", () => meters.get(s.name)?.reset());
  canvases.set(s.name, cv);
  const marks = div("mx-fader");
  marks.title = "Volume for listening (double-click for 0 dB)";
  const rail = div("mx-rail");
  const thumb = div("mx-thumb");
  for (const m of MARKS) {
    const tick = div("mx-tick", m > 0 ? `+${m}` : String(m));
    tick.style.bottom = `${dbToPos(m) * 100}%`;
    rail.append(tick);
  }
  rail.append(thumb);
  marks.append(rail);
  const val = div("mx-val");
  const show = (db: number) => {
    thumb.style.bottom = `${dbToPos(db) * 100}%`;
    val.textContent = dbText(db);
  };
  show(listenDb);
  const set = (db: number) => {
    listenDb = db;
    void invoke("listen_volume", { db });
  };
  drag(marks, {
    rail,
    axis: "y",
    start: () => dbToPos(listenDb),
    move: (p) => {
      const db = commitDb(posToDb(p));
      show(db);
      set(db);
    },
    end: () => localStorage.setItem(LISTEN_KEY, String(listenDb)),
    reset: () => {
      show(0);
      set(0);
      localStorage.setItem(LISTEN_KEY, "0");
    },
  });
  row.append(marks, cv);
  masterText = div("mx-loud");
  const box = div("mx-fm-box");
  box.append(row, val, masterText);
  el.append(box);
  paintMasterText();
  return el;
}

function paintMasterText() {
  if (!masterText) return;
  const m = meters.get("Master");
  masterText.replaceChildren();
  masterText.append(div("mx-loud-n", lufsText(lufs)), div("mx-loud-u", "LUFS"), div("mx-loud-p", `Peak ${dbText(m?.hold ?? -Infinity)}`));
}

// ------------------------------------------------------------------ meters

function paintMeters() {
  for (const [name, cv] of canvases) {
    const m = meters.get(name);
    const dpr = window.devicePixelRatio || 1;
    const w = cv.clientWidth, h = cv.clientHeight;
    if (!w || !h) continue;
    if (cv.width !== Math.round(w * dpr) || cv.height !== Math.round(h * dpr)) {
      cv.width = Math.round(w * dpr);
      cv.height = Math.round(h * dpr);
    }
    const c = cv.getContext("2d")!;
    c.setTransform(dpr, 0, 0, dpr, 0, 0);
    c.fillStyle = C.deep;
    c.fillRect(0, 0, w, h);
    if (!m) continue;
    const y = (db: number) => h - meterPos(db) * h;
    const grad = c.createLinearGradient(0, h, 0, 0);
    grad.addColorStop(0, C.good);
    grad.addColorStop(meterPos(-12), C.good);
    grad.addColorStop(meterPos(-4), C.warn);
    grad.addColorStop(meterPos(0), C.bad);
    grad.addColorStop(1, C.bad);
    c.fillStyle = grad;
    c.fillRect(0, y(m.db), w, h - y(m.db));
    if (isFinite(m.hold)) {
      c.fillStyle = C.onClip;
      c.fillRect(0, Math.min(h - 1, y(m.hold)), w, 1);
    }
    c.fillStyle = C.edge;
    c.fillRect(0, y(0), w, 1);
    if (m.clip) {
      c.fillStyle = C.badBg;
      c.fillRect(0, 0, w, 4);
    }
  }
}

// ------------------------------------------------------------------ polling

async function refresh() {
  try {
    const st = await invoke<{ song_version?: number; playback?: string }>("state");
    if (setPlayback(st.playback)) songVersion = -1;
    if (st.song_version != null && st.song_version !== songVersion) {
      const r = await invoke<{ version: number; song: SongFile | null }>("song");
      songVersion = r.version;
      song = r.song;
      if (busy) stale = true;
      else render();
    }
  } catch {
    // the status line shows the problem; the strips stay as they were
  }
}

async function tick() {
  timer = 0;
  try {
    await refresh();
    const lv = await invoke<Levels>("levels");
    const now = performance.now();
    const dt = last ? Math.min(0.5, (now - last) / 1000) : POLL_MS / 1000;
    last = now;
    for (const s of list) {
      if (!metered(s)) continue;
      let m = meters.get(s.name);
      if (!m) meters.set(s.name, (m = new Meter()));
      m.update(s.kind === "master" ? lv.master : lv.outputs[s.name] ?? 0, dt);
    }
    lufs = lv.lufs;
    paintMeters();
    paintMasterText();
  } catch {
    // no sound engine: the meters stay empty
  }
  if (running) timer = window.setTimeout(tick, POLL_MS);
}

let running = false;

function start() {
  if (running) return;
  running = true;
  last = 0;
  tick();
}

function stop() {
  running = false;
  window.clearTimeout(timer);
  timer = 0;
  closeMenu();
}

invoke<string[]>("effect_names").then((n) => (effects = n)).catch(() => {});
// poll only while the panel is on screen
onPanelShown("mixer", (on) => (on ? start() : stop()));
