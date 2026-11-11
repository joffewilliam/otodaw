// The channel rack panel (docs/editor.md, "Channel rack"): a step sequencer for the named
// patterns of the song. The logic is in rack_model.ts; every edit is one batch of commands sent
// with `edit`, so one gesture is one undo step.
import { invoke } from "@tauri-apps/api/core";
import { showOnTop } from "../popup";
import { mountPanel, onPanelShown } from "../layout";
import { onCurrentPattern, setCurrentPattern } from "./current";
import { openPatternRoll } from "../pianoroll/view";
import { touch } from "../mixer/autorec";
import { VOLUME_SWEEP, panLane, volumeLane, type RecLane } from "../mixer/autorec_model";
import { learnControl } from "../recording/midi";
import "./rack.css";
import { openInstrument } from "./instrument";
import {
  GRIDS, MAX_BARS, PAN, SWING_MAX, SWING_MIN, VOLUME, addRowFromSample as rowFromSample, barAtFrame, cellAt, cloneRow,
  clonePattern, dragKnob, deletePattern, deleteRow, fmtRow, fromJson, hitsOf, isOdd, knobAngle, layout, lineKind, modeFor, nameOk, newPattern,
  paintRange, placeLines, renamePattern, songSigs, stepAt, renameTrack, round, routes, rowSteps, setBars, setMute, setPan, setRoute,
  setRowSteps, setRowSwing, ROW_SWINGS, forRow, setStep, setSwing, setVolume, stepCount, stepNear, trackColors, unplacePattern, uniqueName, LANES, laneAtFy, laneFy, setLaneRange,
  dropNotesLine, noteTracks, notesLine,
  type Knob, type Lane, type Mode, type RowSteps, type Pattern, type RackSong, type SamplePayload,
} from "./rack_model";
import { C, alpha } from "../theme";

const CELL_W = 26, ROW_H = 32;
const BAR_CHOICES = [1, 2, 3, 4, 6, 8, 12, 16, 32, MAX_BARS];

type State = {
  root: HTMLElement;
  song: RackSong | null;
  version: number;
  current: string;
  velMode: boolean;
  /** The graph editor is showing, for the row `graphRow`. */
  graph: boolean;
  graphRow: string;
  /** Rows being painted or sent, by track, until the song they belong to comes back. */
  draft: Map<string, RowSteps>;
  busy: boolean;
  playBar: number;
  placeBar: number | null;
  times: number;
  msg: { text: string; bad: boolean; until: number } | null;
  timer: number;
  /** A drag in progress: the rack does not rebuild under it. */
  dragging: boolean;
  pending: number;
  /** When the edit just sent is waited for in the song the app reads (performance.now()); 0 = not waiting. */
  hold: number;
};

let S: State | null = null;

// ---------------------------------------------------------------- small helpers
function h<K extends keyof HTMLElementTagNameMap>(tag: K, cls = "", text = "", attrs: Record<string, string> = {}): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text) e.textContent = text;
  for (const [k, v] of Object.entries(attrs)) e.setAttribute(k, v);
  return e;
}

function button(label: string, title: string, run: () => void, cls = ""): HTMLButtonElement {
  const b = h("button", cls, label, title ? { title } : {});
  b.addEventListener("click", run);
  return b;
}

const pattern = (s: State): Pattern | undefined => s.song?.patterns.find((p) => p.name === s.current) ?? s.song?.patterns[0];

function say(text: string, bad = false) {
  if (!S) return;
  S.msg = { text, bad, until: performance.now() + (bad ? 9000 : 3500) };
  const m = S.root.querySelector(".rk-msg");
  if (m) {
    m.textContent = text;
    m.classList.toggle("bad", bad);
  }
}

/** Batches go one after the other, in the order the gestures ended. */
let queue: Promise<unknown> = Promise.resolve();

/** Send a batch of commands as the user. One batch is one undo step. The rows' drafts stay until
 * the last batch is in, so a gesture started in between begins from what the page shows. */
function edit(lines: string[]): Promise<boolean> {
  const s = S;
  if (!s || !lines.length) return Promise.resolve(true);
  s.pending++;
  const run = queue.then(async () => {
    let ok = false;
    try {
      const r = await invoke<{ ok: boolean; output: string[] }>("edit", { lines });
      ok = r.ok;
      if (!ok) say(errorLine(r.output), true);
    } catch (err) {
      say(errorLine([String(err)]), true);
    }
    s.pending--;
    if (ok) {
      // The app sees the song file change a moment after the edit. Until it does, the page keeps
      // what it shows (the drafts and the chosen pattern); it reads the song when it changes, or
      // after two seconds if it never does.
      s.hold = performance.now() + 2000;
      await poll();
    } else {
      if (!s.pending) s.draft.clear();
      s.hold = 0;
      await poll(true);
    }
    return ok;
  });
  queue = run;
  return run;
}

/** The line of a failed batch that says what is wrong: the first `error:` line, else the last. */
function errorLine(output: string[]): string {
  const lines = output.flatMap((o) => String(o).split(/\r?\n/)).map((l) => l.trim()).filter(Boolean);
  const e = lines.find((l) => l.startsWith("error:"));
  return (e ? e.slice(6).trim() : lines[lines.length - 1]) || "The edit failed.";
}

// ---------------------------------------------------------------- reading the song
async function poll(force = false) {
  const s = S;
  if (!s || s.dragging) return;
  try {
    const st = await invoke<{ sr?: number; song_version?: number; pos?: number }>("state");
    if (st.pos != null && s.song) s.playBar = barAtFrame(st.pos, s.song.bpm, st.sr ?? 48000, s.song.tempo, s.song.signature);
    const changed = st.song_version != null && st.song_version !== s.version;
    if (force || changed || (s.hold > 0 && performance.now() > s.hold)) {
      const r = await invoke<{ version: number; song: unknown }>("song");
      if (s.dragging) return;
      s.version = r.version;
      s.song = fromJson(r.song);
      if (!s.pending && (changed || force || s.hold > 0)) {
        s.draft.clear();
        s.hold = 0;
      }
      render();
    } else {
      syncPlace();
    }
  } catch (err) {
    say(String(err), true);
  }
}

function syncPlace() {
  const s = S;
  if (!s) return;
  const i = s.root.querySelector<HTMLInputElement>(".rk-bar");
  if (i && document.activeElement !== i && s.placeBar == null) i.value = String(s.playBar);
  const m = s.root.querySelector<HTMLElement>(".rk-msg");
  if (m && s.msg && performance.now() > s.msg.until) {
    m.textContent = "";
    s.msg = null;
  }
}

// ---------------------------------------------------------------- drawing
function drawRow(c: HTMLCanvasElement, p: Pattern, vel: number[], color: string, muted: boolean) {
  const steps = stepCount(p);
  const w = steps * CELL_W;
  const dpr = window.devicePixelRatio || 1;
  if (c.width !== Math.round(w * dpr) || c.height !== Math.round(ROW_H * dpr)) {
    c.width = Math.round(w * dpr);
    c.height = Math.round(ROW_H * dpr);
    c.style.width = `${w}px`;
    c.style.height = `${ROW_H}px`;
  }
  const g = c.getContext("2d")!;
  g.setTransform(dpr, 0, 0, dpr, 0, 0);
  g.clearRect(0, 0, w, ROW_H);
  for (let i = 0; i < steps; i++) {
    const x = i * CELL_W;
    // beats alternate dark and light so the count reads at a glance
    const beat = Math.floor(stepAt(p, i).beat + 1e-9);
    g.fillStyle = beat % 2 ? C.raised : C.hover;
    g.fillRect(x + 1, 2, CELL_W - 2, ROW_H - 4);
    const v = vel[i];
    if (v > 0) {
      g.globalAlpha = muted ? 0.4 : 1;
      g.fillStyle = color;
      g.fillRect(x + 1, 2, CELL_W - 2, ROW_H - 4);
      // velocity: the part of the cell above the level is dimmed
      const top = 2 + (ROW_H - 4) * (1 - v / 127);
      g.fillStyle = alpha(C.deep, 0.62);
      g.fillRect(x + 1, 2, CELL_W - 2, top - 2);
      g.globalAlpha = 1;
    }
  }
  // bar and beat lines
  for (let i = 0; i < steps; i++) {
    const k = lineKind(p, i);
    if (k === "step") continue;
    g.fillStyle = k === "bar" ? C.fg4 : C.lineHi;
    g.fillRect(i * CELL_W, 0, 1, ROW_H);
  }
  // the swing: a small tick under every delayed hit
  if (p.swing > 50) {
    g.fillStyle = C.onClip;
    for (const hit of hitsOf(p, vel)) {
      if (isOdd(p, hit.step)) g.fillRect(hit.step * CELL_W + CELL_W - 5, ROW_H - 4, 3, 2);
    }
  }
}

// ---------------------------------------------------------------- rendering the panel
function render() {
  const s = S;
  if (!s) return;
  const root = s.root;
  const keepScroll = root.querySelector<HTMLElement>(".rk-rows")?.scrollTop ?? 0;
  const keepLeft = root.querySelector<HTMLElement>(".rk-rows")?.scrollLeft ?? 0;
  root.innerHTML = "";
  root.classList.add("rack");
  const song = s.song;
  if (!song) return;
  const p = pattern(s);
  // A pattern an edit is about to make is not in the song yet: keep its name until the edit is in.
  if (p && !s.pending && !s.hold) s.current = p.name;
  if (p) setCurrentPattern(p.name);

  // ---- bar: pattern and its settings
  const bar = h("div", "rk-bar-top");
  const sel = h("select", "rk-pattern", "", { title: "Pattern" });
  for (const x of song.patterns) sel.append(new Option(x.name, x.name, false, x.name === s.current));
  sel.addEventListener("change", () => {
    s.current = sel.value;
    s.placeBar = null;
    setCurrentPattern(sel.value);
    render();
  });
  bar.append(sel);
  bar.append(button("New", "New pattern with these rows", () => void newPat()));
  if (p) {
    bar.append(button("Clone", "Copy this pattern", () => void clonePat()));
    bar.append(button("Rename", "Rename this pattern", () => askName(bar, p.name, (n) => void renamePat(n))));
    bar.append(button("Delete", "Delete this pattern and its clips", () => void edit(deletePattern(p.name))));
    bar.append(h("span", "rk-sep"));
    bar.append(select("Length", BAR_CHOICES.map((n) => [String(n), `${n} bar${n > 1 ? "s" : ""}`]), String(p.bars), (v) => void edit([setBars(p.name, Number(v))])));
    bar.append(select("Step", GRIDS.map((g) => [g.id, g.id]), p.step, (v) => void edit([setStep(p.name, v)])));
    bar.append(swingControl(p));
    bar.append(h("span", "rk-sep"));
    const vel = button("Velocity", "Drag up and down in a cell to set its velocity", () => {
      s.velMode = !s.velMode;
      vel.classList.toggle("on", s.velMode);
    }, s.velMode ? "on" : "");
    bar.append(vel);
    const gr = button("Graph", "Bars for velocity, pan, pitch, cutoff and resonance of each step", () => {
      s.graph = !s.graph;
      render();
    }, s.graph ? "on" : "");
    bar.append(gr);
    bar.append(h("span", "rk-sep"));
    bar.append(placeControls(p));
  }
  bar.append(h("span", "rk-grow"));
  bar.append(h("span", "rk-msg" + (s.msg?.bad ? " bad" : ""), s.msg?.text ?? ""));
  const add = button("+ Row", "Add a row from a sample", () => addMenu(add), "rk-add");
  bar.append(add);
  if (p && noteTracks(song, p).length) {
    const addNotes = h("select", "", "", { title: "Add notes on a track with an instrument" });
    addNotes.append(new Option("+ Notes", "", true, true));
    for (const t of noteTracks(song, p)) addNotes.append(new Option(t, t));
    addNotes.addEventListener("change", () => {
      const t = addNotes.value;
      if (t) void edit([notesLine(p.name, t)]).then((ok) => ok && openPatternRoll(p.name, t));
    });
    bar.append(addNotes);
  }
  root.append(bar);

  // ---- rows
  const rows = h("div", "rk-rows");
  root.append(rows);
  if (!p) {
    rows.append(h("div", "rk-empty", "No pattern yet. New makes one."));
    return;
  }
  if (!p.rows.length) rows.append(h("div", "rk-empty", "No rows yet. + Row adds one from a sample."));
  const colors = trackColors(song.tracks);
  for (const r of p.rows) {
    const t = song.tracks.find((x) => x.name === r.track);
    if (!t) continue;
    rows.append(rowEl(song, p, r.track, r.sample, t, colors.get(t.name) ?? C.accentHi));
  }
  for (const n of p.notes ?? []) {
    if (p.rows.some((r) => r.track === n.track)) continue;
    const t = song.tracks.find((x) => x.name === n.track);
    if (t) rows.append(notesRowEl(p, n.track, colors.get(t.name) ?? C.accentHi));
  }
  if (s.graph && p.rows.length) rows.append(graphEl(p, colors));
  rows.scrollTop = keepScroll;
  rows.scrollLeft = keepLeft;
}

function select(label: string, opts: string[][], value: string, change: (v: string) => void): HTMLElement {
  const w = h("label", "rk-field");
  w.append(h("span", "", label));
  const s = h("select");
  for (const [v, t] of opts) s.append(new Option(t, v, false, v === value));
  s.addEventListener("change", () => change(s.value));
  w.append(s);
  return w;
}

function swingControl(p: Pattern): HTMLElement {
  const w = h("label", "rk-field");
  w.append(h("span", "", "Swing"));
  const r = h("input", "rk-swing", "", { type: "range", min: String(SWING_MIN), max: String(SWING_MAX), step: "1" });
  r.value = String(p.swing);
  const n = h("span", "rk-num", `${Math.round(p.swing)}%`);
  r.addEventListener("input", () => (n.textContent = `${r.value}%`));
  // a drag is one change, sent when the pointer lets go
  r.addEventListener("change", () => void edit([setSwing(p.name, Number(r.value))]));
  w.append(r, n);
  return w;
}

function placeControls(p: Pattern): HTMLElement {
  const s = S!;
  const w = h("span", "rk-place");
  const bar = h("input", "rk-bar rk-small", "", { type: "number", min: "1", title: "Bar" });
  bar.value = String(s.placeBar ?? s.playBar);
  bar.addEventListener("input", () => (s.placeBar = Number(bar.value) || null));
  const times = h("input", "rk-times rk-small", "", { type: "number", min: "1", max: "64", title: "Times" });
  times.value = String(s.times);
  times.addEventListener("input", () => (s.times = Math.max(1, Number(times.value) || 1)));
  w.append(h("span", "", "Bar"), bar, h("span", "", "×"), times);
  w.append(button("Place", "Put the pattern on the playlist", () => void edit(placeLines(p, s.song!, Number(bar.value) || s.playBar, s.times))));
  for (const b of p.placed) {
    const chip = h("button", "rk-chip", `${b}`, { title: `Take the pattern off the playlist at bar ${b}` });
    chip.append(h("span", "x", "×"));
    chip.addEventListener("click", () => void edit(unplacePattern(p.name, b)));
    w.append(chip);
  }
  return w;
}

// ---------------------------------------------------------------- one row
function rowEl(song: RackSong, p: Pattern, track: string, sample: string, t: RackSong["tracks"][number], color: string): HTMLElement {
  const s = S!;
  const row = h("div", "rk-row");
  const head = h("div", "rk-head");
  head.append(h("span", "rk-color", "", { style: `background:${color}` }));
  const name = h("span", "rk-name", track, { title: `${track}\n${sample}` });
  name.addEventListener("dblclick", () => askName(name, track, (n) => void renameRow(track, n)));
  head.append(name);
  const mute = button("M", "Mute", () => void edit([setMute(track, !t.mute)]), "rk-m" + (t.mute ? " on" : ""));
  head.append(mute);
  const hasNotes = (p.notes ?? []).some((n) => n.track === track);
  head.append(button("\u266a", "Piano roll", () => void (hasNotes ? openPatternRoll(p.name, track) : edit([notesLine(p.name, track, sample)]).then((ok) => ok && openPatternRoll(p.name, track))), "rk-m" + (hasNotes ? " on" : "")));
  head.append(knob(VOLUME, t.volume_db, (v) => `${round(v, 1)} dB`, "Volume", (v) => void edit([setVolume(track, round(v, 1))]), { lane: volumeLane(track), lo: VOLUME_SWEEP[0], hi: VOLUME_SWEEP[1], track, control: "volume" }));
  head.append(knob(PAN, t.pan, (v) => (Math.abs(v) < 0.005 ? "C" : v < 0 ? `L${Math.round(-v * 100)}` : `R${Math.round(v * 100)}`), "Pan", (v) => void edit([setPan(track, round(v, 2))]), { lane: panLane(track), lo: -1, hi: 1, track, control: "pan" }));
  const route = h("select", "rk-route", "", { title: "Output" });
  route.append(new Option("Master", "", false, !t.group));
  for (const g of routes(song.tracks, track)) route.append(new Option(g, g, false, g === t.group));
  if (t.group && !routes(song.tracks, track).includes(t.group)) route.append(new Option(t.group, t.group, true, true));
  route.addEventListener("change", () => void edit([setRoute(track, route.value)]));
  head.append(route);
  const own = p.rows.find((r) => r.track === track);
  const swing = h("select", "rk-rowswing", "", { title: "Swing of this row" });
  swing.append(new Option("Swing", "", false, own?.swing === undefined));
  const offered = own?.swing !== undefined && !ROW_SWINGS.includes(own.swing) ? [...ROW_SWINGS, own.swing].sort((a, b) => a - b) : ROW_SWINGS;
  for (const v of offered) swing.append(new Option(`${v}%`, String(v), false, own?.swing === v));
  swing.addEventListener("change", () => void edit([setRowSwing(p.name, track, swing.value === "" ? null : Number(swing.value))]));
  head.append(swing);
  const more = button("⋮", "Rename, instrument, clone or delete", () => rowMenu(more, song, track), "rk-more");
  head.append(more);
  row.append(head);

  const cv = h("canvas", "rk-grid");
  const steps = s.draft.get(track) ?? rowSteps(p, p.rows.find((r) => r.track === track)!);
  const rp = forRow(p, own);
  drawRow(cv, rp, steps.vel, color, t.mute);
  gridInput(cv, rp, track, color, t.mute);
  rowCanvas.set(track, cv);
  const wrap = h("div", "rk-gridwrap");
  wrap.append(cv);
  row.append(wrap);
  return row;
}

/** A channel with notes and no step row: its name, the piano roll, and taking the notes away. */
function notesRowEl(p: Pattern, track: string, color: string): HTMLElement {
  const row = h("div", "rk-row");
  const head = h("div", "rk-head");
  head.append(h("span", "rk-color", "", { style: `background:${color}` }));
  head.append(h("span", "rk-name", track, { title: track }));
  head.append(button("\u266a", "Piano roll", () => openPatternRoll(p.name, track), "rk-m on"));
  head.append(button("\u00d7", "Remove notes", () => void edit([dropNotesLine(p.name, track)]), "rk-m"));
  row.append(head);
  return row;
}

// ---------------------------------------------------------------- painting
function gridInput(cv: HTMLCanvasElement, p: Pattern, track: string, color: string, muted: boolean) {
  const s = S!;
  cv.addEventListener("contextmenu", (e) => e.preventDefault());
  cv.addEventListener("pointerdown", (e) => {
    if (e.button !== 0 && e.button !== 2) return;
    e.preventDefault();
    const r = cv.getBoundingClientRect();
    const m = { cellW: CELL_W, rowH: ROW_H, steps: stepCount(p), rows: 1 };
    const hit = cellAt(m, e.clientX - r.left, e.clientY - r.top);
    if (!hit) return;
    // Edits still on their way count: a quick second click starts from the first one's result.
    const prev = s.draft.get(track);
    const now = pattern(s) ?? p;
    const startRow = prev ?? rowSteps(now, now.rows.find((x) => x.track === track)!);
    const start = startRow.vel;
    let vel = start;
    // a step that is erased loses its pan and pitch; one that is set starts with none
    const keep = (a: number[]): number[] => a.map((x, i) => (v0(i) ? x : 0));
    let cur = start;
    const v0 = (i: number): boolean => cur[i] > 0 && start[i] > 0;
    const row = (v: number[]): RowSteps => {
      cur = v;
      return { vel: v, pan: keep(startRow.pan), pit: keep(startRow.pit), cut: keep(startRow.cut), res: keep(startRow.res) };
    };
    const mode: Mode = modeFor(vel[hit.step], e.button, s.velMode || e.altKey);
    let last = hit.step;
    vel = paintRange(vel, last, last, mode, hit.fy);
    s.draft.set(track, row(vel));
    s.dragging = true;
    cv.setPointerCapture(e.pointerId);
    drawRow(cv, p, vel, color, muted);
    const move = (ev: PointerEvent) => {
      const rr = cv.getBoundingClientRect();
      const step = stepNear(m, ev.clientX - rr.left);
      const fy = Math.min(1, Math.max(0, (ev.clientY - rr.top) / ROW_H));
      // a velocity drag keeps the cell it started in until the pointer crosses into the next
      vel = paintRange(vel, last, step, mode, fy);
      last = step;
      s.draft.set(track, row(vel));
      drawRow(cv, p, vel, color, muted);
    };
    const up = () => {
      cv.removeEventListener("pointermove", move);
      cv.removeEventListener("pointerup", up);
      cv.removeEventListener("pointercancel", up);
      s.dragging = false;
      const end = row(vel);
      if (vel === start || fmtRow(end, layout(p)) === fmtRow(startRow, layout(p))) {
        if (prev) s.draft.set(track, prev);
        else s.draft.delete(track);
        drawRow(cv, p, start, color, muted);
        return;
      }
      void edit([setRowSteps(p, track, end.vel, end)]);
    };
    cv.addEventListener("pointermove", move);
    cv.addEventListener("pointerup", up);
    cv.addEventListener("pointercancel", up);
  });
}

// ---------------------------------------------------------------- the graph
const GRAPH_H = 56;
const rowCanvas = new Map<string, HTMLCanvasElement>();

/** The graph editor: for one row, a lane each of bars for the velocity, pan, pitch, cutoff and resonance of its steps,
 * under the grid, on the same columns. */
function graphEl(p: Pattern, colors: Map<string, string>): HTMLElement {
  const s = S!;
  if (!p.rows.some((r) => r.track === s.graphRow)) s.graphRow = p.rows[0].track;
  const track = s.graphRow;
  const color = colors.get(track) ?? C.accentHi;
  const box = h("div", "rk-graph");
  const head = h("div", "rk-head rk-ghead");
  const pick = h("select", "rk-route", "", { title: "Row" });
  for (const r of p.rows) pick.append(new Option(r.track, r.track, false, r.track === track));
  pick.addEventListener("change", () => {
    s.graphRow = pick.value;
    render();
  });
  const lanes = h("div", "rk-lanes");
  const gw = h("div", "rk-gridwrap");
  const canvases = new Map<Lane, HTMLCanvasElement>();
  const labels = h("div", "rk-lanelabels");
  for (const l of LANES) {
    labels.append(h("span", "", l.label, { style: `height:${GRAPH_H}px` }));
    const cv = h("canvas", "rk-grid");
    canvases.set(l.id, cv);
    gw.append(cv);
  }
  head.append(labels, pick);
  const current = (): RowSteps => s.draft.get(track) ?? rowSteps(pattern(s) ?? p, (pattern(s) ?? p).rows.find((r) => r.track === track)!);
  const paintAll = (r: RowSteps) => {
    for (const l of LANES) drawLane(canvases.get(l.id)!, p, r, l.id, color);
    const rc = rowCanvas.get(track);
    if (rc) drawRow(rc, p, r.vel, color, false);
  };
  paintAll(current());
  for (const l of LANES) laneInput(canvases.get(l.id)!, p, track, l.id, current, paintAll);
  lanes.append(gw);
  box.append(head, lanes);
  return box;
}

function drawLane(c: HTMLCanvasElement, p: Pattern, r: RowSteps, lane: Lane, color: string) {
  const steps = stepCount(p);
  const w = steps * CELL_W;
  const dpr = window.devicePixelRatio || 1;
  if (c.width !== Math.round(w * dpr) || c.height !== Math.round(GRAPH_H * dpr)) {
    c.width = Math.round(w * dpr);
    c.height = Math.round(GRAPH_H * dpr);
    c.style.width = `${w}px`;
    c.style.height = `${GRAPH_H}px`;
  }
  const g = c.getContext("2d")!;
  g.setTransform(dpr, 0, 0, dpr, 0, 0);
  g.clearRect(0, 0, w, GRAPH_H);
  g.fillStyle = C.raised;
  g.fillRect(0, 0, w, GRAPH_H);
  const mid = lane === "pan" || lane === "pit" ? GRAPH_H / 2 : GRAPH_H;
  if (lane === "pan" || lane === "pit") {
    g.fillStyle = C.lineHi;
    g.fillRect(0, GRAPH_H / 2, w, 1);
  }
  for (let i = 0; i < steps; i++) {
    const k = lineKind(p, i);
    if (k !== "step") {
      g.fillStyle = k === "bar" ? C.fg4 : C.lineHi;
      g.fillRect(i * CELL_W, 0, 1, GRAPH_H);
    }
    if (r.vel[i] <= 0) continue;
    // a resonance needs a cutoff: a step with none has no bar to drag
    if (lane === "res" && r.cut[i] === 0) continue;
    const y = laneFy(lane, r[lane][i]) * (GRAPH_H - 4) + 2;
    g.fillStyle = color;
    const top = Math.min(y, mid), bottom = Math.max(y, mid);
    g.fillRect(i * CELL_W + 4, top, CELL_W - 8, Math.max(2, bottom - top));
  }
}

/** A drag in a lane sets the value of every hit it crosses from the pointer's height, like a
 * velocity drag in the grid. The drag is one command, sent when the pointer lets go. */
function laneInput(cv: HTMLCanvasElement, p: Pattern, track: string, lane: Lane, current: () => RowSteps, paintAll: (r: RowSteps) => void) {
  const s = S!;
  cv.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const m = { cellW: CELL_W, rowH: GRAPH_H, steps: stepCount(p), rows: 1 };
    const prev = s.draft.get(track);
    const startRow = current();
    let row = startRow;
    let last = -1;
    const at = (ev: PointerEvent) => {
      const rr = cv.getBoundingClientRect();
      const step = stepNear(m, ev.clientX - rr.left);
      const v = laneAtFy(lane, (ev.clientY - rr.top) / GRAPH_H);
      row = setLaneRange(row, lane, last < 0 ? step : last, step, v);
      last = step;
      s.draft.set(track, row);
      paintAll(row);
    };
    s.dragging = true;
    cv.setPointerCapture(e.pointerId);
    at(e);
    const move = (ev: PointerEvent) => at(ev);
    const up = () => {
      cv.removeEventListener("pointermove", move);
      cv.removeEventListener("pointerup", up);
      cv.removeEventListener("pointercancel", up);
      s.dragging = false;
      const lay = layout(p);
      if (fmtRow(row, lay) === fmtRow(startRow, lay)) {
        if (prev) s.draft.set(track, prev);
        else s.draft.delete(track);
        paintAll(startRow);
        return;
      }
      void edit([setRowSteps(p, track, row.vel, row)]);
    };
    cv.addEventListener("pointermove", move);
    cv.addEventListener("pointerup", up);
    cv.addEventListener("pointercancel", up);
  });
}

// ---------------------------------------------------------------- knobs
/** What a knob does beyond showing a value: the automation lane it records into while record is
 *  on, and the MIDI control a right-click learns. */
interface KnobLane {
  lane: RecLane;
  lo: number;
  hi: number;
  track: string;
  control: string;
}

function knob(k: Knob, value: number, text: (v: number) => string, title: string, commit: (v: number) => void, auto?: KnobLane): HTMLElement {
  const w = h("span", "rk-knob", "", { title: `${title}: ${text(value)}` });
  const dial = h("span", "dial");
  const tick = h("span", "tick");
  dial.append(tick);
  const label = h("span", "val", text(value));
  const show = (v: number) => {
    tick.style.transform = `rotate(${knobAngle(k, v)}deg)`;
    label.textContent = text(v);
    w.title = `${title}: ${text(v)}`;
  };
  show(value);
  w.append(dial, label);
  w.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const s = S!;
    s.dragging = true;
    const y0 = e.clientY;
    let v = value;
    const rec = auto ? touch(auto.lane, value, auto.lo, auto.hi) : null;
    w.setPointerCapture(e.pointerId);
    const move = (ev: PointerEvent) => {
      v = dragKnob(k, value, ev.clientY - y0, ev.shiftKey);
      show(v);
      rec?.move(v);
    };
    const up = () => {
      w.removeEventListener("pointermove", move);
      w.removeEventListener("pointerup", up);
      w.removeEventListener("pointercancel", up);
      s.dragging = false;
      // a recorded pass is in the song as one change; the knob's own value then stays as it was
      void (rec ? rec.release() : Promise.resolve(false)).then((wrote) => {
        if (wrote) return show(value);
        if (v !== value) commit(v);
      });
    };
    w.addEventListener("pointermove", move);
    w.addEventListener("pointerup", up);
    w.addEventListener("pointercancel", up);
  });
  w.addEventListener("dblclick", () => {
    if (value !== k.home) commit(k.home);
  });
  if (auto) {
    w.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      void learnControl(auto.track, auto.control);
    });
  }
  return w;
}

// ---------------------------------------------------------------- menus and names
function popup(anchor: HTMLElement, build: (box: HTMLElement, close: () => void) => void) {
  document.querySelector(".rk-pop")?.remove();
  const box = h("div", "rk-pop");
  const close = () => {
    box.remove();
    window.removeEventListener("pointerdown", away, true);
    window.removeEventListener("keydown", key, true);
  };
  const away = (e: Event) => {
    if (!box.contains(e.target as Node)) close();
  };
  const key = (e: KeyboardEvent) => e.key === "Escape" && close();
  build(box, close);
  showOnTop(box);
  const r = anchor.getBoundingClientRect();
  const bw = box.offsetWidth, bh = box.offsetHeight;
  box.style.left = `${Math.max(4, Math.min(window.innerWidth - bw - 4, r.left))}px`;
  box.style.top = `${r.bottom + bh + 6 > window.innerHeight ? Math.max(4, r.top - bh - 2) : r.bottom + 2}px`;
  window.addEventListener("pointerdown", away, true);
  window.addEventListener("keydown", key, true);
}

function askName(anchor: HTMLElement, initial: string, done: (name: string) => void) {
  popup(anchor, (box, close) => {
    const i = h("input", "rk-ask", "", { spellcheck: "false", autocomplete: "off" });
    i.value = initial;
    const err = h("div", "rk-err");
    const ok = () => {
      const v = i.value.trim();
      if (!nameOk(v)) {
        err.textContent = "Letters, digits, _ and - only.";
        return;
      }
      close();
      if (v !== initial) done(v);
    };
    i.addEventListener("keydown", (e) => {
      if (e.key === "Enter") ok();
    });
    box.append(i, err);
    setTimeout(() => (i.focus(), i.select()), 0);
  });
}

function rowMenu(anchor: HTMLElement, song: RackSong, track: string) {
  popup(anchor, (box, close) => {
    const item = (label: string, run: () => void) => {
      const b = h("button", "rk-item", label);
      b.addEventListener("click", () => (close(), run()));
      box.append(b);
    };
    item("Rename", () => askName(anchor, track, (n) => void renameRow(track, n)));
    item("Instrument", () => void openInstrument(anchor, track, edit));
    item("Clone", () => void edit(cloneRow(song, track).lines));
    item("Delete", async () => {
      const d = deleteRow(song, track);
      if (await edit(d.lines) && d.trackKept) say("The track stays: it has other clips.");
    });
  });
}

function addMenu(anchor: HTMLElement) {
  const s = S!;
  popup(anchor, (box, close) => {
    const samples = s.song?.samples ?? [];
    for (const n of samples) {
      const b = h("button", "rk-item", n);
      b.addEventListener("click", () => (close(), void addRow(n)));
      box.append(b);
    }
    if (samples.length) box.append(h("div", "rk-rule"));
    const imp = h("button", "rk-item", "Import audio…");
    imp.addEventListener("click", () => {
      close();
      void importAudio();
    });
    box.append(imp);
  });
}

// ---------------------------------------------------------------- actions
async function importAudio() {
  try {
    const names = await invoke<string[]>("project_import");
    for (const n of names) await addRow(n);
  } catch (err) {
    say(errorLine([String(err)]), true);
  }
}

async function addRow(ref: string, name?: string) {
  const s = S;
  if (!s?.song) return;
  const add = rowFromSample(s.song, ref, name);
  if (await edit(add.lines)) s.current = s.song.patterns.find((p) => p.name === s.current)?.name ?? add.pattern;
}

async function newPat() {
  const s = S;
  if (!s?.song) return;
  const name = uniqueName(`pattern_${s.song.patterns.length + 1}`, s.song.patterns.map((p) => p.name));
  s.current = name;
  if (!(await edit(newPattern(name, pattern(s), songSigs(s.song, s.playBar, 1)[0])))) s.current = pattern(s)?.name ?? "";
}

async function clonePat() {
  const s = S;
  const p = s && pattern(s);
  if (!s?.song || !p) return;
  const name = uniqueName(`${p.name}_copy`, s.song.patterns.map((x) => x.name));
  s.current = name;
  if (!(await edit(clonePattern(p.name, name)))) s.current = p.name;
}

async function renamePat(to: string) {
  const s = S;
  const p = s && pattern(s);
  if (!s || !p) return;
  s.current = to;
  if (!(await edit(renamePattern(p.name, to)))) s.current = p.name;
}

async function renameRow(from: string, to: string) {
  await edit([renameTrack(from, to)]);
}

// ---------------------------------------------------------------- the panel
/** Add a row for a sample the browser dragged here: a new track and a row in every pattern. The
 * song takes the library id (`sample <name> <id>`); the row is named after the sample. */
export async function addRowFromSample(payload: SamplePayload): Promise<void> {
  await addRow(payload.id, payload.name);
}

const root = h("div", "rack");
mountPanel("rack", root);
S = {
  root, song: null, version: -1, current: "", velMode: false, graph: false, graphRow: "", draft: new Map(), busy: false,
  playBar: 1, placeBar: null, times: 1, msg: null, timer: 0, dragging: false, pending: 0, hold: 0,
};

// The browser's pointer drag: a sample is accepted anywhere on the panel.
const dragSample = (e: Event): SamplePayload | null => {
  const p = (e as CustomEvent<{ payload?: { type?: string } }>).detail?.payload;
  return p?.type === "sample" ? (p as SamplePayload) : null;
};
root.addEventListener("browser-dragover", (e) => {
  if (!dragSample(e)) return;
  e.preventDefault();
  root.classList.add("drop");
});
root.addEventListener("browser-dragleave", () => root.classList.remove("drop"));
root.addEventListener("browser-drop", (e) => {
  root.classList.remove("drop");
  const p = dragSample(e);
  if (p) void addRowFromSample(p);
});

// The song is read while the panel is on screen.
onPanelShown("rack", (on) => {
  clearInterval(S!.timer);
  if (!on) return;
  void poll(true);
  S!.timer = window.setInterval(() => {
    if (!S!.pending) void poll();
  }, 250);
});


// the canvases take their colours when drawn: draw them again for a new theme
window.addEventListener("themechange", () => S && void poll(true));

// the playlist's picker and a double-click on a pattern clip choose the rack's pattern
onCurrentPattern((name) => {
  const s = S;
  if (s && s.current !== name && s.song?.patterns.some((p) => p.name === name)) {
    s.current = name;
    render();
  }
});
