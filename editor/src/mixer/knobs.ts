// The value knobs of an insert (mixer) or a plugin instrument (channel rack), and the button that
// opens a hosted plugin's own window (docs/editor.md, "Effect and plugin knobs"). A drag is one
// command line on release (one undo step); while automation record is on and the song plays, a
// knob with a lane writes its lane instead. A right-click learns a MIDI control, a double-click
// puts the value back. The logic is in knobs_model.ts.
import { invoke } from "@tauri-apps/api/core";
import { showOnTop } from "../popup";
import { listen } from "@tauri-apps/api/event";
import { showError } from "../shell";
import { learnControl } from "../recording/midi";
import { touch } from "./autorec";
import {
  choiceLine, dialAngle, dialLane, dialLearn, dragValue, effectDials, effectSwitches, followKey, patternLine, patternOk, pluginDials, pluginGroups, setLine, spectrumPoints, switchLane,
  switchLine, valueText,
  type Dial, type Knobs, type Place, type Switch, type SwitchRow,
} from "./knobs_model";
import { eqPanel } from "./eq_panel";
import { presetBar } from "./presets";
import "./knobs.css";
import { C } from "../theme";

type Edit = (lines: string[]) => Promise<boolean>;

function el<K extends keyof HTMLElementTagNameMap>(tag: K, cls = "", text = ""): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text) e.textContent = text;
  return e;
}

// a plugin window's changes went into the song when it closed (or failed to)
const windowDone: Array<() => void> = [];
void listen<{ key: string; ok: boolean; error: string }>("plugin-window", (e) => {
  if (!e.payload.ok && e.payload.error) showError(e.payload.error);
  for (const f of windowDone) f();
}).catch(() => {});

/** Call `f` after a plugin window's changes are in the song. */
export function onWindowDone(f: () => void) {
  windowDone.push(f);
}

/** Open the plugin's own window. */
export async function openWindow(track: string, place: Place) {
  try {
    await invoke("plugin_window", { track, fx: String(place) });
  } catch (e) {
    showError(String(e));
  }
}

function knob(track: string, place: Place, k: Knobs, d: Dial, commit: (v: number | null) => void): HTMLElement {
  const w = el("div", `kn-knob${d.set ? "" : " unset"}`);
  const dial = el("span", "kn-dial");
  const tick = el("span", "kn-tick");
  dial.append(tick);
  const name = el("span", "kn-name", d.label);
  const val = el("span", "kn-val");
  const show = (v: number) => {
    tick.style.transform = `rotate(${dialAngle(d, v)}deg)`;
    val.textContent = valueText(d, v);
    w.title = `${d.label}: ${valueText(d, v)}`;
  };
  show(d.value);
  w.append(dial, name, val);
  w.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const y0 = e.clientY;
    let v = d.value;
    const lane = dialLane(track, place, k, d);
    const rec = lane ? touch(lane, d.value, d.lo, d.hi) : null;
    w.setPointerCapture(e.pointerId);
    const move = (ev: PointerEvent) => {
      v = dragValue(d, d.value, ev.clientY - y0, ev.shiftKey);
      show(v);
      rec?.move(v);
    };
    const up = () => {
      w.removeEventListener("pointermove", move);
      w.removeEventListener("pointerup", up);
      w.removeEventListener("pointercancel", up);
      // a recorded pass is in the song as one change; the knob's own value then stays as it was
      void (rec ? rec.release() : Promise.resolve(false)).then((wrote) => {
        if (wrote) return commit(d.value);
        if (v !== d.value) commit(v);
      });
    };
    w.addEventListener("pointermove", move);
    w.addEventListener("pointerup", up);
    w.addEventListener("pointercancel", up);
  });
  w.addEventListener("dblclick", () => {
    if (k.kind === "plugin") {
      if (d.set) commit(null);
    } else if (d.home != null && d.home !== d.value) commit(d.home);
  });
  w.addEventListener("contextmenu", (e) => {
    e.preventDefault();
    const l = dialLearn(place, d);
    void learnControl(track, l.control, l.fx);
  });
  return w;
}

/** A switch: a click sets the opposite, 1 or 0, as one change (`send` runs its line); with automation
 *  record on, the click records into the lane the way a knob does and `again` shows the song. */
function toggle(track: string, place: Place, s: Switch, send: (line: string) => void, again: () => void): HTMLElement {
  const b = el("button", `kn-switch${s.on ? " on" : ""}`, s.label);
  b.setAttribute("role", "switch");
  b.setAttribute("aria-checked", String(s.on));
  b.title = `${s.key}: ${s.on ? "on" : "off"}`;
  b.addEventListener("click", () => {
    const lane = switchLane(track, place, s);
    const rec = lane ? touch(lane, s.on ? 1 : 0, 0, 1) : null;
    rec?.move(s.on ? 0 : 1);
    void (rec ? rec.release() : Promise.resolve(false)).then((wrote) => (wrote ? again() : send(switchLine(track, place, s))));
  });
  return b;
}

/** The analyser's display: the bands the engine publishes for the effect at `place`, read the way the
 *  meters are (a command the page polls). It draws until `canvas` leaves the page. */
function spectrumView(track: string, place: number, floor: () => number): HTMLCanvasElement {
  const canvas = el("canvas", "kn-spectrum");
  canvas.width = 240;
  canvas.height = 80;
  let last = -1;
  let busy = false;
  // a new theme or accent: draw the same bands again in the new colour
  const recolour = () => (last = -2);
  window.addEventListener("themechange", recolour);
  const timer = window.setInterval(() => void (async () => {
    if (!canvas.isConnected) {
      if (last >= 0 || canvas.dataset.seen) {
        clearInterval(timer);
        window.removeEventListener("themechange", recolour);
      }
      return;
    }
    canvas.dataset.seen = "1";
    if (busy) return;
    busy = true;
    try {
      const r = await invoke<{ bands: number[]; count: number } | null>("spectrum", { track, fx: String(place) });
      const g = canvas.getContext("2d");
      if (!g || !r || r.count === last) return;
      last = r.count;
      g.clearRect(0, 0, canvas.width, canvas.height);
      const pts = spectrumPoints(r.bands, floor(), canvas.width, canvas.height);
      g.beginPath();
      g.moveTo(0, canvas.height);
      for (const [x, y] of pts) g.lineTo(x, y);
      g.lineTo(canvas.width, canvas.height);
      g.closePath();
      g.fillStyle = C.accentHi;
      g.fill();
    } catch {
      // no sound engine: the display stays empty
    } finally {
      busy = false;
    }
  })(), 50);
  return canvas;
}

/** The knobs of the values at `place` on `track`, in `box` (filled again after each change). */
export async function fillKnobs(box: HTMLElement, track: string, place: Place, edit: Edit, state: { group: string | null; band?: number } = { group: null }) {
  let k: Knobs;
  try {
    k = await invoke<Knobs>("knob_params", { track, fx: String(place) });
  } catch (e) {
    box.replaceChildren(el("div", "kn-note", String(e)));
    return;
  }
  const again = () => void fillKnobs(box, track, place, edit, state);
  const run = async (lines: string[]) => {
    await edit(lines);
    again();
  };
  const head = el("div", "kn-head");
  head.append(el("span", "kn-title", k.name));
  if (k.kind === "plugin") {
    const b = el("button", "kn-window", "Plugin window");
    b.addEventListener("click", () => void openWindow(track, place));
    head.append(b);
  }
  const parts: HTMLElement[] = [head];
  let dials: Dial[];
  let switches: SwitchRow[] = [];
  if (k.kind === "plugin") {
    const presets = await presetBar(track, place, k.key, run);
    if (presets) parts.push(presets);
    const gs = pluginGroups(k);
    if (gs.length > 1) {
      if (state.group == null || !gs.includes(state.group)) state.group = gs[0];
      const s = el("select", "kn-group");
      for (const g of gs) {
        const o = el("option", "", g || "Other");
        o.value = g;
        if (g === state.group) o.selected = true;
        s.append(o);
      }
      s.addEventListener("change", () => {
        state.group = s.value;
        again();
      });
      parts.push(s);
    } else state.group = null;
    dials = pluginDials(k, state.group);
  } else if (k.name === "eq" && typeof place === "number") {
    // the eq is a graph with a handle per band, not a grid of knobs
    parts.push(eqPanel(track, place, k.params, edit, state, again));
    dials = [];
  } else {
    // an effect's choices (eq mode, filter mode) are lists beside its knobs
    for (const p of k.params.filter((x) => x.unit === "choice")) {
      const s = el("select", "kn-choice");
      for (const c of p.choices) {
        const o = el("option", "", c);
        o.value = c;
        if (c === p.value) o.selected = true;
        s.append(o);
      }
      s.title = p.name;
      s.addEventListener("change", () => void run([choiceLine(track, place as number, p.name, s.value)]));
      parts.push(s);
    }
    // a step pattern (the step gate's) is a line of x and - beside its knobs
    for (const p of k.params.filter((x) => x.unit === "pattern")) {
      const inp = el("input", "kn-pattern") as HTMLInputElement;
      inp.value = String(p.value);
      inp.title = p.name;
      inp.maxLength = 32;
      inp.spellcheck = false;
      inp.addEventListener("input", () => inp.classList.toggle("kn-bad", !patternOk(inp.value)));
      inp.addEventListener("change", () => {
        if (patternOk(inp.value)) void run([patternLine(track, place as number, p.name, inp.value)]);
        else again();
      });
      parts.push(inp);
    }
    dials = effectDials(k);
    switches = effectSwitches(k);
  }
  if (k.kind === "effect" && k.name === "spectrum" && typeof place === "number") {
    const fl = k.params.find((p) => p.name === "floor");
    parts.push(spectrumView(track, place, () => (typeof fl?.value === "number" ? fl.value : -90)));
  }
  if (dials.length) {
    const grid = el("div", "kn-grid");
    for (const d of dials) grid.append(knob(track, place, k, d, (v) => void run([setLine(track, place, d, v)])));
    parts.push(grid);
  }
  for (const row of switches) {
    const r = el("div", "kn-switches");
    if (row.group) r.append(el("span", "kn-switch-group", row.group));
    for (const sw of row.switches) r.append(toggle(track, place, sw, (line) => void run([line]), again));
    parts.push(r);
  }
  box.replaceChildren(...parts);
}

let open: { box: HTMLElement; close: () => void } | null = null;

/** A pop-up with the knobs of insert `place` on `track`, under `anchor`. */
export async function openKnobs(anchor: HTMLElement, track: string, place: number, edit: Edit) {
  open?.close();
  const box = el("div", "kn-pop");
  const away = (e: Event) => {
    if (!box.contains(e.target as Node)) close();
  };
  const key = (e: KeyboardEvent) => e.key === "Escape" && close();
  const group: { group: string | null; band?: number } = { group: null };
  type Followed = { tracks: { name: string; fx?: string[] }[]; plugins?: unknown };
  let shown = "";
  let shownVersion = -1;
  let pressed = false;
  let following = false;
  box.addEventListener("pointerdown", () => (pressed = true));
  const up = () => (pressed = false);
  window.addEventListener("pointerup", up, true);
  // The knobs follow the song: a change made elsewhere (undo, the agent) shows here.
  const follow = window.setInterval(() => void (async () => {
    if (open?.box !== box || pressed || following) return;
    following = true;
    try {
      const st = await invoke<{ song_version?: number }>("state");
      if (st.song_version == null || st.song_version === shownVersion) return;
      const r = await invoke<{ version: number; song: Followed | null }>("song");
      shownVersion = r.version;
      const now = followKey(r.song, track);
      if (now !== shown) {
        const first = shown === "";
        shown = now;
        if (!first && open?.box === box && !pressed) await fillKnobs(box, track, place, edit, group);
      }
    } catch {
      // the status line shows the problem; the knobs stay as they were
    } finally {
      following = false;
    }
  })(), 250);
  const close = () => {
    clearInterval(follow);
    window.removeEventListener("pointerup", up, true);
    box.remove();
    window.removeEventListener("pointerdown", away, true);
    window.removeEventListener("keydown", key, true);
    open = null;
  };
  open = { box, close };
  showOnTop(box);
  window.addEventListener("pointerdown", away, true);
  window.addEventListener("keydown", key, true);
  await fillKnobs(box, track, place, edit, group);
  const r = anchor.getBoundingClientRect();
  const b = box.getBoundingClientRect();
  box.style.left = `${Math.max(4, Math.min(innerWidth - b.width - 4, r.left))}px`;
  box.style.top = `${Math.max(4, Math.min(innerHeight - b.height - 4, r.bottom + 2))}px`;
}
