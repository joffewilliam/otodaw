// The playlist (timeline): draws the song and edits it by hand (docs/editor.md part 11). Every
// edit is command lines (playlist/model.ts) sent as one batch through `edit`, so a gesture is one
// undo step and lands in commands.log as the user's. While a drag runs, only this file's preview
// changes; the song changes once, on mouse-up.
import { invoke } from "@tauri-apps/api/core";
import { showError } from "../shell";
import { showOnTop } from "../popup";
import { everyTrack, soloed, toggleSolo } from "../solo";
import { openPianoRoll } from "../pianoroll/view";
import { currentPattern, onCurrentPattern, setCurrentPattern } from "../rack/current";
import { panelShown, togglePanel } from "../layout";
import { drawClipWave, sampleSec } from "../waveform";
import * as W from "./warp.ts";
import * as M from "./model";
import * as A from "./automation";
import * as K from "./marks";
import * as S from "./scroll_model";
import * as CM from "./clip_menu_model";
import { openSampleEditor, songChanged as sampleEditorSong } from "../sample_editor";
import { PLAIN, type Timing } from "./timing";
import type { Placed } from "../browser/drops_model";
import type { Clip, Copied, Part, Row, RowBox, Snap, Song } from "./model";
import { C, alpha, onColour } from "../theme";
import { meterOf, type Meter } from "../pianoroll/model";
import { commandFor, onKeys, tipOf } from "../shortcuts";

/// The tempo, signature and marker row, the ruler and the sections row, top down.
export const HEAD = 190, MARKS = 18, RULER = 20, SECT = 22;
const TOP = MARKS + RULER + SECT;
/// A muted clip's fill.
const PALETTE = ["#5b8def", "#e0864a", "#56b37f", "#c46fd1", "#d4b13f", "#4fb6c4", "#e06374", "#8f9bd8", "#9bc25a", "#c99567"];
/// Row heights: a track starts at this, a drag sets it per track (kept per song on this PC).
export const ROW_H = 72, GROUP_H = 30, LANE_H = 48, MIN_H = 20, MAX_H = 240;
/// Bar lines are whole frames (mixer.rs BarGrid rounds), so bar positions match to about this.
const BAR_EPS = 1e-4;

export type State = { sr: number; pos?: number; playing?: boolean; loop?: [number, number] };
export type Picked = { tracks: string[]; sections: string[]; clips: number[]; removed: { track: string; a: number; b: number }[] };
/// The change log's marks, set by main.ts: outlines by who changed it, stripes, the picked entry.
export const marks = {
  tracks: new Map<string, string>(),
  sections: new Map<string, string>(),
  clips: new Map<number, string>(),
  striped: new Set<number>(),
  picked: null as Picked | null,
  whoColor: (_who: string) => C.fg3,
};

type Span = { a: number; b: number; i: number };
type Tool = "select" | "draw" | "slice" | "delete" | "mute";
type Box = { i: number; x: number; w: number; y: number; h: number; row: number };

const cv = document.getElementById("tl") as HTMLCanvasElement;
const ctx = cv.getContext("2d")!;
const panel = cv.parentElement as HTMLElement;

let song: Song | null = null;
let rows: Row[] = [];
let boxes: RowBox[] = [];
let spans = new Map<string, Span[]>();
let closed = new Set<string>();
/// Track names picked in the track list (a click picks one, Ctrl-click adds or removes one), for
/// Group.
let trackSel = new Set<string>();
let st: State = { sr: 48000 };
let barFrames = 1;
/// The song's timing (tempo changes and time signatures).
let T: Timing = PLAIN;
// view: first visible place and pixels a place unit, vertical scroll in px. A place unit is 4
// beats (1 = song start), so it is a bar in 4/4; with signatures a bar can be shorter or longer.
let x0 = 1, ppb = 24, yScroll = 0;
let fitted = false, lastLanesW = 0;
let follow = true;
// per song on this PC: row heights
let heights = new Map<string, number>();
let sel = new Set<number>();
let tool: Tool = "select";
let snap: Snap = (localStorage.getItem("playlist.snap") as Snap) || "beat";
let brush: Clip | null = null;
let clipboard: Copied | null = null;
/// The time selection (a ruler drag): whole bars across every track, or null.
let tsel: M.TimeSel | null = null;
/// The last click was in the timeline: its keys (tools, Delete, arrows) are live.
let active = false;
/// The last click was in a panel other than the timeline.
let elsewhere = false;
let hover: { i: number; part: Part } | null = null;
let stripe: CanvasPattern | null = null;
let shown: Box[] = [];
// automation lanes: the effects' parameters (from the model), and per song on this PC the lanes
// opened by hand (no points yet) and the hidden ones, by lane key
let effects: A.EffectInfo[] = [];
let lanesOpen: string[] = [];
let lanesHidden = new Set<string>();
/// The automation point last clicked: Delete removes it.
let pointSel: { key: string; lane: string; clip: number | null; i: number } | null = null;
/// The automation clip last clicked: Delete removes it (its place in the song's list).
let aclipSel: number | null = null;
invoke<A.EffectInfo[]>("effect_params").then(
  (e) => {
    effects = e;
    if (song) build();
  },
  () => {},
);
/// The plugin parameters each track's lanes can draw (`lane_params`), kept while the track's
/// plugins (its chain and instrument) stay the same.
const laneParams = new Map<string, { sig: string; params: A.PluginParam[] }>();
const paramsOf = (track: string) => laneParams.get(track)?.params ?? [];
function loadLaneParams(s: Song) {
  for (const t of s.tracks) {
    const has = (t.fx || []).some((f) => f.trim().startsWith("plugin ")) || !!t.instrument;
    if (!has) {
      laneParams.delete(t.name);
      continue;
    }
    const sig = JSON.stringify([t.fx || [], t.instrument || ""]);
    const have = laneParams.get(t.name);
    if (have?.sig === sig) continue;
    // keep the old list until the new one comes (the places in the chain may have moved)
    laneParams.set(t.name, { sig, params: have?.params ?? [] });
    invoke<{ params: A.PluginParam[]; errors: string[] }>("lane_params", { track: t.name }).then(
      (r) => {
        const cur = laneParams.get(t.name);
        if (cur?.sig !== sig) return;
        cur.params = r.params;
        if (song) build();
      },
      () => {},
    );
  }
}

// ------------------------------------------------------------------ song -> rows
function viewKey(kind: string) {
  return `playlist.${kind}.${song?.song.name ?? ""}`;
}
function loadView() {
  const read = (k: string) => {
    try {
      return new Map<string, any>(Object.entries(JSON.parse(localStorage.getItem(viewKey(k)) || "{}")));
    } catch {
      return new Map<string, any>();
    }
  };
  heights = read("heights");
  const lanes = read("lanes");
  lanesOpen = Array.isArray(lanes.get("open")) ? lanes.get("open") : [];
  lanesHidden = new Set(Array.isArray(lanes.get("hidden")) ? lanes.get("hidden") : []);
  const folds = read("folds").get("closed");
  closed = new Set(Array.isArray(folds) ? folds : []);
}
function saveView() {
  localStorage.setItem(viewKey("heights"), JSON.stringify(Object.fromEntries(heights)));
  localStorage.setItem(viewKey("lanes"), JSON.stringify({ open: lanesOpen, hidden: [...lanesHidden] }));
  localStorage.setItem(viewKey("folds"), JSON.stringify({ closed: [...closed] }));
}

function build() {
  const s = song;
  if (!s) return;
  const idx = new Map(s.tracks.map((t, i) => [t.name, i]));
  const kids = new Map<string, M.Track[]>();
  for (const t of s.tracks) if (t.group && idx.has(t.group)) kids.set(t.group, [...(kids.get(t.group) || []), t]);
  const first = new Map<string, number>();
  const firstOf = (n: string): number => {
    if (first.has(n)) return first.get(n)!;
    const v = Math.min(idx.get(n)!, ...(kids.get(n) || []).map((k) => firstOf(k.name)));
    first.set(n, v);
    return v;
  };
  const byFirst = (a: M.Track, b: M.Track) => firstOf(a.name) - firstOf(b.name);
  const below = (n: string): string[] => [n, ...(kids.get(n) || []).flatMap((k) => below(k.name))];
  rows = [];
  const add = (t: M.Track, depth: number, color: string) => {
    const group = t.kind === "group";
    const open = !closed.has(t.name);
    const c = t.color || color;
    rows.push({ name: t.name, depth, group, kind: t.kind, color: c, mute: t.mute, tracks: group && !open ? below(t.name) : [t.name] });
    if (!group || open) {
      for (const l of A.lanesOf(s, t.name, effects, lanesOpen, lanesHidden, paramsOf(t.name))) {
        const key = A.laneKey(l.target);
        rows.push({ name: `lane:${key}`, depth: depth + 1, group: false, kind: "lane", color: c, mute: false, tracks: [], lane: { key, target: l.target, points: l.points, lfo: l.lfo } });
      }
    }
    if (group && open) for (const k of (kids.get(t.name) || []).sort(byFirst)) add(k, depth + 1, c);
  };
  s.tracks.filter((t) => !t.group || !idx.has(t.group)).sort(byFirst).forEach((t, i) => add(t, 0, PALETTE[i % PALETTE.length]));
  boxes = M.rowBoxes(rows, heightOf);
  T = M.timingOf(s);
  spans = new Map();
  s.clips.forEach((c, i) => {
    const a = 1 + M.clipStart(c, T) / 4;
    const list = spans.get(c.track) || [];
    list.push({ a, b: a + M.clipLen(c, T) / 4, i });
    spans.set(c.track, list);
  });
  barFrames = (240 / M.tempo(s)) * st.sr;
}
const heightOf = (r: Row) => heights.get(r.name) ?? (r.lane ? LANE_H : r.group ? GROUP_H : ROW_H);
const totalH = () => (boxes.length ? boxes[boxes.length - 1].top + boxes[boxes.length - 1].h : 0);
const rowY = (i: number) => TOP + boxes[i].top - yScroll;
const rowOfTrack = (t: string) => rows.findIndex((r) => r.tracks.includes(t));

// ------------------------------------------------------------------ positions
const lanesW = () => cv.clientWidth - HEAD;
// `u`: a place in place units (1 + beats / 4); the same as the bar in a steady 4/4 song
const xOf = (u: number) => HEAD + (u - x0) * ppb;
const barAt = (x: number) => x0 + (x - HEAD) / ppb;
const beatAt = (x: number) => (barAt(x) - 1) * 4;
const xOfBeat = (p: number) => xOf(1 + p / 4);
/// A bar position of the song (1-based, fractional) as a place, and back.
const uOf = (bar: number) => (T.steady ? bar : 1 + T.beatAt(bar) / 4);
const barOfU = (u: number) => (T.steady ? u : T.barAtBeat((u - 1) * 4));
const xOfBar = (bar: number) => xOf(uOf(bar));
const barAtX = (x: number) => barOfU(barAt(x));
const frameOf = (u: number) => (T.steady ? Math.round((u - 1) * barFrames) : Math.round(T.beatTime((u - 1) * 4) * st.sr));
const barOfFrame = (f: number) => (T.steady ? 1 + f / barFrames : 1 + T.timeBeat(f / st.sr) / 4);
const songEnd = () => (song ? uOf(song.song.bars + 1) : 2);
const songBeats = () => (song ? T.beatAt(song.song.bars + 1) : 0);
const playBeat = () => (st.pos != null ? (barOfFrame(st.pos) - 1) * 4 : 0);

function clampView() {
  const minPpb = lanesW() / (songEnd() - 1 + 2);
  ppb = Math.min(2000, Math.max(minPpb, ppb));
  const vis = lanesW() / ppb;
  x0 = Math.max(1, Math.min(x0, Math.max(1, songEnd() - vis + 0.5)));
  const maxY = Math.max(0, trackContentHeight() - trackViewportHeight());
  yScroll = Math.max(0, Math.min(yScroll, maxY));
}

// ------------------------------------------------------------------ the drag in progress
type Drag =
  | { kind: "ruler"; x: number; cur: number; moved: boolean; alt: boolean }
  | { kind: "mark"; item: K.Item; x: number; to: number; moved: boolean }
  | { kind: "band"; x: number; y: number; cx: number; cy: number; base: Set<number> }
  | { kind: "move"; ids: number[]; grab: number; x: number; y: number; row: number; delta: number; drow: number; copy: boolean; moved: boolean; click: number | null; ctrl: boolean }
  | { kind: "trim"; side: "left" | "right"; ids: number[]; grab: number; x: number; delta: number }
  | { kind: "stretch"; side: "left" | "right"; ids: number[]; grab: number; x: number; edge: number }
  | { kind: "slip"; ids: number[]; x: number; delta: number }
  | { kind: "warp-marker"; i: number; k: number; x: number; beat: number; moved: boolean }
  | { kind: "transpose"; i: number; y: number; from: number; value: number; moved: boolean }
  | { kind: "fade"; i: number; which: "in" | "out"; x: number; ms: number }
  | { kind: "gain"; ids: number[]; y: number; db: number }
  | { kind: "paint"; track: string; row: number; clip: Clip; at: number; places: number[] }
  | { kind: "erase"; ids: Set<number> }
  | { kind: "mute"; ids: Set<number> }
  | { kind: "height"; name: string; y: number; h: number }
  | { kind: "reorder"; name: string; row: number; y: number; target: number; moved: boolean }
  | { kind: "section"; name: string; mode: "move" | "left" | "right"; x: number; a: number; b: number; da: number; db: number; moved: boolean }
  | { kind: "pan"; x: number; y: number; x0: number; ys: number }
  | { kind: "aclip"; row: number; toRow: number; target: A.Target; i: number; clip: M.AutomationClip; mode: "move" | "left" | "right"; stretch: boolean; copy: boolean; x: number; y: number; to: number; moved: boolean }
  | { kind: "aclipnew"; row: number; target: A.Target; x: number; from: number; to: number; value: number; flat: boolean; moved: boolean }
  | { kind: "apoint"; row: number; key: string; clip: number | null; target: A.Target; base: A.Point[]; pts: A.Point[]; i: number; x: number; y: number; moved: boolean; added: boolean }
  | { kind: "abend"; row: number; key: string; clip: number | null; target: A.Target; base: A.Point[]; pts: A.Point[]; k: number; x: number; y: number; moved: boolean };
let drag: Drag | null = null;
/// A gesture sent and not yet back as a new song: its preview stays up so nothing jumps back.
let pending: { drag: Drag; version: number; until: number } | null = null;
let songVersion = -1;
const live = () => drag ?? (pending && performance.now() < pending.until ? pending.drag : null);

/// Where clip i shows now: its place and length in beats, its row and the clip as drawn.
function placeOf(i: number, d: Drag | null): { p: number; len: number; row: number; clip: Clip } | null {
  const c = song!.clips[i];
  let p = M.clipStart(c, T), len = M.clipLen(c, T), row = rowOfTrack(c.track), clip = c;
  const bs = M.beatSecAt(song!, p);
  if (!d) return { p, len, row, clip };
  if (d.kind === "move" && d.ids.includes(i) && !d.copy) {
    p += d.delta;
    row = moveRow(row, d.drow);
  } else if (d.kind === "trim" && d.ids.includes(i)) {
    if (d.side === "right") len = Math.max(M.minLen(snap, true, T), len + d.delta);
    else {
      const dd = Math.max(M.leftRoom(song!, i), Math.min(d.delta, len - M.minLen(snap, true, T)));
      p += dd;
      len -= dd;
      if (!M.isNote(c)) clip = { ...c, start: M.startMoved(song!, c, dd, p - dd) };
    }
  } else if (d.kind === "stretch" && d.grab === i) {
    ({ p, len, clip } = M.stretchPreview(song!, i, d.side, d.edge));
  } else if (d.kind === "slip" && d.ids.includes(i) && !M.isNote(c)) {
    clip = { ...c, start: M.startMoved(song!, c, -d.delta, p) };
  } else if (d.kind === "warp-marker" && d.i === i) {
    clip = { ...c, warp_markers: W.withMarker(c, d.k, d.beat) };
  } else if (d.kind === "transpose" && d.i === i) {
    clip = { ...c, transpose: d.value };
  } else if (d.kind === "fade" && d.i === i) {
    clip = { ...c, [d.which === "in" ? "fade_in_ms" : "fade_out_ms"]: d.ms };
  } else if (d.kind === "gain" && d.ids.includes(i)) {
    clip = { ...c, gain_db: M.clampGain(c.gain_db + d.db) };
  } else if (d.kind === "erase" && d.ids.has(i)) {
    return null;
  } else if (d.kind === "mute" && d.ids.has(i)) {
    clip = { ...c, mute: !c.mute };
  }
  return { p, len, row, clip };
}
/// The plain track row `drow` rows from `row`, or `row` when that is not one.
function moveRow(row: number, drow: number): number {
  const r = rows[row + drow];
  return r && !r.group && r.tracks.length === 1 ? row + drow : row;
}
/// Every clip of the move lands on a plain track row.
function rowsFit(ids: number[], drow: number): boolean {
  if (!drow) return true;
  return ids.every((i) => {
    const r0 = rowOfTrack(song!.clips[i].track);
    const r = rows[r0 + drow];
    return rows[r0] && !rows[r0].group && r && !r.group && r.tracks.length === 1;
  });
}

// ------------------------------------------------------------------ drawing
const noteCache = new Map<string, { shapes: ReturnType<typeof M.noteShapes>; bars: number; steps: number; lo: number; hi: number }>();
/// The first pass of a clip's note text on the bars it lands on.
function notesOf(text: string, meter: Meter) {
  const key = meter.marks.length ? `${meter.first} ${JSON.stringify(meter.marks)}\n${text}` : text;
  let n = noteCache.get(key);
  if (!n) {
    const shapes = M.noteShapes(text, meter);
    const ps = shapes.map((s) => s.pitch);
    n = { shapes, bars: M.noteBars(text), steps: M.noteSteps(text, meter), lo: Math.min(0, ...ps), hi: Math.max(4, ...ps) };
    if (noteCache.size > 500) noteCache.clear();
    noteCache.set(key, n);
  }
  return n;
}

function drawNotes(c: Clip, x: number, w: number, y: number, h: number, len: number) {
  // each pass of the text lies on the song bars it lands on
  const meter = meterOf(c.bars[0], song!.signature);
  const n = notesOf(c.notes!, meter);
  if (!n.shapes.length || !n.steps) return;
  const per = ppb / 48; // px a step
  const range = n.hi - n.lo + 1;
  const nh = Math.max(1.5, Math.min(4, (h - 6) / range));
  const total = len * 12; // steps the clip plays
  ctx.fillStyle = alpha(C.onClip, 0.82);
  for (let rep = 0; ; rep++) {
    const off = M.placeInPass(meter, n.bars, rep, 0);
    if (off >= total || x + off * per > HEAD + lanesW()) break;
    for (const s of n.shapes) {
      const a = M.placeInPass(meter, n.bars, rep, s.at);
      if (a >= total) continue;
      const b = Math.min(total, M.placeInPass(meter, n.bars, rep, s.at + s.len));
      const sx = x + a * per, sw = Math.max(1, (b - a) * per - 0.5);
      if (sx + sw < HEAD || sx > x + w) continue;
      const sy = y + h - 3 - ((s.pitch - n.lo + 0.5) / range) * (h - 6) - nh / 2;
      ctx.fillRect(sx, sy, sw, nh);
    }
  }
}

/// A lane's automation clips: a box across its bars with its line, lighter than the lane's. A
/// clip being dragged shows where it would land.
function drawClips(row: number, y: number, h: number, d: Drag | null) {
  const l = rows[row].lane!;
  const t = l.target;
  const list: { i: number; clip: M.AutomationClip; on: boolean }[] = A.clipsOnLane(song!, l.key).map((q) => ({ ...q, on: q.i === aclipSel }));
  if (d?.kind === "aclip" && d.moved) {
    const k = list.findIndex((q) => q.i === d.i);
    const shown = dragged(d);
    if (d.toRow === row) {
      if (k >= 0) list[k].clip = shown;
      else list.push({ i: d.i, clip: shown, on: true });
      if (d.copy && k >= 0) list.splice(k, 0, { i: d.i, clip: A.clipsOnLane(song!, l.key)[k].clip, on: false });
    } else if (k >= 0 && !d.copy) list.splice(k, 1);
  }
  const xy = laneXY(t, y, h);
  for (const c of list) {
    const editing = (d?.kind === "apoint" || d?.kind === "abend") && d.clip === c.i ? d : null;
    const clip = editing ? { ...c.clip, points: A.clipRelPoints(c.clip, editing.pts) } : c.clip;
    drawAutoClip(clip, t, y, h, c.on);
    if (t.editable) drawPointMarks(A.clipBarPoints(clip), A.clipXY(clip, xy), t, y, HEAD + lanesW(), clipEditKey(l.key, c.i), d);
  }
  if (d?.kind === "aclipnew" && d.row === row && Math.abs(d.to - d.from) > 0) {
    const x0 = xOfBar(Math.min(d.from, d.to)), x1 = xOfBar(Math.max(d.from, d.to));
    ctx.fillStyle = alpha(C.hl, 0.18);
    ctx.fillRect(x0, y + 1, Math.max(1, x1 - x0), h - 2);
  }
}

/// One clip's box and its line.
function drawAutoClip(c: M.AutomationClip, t: A.Target, y: number, h: number, on: boolean) {
  const x0 = Math.max(HEAD, xOfBar(c.start)), x1 = Math.min(HEAD + lanesW(), xOfBar(A.clipEnd(c)));
  if (x1 <= x0) return;
  ctx.fillStyle = alpha(C.hl, 0.14);
  ctx.fillRect(x0, y + 1, x1 - x0, h - 2);
  ctx.strokeStyle = on ? C.onClip : alpha(C.hl, 0.75);
  ctx.lineWidth = on ? 1.5 : 1;
  ctx.strokeRect(x0 + 0.5, y + 1.5, x1 - x0 - 1, h - 3);
  const xy = laneXY(t, y, h);
  ctx.save();
  ctx.beginPath();
  ctx.rect(x0, y + 1, x1 - x0, h - 2);
  ctx.clip();
  ctx.beginPath();
  A.clipPath(c).forEach((q, k) => {
    const [px, py] = xy(q);
    if (k === 0) ctx.moveTo(px, py);
    else ctx.lineTo(px, py);
  });
  ctx.strokeStyle = alpha(C.hl, 0.95);
  ctx.lineWidth = 1.5;
  ctx.stroke();
  ctx.restore();
}

/// The clip as a drag has it now.
function dragged(d: Extract<Drag, { kind: "aclip" }>): M.AutomationClip {
  if (d.mode === "move") return A.clipMoved(d.clip, d.to);
  const end = d.mode === "right";
  return d.stretch ? A.clipStretched(d.clip, end, d.to) : A.clipTrimmed(d.clip, end, d.to);
}

/// The lanes hidden from under the track show as a line over it.
function drawAutomation(track: string, y: number, h: number, last: number) {
  for (const a of song!.automation || []) {
    if (a.track !== track || a.points.length < 1) continue;
    if (!lanesHidden.has(A.laneKey(A.targetOf(song!, a, effects)))) continue;
    const pts = A.pointsOf(a);
    const vs = pts.map((p) => p[1]);
    const lo = Math.min(...vs), hi = Math.max(...vs);
    const yv = (v: number) => (hi > lo ? y + h - 3 - ((v - lo) / (hi - lo)) * (h - 6) : y + h / 2);
    ctx.strokeStyle = alpha(C.hl, 0.75);
    ctx.lineWidth = 1.25;
    ctx.beginPath();
    let started = false;
    for (let k = 0; k < pts.length; k++) {
      const [bar, v] = pts[k];
      if (k < pts.length - 1 && uOf(pts[k + 1][0]) < x0) continue;
      const px = xOfBar(bar), py = yv(v);
      if (!started) {
        ctx.moveTo(Math.max(HEAD, xOf(Math.max(1, x0))), py);
        ctx.lineTo(px, py);
        started = true;
      }
      if (uOf(bar) > last) break;
      if (k + 1 < pts.length) for (const [b, w] of A.segmentPath(pts, k).slice(1)) ctx.lineTo(xOfBar(b), yv(w));
    }
    if (started) {
      const lastV = pts[pts.length - 1];
      if (uOf(lastV[0]) <= last) ctx.lineTo(HEAD + lanesW(), yv(lastV[1]));
      ctx.stroke();
    }
  }
}

/// A lane's point in px: x by bar, y by the value's place in the lane's height.
const laneY = (t: A.Target, v: number, y: number, h: number) => y + h - 4 - A.toPos(t, v) * (h - 8);
const lanePos = (y: number, top: number, h: number) => (top + h - 4 - y) / Math.max(1, h - 8);
/// The points a lane shows now: a drag's, or the song's.
function lanePoints(row: number, d: Drag | null): A.Point[] {
  const l = rows[row].lane!;
  return (d?.kind === "apoint" || d?.kind === "abend") && d.key === l.key ? d.pts : l.points;
}
/// A lane's bar and value to px.
const laneXY = (t: A.Target, y: number, h: number) => (p: A.Point | [number, number]): [number, number] => [xOfBar(p[0]), laneY(t, p[1], y, h)];

/// An LFO lane: its wave, one value every 2 px.
function drawLfo(lfo: A.Lfo, t: A.Target, y: number, h: number) {
  const right = HEAD + lanesW();
  const at = (x: number) => laneY(t, A.lfoValue(lfo, barAtX(x), T.barS(), (b) => T.barTime(b)), y, h);
  ctx.beginPath();
  ctx.moveTo(HEAD, at(HEAD));
  for (let x = HEAD + 2; x <= right; x += 2) ctx.lineTo(x, at(x));
  ctx.strokeStyle = alpha(C.hl, 0.9);
  ctx.lineWidth = 1.5;
  ctx.stroke();
  ctx.lineTo(right, y + h - 1);
  ctx.lineTo(HEAD, y + h - 1);
  ctx.closePath();
  ctx.fillStyle = alpha(C.hl, 0.08);
  ctx.fill();
}

function drawLane(row: number, y: number, h: number, w: number, d: Drag | null) {
  const l = rows[row].lane!;
  const t = l.target, pts = lanePoints(row, d);
  if (l.lfo) return drawLfo(l.lfo, t, y, h);
  if (!pts.length) return;
  const xs = pts.map((p) => xOfBar(p[0])), ys = pts.map((p) => laneY(t, p[1], y, h));
  const right = HEAD + lanesW();
  // the line and a faint fill under it: the first value before the first point, the last after
  const xy = laneXY(t, y, h);
  ctx.beginPath();
  ctx.moveTo(HEAD, ys[0]);
  ctx.lineTo(Math.max(HEAD, xs[0]), ys[0]);
  for (let k = 0; k + 1 < pts.length; k++) {
    if (xs[k + 1] < HEAD || xs[k] > right) {
      ctx.lineTo(Math.min(right, Math.max(HEAD, xs[k + 1])), ys[k + 1]);
      continue;
    }
    for (const q of A.segmentPath(pts, k).slice(1)) {
      const [px, py] = xy(q);
      ctx.lineTo(Math.max(HEAD, px), py);
    }
  }
  ctx.lineTo(right, ys[ys.length - 1]);
  ctx.strokeStyle = t.editable ? alpha(C.hl, 0.9) : alpha(C.hl, 0.5);
  ctx.lineWidth = 1.5;
  ctx.stroke();
  ctx.lineTo(right, y + h - 1);
  ctx.lineTo(HEAD, y + h - 1);
  ctx.closePath();
  ctx.fillStyle = alpha(C.hl, 0.08);
  ctx.fill();
  if (t.editable) drawPointMarks(pts, xy, t, y, w, l.key, d);
}

/// The handles on a lane's or a clip's points; `key` says which, for the drag and the selection.
function drawPointMarks(pts: A.Point[], xy: (p: A.Point) => [number, number], t: A.Target, y: number, w: number, key: string, d: Drag | null) {
  const places = pts.map((p) => xy(p));
  const xs = places.map((p) => p[0]), ys = places.map((p) => p[1]);
  // each segment's middle: drag it to bend the segment (hollow; filled while bent or held)
  for (let k = 0; k + 1 < pts.length; k++) {
    if (pts[k][1] === pts[k + 1][1] || Math.abs(xs[k + 1] - xs[k]) < 16) continue;
    const [hx, hy] = xy(A.segmentMid(pts, k));
    if (!Number.isFinite(hx) || hx < HEAD || hx > w) continue;
    const on = d?.kind === "abend" && d.key === key && d.k === k;
    ctx.beginPath();
    ctx.arc(hx, hy, 3, 0, Math.PI * 2);
    ctx.strokeStyle = on ? C.onClip : C.hl;
    ctx.lineWidth = 1.25;
    ctx.stroke();
    if (A.bendOf(pts[k]) !== 0) {
      ctx.fillStyle = on ? C.onClip : C.hl;
      ctx.fill();
    }
  }
  for (let k = 0; k < pts.length; k++) {
    if (!Number.isFinite(xs[k]) || xs[k] < HEAD - 4 || xs[k] > w + 4) continue;
    const on = (pointSel?.key === key && pointSel.i === k) || (d?.kind === "apoint" && d.key === key && d.i === k);
    ctx.fillStyle = on ? C.onClip : C.hl;
    ctx.fillRect(xs[k] - 3, ys[k] - 3, 6, 6);
  }
  if (d?.kind === "apoint" && d.key === key && d.moved && pts[d.i] && Number.isFinite(xs[d.i])) {
    const [b, v] = pts[d.i];
    tag(`${A.valueText(t, v)}  ${M.pointText(T.beatAt(b), T)}`, Math.max(HEAD + 60, xs[d.i]), Math.max(y + 10, ys[d.i] - 14));
  }
}

/// A pattern clip's preview: its hits and notes, through trim and repeats.
function drawPattern(c: Clip, x: number, w: number, y: number, h: number, len: number) {
  const per = ppb / 4; // px a beat
  const nh = Math.max(1.5, Math.min(4, (h - 6) / 8));
  ctx.fillStyle = alpha(C.onClip, 0.82);
  for (const s of M.patternPreview(song!, c, len)) {
    const sx = x + s.at * per, sw = Math.max(1, s.len * per - 0.5);
    if (sx + sw < HEAD || sx > x + w) continue;
    ctx.fillRect(sx, y + h - 3 - s.y * (h - 6) - nh / 2, sw, nh);
  }
}

function drawClip(i: number, pl: { p: number; len: number; row: number; clip: Clip }, w: number, last: number, ghost: boolean) {
  const r = rows[pl.row];
  if (!r) return;
  const a = 1 + pl.p / 4, b = a + pl.len / 4;
  if (b < x0 || a > last) return;
  const y = rowY(pl.row), rh = boxes[pl.row].h;
  if (y + rh < TOP || y > cv.clientHeight) return;
  const c = pl.clip;
  const cx = xOf(a), cw = Math.max(1.5, (b - a) * ppb - (ppb > 20 ? 1 : 0));
  const cy = y + 2, ch = rh - 4;
  const on = sel.has(i);
  const owner = song!.tracks.find((t) => t.name === c.track);
  const muted = r.mute || (owner?.mute ?? false) || !!owner?.frozen;
  const fill = c.mute ? C.clipOff : c.color || r.color;
  ctx.globalAlpha = ghost ? 0.55 : muted || c.mute ? 0.45 : 1;
  ctx.fillStyle = fill;
  ctx.fillRect(cx, cy, cw, ch);
  if (on) {
    ctx.fillStyle = alpha(C.onClip, 0.16);
    ctx.fillRect(cx, cy, cw, ch);
  }
  // a sample plays at its own speed: across tempo changes the waveform is drawn in pieces
  const secBar = 4 * M.beatSecAt(song!, pl.p);
  const clipSec = T.steady ? pl.len * (secBar / 4) : M.clipSeconds(T, pl.p, pl.len);
  let waved = false;
  if (cw >= 3 && ch >= 6 && M.isAudio(c)) {
    const pieces = c.notes != null || W.isWarped(c) ? [] : M.wavePieces(T, pl.p, pl.len);
    if (pieces.length < 2) waved = drawClipWave(ctx, c, { x: cx, w: cw, y: cy, h: ch, ppb, secPerBar: secBar, from: HEAD, to: w, color: fill, clipSec });
    else {
      waved = true;
      for (let k = 0; k < pieces.length; k++) {
        const x1 = k === 0 ? cx : xOfBeat(pieces[k].a), x2 = k === pieces.length - 1 ? cx + cw : xOfBeat(pieces[k].b);
        if (!drawClipWave(ctx, c, { x: x1, w: x2 - x1, y: cy, h: ch, ppb, secPerBar: pieces[k].secPerBar, from: HEAD, to: w, color: fill, clipSec, skipSec: pieces[k].sec0 })) waved = false;
      }
    }
  }
  if (c.notes != null && cw >= 4 && ch >= 10) drawNotes(c, cx, cw, cy, ch, pl.len);
  if (M.isPattern(c) && cw >= 4 && ch >= 10) drawPattern(c, cx, cw, cy, ch, pl.len);
  if (marks.striped.has(i) && stripe) {
    ctx.fillStyle = stripe;
    ctx.fillRect(cx, cy, cw, ch);
  }
  // fades: the part a fade covers is darker, its edge a line
  if (M.isAudio(c) && cw > 8) {
    // a fade lasts seconds, so across tempo changes its width follows the tempo map
    const pxMs = ppb / (secBar * 1000);
    const fi = T.steady ? Math.min(cw, c.fade_in_ms * pxMs) : Math.min(cw, xOfBeat(M.beatAfter(T, pl.p, c.fade_in_ms / 1000)) - cx);
    const fo = T.steady ? Math.min(cw, c.fade_out_ms * pxMs) : Math.min(cw, cx + cw - xOfBeat(M.beatAfter(T, pl.p, Math.max(0, clipSec - c.fade_out_ms / 1000))));
    ctx.strokeStyle = alpha(C.onClip, 0.7);
    ctx.fillStyle = alpha(C.deep, 0.35);
    ctx.lineWidth = 1;
    // a straight fade is a line; an equal-power one (a crossfade) follows its curve
    const steps = c.fade_curve === "equal_power" ? 16 : 1;
    const edge = (x0: number, w0: number, out: boolean) => {
      for (let k = 0; k <= steps; k++) {
        const u = k / steps;
        const x = x0 + w0 * u, g = M.fadeGain(c.fade_curve, out ? 1 - u : u);
        if (k === 0) ctx.moveTo(x, cy + ch * (1 - g));
        else ctx.lineTo(x, cy + ch * (1 - g));
      }
    };
    if (fi >= 3) {
      ctx.beginPath();
      edge(cx, fi, false);
      ctx.lineTo(cx, cy);
      ctx.closePath();
      ctx.fill();
      ctx.beginPath();
      edge(cx, fi, false);
      ctx.stroke();
    }
    if (fo >= 3) {
      ctx.beginPath();
      edge(cx + cw - fo, fo, true);
      ctx.lineTo(cx + cw, cy);
      ctx.closePath();
      ctx.fill();
      ctx.beginPath();
      edge(cx + cw - fo, fo, true);
      ctx.stroke();
    }
  }
  if (cw > 46 && r.tracks.length === 1 && ch >= 12) {
    ctx.save();
    ctx.beginPath();
    ctx.rect(cx, cy, cw - 3, ch);
    ctx.clip();
    const sx = M.stretchText(c);
    const shownName = c.name || c.sample;
    const label = c.pattern ? c.pattern : (c.gain_db ? `${shownName}  ${c.gain_db > 0 ? "+" : ""}${M.num(c.gain_db)} dB` : shownName) + (sx ? `  ${sx}` : "") + (c.transpose ? `  ${W.pitchText(c.transpose)} st` : "");
    const lx = M.hasMenu(cw, ch, M.clipHasMenu(c)) ? cx + M.MENU + 4 : cx + 4;
    const ty = cy + Math.min(ch / 2, 9);
    const tag = onColour(fill);
    if (waved || !M.isAudio(c)) {
      ctx.lineWidth = 3;
      ctx.strokeStyle = alpha(tag === C.onClip ? C.shade : C.onClip, 0.7);
      ctx.strokeText(label, lx, ty);
    }
    ctx.fillStyle = alpha(tag, 0.9);
    ctx.fillText(label, lx, ty);
    ctx.restore();
  }
  ctx.globalAlpha = 1;
  if (!ghost && M.hasMenu(cw, ch, M.clipHasMenu(c))) {
    // the menu icon: three bars on a dark square at the top-left corner
    ctx.fillStyle = alpha(C.shade, 0.55);
    ctx.fillRect(cx + 1, cy + 1, M.MENU - 2, M.MENU - 2);
    ctx.fillStyle = C.onClip;
    for (let k = 0; k < 3; k++) ctx.fillRect(cx + 4, cy + 4 + k * 3, M.MENU - 8, 1);
  }
  const who = marks.clips.get(i);
  if (who != null && !ghost) {
    ctx.strokeStyle = marks.whoColor(who);
    ctx.lineWidth = 1;
    ctx.strokeRect(cx - 0.5, cy - 0.5, cw + 1, ch + 1);
  }
  if (on || marks.picked?.clips.includes(i)) {
    ctx.strokeStyle = on ? C.onClip : alpha(C.onClip, 0.8);
    ctx.lineWidth = on ? 1.5 : 2;
    ctx.strokeRect(cx - 0.75, cy - 0.75, cw + 1.5, ch + 1.5);
  }
  // the fade and gain handles of the clip under the mouse
  if (hover?.i === i && !ghost && M.isAudio(c) && ch >= 24 && cw >= 4 * M.HANDLE) {
    ctx.fillStyle = C.onClip;
    const pxMs = ppb / (secBar * 1000);
    const fi = Math.min(cw - M.HANDLE, c.fade_in_ms * pxMs), fo = Math.min(cw - M.HANDLE, c.fade_out_ms * pxMs);
    ctx.fillRect(cx + Math.max(0, fi - 3), cy, 6, 6);
    ctx.fillRect(cx + cw - Math.max(6, fo + 3), cy, 6, 6);
    ctx.fillRect(cx + cw / 2 - 3, cy, 6, 6);
  }
  if (!ghost && M.isAudio(c)) drawWarpParts(i, c, pl, cx, cy, cw, ch, on);
  if (!ghost) shown.push({ i, x: cx, w: cw, y: cy, h: ch, row: pl.row });
}

export function draw() {
  const dpr = window.devicePixelRatio || 1;
  const w = cv.clientWidth, h = cv.clientHeight;
  if (cv.width !== Math.round(w * dpr) || cv.height !== Math.round(h * dpr)) {
    cv.width = Math.round(w * dpr);
    cv.height = Math.round(h * dpr);
  }
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.fillStyle = C.page;
  ctx.fillRect(0, 0, w, h);
  shown = [];
  warpBoxes = [];
  if (!song) { paintTrackScroll(); return; }
  const lw = lanesW();
  if (lw > 0 && lastLanesW > 0 && lw !== lastLanesW && x0 <= 1 && lastLanesW / ppb >= songEnd() - 1) ppb = lw / songEnd();
  if (lw > 0) lastLanesW = lw;
  clampView();
  paintScroll();
  paintTrackScroll();
  const d = live();
  const last = barAt(w);
  const loop = st.loop && st.loop[1] > st.loop[0] ? [barOfFrame(st.loop[0]), barOfFrame(st.loop[1])] : [1, songEnd()];
  const wholeLoop = !st.loop || st.loop[1] <= st.loop[0];

  // lanes
  ctx.save();
  ctx.beginPath();
  ctx.rect(HEAD, TOP, w - HEAD, h - TOP);
  ctx.clip();
  let r0 = Math.max(0, M.rowAt(boxes, yScroll)), r1 = M.rowAt(boxes, yScroll + h - TOP);
  if (r1 < 0) r1 = rows.length - 1;
  for (let i = r0; i <= r1; i++) {
    ctx.fillStyle = rows[i].lane ? C.well : rows[i].group ? C.panel : i % 2 ? C.page : C.page;
    ctx.fillRect(HEAD, rowY(i), w - HEAD, boxes[i].h);
    ctx.fillStyle = C.raised;
    ctx.fillRect(HEAD, rowY(i) + boxes[i].h - 1, w - HEAD, 1);
  }
  // grid: beats when there is room, bars, section starts brighter
  const sectStarts = new Set(song.song.sections.map((s) => s.bars[0]));
  const g = M.snapStep(snap);
  if (T.steady) {
    if (g && g < 4 && ppb * (g / 4) >= 10) {
      ctx.fillStyle = C.panel;
      const per = M.stepsPerBar(snap);
      for (let k = Math.max(0, Math.floor((x0 - 1) * 4 / g)); 1 + M.gridAt(snap, k) / 4 <= Math.min(last, songEnd()); k++) {
        if (k % per) ctx.fillRect(Math.round(xOfBeat(M.gridAt(snap, k))), TOP, 1, h - TOP);
      }
    }
    for (let b = Math.max(1, Math.floor(x0)); b <= Math.min(last, songEnd()); b++) {
      if (ppb < 6 && !sectStarts.has(b)) continue;
      ctx.fillStyle = sectStarts.has(b) ? C.edge : C.hover;
      ctx.fillRect(Math.round(xOf(b)), TOP, 1, h - TOP);
    }
  } else {
    // the grid starts again at each bar line
    const b0 = Math.max(1, Math.floor(barOfU(x0))), b1 = song.song.bars + 1;
    if (g && g < 4 && ppb * (g / 4) >= 10) {
      ctx.fillStyle = C.panel;
      for (let b = b0; b < b1 && uOf(b) <= last; b++) {
        const p0 = T.beatAt(b), len = T.barBeats(b);
        for (let k = 1; M.gridAt(snap, k) < len - 1e-9; k++) ctx.fillRect(Math.round(xOfBeat(p0 + M.gridAt(snap, k))), TOP, 1, h - TOP);
      }
    }
    for (let b = b0; b <= b1 && uOf(b) <= last; b++) {
      if (ppb < 6 && !sectStarts.has(b)) continue;
      ctx.fillStyle = sectStarts.has(b) ? C.edge : C.hover;
      ctx.fillRect(Math.round(xOfBar(b)), TOP, 1, h - TOP);
    }
  }
  if (!wholeLoop) {
    ctx.fillStyle = alpha(C.accent, 0.08);
    ctx.fillRect(xOf(loop[0]), TOP, (loop[1] - loop[0]) * ppb, h - TOP);
  }
  // the time selection: a shaded band across every track
  const ts = d?.kind === "ruler" && d.moved ? rulerSel(d) : tsel;
  if (ts) {
    const xa = xOfBar(ts.a), xb = xOfBar(ts.b);
    ctx.fillStyle = alpha(C.onClip, 0.09);
    ctx.fillRect(xa, TOP, xb - xa, h - TOP);
    ctx.fillStyle = alpha(C.onClip, 0.45);
    ctx.fillRect(Math.round(xa), TOP, 1, h - TOP);
    ctx.fillRect(Math.round(xb) - 1, TOP, 1, h - TOP);
  }
  ctx.font = "500 10px 'Segoe UI', system-ui, sans-serif";
  ctx.textBaseline = "middle";
  const pickTracks = new Set(marks.picked?.tracks || []);
  if (!stripe) stripe = makeStripe();
  const floating: number[] = [];
  for (let i = r0; i <= r1; i++) {
    const r = rows[i];
    const y = rowY(i);
    if (r.tracks.some((t) => pickTracks.has(t))) {
      ctx.fillStyle = alpha(C.accentHi, 0.1);
      ctx.fillRect(HEAD, y, w - HEAD, boxes[i].h);
    }
    if (r.lane) {
      drawLane(i, y, boxes[i].h, w, d);
      drawClips(i, y, boxes[i].h, d);
      continue;
    }
    if (r.tracks.length === 1 && boxes[i].h >= 20) drawAutomation(r.name, y + 2, boxes[i].h - 4, last);
    for (const tn of r.tracks) {
      for (const c of spans.get(tn) || []) {
        if (d && (d.kind === "move" || d.kind === "trim" || d.kind === "stretch") && d.ids.includes(c.i) && !(d.kind === "move" && d.copy)) {
          floating.push(c.i);
          continue;
        }
        if (c.b < x0 || c.a > last) continue;
        const pl = placeOf(c.i, d);
        if (pl) drawClip(c.i, { ...pl, row: i }, w, last, false);
      }
    }
    for (const gone of marks.picked?.removed || []) {
      if (!r.tracks.includes(gone.track) || gone.b < x0 || gone.a > last) continue;
      ctx.strokeStyle = alpha(C.onClip, 0.8);
      ctx.lineWidth = 1;
      ctx.setLineDash([3, 3]);
      ctx.strokeRect(xOf(gone.a) + 0.5, y + 3.5, Math.max(1.5, (gone.b - gone.a) * ppb - 1), boxes[i].h - 7);
      ctx.setLineDash([]);
    }
  }
  // what a drag moves or trims, on top; a copy drag shows the copies
  for (const i of floating) {
    const pl = placeOf(i, d);
    if (pl) drawClip(i, pl, w, last, false);
  }
  if (d?.kind === "move" && d.copy && d.moved) {
    for (const i of d.ids) {
      const c = song.clips[i];
      drawClip(i, { p: M.clipStart(c, T) + d.delta, len: M.clipLen(c, T), row: moveRow(rowOfTrack(c.track), d.drow), clip: c }, w, last, true);
    }
  }
  if (d?.kind === "paint") {
    for (const p of d.places) drawClip(-1, { p, len: M.clipLen(d.clip, T), row: d.row, clip: d.clip }, w, last, true);
  }
  if (d?.kind === "band") {
    ctx.fillStyle = alpha(C.accent, 0.15);
    ctx.strokeStyle = C.accentHi;
    ctx.lineWidth = 1;
    const bx = Math.min(d.x, d.cx), by = Math.min(d.y, d.cy);
    ctx.fillRect(bx, by, Math.abs(d.cx - d.x), Math.abs(d.cy - d.y));
    ctx.strokeRect(bx + 0.5, by + 0.5, Math.abs(d.cx - d.x), Math.abs(d.cy - d.y));
  }
  if (d?.kind === "gain") {
    const b = shown.find((s) => s.i === d.ids[0]);
    if (b) {
      const db = M.clampGain(song.clips[d.ids[0]].gain_db + d.db);
      tag(`${db > 0 ? "+" : ""}${M.num(db)} dB`, b.x + b.w / 2, b.y + 14);
    }
  }
  if (d?.kind === "stretch") {
    const b = shown.find((s) => s.i === d.grab);
    const pv = M.stretchPreview(song, d.grab, d.side, d.edge);
    if (b) tag(M.stretchText(pv.clip) || "1x", b.x + b.w / 2, b.y + 14);
  }
  if (fileMark) {
    // where files dragged in from Explorer will land
    ctx.fillStyle = C.onClip;
    ctx.fillRect(Math.round(fileMark.x) - 1, fileMark.y, 2, fileMark.h);
  }
  if (d?.kind === "fade") {
    const b = shown.find((s) => s.i === d.i);
    if (b) tag(`${Math.round(d.ms)} ms`, d.which === "in" ? b.x + 30 : b.x + b.w - 30, b.y + 14);
  }
  ctx.restore();

  drawHeads(r0, r1, h, pickTracks, d);
  drawRuler(w, last, loop, wholeLoop, d);

  // playhead
  if (st.pos != null) {
    const x = xOf(barOfFrame(st.pos));
    if (x >= HEAD && x <= w) {
      ctx.fillStyle = C.onClip;
      ctx.fillRect(Math.round(x) - 1, 0, 2, h);
    }
  }
}

function tag(text: string, x: number, y: number) {
  ctx.font = "600 11px 'Segoe UI', system-ui, sans-serif";
  const tw = ctx.measureText(text).width + 10;
  ctx.fillStyle = alpha(C.deep, 0.9);
  ctx.fillRect(x - tw / 2, y - 9, tw, 18);
  ctx.fillStyle = C.onClip;
  ctx.fillText(text, x - tw / 2 + 5, y);
  ctx.font = "500 10px 'Segoe UI', system-ui, sans-serif";
}

/// The mute and solo buttons' boxes in a track header row. With the live engine every row has
/// solo; with playback = "python" only outputs do: tracks outside a group, groups and returns
/// (the rows at the top level).
const muteBox = (y: number, h: number) => ({ x: HEAD - 48, y: y + Math.min(h / 2, 15) - 8, w: 18, h: 16 });
const soloBox = (y: number, h: number) => ({ x: HEAD - 26, y: y + Math.min(h / 2, 15) - 8, w: 18, h: 16 });
const canSolo = (r: Row) => r.depth === 0 || everyTrack();

function drawHeads(r0: number, r1: number, h: number, pickTracks: Set<string>, d: Drag | null) {
  ctx.fillStyle = C.raised;
  ctx.fillRect(0, TOP, HEAD, h - TOP);
  ctx.save();
  ctx.beginPath();
  ctx.rect(0, TOP, HEAD, h - TOP);
  ctx.clip();
  for (let i = r0; i <= r1; i++) {
    const r = rows[i];
    const y = rowY(i), rh = boxes[i].h;
    if (r.lane) {
      ctx.fillStyle = C.panel;
      ctx.fillRect(0, y, HEAD, rh);
      ctx.fillStyle = r.color;
      ctx.fillRect(0, y + 1, 2, rh - 2);
      ctx.fillStyle = r.lane.target.editable ? C.fg2 : C.fg4;
      ctx.font = "11px 'Segoe UI', system-ui, sans-serif";
      ctx.save();
      ctx.beginPath();
      ctx.rect(0, y, HEAD - 4, rh);
      ctx.clip();
      ctx.fillText(r.lane.target.label, 10 + r.depth * 12, y + Math.min(rh / 2, 12));
      ctx.restore();
      ctx.fillStyle = C.hover;
      ctx.fillRect(0, y + rh - 1, HEAD, 1);
      continue;
    }
    if (r.group || trackSel.has(r.name)) {
      ctx.fillStyle = trackSel.has(r.name) ? C.accentDim : C.hover;
      ctx.fillRect(0, y, HEAD, rh);
    }
    ctx.fillStyle = r.color;
    ctx.fillRect(0, y + 1, 4, rh - 2);
    const x = 10 + r.depth * 12;
    const ty = y + Math.min(rh / 2, 15);
    ctx.fillStyle = C.fg4;
    ctx.font = "9px 'Segoe UI', system-ui, sans-serif";
    if (r.group) ctx.fillText(closed.has(r.name) ? "▸" : "▾", x, ty);
    ctx.fillStyle = r.mute ? C.fg4 : C.fg1;
    ctx.font = `${r.group ? 600 : 400} 12px 'Segoe UI', system-ui, sans-serif`;
    ctx.save();
    ctx.beginPath();
    ctx.rect(0, y, HEAD - 52, rh);
    ctx.clip();
    ctx.fillText(r.name, x + 12, ty);
    ctx.restore();
    const m = muteBox(y, rh);
    ctx.fillStyle = r.mute ? C.warn : C.line;
    ctx.fillRect(m.x, m.y, m.w, m.h);
    ctx.fillStyle = r.mute ? C.well : C.fg4;
    ctx.font = "600 9px 'Segoe UI', system-ui, sans-serif";
    ctx.fillText("M", m.x + 5, m.y + m.h / 2);
    if (canSolo(r)) {
      const so = soloBox(y, rh), on = soloed(r.name);
      ctx.fillStyle = on ? C.warn : C.line;
      ctx.fillRect(so.x, so.y, so.w, so.h);
      ctx.fillStyle = on ? C.well : C.fg4;
      ctx.fillText("S", so.x + 6, so.y + so.h / 2);
    }
    ctx.fillStyle = C.hover;
    ctx.fillRect(0, y + rh - 1, HEAD, 1);
    const who = r.tracks.map((t) => marks.tracks.get(t)).find((x) => x != null);
    if (who != null) {
      ctx.strokeStyle = marks.whoColor(who);
      ctx.lineWidth = 1;
      ctx.strokeRect(4.5, y + 1.5, HEAD - 7, rh - 3);
    }
    if (r.tracks.some((t) => pickTracks.has(t))) {
      ctx.strokeStyle = C.onClip;
      ctx.lineWidth = 2;
      ctx.strokeRect(4, y + 1, HEAD - 6, rh - 2);
    }
  }
  if (d?.kind === "reorder" && d.moved && rows[d.target]) {
    const yy = d.target > d.row ? rowY(d.target) + boxes[d.target].h : rowY(d.target);
    ctx.fillStyle = C.accentHi;
    ctx.fillRect(0, yy - 1, HEAD, 2);
  }
  ctx.restore();
  ctx.fillStyle = C.line;
  ctx.fillRect(HEAD - 1, TOP, 1, h - TOP);
}

function drawRuler(w: number, last: number, loop: number[], wholeLoop: boolean, d: Drag | null) {
  ctx.fillStyle = C.raised;
  ctx.fillRect(0, 0, w, TOP);
  ctx.fillStyle = C.line;
  ctx.fillRect(0, TOP - 1, w, 1);
  ctx.fillStyle = C.panel;
  ctx.fillRect(HEAD, 0, w - HEAD, MARKS);
  drawMarks(w, d);
  ctx.save();
  ctx.beginPath();
  ctx.rect(HEAD, MARKS, w - HEAD, RULER + SECT);
  ctx.clip();
  ctx.translate(0, MARKS);
  let la = loop[0], lb = loop[1], showLoop = !wholeLoop;
  if (d?.kind === "ruler" && d.moved) {
    [la, lb] = rulerRange(d);
    showLoop = true;
  }
  if (showLoop) {
    ctx.fillStyle = alpha(C.accent, 0.55);
    ctx.fillRect(xOf(la), 0, (lb - la) * ppb, RULER);
  }
  const step = [1, 2, 4, 8, 16, 32].find((s) => s * ppb >= 34) || 64;
  ctx.font = "10px 'Segoe UI', system-ui, sans-serif";
  for (let b = 1; b <= song!.song.bars && uOf(b) <= last; b++) {
    if ((b - 1) % step) continue;
    const x = xOfBar(b);
    ctx.fillStyle = C.lineHi;
    ctx.fillRect(Math.round(x), RULER - 6, 1, 6);
    ctx.fillStyle = C.fg4;
    ctx.fillText(String(b), x + 3, RULER / 2);
  }
  if (ppb >= 60) {
    ctx.fillStyle = C.edge;
    if (T.steady) for (let p = Math.floor((x0 - 1) * 4); 1 + p / 4 <= Math.min(last, songEnd()); p++) if (p % 4) ctx.fillRect(Math.round(xOfBeat(p)), RULER - 3, 1, 3);
    else {
      for (let b = Math.max(1, Math.floor(barOfU(x0))); b <= song!.song.bars && uOf(b) <= last; b++) {
        const p0 = T.beatAt(b), len = T.barBeats(b);
        for (let k = 1; k < len - 1e-9; k++) ctx.fillRect(Math.round(xOfBeat(p0 + k)), RULER - 3, 1, 3);
      }
    }
  }
  for (const s of song!.song.sections) {
    let a = s.bars[0], b = s.bars[1] + 1;
    if (d?.kind === "section" && d.name === s.name) {
      a += d.da;
      b += d.db;
    }
    const ua = uOf(a), ub = uOf(b);
    if (ub < x0 || ua > last) continue;
    const on = !wholeLoop && Math.abs(loop[0] - ua) < BAR_EPS && Math.abs(loop[1] - ub) < BAR_EPS;
    const x = xOf(ua) + 1, sw = (ub - ua) * ppb - 2;
    ctx.fillStyle = on ? C.accent : C.button;
    roundRect(x, RULER + 3, sw, SECT - 6, 3);
    const who = marks.sections.get(s.name);
    const pick = marks.picked?.sections.includes(s.name);
    if (who != null || pick) {
      ctx.strokeStyle = pick ? C.onClip : marks.whoColor(who!);
      ctx.lineWidth = pick ? 2 : 1;
      ctx.strokeRect(x + 0.5, RULER + 3.5, sw - 1, SECT - 7);
    }
    ctx.save();
    ctx.beginPath();
    ctx.rect(x, RULER, sw - 3, SECT);
    ctx.clip();
    ctx.fillStyle = on ? C.onClip : C.fg2;
    ctx.fillText(s.name, x + 5, RULER + SECT / 2);
    ctx.restore();
  }
  ctx.restore();
}

/// Diagonal stripes over a clip that waits for new audio.
function makeStripe(): CanvasPattern | null {
  const c = document.createElement("canvas");
  c.width = c.height = 8;
  const g = c.getContext("2d")!;
  g.strokeStyle = alpha(C.onClip, 0.32);
  g.lineWidth = 2.5;
  for (const o of [-8, 0, 8]) {
    g.beginPath();
    g.moveTo(o, 8);
    g.lineTo(o + 8, 0);
    g.stroke();
  }
  return ctx.createPattern(c, "repeat");
}

function roundRect(x: number, y: number, w: number, h: number, r: number) {
  if (w <= 0) return;
  r = Math.min(r, w / 2, h / 2);
  ctx.beginPath();
  ctx.moveTo(x + r, y);
  ctx.arcTo(x + w, y, x + w, y + h, r);
  ctx.arcTo(x + w, y + h, x, y + h, r);
  ctx.arcTo(x, y + h, x, y, r);
  ctx.arcTo(x, y, x + w, y, r);
  ctx.fill();
}

// ------------------------------------------------------------------ sending edits
/// The clips to select once the song comes back from an edit: the same indexes, or the clips
/// added after index n (copies, pastes, drawn clips).
let selectAfter: { same?: number[]; from?: number } | null = null;
/// Edits waiting for `edit` to answer, for settled().
const busy = new Set<Promise<boolean>>();

/// Send one gesture's lines as one batch. Resolves true when every line worked.
export function send(lines: string[], d: Drag | null = null, after: typeof selectAfter = null): Promise<boolean> {
  if (!lines.length || !song) return Promise.resolve(false);
  if (d) pending = { drag: d, version: songVersion, until: performance.now() + 4000 };
  selectAfter = after;
  const p = invoke<{ ok: boolean; output: string[] | string }>("edit", { lines }).then(
    (r) => {
      if (!r.ok) {
        pending = null;
        selectAfter = null;
        showError(errorLine(r.output));
      }
      return r.ok;
    },
    (err) => {
      pending = null;
      selectAfter = null;
      showError(String(err));
      return false;
    },
  );
  busy.add(p);
  p.finally(() => busy.delete(p));
  return p;
}
/// The first `error:` of a batch's output, else its last line.
export function errorLine(out: string[] | string): string {
  const lines = (Array.isArray(out) ? out : [out]).flatMap((l) => l.split("\n"));
  const e = lines.find((l) => l.trim().startsWith("error:"));
  return (e ? e.trim().slice(6) : lines[lines.length - 1] || "The edit failed").trim();
}

// ------------------------------------------------------------------ hit-testing
type Hit =
  | { at: "clip"; i: number; part: Part; row: number }
  | { at: "warp"; i: number; part: WarpPart; k: number; row: number }
  | { at: "lane"; row: number; p: number }
  | { at: "auto"; row: number; i: number; seg: number }
  | ({ at: "aclip"; row: number } & A.ClipHit)
  | { at: "below"; p: number }
  | { at: "head"; row: number; zone: "mute" | "solo" | "fold" | "name" | "edge" }
  | { at: "ruler" }
  | { at: "marks"; item: K.ItemBox | null; bar: number }
  | { at: "section"; name: string | null; zone: "left" | "right" | "body" | null; bar: number }
  | { at: "corner" };

function hitAt(x: number, y: number): Hit {
  if (y < TOP && x < HEAD) return { at: "corner" };
  if (y < MARKS) return { at: "marks", item: K.itemAt(markBoxes, x), bar: barAtX(x) };
  if (y < MARKS + RULER) return { at: "ruler" };
  if (y < TOP) {
    const bar = barAtX(x);
    for (const s of song!.song.sections) {
      const xa = xOfBar(s.bars[0]), xb = xOfBar(s.bars[1] + 1);
      if (x >= xa && x <= xb) {
        const e = Math.min(6, (xb - xa) / 4);
        return { at: "section", name: s.name, zone: x <= xa + e ? "left" : x >= xb - e ? "right" : "body", bar };
      }
    }
    return { at: "section", name: null, zone: null, bar };
  }
  const row = M.rowAt(boxes, y - TOP + yScroll);
  if (x < HEAD) {
    if (row < 0) {
      // the bottom edge of the last row sizes it too
      const lastY = rows.length ? rowY(rows.length - 1) + boxes[rows.length - 1].h : -99;
      if (Math.abs(y - lastY) <= 3) return { at: "head", row: rows.length - 1, zone: "edge" };
      return { at: "below", p: 0 };
    }
    const ry = rowY(row), rh = boxes[row].h;
    if (y >= ry + rh - 3) return { at: "head", row, zone: "edge" };
    if (rows[row].lane) return { at: "head", row, zone: "name" };
    const m = muteBox(ry, rh);
    if (x >= m.x && x <= m.x + m.w && y >= m.y && y <= m.y + m.h) return { at: "head", row, zone: "mute" };
    const so = soloBox(ry, rh);
    if (canSolo(rows[row]) && x >= so.x && x <= so.x + so.w && y >= so.y && y <= so.y + so.h) return { at: "head", row, zone: "solo" };
    const fx = 10 + rows[row].depth * 12;
    if (rows[row].group && x >= fx - 4 && x <= fx + 10) return { at: "head", row, zone: "fold" };
    return { at: "head", row, zone: "name" };
  }
  if (row < 0) return { at: "below", p: beatAt(x) };
  if (rows[row].lane) {
    const t = rows[row].lane!.target, ry = rowY(row), rh = boxes[row].h;
    const clips = A.clipsOnLane(song!, rows[row].lane!.key);
    const xy = laneXY(t, ry, rh);
    const hitClip = t.editable ? A.clipHit(clips, xOfBar, xy, x, y) : null;
    if (hitClip) return { at: "aclip", row, ...hitClip };
    const pts = lanePoints(row, null);
    const i = A.pointAt(pts, xy, x, y);
    return { at: "auto", row, i, seg: i < 0 && t.editable ? A.segmentAt(pts, xy, x, y) : -1 };
  }
  for (let k = warpBoxes.length - 1; k >= 0; k--) {
    const b = warpBoxes[k];
    if (x >= b.x && x <= b.x + b.w && y >= b.y && y <= b.y + b.h) return { at: "warp", i: b.i, part: b.part, k: b.k, row };
  }
  // the topmost drawn clip under the mouse
  for (let k = shown.length - 1; k >= 0; k--) {
    const b = shown[k];
    if (b.row !== row) continue;
    const part = M.clipPart(b.x, b.w, b.y, b.h, x, y, M.isAudio(song!.clips[b.i]), M.clipHasMenu(song!.clips[b.i]));
    if (part) return { at: "clip", i: b.i, part, row };
  }
  return { at: "lane", row, p: beatAt(x) };
}

// ------------------------------------------------------------------ input
const pos = (e: MouseEvent) => {
  const r = cv.getBoundingClientRect();
  return { x: e.clientX - r.left, y: e.clientY - r.top };
};
const plainRow = (row: number) => !!rows[row] && !rows[row].group && rows[row].tracks.length === 1;

cv.addEventListener("mousedown", (e) => {
  if (!song) return;
  active = true;
  closeMenu();
  const { x, y } = pos(e);
  if (e.button === 1) {
    e.preventDefault();
    drag = { kind: "pan", x, y, x0, ys: yScroll };
    return;
  }
  const h = hitAt(x, y);
  if (h.at === "warp" && e.button === 2) {
    if (h.part === "marker") warpSend(h.i, `remove ${h.k + 1}`);
    return;
  }
  if (e.button === 2) return rightDown(h, e, x, y);
  if (e.button !== 0) return;
  if (h.at === "warp") return warpDown(h, x, y);
  switch (h.at) {
    case "ruler":
      drag = { kind: "ruler", x, cur: x, moved: false, alt: e.altKey };
      return;
    case "marks":
      if (e.detail === 2) return h.item ? editMark(h.item) : addMarkMenu(nearestBar(h.bar), e.clientX, e.clientY);
      if (h.item) drag = { kind: "mark", item: h.item, x, to: h.item.bar, moved: false };
      return;
    case "section":
      if (h.name) {
        const s = song.song.sections.find((s) => s.name === h.name)!;
        if (e.detail === 2) return renameSection(s.name, x);
        drag = { kind: "section", name: s.name, mode: h.zone === "body" ? "move" : h.zone!, x, a: s.bars[0], b: s.bars[1], da: 0, db: 0, moved: false };
      } else if (e.detail === 2) addSection(Math.max(1, Math.floor(h.bar)));
      return;
    case "head":
      return headDown(h.row, h.zone, e, y);
    case "below":
      if (!e.ctrlKey) sel.clear();
      if (x > HEAD) drag = { kind: "band", x, y, cx: x, cy: y, base: new Set(sel) };
      return;
    case "corner":
      return;
    case "aclip":
      // Ctrl and Shift only ever act on the clip
      if (!e.ctrlKey && !e.shiftKey) {
        const ed = clipEdit(h.row, h.i);
        if (h.seg >= 0) return bendDown(ed, h.row, h.seg, x, y, e.altKey);
        if (h.point >= 0 || h.line) {
          aclipSel = null;
          return autoDown(ed, h.row, h.point, x, y, e.altKey);
        }
      }
      return aclipDown(h.row, h.i, h.part, x, y, e);
    case "auto":
      if (e.shiftKey && h.i < 0 && h.seg < 0 && !rows[h.row].lane?.lfo && rows[h.row].lane?.target.editable) return aclipNewDown(h.row, x, y, e);
      if (h.seg >= 0) return bendDown(laneEdit(h.row), h.row, h.seg, x, y, e.altKey);
      if (rows[h.row].lane?.lfo) return lfoPanel(h.row, e.clientX, e.clientY);
      aclipSel = null;
      return autoDown(laneEdit(h.row), h.row, h.i, x, y, e.altKey);
  }
  pointSel = null;
  aclipSel = null;
  if (tool === "delete") {
    drag = { kind: "erase", ids: new Set(h.at === "clip" ? [h.i] : []) };
    return;
  }
  if (tool === "mute") {
    drag = { kind: "mute", ids: new Set(h.at === "clip" ? [h.i] : []) };
    return;
  }
  if (tool === "slice") {
    if (h.at === "clip") {
      const p = M.snapTo(beatAt(x), snap, e.altKey, T);
      send(M.splitLines(song, [h.i], p));
    }
    return;
  }
  if (h.at === "lane") {
    if (tool === "draw") return paintDown(h.row, x, e.altKey);
    if (!e.ctrlKey) sel.clear();
    drag = { kind: "band", x, y, cx: x, cy: y, base: new Set(sel) };
    return;
  }
  if (h.at !== "clip") return;
  const c = song.clips[h.i];
  if (h.part === "menu") return clipMenu(h.i, e.clientX, e.clientY);
  brush = { ...c };
  if (e.detail === 2 && M.isPattern(c) && h.part === "body") {
    // the channel rack shows the clip's pattern
    setCurrentPattern(c.pattern!);
    if (!panelShown("rack")) togglePanel("rack");
    return;
  }
  if (e.detail === 2 && M.isAudio(c) && h.part === "body") {
    // the sample editor shows the clip's sample
    openSampleEditor(h.i);
    return;
  }
  if (e.detail === 2 && M.isNote(c) && h.part === "body") {
    // the piano roll shows the clip (by its index in the song's clips) and opens its panel
    openPianoRoll(c.track, h.i);
    return;
  }
  if (h.part === "fadein" || h.part === "fadeout") {
    const which = h.part === "fadein" ? "in" : "out";
    drag = { kind: "fade", i: h.i, which, x, ms: which === "in" ? c.fade_in_ms : c.fade_out_ms };
    return;
  }
  const wasSel = sel.has(h.i);
  if (e.ctrlKey && !e.shiftKey && wasSel && h.part === "body") {
    // Ctrl-click on a selected clip takes it out, unless the mouse moves (then it copies them)
  } else if (e.ctrlKey && !wasSel) sel.add(h.i);
  else if (!wasSel) {
    sel.clear();
    sel.add(h.i);
  }
  const ids = [...sel].filter((i) => song!.clips[i]);
  if (h.part === "gain") {
    drag = { kind: "gain", ids, y, db: 0 };
  } else if ((h.part === "left" || h.part === "right") && e.shiftKey && !M.isNote(c)) {
    // Shift on an edge stretches the clip (pitch kept) instead of trimming it
    drag = { kind: "stretch", side: h.part, ids: [h.i], grab: h.i, x, edge: h.part === "right" ? M.clipEnd(c, T) : M.clipStart(c, T) };
  } else if (h.part === "left" || h.part === "right") {
    drag = { kind: "trim", side: h.part, ids, grab: h.i, x, delta: 0 };
  } else if (e.shiftKey && !M.isNote(c)) {
    drag = { kind: "slip", ids: ids.filter((i) => !M.isNote(song!.clips[i])), x, delta: 0 };
  } else {
    drag = { kind: "move", ids, grab: h.i, x, y, row: h.row, delta: 0, drow: 0, copy: false, moved: false, click: e.ctrlKey && wasSel ? h.i : null, ctrl: e.ctrlKey };
  }
});

function headDown(row: number, zone: "mute" | "solo" | "fold" | "name" | "edge", e: MouseEvent, y: number) {
  const r = rows[row];
  if (!r) return;
  if (zone === "edge") {
    drag = { kind: "height", name: r.name, y, h: boxes[row].h };
    return;
  }
  if (r.lane) return;
  if (zone === "solo") {
    toggleSolo(r.name);
    return;
  }
  if (zone === "mute") {
    const muted = r.mute;
    // a closed group's row mutes the group itself
    send([`track set ${M.quote(r.name)} ${muted ? "unmute" : "mute"}`]);
    return;
  }
  if (zone === "fold" || (r.group && e.detail === 2)) return fold(r.name, !closed.has(r.name));
  if (e.detail === 2) return renameTrack(r.name, row);
  // a click picks the track and selects the row's clips (Ctrl adds them); a drag reorders it
  if (e.ctrlKey) trackSel.has(r.name) ? trackSel.delete(r.name) : trackSel.add(r.name);
  else trackSel = new Set([r.name]);
  if (!e.ctrlKey) sel.clear();
  for (const t of r.tracks) for (const c of spans.get(t) || []) sel.add(c.i);
  drag = { kind: "reorder", name: r.name, row, y, target: row, moved: false };
}

/// Snapped bar and value under the mouse in a lane row.
function laneAt(row: number, x: number, y: number, free: boolean): [number, number] {
  const t = rows[row].lane!.target;
  const q = M.snapTo(beatAt(x), snap, free, T);
  const bar = A.clampBar(song!, T.steady ? 1 + q / 4 : T.barAtBeat(q));
  return [Math.round(bar * 1e6) / 1e6, A.fromPos(t, lanePos(y, rowY(row), boxes[row].h))];
}

/// A press on an automation clip: the body moves it (Ctrl copies), an edge trims it (Shift stretches).
function aclipDown(row: number, i: number, part: A.ClipPart, x: number, y: number, e: MouseEvent) {
  sel.clear();
  pointSel = null;
  aclipSel = i;
  const clip = song!.automation_clips![i];
  const target = rows[row].lane!.target;
  const mode = part === "body" ? "move" : part;
  const to = part === "right" ? A.clipEnd(clip) : clip.start;
  drag = { kind: "aclip", row, toRow: row, target, i, clip, mode, stretch: e.shiftKey && part !== "body", copy: e.ctrlKey && part === "body", x, y, to, moved: false };
}

/// Shift+drag across a lane makes a clip of the range (Ctrl: a new flat clip at the height pressed).
function aclipNewDown(row: number, x: number, y: number, e: MouseEvent) {
  const [bar, v] = laneAt(row, x, y, e.altKey);
  sel.clear();
  pointSel = null;
  aclipSel = null;
  drag = { kind: "aclipnew", row, target: rows[row].lane!.target, x, from: bar, to: bar, value: v, flat: e.ctrlKey, moved: false };
}

/// The points a press edits: a lane's, or a clip's in song bars (`clip` is its index). The point
/// gestures below work on either.
type PointEdit = { key: string; lane: string; clip: number | null; target: A.Target; points: A.Point[] };

function laneEdit(row: number): PointEdit {
  const l = rows[row].lane!;
  return { key: l.key, lane: l.key, clip: null, target: l.target, points: l.points };
}

const clipEditKey = (lane: string, i: number) => `${lane}|clip ${i}`;

function clipEdit(row: number, i: number): PointEdit {
  const l = rows[row].lane!;
  return { key: clipEditKey(l.key, i), lane: l.key, clip: i, target: l.target, points: A.clipBarPoints(song!.automation_clips![i]) };
}

/// The bar and value of a press for this edit: a clip's points stay inside its bars.
function pointAtMouse(clip: number | null, row: number, x: number, y: number, free: boolean): [number, number] {
  const [bar, v] = laneAt(row, x, y, free);
  return [clip == null ? bar : A.clipClampBar(song!.automation_clips![clip], bar), v];
}

/// A click on a lane or a clip's line: on a point it grabs it, elsewhere it adds one there (and grabs that).
function autoDown(ed: PointEdit, row: number, i: number, x: number, y: number, free: boolean) {
  sel.clear();
  if (!ed.target.editable) {
    showError("This lane can't be edited here.");
    return;
  }
  const { key, lane, clip, target } = ed;
  if (i >= 0) {
    pointSel = { key, lane, clip, i };
    drag = { kind: "apoint", row, key, clip, target, base: ed.points, pts: ed.points, i, x, y, moved: false, added: false };
    return;
  }
  const [bar, v] = pointAtMouse(clip, row, x, y, free);
  const add = A.addPoint(ed.points, bar, v);
  pointSel = { key, lane, clip, i: add.i };
  drag = { kind: "apoint", row, key, clip, target, base: add.points, pts: add.points, i: add.i, x, y, moved: false, added: true };
}

/// A click on a segment's middle: a drag bends it; Alt-click switches hold on or off.
function bendDown(ed: PointEdit, row: number, k: number, x: number, y: number, alt: boolean) {
  sel.clear();
  pointSel = null;
  if (alt) {
    setBend(ed, k, A.bendOf(ed.points[k]) === "hold" ? 0 : "hold");
    return;
  }
  drag = { kind: "abend", row, key: ed.key, clip: ed.clip, target: ed.target, base: ed.points, pts: ed.points, k, x, y, moved: false };
}

/// Give segment k this shape: one command line, one undo step.
function setBend(ed: PointEdit, k: number, b: A.Bend) {
  if (!ed.target.editable || !ed.points[k + 1] || A.bendOf(ed.points[k]) === b) return;
  sendPoints(ed, A.bendSegment(ed.points, k, b), null);
}

/// The right-click menu of a segment's middle.
function segMenu(ed: PointEdit, k: number, x: number, y: number) {
  if (!ed.target.editable) return;
  const b = A.bendOf(ed.points[k]);
  menu(
    [
      { label: "Straight", off: b === 0, run: () => setBend(ed, k, 0) },
      { label: "Hold", off: b === "hold", run: () => setBend(ed, k, "hold") },
    ],
    x,
    y,
  );
}

/// The value at height y of a lane row, not rounded (a bend follows the mouse smoothly).
function laneValueAt(row: number, y: number): number {
  const t = rows[row].lane!.target;
  const pos = Math.min(1, Math.max(0, lanePos(y, rowY(row), boxes[row].h)));
  if (t.kind === "volume") return A.fromPos(t, pos);
  if (t.unit === "Hz" && t.lo > 0) return t.lo * Math.pow(t.hi / t.lo, pos);
  return t.lo + pos * (t.hi - t.lo);
}

/// Send a lane's new points: one `automate` line, one undo step. A lane left with no points
/// stays open, empty.
function sendLane(t: A.Target, pts: A.Point[], d: Drag | null) {
  const key = A.laneKey(t);
  if (!pts.length && !lanesOpen.includes(key)) {
    lanesOpen.push(key);
    saveView();
  }
  return send([A.automateLine(t, pts)], d);
}

/// Send new points for a lane or a clip: one line, one undo step. A clip left with no points goes.
function sendPoints(ed: Pick<PointEdit, "target" | "clip">, pts: A.Point[], d: Drag | null) {
  if (ed.clip == null) return sendLane(ed.target, pts, d);
  const c = song!.automation_clips![ed.clip];
  return send([pts.length ? A.clipPointsLine(ed.target, c, ed.clip, A.clipRelPoints(c, pts)) : A.clipDeleteLine(ed.target, c, ed.clip)], d);
}

function removePointAt(ed: PointEdit, i: number) {
  if (!ed.target.editable || i < 0) return;
  if (pointSel?.key === ed.key) pointSel = null;
  sendPoints(ed, A.removePoint(ed.points, i), null);
}

function paintDown(row: number, x: number, alt: boolean) {
  if (!song || !plainRow(row)) return;
  const track = rows[row].tracks[0];
  const pick = patSel.value;
  const b = pick && song.patterns?.some((p) => p.name === pick) ? M.patternBrush(song, track, pick) : brush ?? lastClipOn(track);
  if (!b) {
    showError("Click a clip first: the draw tool places copies of the last clip you clicked.");
    return;
  }
  const at = M.snapDown(beatAt(x), snap, alt, T);
  drag = { kind: "paint", track, row, clip: b, at, places: [at] };
}
function lastClipOn(track: string): Clip | null {
  const list = spans.get(track) || [];
  return list.length ? { ...song!.clips[list[list.length - 1].i] } : null;
}

function rightDown(h: Hit, e: MouseEvent, x: number, y: number) {
  if (h.at === "aclip") {
    if (h.point >= 0) return removePointAt(clipEdit(h.row, h.i), h.point);
    if (h.seg >= 0) return segMenu(clipEdit(h.row, h.i), h.seg, e.clientX, e.clientY);
    const t = rows[h.row].lane!.target;
    if (aclipSel === h.i) aclipSel = null;
    pointSel = null;
    send([A.clipDeleteLine(t, song!.automation_clips![h.i], h.i)]);
    return;
  }
  if (h.at === "clip") {
    // as in FL Studio: right-click deletes, right-drag deletes what it crosses
    drag = { kind: "erase", ids: new Set([h.i]) };
    return;
  }
  if (h.at === "auto" && h.seg >= 0) return segMenu(laneEdit(h.row), h.seg, e.clientX, e.clientY);
  if (h.at === "auto" && rows[h.row]?.lane?.lfo) return laneMenu(h.row, e.clientX, e.clientY);
  if (h.at === "auto") return removePointAt(laneEdit(h.row), h.i);
  if (h.at === "head") return rows[h.row]?.lane ? laneMenu(h.row, e.clientX, e.clientY) : headMenu(h.row, e.clientX, e.clientY);
  if (h.at === "section") return sectionMenu(h.name, Math.max(1, Math.floor(h.bar)), e.clientX, e.clientY);
  if (h.at === "marks") return h.item ? markMenu(h.item, e.clientX, e.clientY) : addMarkMenu(nearestBar(h.bar), e.clientX, e.clientY);
  if (h.at === "lane" || h.at === "below") {
    drag = { kind: "erase", ids: new Set() };
    return;
  }
  void x;
  void y;
}

window.addEventListener("mousemove", (e) => {
  if (!song) return;
  const { x, y } = pos(e);
  if (!drag) return hoverAt(x, y, e.target === cv);
  const d = drag;
  const alt = e.altKey;
  switch (d.kind) {
    case "pan":
      x0 = d.x0 - (x - d.x) / ppb;
      yScroll = d.ys - (y - d.y);
      break;
    case "ruler":
      d.cur = x;
      d.alt = alt;
      if (Math.abs(x - d.x) > 4) d.moved = true;
      break;
    case "mark":
      if (Math.abs(x - d.x) > 4) d.moved = true;
      if (d.moved) d.to = Math.max(K.firstBar(d.item.kind), Math.min(song.song.bars, d.item.bar + Math.round(barAtX(x) - barAtX(d.x))));
      break;
    case "band": {
      d.cx = x;
      d.cy = y;
      sel = new Set([...d.base, ...bandIds(d)]);
      break;
    }
    case "move": {
      if (!d.moved && Math.abs(x - d.x) < 3 && Math.abs(y - d.y) < 3) return;
      if (!d.moved) d.copy = d.ctrl;
      d.moved = true;
      const anchor = M.clipStart(song.clips[d.grab], T);
      d.delta = M.snapDelta(anchor, (x - d.x) / ppb * 4, snap, alt, T);
      // not before the song start
      const first = Math.min(...d.ids.map((i) => M.clipStart(song!.clips[i], T)));
      if (first + d.delta < 0) d.delta = -first;
      const row = M.rowAt(boxes, y - TOP + yScroll);
      if (row >= 0) {
        const drow = row - d.row;
        if (rowsFit(d.ids, drow)) d.drow = drow;
      }
      break;
    }
    case "trim": {
      const c = song.clips[d.grab];
      const raw = (x - d.x) / ppb * 4;
      if (d.side === "right") {
        const end = M.snapTo(M.clipEnd(c, T) + raw, snap, alt, T);
        d.delta = Math.max(M.minLen(snap, alt, T) - M.clipLen(c, T), end - M.clipEnd(c, T));
      } else {
        const p = M.snapTo(M.clipStart(c, T) + raw, snap, alt, T);
        d.delta = Math.min(p - M.clipStart(c, T), M.clipLen(c, T) - M.minLen(snap, alt, T));
        d.delta = Math.max(d.delta, M.leftRoom(song, d.grab));
      }
      break;
    }
    case "stretch": {
      const edge = M.stretchEdge(song, d.grab, d.side, (x - d.x) / ppb * 4, snap, alt);
      if (edge != null) d.edge = edge;
      break;
    }
    case "slip":
      d.delta = M.snapDelta(0, (x - d.x) / ppb * 4, e.altKey ? "none" : snap === "bar" ? "beat" : snap, false);
      break;
    case "warp-marker": {
      const c = song.clips[d.i], first = W.firstBeat(c), p0 = M.clipStart(c, T);
      const place = M.snapTo(beatAt(x), snap, alt, T);
      d.beat = W.withMarker(c, d.k, first + place - p0)[d.k][1];
      d.moved = true;
      break;
    }
    case "transpose": {
      // a semitone every 6 pixels; Alt: a cent a pixel
      const moved = d.y - y;
      d.value = Math.max(-24, Math.min(24, Math.round((d.from + (alt ? moved / 100 : Math.round(moved / 6))) * 100) / 100));
      if (moved !== 0) d.moved = true;
      break;
    }
    case "fade": {
      const c = song.clips[d.i];
      const msPx = 4 * M.beatSecAt(song, M.clipStart(c, T)) * 1000 / ppb;
      const start = d.which === "in" ? c.fade_in_ms : c.fade_out_ms;
      const dx = d.which === "in" ? x - d.x : d.x - x;
      d.ms = Math.max(0, Math.min(M.maxFadeMs(song, d.i), start + dx * msPx));
      break;
    }
    case "gain":
      d.db = Math.round(((d.y - y) / 4) * (e.shiftKey ? 0.25 : 1) * 2) / 2;
      break;
    case "paint": {
      d.places = M.paintPlaces(d.at, beatAt(x), M.clipLen(d.clip, T), alt ? "none" : snap, T);
      break;
    }
    case "aclip": {
      if (!d.moved && Math.abs(x - d.x) < 3 && Math.abs(y - d.y) < 3) return;
      d.moved = true;
      const [bar] = laneAt(d.row, x, y, alt);
      if (d.mode === "move") {
        // the bars the mouse moved by; a drag to another lane row aims at that lane
        const shift = bar - laneAt(d.row, d.x, d.y, alt)[0];
        const r = M.rowAt(boxes, y - TOP + yScroll);
        if (r >= 0 && rows[r].lane?.target.editable) d.toRow = r;
        d.to = Math.max(1, Math.min(song.song.bars + 1 - d.clip.len, d.clip.start + shift));
      } else if (d.mode === "right") d.to = Math.max(d.clip.start + 1 / 256, Math.min(song.song.bars + 1, bar));
      else d.to = Math.max(1, Math.min(A.clipEnd(d.clip) - 1 / 256, bar));
      break;
    }
    case "aclipnew": {
      if (!d.moved && Math.abs(x - d.x) < 3) return;
      d.moved = true;
      d.to = laneAt(d.row, x, y, alt)[0];
      break;
    }
    case "apoint": {
      if (!d.moved && Math.abs(x - d.x) < 3 && Math.abs(y - d.y) < 3) return;
      d.moved = true;
      const [bar, v] = pointAtMouse(d.clip, d.row, x, y, alt);
      d.pts = A.movePoint(d.base, d.i, bar, v);
      break;
    }
    case "abend": {
      if (!d.moved && Math.abs(y - d.y) < 3) return;
      d.moved = true;
      d.pts = A.bendSegment(d.base, d.k, A.bendFor(d.base, d.k, laneValueAt(d.row, y)));
      break;
    }
    case "erase":
    case "mute": {
      const h = hitAt(x, y);
      if (h.at === "clip") d.ids.add(h.i);
      break;
    }
    case "height": {
      const nh = Math.round(Math.max(MIN_H, Math.min(MAX_H, d.h + (y - d.y))));
      heights.set(d.name, nh);
      boxes = M.rowBoxes(rows, heightOf);
      break;
    }
    case "reorder": {
      if (Math.abs(y - d.y) > 4) d.moved = true;
      const row = M.rowAt(boxes, y - TOP + yScroll);
      d.target = row < 0 ? (y < TOP ? 0 : rows.length - 1) : row;
      break;
    }
    case "section": {
      const db = Math.round(T.steady ? (x - d.x) / ppb : barAtX(x) - barAtX(d.x));
      if (db) d.moved = true;
      const len = d.b - d.a;
      if (d.mode === "move") {
        const a = Math.max(1, Math.min(song.song.bars - len, d.a + db));
        d.da = d.db = a - d.a;
      } else if (d.mode === "left") d.da = Math.max(1, Math.min(d.b, d.a + db)) - d.a;
      else d.db = Math.max(d.a, Math.min(song.song.bars, d.b + db)) - d.b;
      break;
    }
  }
});

function bandIds(d: { x: number; y: number; cx: number; cy: number }): number[] {
  // in song terms, so clips scrolled out of view count too
  const pa = beatAt(Math.min(d.x, d.cx)), pb = beatAt(Math.max(d.x, d.cx));
  const ya = Math.min(d.y, d.cy) - TOP + yScroll, yb = Math.max(d.y, d.cy) - TOP + yScroll;
  const out: number[] = [];
  rows.forEach((r, k) => {
    const b = boxes[k];
    if (b.top + b.h < ya || b.top > yb) return;
    for (const t of r.tracks) for (const c of spans.get(t) || []) {
      const p0 = (c.a - 1) * 4, p1 = (c.b - 1) * 4;
      if (p1 >= pa && p0 <= pb) out.push(c.i);
    }
  });
  return out;
}

function hoverAt(x: number, y: number, over: boolean) {
  if (!over) {
    hover = null;
    cv.style.cursor = "";
    return;
  }
  const h = hitAt(x, y);
  hover = h.at === "clip" ? { i: h.i, part: h.part } : null;
  let cur = "";
  if (h.at === "clip") {
    if (tool === "slice") cur = "col-resize";
    else if (tool === "delete") cur = "not-allowed";
    else if (tool === "mute") cur = "pointer";
    else if (h.part === "left" || h.part === "right") cur = "ew-resize";
    else if (h.part === "fadein" || h.part === "fadeout") cur = "pointer";
    else if (h.part === "gain") cur = "ns-resize";
    else cur = "grab";
  } else if (h.at === "head" && h.zone === "edge") cur = "row-resize";
  else if (h.at === "section" && h.zone && h.zone !== "body") cur = "ew-resize";
  else if (h.at === "lane" && tool === "draw") cur = "copy";
  else if (h.at === "auto") cur = h.i >= 0 ? "move" : h.seg >= 0 ? "ns-resize" : "crosshair";
  else if (h.at === "aclip") cur = h.point >= 0 ? "move" : h.seg >= 0 ? "ns-resize" : h.part !== "body" ? "ew-resize" : h.line ? "crosshair" : "grab";
  cv.style.cursor = cur;
}

window.addEventListener("mouseup", (e) => {
  const d = drag;
  if (!d || !song) return;
  drag = null;
  const s = song;
  switch (d.kind) {
    case "pan":
    case "band":
      return;
    case "ruler": {
      const { x } = pos(e);
      if (!d.moved) {
        const bar = Math.max(1, Math.min(barAt(x), uOf(s.song.bars + 0.999)));
        const p = M.snapTo((bar - 1) * 4, snap === "bar" ? "beat" : snap, e.altKey, T);
        invoke("seek", { frame: frameOf(Math.min(1 + p / 4, uOf(s.song.bars + 0.75))) });
      } else {
        // a time selection, looped as FL Studio does
        tsel = rulerSel(d);
        const [la, lb] = rulerRange({ ...d, alt: e.altKey });
        invoke("set_loop", { a: frameOf(la), b: frameOf(lb) });
      }
      return;
    }
    case "mark": {
      if (!d.moved) {
        if (d.item.kind === "marker") invoke("seek", { frame: frameOf(uOf(d.item.bar)) });
        return;
      }
      const l = K.moveLine(s, d.item, d.to);
      if (l) send([l], d);
      return;
    }
    case "move": {
      if (!d.moved) {
        if (d.click != null) sel.delete(d.click);
        return;
      }
      const dest = (t: string) => {
        const r = rowOfTrack(t);
        return rows[moveRow(r, d.drow)]?.tracks[0] ?? t;
      };
      const to = d.drow ? dest : (t: string) => t;
      const lines = M.moveLines(s, d.ids, d.delta, to, d.copy);
      // a clip dropped over another one on its track crossfades with it, in the same undo step
      if (lines.length) lines.push(...M.crossfadeLines(s, d.ids, d.delta, to, d.copy));
      send(lines, d, d.copy ? { from: s.clips.length } : { same: d.ids });
      return;
    }
    case "trim": {
      const lines: string[] = [];
      // a left trim splits and removes: highest index first, so the others keep theirs
      const ids = [...d.ids].sort((a, b) => b - a);
      for (const i of ids) {
        if (d.side === "right") {
          const c = s.clips[i];
          const l = M.trimRightLine(s, i, M.clipEnd(c, T) + Math.max(M.minLen(snap, true, T) - M.clipLen(c, T), d.delta));
          if (l) lines.push(l);
        } else {
          const c = s.clips[i];
          const dd = Math.max(M.leftRoom(s, i), Math.min(d.delta, M.clipLen(c, T) - M.minLen(snap, true, T)));
          lines.push(...M.trimLeftLines(s, i, dd));
        }
      }
      send(lines, d, d.side === "right" ? { same: d.ids } : null);
      return;
    }
    case "stretch": {
      const l = M.stretchLine(s, d.grab, d.side, d.edge);
      if (l) send([l], d, { same: d.ids });
      return;
    }
    case "slip":
      send(d.ids.map((i) => M.slipLine(s, i, d.delta)).filter((l): l is string => !!l), d, { same: d.ids });
      return;
    case "warp-marker":
      if (d.moved && d.beat !== s.clips[d.i].warp_markers?.[d.k][1]) send([warpLine(s, d.i, W.moveArgs(d.k, d.beat))], d, { same: [d.i] });
      return;
    case "transpose":
      if (!d.moved) pitchBox(d.i);
      else if (d.value !== (s.clips[d.i].transpose ?? 0)) send([M.setLine(s, d.i, `transpose=${M.num(d.value)}`)], d, { same: [d.i] });
      return;
    case "fade": {
      const l = M.fadeLine(s, d.i, d.which, d.ms);
      if (l) send([l], d, { same: [...sel] });
      return;
    }
    case "gain":
      send(d.ids.map((i) => M.gainLine(s, i, s.clips[i].gain_db + d.db)).filter((l): l is string => !!l), d, { same: d.ids });
      return;
    case "paint":
      send(d.places.filter((p) => p >= 0).sort((a, b) => a - b).map((p) => M.addLine(d.clip, d.track, p, T)), d, { from: s.clips.length });
      return;
    case "erase":
      if (d.ids.size) {
        for (const i of d.ids) sel.delete(i);
        send(M.removeLines(s, [...d.ids]), d);
      }
      return;
    case "mute": {
      const ids = [...d.ids].filter((i) => s.clips[i]);
      const lines = [...M.muteLines(s, ids.filter((i) => !s.clips[i].mute), true), ...M.muteLines(s, ids.filter((i) => s.clips[i].mute), false)];
      if (lines.length) send(lines, d, { same: [...sel] });
      return;
    }
    case "height":
      saveView();
      return;
    case "aclip": {
      if (!d.moved) return;
      if (d.mode === "move") {
        const to = rows[d.toRow]?.lane?.target ?? null;
        if (d.to === d.clip.start && d.toRow === d.row && !d.copy) return;
        send([A.clipMoveLine(d.target, d.clip, d.i, d.to, d.copy, to)], d);
        return;
      }
      const end = d.mode === "right";
      if (d.to !== (end ? A.clipEnd(d.clip) : d.clip.start)) send([A.clipEdgeLine(d.target, d.clip, d.i, end, d.to, d.stretch)], d);
      return;
    }
    case "aclipnew": {
      if (!d.moved) return;
      const [from, to] = [Math.min(d.from, d.to), Math.max(d.from, d.to)];
      if (!(to > from)) return;
      const hasLane = (rows[d.row].lane?.points.length ?? 0) > 0;
      send([A.clipNewLine(d.target, from, to, d.flat || !hasLane ? A.flatClipPoints(from, to, d.value) : null)], d);
      return;
    }
    case "apoint":
      if (d.moved || d.added) sendPoints(d, d.pts, d);
      return;
    case "abend":
      if (d.moved && A.bendOf(d.pts[d.k]) !== A.bendOf(d.base[d.k])) sendPoints(d, d.pts, d);
      return;
    case "reorder": {
      if (!d.moved || d.target === d.row) return;
      const target = rows[d.target];
      if (!target) return;
      // over a lane: its track
      const to = target.lane ? target.lane.target.track : target.name;
      if (to !== d.name) send([`track move ${M.quote(d.name)} ${d.target > d.row ? "after" : "before"} ${M.quote(to)}`]);
      return;
    }
    case "section": {
      if (!d.moved) {
        invoke("set_loop", { a: frameOf(uOf(d.a)), b: frameOf(uOf(d.b + 1)) });
        return;
      }
      if (d.da || d.db) send([M.sectionLine(d.name, d.a + d.da, d.b + d.db)], d);
      return;
    }
  }
});

/// The bars a ruler drag selects (and loops).
function rulerSel(d: { x: number; cur: number }): M.TimeSel {
  return M.timeSel(barAtX(d.x), barAtX(d.cur), song ? song.song.bars : 1);
}
/// The same bars as places.
function rulerRange(d: { x: number; cur: number; alt: boolean }): [number, number] {
  const [a, b] = M.loopRange(beatAt(d.x), beatAt(d.cur), snap, d.alt, songBeats(), T);
  return [1 + a / 4, 1 + b / 4];
}

cv.addEventListener("dblclick", (e) => e.preventDefault());

cv.addEventListener("wheel", (e) => {
  e.preventDefault();
  const { x } = pos(e);
  if (e.ctrlKey) {
    const at = barAt(Math.max(HEAD, x));
    ppb *= Math.exp(-e.deltaY * 0.0015);
    clampView();
    x0 = at - (Math.max(HEAD, x) - HEAD) / ppb;
  } else if (e.altKey) {
    // every track taller or shorter
    const f = Math.exp(-e.deltaY * 0.0015);
    for (const r of rows) heights.set(r.name, Math.round(Math.max(MIN_H, Math.min(MAX_H, heightOf(r) * f))));
    boxes = M.rowBoxes(rows, heightOf);
    saveView();
  } else if (e.shiftKey || Math.abs(e.deltaX) > Math.abs(e.deltaY)) {
    x0 += (e.shiftKey ? e.deltaY : e.deltaX) / ppb;
  } else {
    yScroll += e.deltaY;
  }
}, { passive: false });

// the timeline's keys, when it was clicked last and no text field has the keyboard
window.addEventListener("mousedown", (e) => {
  const t = e.target as HTMLElement;
  if (!t.closest?.('[data-panel="timeline"]') && !t.closest?.(".menu")) active = false;
  // the last click in another panel (rack, mixer, piano roll...) keeps the clip keys from the timeline
  const panel = t.closest?.("[data-panel]") as HTMLElement | null;
  if (!t.closest?.(".menu")) elsewhere = !!panel && panel.dataset.panel !== "timeline";
}, true);
window.addEventListener("keydown", (e) => {
  if (!active || !song || e.metaKey) return;
  const id = commandFor(e, "timeline");
  const tools: Record<string, Tool> = { "timeline.select": "select", "timeline.draw": "draw", "timeline.slice": "slice", "timeline.delete": "delete", "timeline.mute": "mute" };
  if (id && tools[id]) {
    setTool(tools[id]);
    e.preventDefault();
  } else if (id === "timeline.clear") {
    if (drag) {
      drag = null;
    } else {
      sel.clear();
      tsel = null;
      trackSel.clear();
    }
    closeMenu();
  }
});

// ------------------------------------------------------------------ tool bar (the corner above the track names)
const bar = document.createElement("div");
bar.id = "pltools";
bar.innerHTML = [
  ["select", "Select", '<path d="M3 2l9 5-4 1 2.5 4.5-1.6.9L6.4 9 3 12z"/>'],
  ["draw", "Draw", '<path d="M2 12l1-3 6.5-6.5 2 2L5 11zM10.5 1.5l2 2"/>'],
  ["slice", "Slice", '<path d="M7 1v12M4 4l3-3 3 3"/>'],
  ["delete", "Delete", '<path d="M3 4h8M5.5 4V2.5h3V4M4 4l.6 8h4.8L10 4"/>'],
  ["mute", "Mute", '<path d="M2 5h2.5L8 2v10L4.5 9H2zM10 5l3 4M13 5l-3 4"/>'],
].map(([id, title, svg]) => `<button data-tool="${id}" title="${tipOf(title, `timeline.${id}`)}"><svg viewBox="0 0 14 14">${svg}</svg></button>`).join("")
  + `<select id="plsnap" title="Snap">${M.SNAPS.map((s) => `<option value="${s.id}">${s.label}</option>`).join("")}</select><span id="plsig">4/4</span>`;
panel.append(bar);
onKeys(() => bar.querySelectorAll<HTMLButtonElement>("[data-tool]").forEach((b) => (b.title = tipOf(b.title.replace(/ \(.*\)$/, ""), `timeline.${b.dataset.tool}`))));
const snapSel = bar.querySelector("#plsnap") as HTMLSelectElement;
snapSel.value = snap;
snapSel.addEventListener("change", () => {
  snap = snapSel.value as Snap;
  localStorage.setItem("playlist.snap", snap);
  snapSel.blur();
});
bar.addEventListener("mousedown", (e) => {
  active = true;
  e.stopPropagation();
});
bar.querySelectorAll<HTMLButtonElement>("[data-tool]").forEach((b) => b.addEventListener("click", () => setTool(b.dataset.tool as Tool)));
// the current pattern: the draw tool paints it on the track it is dragged over
const patSel = document.createElement("select");
patSel.id = "plpattern";
patSel.title = "Pattern to paint";
patSel.addEventListener("mousedown", (e) => e.stopPropagation());
patSel.addEventListener("change", () => {
  setCurrentPattern(patSel.value);
  if (patSel.value) setTool("draw");
});
bar.append(patSel);
onCurrentPattern((n) => {
  patSel.value = song?.patterns?.some((p) => p.name === n) ? n : "";
});
/** The pattern list follows the song; the pick stays on its name while it exists. */
function fillPatterns() {
  const names = song?.patterns?.map((p) => p.name) ?? [];
  const html = ['<option value="">Clip</option>', ...names.map((n) => `<option value="${n}">${n}</option>`)].join("");
  if (patSel.dataset.html !== html) {
    patSel.innerHTML = html;
    patSel.dataset.html = html;
  }
  patSel.value = names.includes(currentPattern()) ? currentPattern() : "";
  patSel.hidden = names.length === 0;
}
function setTool(t: Tool) {
  tool = t;
  bar.querySelectorAll<HTMLElement>("[data-tool]").forEach((b) => b.classList.toggle("on", b.dataset.tool === t));
}
setTool("select");

// ------------------------------------------------------------------ foot bar (zoom buttons and the scroll bar)
/// A drag of the scroll bar's thumb is going on: the view stays where the thumb puts it.
let scrolling = false;
const foot = document.createElement("div");
foot.id = "plfoot";
foot.innerHTML = [
  ["out", "Zoom out", '<path d="M3 7h8"/>'],
  ["in", "Zoom in", '<path d="M3 7h8M7 3v8"/>'],
].map(([id, title, svg]) => `<button data-zoom="${id}" title="${title}"><svg viewBox="0 0 14 14">${svg}</svg></button>`).join("")
  + '<div id="plscroll"><i id="plthumb"></i></div>';
panel.append(foot);
const scrollTrack = foot.querySelector("#plscroll") as HTMLElement;
const scrollThumb = foot.querySelector("#plthumb") as HTMLElement;
const trackScroll = document.createElement("div");
trackScroll.id = "plvscroll";
trackScroll.tabIndex = 0;
trackScroll.setAttribute("aria-label", "Scroll playlist tracks");
trackScroll.style.top = TOP + "px";
const scrollHeight = document.createElement("div");
trackScroll.append(scrollHeight);
panel.append(trackScroll);
const trackViewportHeight = () => Math.max(1, cv.clientHeight - TOP);
const trackContentHeight = () => song ? totalH() + 40 : 0;
trackScroll.addEventListener("scroll", () => {
  // Native scroll positions snap to pixels. Preserve fractional wheel/pan offsets.
  if (Math.abs(trackScroll.scrollTop - yScroll) > 0.5) yScroll = trackScroll.scrollTop;
});
function paintTrackScroll() {
  const height = trackContentHeight() + "px";
  if (scrollHeight.style.height !== height) scrollHeight.style.height = height;
  if (Math.abs(trackScroll.scrollTop - yScroll) > 0.5) trackScroll.scrollTop = yScroll;
}
foot.addEventListener("mousedown", (e) => {
  active = true;
  e.stopPropagation();
});
foot.querySelector('[data-zoom="out"]')!.addEventListener("click", () => zoom(0.8));
foot.querySelector('[data-zoom="in"]')!.addEventListener("click", () => zoom(1.25));
const visPlaces = () => lanesW() / ppb;
scrollThumb.addEventListener("pointerdown", (e) => {
  if (e.button !== 0 || !song) return;
  e.preventDefault();
  e.stopPropagation();
  scrollThumb.setPointerCapture(e.pointerId);
  scrolling = true;
  const startX = e.clientX, startLeft = scrollThumb.offsetLeft;
  const move = (ev: PointerEvent) => {
    if (!song) return;
    x0 = S.x0At(startLeft + ev.clientX - startX, visPlaces(), songEnd(), scrollTrack.clientWidth);
  };
  const up = () => {
    scrolling = false;
    scrollThumb.removeEventListener("pointermove", move);
    scrollThumb.removeEventListener("pointerup", up);
    scrollThumb.removeEventListener("pointercancel", up);
  };
  scrollThumb.addEventListener("pointermove", move);
  scrollThumb.addEventListener("pointerup", up);
  scrollThumb.addEventListener("pointercancel", up);
});
scrollTrack.addEventListener("pointerdown", (e) => {
  if (e.button !== 0 || !song || e.target === scrollThumb) return;
  const toward = e.clientX < scrollThumb.getBoundingClientRect().left ? -1 : 1;
  x0 = S.page(x0, visPlaces(), songEnd(), toward);
});
scrollTrack.addEventListener("wheel", (e) => {
  e.preventDefault();
  x0 += (Math.abs(e.deltaX) > Math.abs(e.deltaY) ? e.deltaX : e.deltaY) / ppb;
}, { passive: false });
/// The thumb follows the view; called every frame, writes only when it moved.
function paintScroll() {
  const t = song ? S.thumb(x0, visPlaces(), songEnd(), scrollTrack.clientWidth) : { left: 0, width: 0 };
  const left = `${t.left}px`, width = `${t.width}px`;
  if (scrollThumb.style.left !== left) scrollThumb.style.left = left;
  if (scrollThumb.style.width !== width) scrollThumb.style.width = width;
  scrollTrack.classList.toggle("whole", !!song && t.width >= scrollTrack.clientWidth);
}

// ------------------------------------------------------------------ warp on a clip
type WarpPart = "marker" | "strip" | "toggle" | "detect" | "pitch";
/// What the mouse can take on a clip that is drawn: its markers and, when selected, its controls.
let warpBoxes: { i: number; part: WarpPart; k: number; x: number; y: number; w: number; h: number }[] = [];
const MARKER_STRIP = 10;

const warpLine = (s: M.Song, i: number, args: string) => {
  const c = s.clips[i];
  return `clip warp ${M.quote(c.track)} ${M.pointText(M.clipStart(c, T), T)} ${args} clip=${i}`;
};
const warpSend = (i: number, args: string) => send([warpLine(song!, i, args)], null, { same: [i] });

/// The warp markers of a clip and, on the selected clip, the Warp, Detect and pitch controls.
function drawWarpParts(i: number, c: M.Clip, pl: { p: number; len: number }, cx: number, cy: number, cw: number, ch: number, on: boolean) {
  if (W.isWarped(c) && ch >= MARKER_STRIP) {
    warpBoxes.push({ i, part: "strip", k: -1, x: cx, y: cy, w: cw, h: MARKER_STRIP });
    ctx.fillStyle = ctx.strokeStyle = alpha(C.onClip, 0.9);
    ctx.lineWidth = 1;
    for (const [k, d] of W.shownMarkers(c, pl.len)) {
      const x = Math.round(xOfBeat(pl.p + d)) + 0.5;
      ctx.beginPath();
      ctx.moveTo(x, cy);
      ctx.lineTo(x, cy + ch);
      ctx.stroke();
      ctx.beginPath();
      ctx.moveTo(x - 4, cy);
      ctx.lineTo(x + 4, cy);
      ctx.lineTo(x, cy + 6);
      ctx.closePath();
      ctx.fill();
      warpBoxes.push({ i, part: "marker", k, x: x - 4, y: cy, w: 8, h: MARKER_STRIP });
    }
  }
  if (!on || ch < 18 || cw < 120) return;
  const warped = W.isWarped(c);
  ctx.save();
  ctx.font = "500 10px 'Segoe UI', system-ui, sans-serif";
  ctx.textBaseline = "middle";
  const y = cy + ch - 15, h = 13;
  let x = cx + cw - 3;
  const button = (text: string, part: WarpPart, lit: boolean, w: number) => {
    x -= w;
    ctx.fillStyle = lit ? alpha(C.onClip, 0.85) : alpha(C.shade, 0.7);
    ctx.fillRect(x, y, w, h);
    ctx.fillStyle = lit ? C.shade : alpha(C.onClip, 0.9);
    ctx.textAlign = "center";
    ctx.fillText(text, x + w / 2, y + h / 2 + 0.5);
    warpBoxes.push({ i, part, k: -1, x, y, w, h });
    x -= 3;
  };
  button(W.pitchText(c.transpose ?? 0), "pitch", !!c.transpose, 34);
  if (warped) button("Detect", "detect", false, 38);
  button("Warp", "toggle", warped, 32);
  ctx.restore();
}

function warpDown(h: Extract<Hit, { at: "warp" }>, x: number, y: number) {
  const s = song!, c = s.clips[h.i];
  sel.clear();
  sel.add(h.i);
  if (h.part === "toggle") return void warpSend(h.i, W.isWarped(c) ? "off" : "on");
  if (h.part === "detect") return void warpSend(h.i, "detect");
  if (h.part === "pitch") {
    drag = { kind: "transpose", i: h.i, y, from: c.transpose ?? 0, value: c.transpose ?? 0, moved: false };
    return;
  }
  if (h.part === "marker") {
    drag = { kind: "warp-marker", i: h.i, k: h.k, x, beat: c.warp_markers![h.k][1], moved: false };
    return;
  }
  // a click on the strip is nothing yet; a double click puts a marker there
  if (lastStrip && lastStrip.i === h.i && performance.now() - lastStrip.t < 400) {
    lastStrip = null;
    const d = beatAt(x) - M.clipStart(c, T);
    const [sample, beat] = W.markerAt(c, d);
    return void warpSend(h.i, W.addArgs(sample, beat));
  }
  lastStrip = { i: h.i, t: performance.now() };
}
let lastStrip: { i: number; t: number } | null = null;

/// Type a pitch for the clip.
function pitchBox(i: number) {
  const c = song!.clips[i], b = warpBoxes.find((w) => w.i === i && w.part === "pitch");
  if (!b) return;
  textBox(b.x, b.y - 4, 60, W.pitchText(c.transpose ?? 0), (typed) => {
    const v = W.pitchOf(typed);
    if (v != null && v !== (c.transpose ?? 0)) send([M.setLine(song!, i, `transpose=${M.num(v)}`)], null, { same: [i] });
  });
}

// ------------------------------------------------------------------ menus and text boxes
let menuEl: HTMLElement | null = null;
function closeMenu() {
  menuEl?.remove();
  menuEl = null;
}
type MItem = { label: string; run?: () => void; off?: boolean; on?: boolean } | "-" | { swatches: string[]; pick: (c: string) => void };
function menu(items: MItem[], x: number, y: number) {
  closeMenu();
  const m = document.createElement("div");
  m.className = "menu plmenu";
  m.innerHTML = items
    .map((it, k) => {
      if (it === "-") return `<div class="msep"></div>`;
      if ("swatches" in it) return `<div class="plswatches">${it.swatches.map((c) => `<i data-k="${k}" data-c="${c}" style="background:${c}"></i>`).join("")}</div>`;
      return `<div class="mitem${it.off ? " off" : ""}${it.on ? " on" : ""}" data-k="${k}"><span>${it.label}</span></div>`;
    })
    .join("");
  showOnTop(m);
  const r = m.getBoundingClientRect();
  m.style.left = `${Math.max(0, Math.min(x, innerWidth - r.width - 2))}px`;
  m.style.top = `${Math.max(0, Math.min(y, innerHeight - r.height - 2))}px`;
  m.addEventListener("mousedown", (e) => e.preventDefault());
  m.addEventListener("mousemove", (e) => {
    m.querySelectorAll(".hot").forEach((x) => x.classList.remove("hot"));
    (e.target as HTMLElement).closest(".mitem:not(.off)")?.classList.add("hot");
  });
  m.addEventListener("click", (e) => {
    const t = e.target as HTMLElement;
    const sw = t.closest("i[data-c]") as HTMLElement | null;
    const it = t.closest(".mitem") as HTMLElement | null;
    const k = Number((sw ?? it)?.dataset.k);
    const item = items[k];
    if (!item || item === "-") return;
    closeMenu();
    if ("swatches" in item) item.pick(sw!.dataset.c!);
    else if (!item.off) item.run?.();
  });
  menuEl = m;
}
window.addEventListener("mousedown", (e) => {
  // the canvas closes menus itself: its mousedown may have just opened this one
  if (menuEl && e.target !== cv && !(e.target as HTMLElement).closest(".plmenu")) closeMenu();
});
window.addEventListener("blur", closeMenu);

/// A text box over the canvas at (x, y) that edits `value`; Enter keeps it, Esc or a click away
/// drops it.
function textBox(x: number, y: number, w: number, value: string, done: (v: string) => void, fresh = false) {
  const inp = document.createElement("input");
  inp.className = "text plrename";
  inp.value = value;
  inp.spellcheck = false;
  inp.style.left = `${x}px`;
  inp.style.top = `${y}px`;
  inp.style.width = `${w}px`;
  panel.append(inp);
  inp.focus();
  inp.select();
  let over = false;
  const end = (keep: boolean) => {
    if (over) return;
    over = true;
    const v = inp.value.trim();
    inp.remove();
    if (keep && v && (fresh || v !== value)) done(v);
  };
  inp.addEventListener("keydown", (e) => {
    e.stopPropagation();
    if (e.key === "Enter") end(true);
    if (e.key === "Escape") end(false);
  });
  inp.addEventListener("blur", () => end(false));
}

function renameTrack(name: string, row: number) {
  const r = rows[row];
  textBox(22 + r.depth * 12, rowY(row) + Math.min(boxes[row].h / 2, 15) - 11, HEAD - 58 - r.depth * 12, name, (typed) => {
    const v = named(typed);
    if (!v || v === name) return;
    send([`track rename ${M.quote(name)} ${M.quote(v)}`]).then((ok) => {
      if (ok) {
        if (heights.has(name)) heights.set(v, heights.get(name)!);
        if (closed.delete(name)) closed.add(v);
        if (trackSel.delete(name)) trackSel.add(v);
      }
      saveView();
    });
  });
}

function renameSection(name: string, x: number) {
  const s = song!.song.sections.find((s) => s.name === name);
  if (!s) return;
  const xa = Math.max(HEAD, xOfBar(s.bars[0]));
  textBox(xa, MARKS + RULER, Math.max(90, Math.min(220, xOfBar(s.bars[1] + 1) - xa)), name, (typed) => {
    const v = named(typed);
    if (v && v !== name) send(M.renameSectionLines(s, v));
  });
  void x;
}

/// A typed name the song takes, or null (and the reason in the status line).
function named(typed: string): string | null {
  const v = M.cleanName(typed);
  if (!v) showError("Names use letters, digits, _ and -.");
  return v;
}

function addSection(at: number) {
  if (!song) return;
  const bars = M.newSectionBars(song, at);
  if (!bars) return;
  const name = M.freeSection(song);
  send([M.sectionLine(name, bars[0], bars[1])]).then((ok) => ok && setTimeout(() => renameSection(name, 0), 300));
}

/// The menu of an audio or pattern clip's top-left icon: every item is one batch (one undo step).
function clipMenu(i: number, x: number, y: number) {
  if (!song || !song.clips[i]) return;
  sel.clear();
  sel.add(i);
  const run = (id: CM.ClipAction) => {
    const s = song;
    if (!s || !s.clips[i]) return;
    switch (id) {
      case "editor":
        return openSampleEditor(i);
      case "rename":
        return renameClip(i);
      case "colour":
        return menu(
          [
            { swatches: PALETTE, pick: (c) => send(CM.colourLines(s, i, c)) },
            { label: "Default colour", off: !s.clips[i].color, run: () => send(CM.colourLines(s, i, "")) },
          ],
          x,
          y,
        );
      case "reverse":
        return void send(CM.reverseLines(s, i));
      case "loop":
        return void send(CM.loopLines(s, i));
      case "normalize":
        return void send(CM.normalizeLines(s, i));
      case "split":
        return void send(CM.splitLines(s, i, playBeat()));
      case "duplicate":
        return void send(CM.duplicateClipLines(s, i, snap), null, { from: s.clips.length });
      case "unique":
        return void send(CM.uniqueLines(s, i));
      case "consolidate":
        return void send(CM.consolidateClipLines(i));
      case "delete":
        sel.clear();
        return void send(CM.deleteLines(s, i));
    }
  };
  menu(CM.clipMenuItems(song, i, playBeat()).map((it) => ({ label: it.label, off: it.off, on: it.on, run: () => run(it.id) })), x, y);
}

/// A text box over the clip for its name.
function renameClip(i: number) {
  const b = shown.find((s) => s.i === i);
  const c = song?.clips[i];
  if (!b || !c) return;
  textBox(Math.max(HEAD, b.x), b.y, Math.max(120, Math.min(260, b.w)), c.name || c.sample, (typed) => void send(CM.renameLines(song!, i, typed)), true);
}

function headMenu(row: number, x: number, y: number) {
  const r = rows[row];
  if (!r || !song) return;
  const t = song.tracks.find((t) => t.name === r.name)!;
  const sibs = song.tracks.filter((o) => o.group === t.group && o.name !== t.name);
  // Group takes the picked tracks when this row is one of them, else this row's track
  const picked = trackSel.has(r.name) ? [...trackSel] : [r.name];
  const grouping = M.groupLines(song, picked);
  const groupTo = M.groupTargets(song, r.name);
  menu(
    [
      { label: "Add track", run: () => send([`track add ${M.freeName(song!)}${t.group ? ` group=${M.quote(t.group)}` : ""}`]) },
      { label: "Rename", run: () => renameTrack(r.name, row) },
      { label: "Group", off: !grouping.length, run: () => send(grouping).then((ok) => { if (ok) trackSel.clear(); }) },
      ...(r.group
        ? [
            { label: "Ungroup", run: () => send([M.ungroupLine(r.name)]) },
            { label: closed.has(r.name) ? "Expand" : "Collapse", run: () => fold(r.name, !closed.has(r.name)) },
          ]
        : []),
      { label: r.mute ? "Unmute" : "Mute", run: () => send([`track set ${M.quote(r.name)} ${r.mute ? "unmute" : "mute"}`]) },
      ...(!r.group && r.tracks.length === 1 && t.kind === "track"
        ? [
            t.frozen
              ? { label: "Unfreeze", run: () => send([`track unfreeze ${M.quote(r.name)}`]) }
              : { label: "Freeze", run: () => send([`track freeze ${M.quote(r.name)}`]) },
            { label: "Bounce", off: !!t.frozen, run: () => send([`track bounce ${M.quote(r.name)}`]) },
          ]
        : []),
      ...(r.tracks.length === 1 && M.takeGroups(song, r.name).length ? [{ label: "Takes", run: () => takesMenu(r.name, x, y) }] : []),
      "-",
      { label: "Add lane", off: r.tracks.length !== 1, run: () => addLaneMenu(r.name, x, y) },
      { label: "Show lanes", off: !hiddenOn(r.name).length, run: () => showLanes(r.name) },
      "-",
      { swatches: PALETTE, pick: (c) => send([M.colorLine(r.name, c)]) },
      { label: "Default color", off: !t.color, run: () => send([M.colorLine(r.name, "")]) },
      "-",
      { label: "Move to group", off: !groupTo.length && !t.group, run: () => groupMenu(r.name, x, y) },
      { label: "Move up", off: !sibs.length || row === 0, run: () => moveTrack(r.name, -1) },
      { label: "Move down", off: !sibs.length, run: () => moveTrack(r.name, 1) },
      "-",
      { label: "Delete track", run: () => send([`track remove ${M.quote(r.name)} clips`]) },
    ],
    x,
    y,
  );
}
/// The takes of a track's loop recordings: a take plays the whole pass (the others mute), or, with
/// a time selection, only the bars selected (a comp). Each is one `clip take` line, one undo step.
function takesMenu(track: string, x: number, y: number) {
  if (!song) return;
  const groups = M.takeGroups(song, track);
  const ts = timeSel();
  const items: MItem[] = [];
  for (const g of groups) {
    if (items.length) items.push("-");
    if (groups.length > 1) items.push({ label: g.group, off: true });
    for (const k of g.takes) {
      const on = M.takeIsPicked(song, g, k.take);
      items.push({ label: `${on ? "✓ " : ""}Take ${k.take}`, run: () => send([M.takeLine(g, k.take)]) });
    }
    if (ts) {
      for (const k of g.takes) {
        items.push({ label: `Take ${k.take} in selection`, run: () => send([M.compLine(g, k.take, T.beatAt(ts.a), T.beatAt(ts.b), T)]) });
      }
    }
  }
  menu(items, x, y);
}
/// The groups a track can move into, and no group.
function groupMenu(name: string, x: number, y: number) {
  if (!song) return;
  const t = song.tracks.find((o) => o.name === name);
  if (!t) return;
  menu(
    [
      ...M.groupTargets(song, name).map((g) => ({ label: g, run: () => void send([M.moveToGroupLine(name, g)]) })),
      ...(t.group ? [{ label: "No group", run: () => void send([M.moveToGroupLine(name, "")]) }] : []),
    ],
    x,
    y,
  );
}
/// Fold (collapse) or open (expand) a group's rows; kept per song on this PC, not in the song.
function fold(group: string, shut: boolean) {
  if (shut) closed.add(group);
  else closed.delete(group);
  saveView();
  build();
}

/// The hidden lanes of a track.
const hiddenOn = (track: string) => [...lanesHidden].filter((k) => k.startsWith(`${track}|`));
function showLanes(track: string) {
  for (const k of hiddenOn(track)) lanesHidden.delete(k);
  saveView();
  build();
}
/// The track's parameters to open a lane for: volume, pan, its effects' parameters and its plugins'
/// (insert plugins and the instrument), in a list with a search box.
function addLaneMenu(track: string, x: number, y: number) {
  if (!song) return;
  closeMenu();
  const shownKeys = new Set(rows.filter((r) => r.lane && r.lane.target.track === track).map((r) => r.lane!.key));
  const all = A.targets(song, track, effects, paramsOf(track));
  const m = document.createElement("div");
  m.className = "menu plmenu pllanes";
  const box = document.createElement("input");
  box.type = "search";
  box.placeholder = "Search";
  const list = document.createElement("div");
  list.className = "pllanelist";
  m.append(box, list);
  let shown: A.Target[] = [];
  const fill = () => {
    shown = A.filterTargets(all, box.value);
    list.replaceChildren(
      ...shown.map((t, k) => {
        const it = document.createElement("div");
        it.className = `mitem${shownKeys.has(A.laneKey(t)) ? " off" : ""}`;
        it.dataset.k = String(k);
        const sp = document.createElement("span");
        sp.textContent = t.label;
        it.append(sp);
        return it;
      }),
    );
  };
  fill();
  box.addEventListener("input", fill);
  box.addEventListener("keydown", (e) => {
    if (e.key === "Escape") closeMenu();
    else if (e.key === "Enter") {
      const t = shown.find((x) => !shownKeys.has(A.laneKey(x)));
      if (t) open(t);
    }
    e.stopPropagation();
  });
  const open = (t: A.Target) => {
    const k = A.laneKey(t);
    closeMenu();
    lanesHidden.delete(k);
    if (!lanesOpen.includes(k)) lanesOpen.push(k);
    saveView();
    build();
  };
  list.addEventListener("mousedown", (e) => e.preventDefault());
  list.addEventListener("mousemove", (e) => {
    list.querySelectorAll(".hot").forEach((x) => x.classList.remove("hot"));
    (e.target as HTMLElement).closest(".mitem:not(.off)")?.classList.add("hot");
  });
  list.addEventListener("click", (e) => {
    const it = (e.target as HTMLElement).closest(".mitem:not(.off)") as HTMLElement | null;
    const t = it ? shown[Number(it.dataset.k)] : undefined;
    if (t) open(t);
  });
  showOnTop(m);
  const r = m.getBoundingClientRect();
  m.style.left = `${Math.max(0, Math.min(x, innerWidth - r.width - 2))}px`;
  m.style.top = `${Math.max(0, Math.min(y, innerHeight - r.height - 2))}px`;
  menuEl = m;
  box.focus();
}
function laneMenu(row: number, x: number, y: number) {
  const l = rows[row]?.lane;
  if (!l) return;
  menu(
    [
      l.lfo
        ? { label: "Points", off: !l.target.editable, run: () => sendLane(l.target, A.pointsFrom(l.lfo!), null) }
        : { label: "LFO", off: !l.target.editable, run: () => send([A.lfoLine(l.target, A.lfoFrom(l.target, l.points))]) },
      ...(l.lfo ? [{ label: "LFO settings", run: () => lfoPanel(row, x, y) }] : []),
      "-",
      { label: "Hide lane", run: () => {
        lanesHidden.add(l.key);
        saveView();
        build();
      } },
      { label: "Delete lane", off: !l.target.editable, run: () => {
        lanesOpen = lanesOpen.filter((k) => k !== l.key);
        saveView();
        if (l.points.length || l.lfo) send([A.automateLine(l.target, [])]);
        else build();
      } },
    ],
    x,
    y,
  );
}

/// An LFO lane's settings by (x, y): shape, rate (bars a cycle or Hz), depth, center and phase.
/// Each change sends one `automate ... lfo` line, so one undo step; a number goes on Enter or when
/// its box loses focus.
function lfoPanel(row: number, x: number, y: number) {
  const l = rows[row]?.lane;
  if (!l?.lfo || !l.target.editable) return;
  closeMenu();
  const t = l.target;
  let cur = l.lfo;
  const m = document.createElement("div");
  m.className = "menu plmenu pllfo";
  const field = (label: string, el: HTMLElement) => {
    const r = document.createElement("label");
    const s = document.createElement("span");
    s.textContent = label;
    r.append(s, el);
    m.append(r);
    return r;
  };
  const pick = (opts: [string, string][], value: string, key: A.LfoKey) => {
    const sel = document.createElement("select");
    for (const [v, text] of opts) sel.add(new Option(text, v, false, v === value));
    sel.addEventListener("change", () => apply(key, sel.value));
    return sel;
  };
  const box = (value: number, key: A.LfoKey) => {
    const inp = document.createElement("input");
    inp.type = "number";
    inp.value = String(value);
    inp.step = "any";
    inp.addEventListener("change", () => apply(key, inp.value));
    inp.addEventListener("keydown", (e) => {
      if (e.key === "Escape") closeMenu();
      e.stopPropagation();
    });
    return inp;
  };
  const shapeName = (s: string) => s[0].toUpperCase() + s.slice(1);
  field("Shape", pick(A.LFO_SHAPES.map((s) => [s, shapeName(s)]), cur.shape, "shape"));
  field("Rate", pick([...A.LFO_RATES.map((r): [string, string] => [r, r.includes("/") || r === "1" ? `${r} bar` : `${r} bars`]), ["Hz", "Hz"]], cur.rate ?? "Hz", "rate"));
  const hzRow = field("Hz", box(cur.hz ?? 1, "hz"));
  hzRow.style.display = cur.rate ? "none" : "";
  const unit = t.unit && t.kind !== "pan" && t.unit !== "frac" ? ` (${t.unit})` : "";
  field(`Depth${unit}`, box(cur.depth, "depth"));
  field(`Center${unit}`, box(cur.center, "center"));
  field("Phase", box(cur.phase ?? 0, "phase"));
  function apply(key: A.LfoKey, value: string) {
    const next = A.lfoWith(cur, key, value);
    if (key === "rate") hzRow.style.display = next.rate ? "none" : "";
    const line = A.lfoLine(t, next);
    if (line === A.lfoLine(t, cur)) return;
    cur = next;
    send([line]);
  }
  showOnTop(m);
  const r = m.getBoundingClientRect();
  m.style.left = `${Math.max(0, Math.min(x, innerWidth - r.width - 2))}px`;
  m.style.top = `${Math.max(0, Math.min(y, innerHeight - r.height - 2))}px`;
  menuEl = m;
}

/// Move a track one place among the tracks it shares a group (or the top level) with.
function moveTrack(name: string, dir: number) {
  const row = rows.findIndex((r) => r.name === name);
  const depth = rows[row].depth;
  for (let k = row + dir; k >= 0 && k < rows.length; k += dir) {
    if (rows[k].lane) continue;
    if (rows[k].depth < depth) return;
    if (rows[k].depth === depth) {
      send([`track move ${M.quote(name)} ${dir > 0 ? "after" : "before"} ${M.quote(rows[k].name)}`]);
      return;
    }
  }
}

// ------------------------------------------------------------------ tempo, signature and marker row
/// Where the row's items drew last (for clicks).
let markBoxes: K.ItemBox[] = [];
const MARK_COLOR: Record<K.Kind, string> = { tempo: "#d4b13f", signature: "#4fb6c4", marker: "#e06374" };

/// The bar line nearest a bar position.
const nearestBar = (bar: number) => Math.max(1, Math.min(song ? song.song.bars : 1, Math.round(bar)));

function drawMarks(w: number, d: Drag | null) {
  if (!song) return;
  ctx.save();
  ctx.beginPath();
  ctx.rect(HEAD, 0, w - HEAD, MARKS);
  ctx.clip();
  ctx.font = "10px 'Segoe UI', system-ui, sans-serif";
  ctx.textBaseline = "middle";
  let list = K.items(song);
  if (d?.kind === "mark" && d.moved) list = list.map((it) => (it.kind === d.item.kind && it.bar === d.item.bar ? { ...it, bar: d.to } : it)).sort((a, b) => a.bar - b.bar);
  // tempo ramps: a slope from the previous change's bar line up (faster) or down (slower) to the
  // ramp's bar line
  for (const r of K.slopes(song)) {
    const x0 = xOfBar(r.from), x1 = xOfBar(r.to);
    if (x1 < HEAD || x0 > w) continue;
    const top = 3, bot = MARKS - 3;
    const y0 = r.bpm1 > r.bpm0 ? bot : r.bpm1 < r.bpm0 ? top : MARKS / 2;
    const y1 = r.bpm1 > r.bpm0 ? top : r.bpm1 < r.bpm0 ? bot : MARKS / 2;
    ctx.fillStyle = MARK_COLOR.tempo;
    ctx.globalAlpha = 0.16;
    ctx.beginPath();
    ctx.moveTo(x0, bot);
    ctx.lineTo(x0, y0);
    ctx.lineTo(x1, y1);
    ctx.lineTo(x1, bot);
    ctx.closePath();
    ctx.fill();
    ctx.globalAlpha = 1;
    ctx.strokeStyle = MARK_COLOR.tempo;
    ctx.lineWidth = 1.5;
    ctx.beginPath();
    ctx.moveTo(x0, y0);
    ctx.lineTo(x1, y1);
    ctx.stroke();
  }
  markBoxes = K.layout(list, (b) => xOfBar(b), (it) => Math.min(140, ctx.measureText(it.text).width + 9));
  for (const b of markBoxes) {
    if (b.x > w || b.x + b.w < HEAD) continue;
    ctx.fillStyle = MARK_COLOR[b.kind];
    ctx.fillRect(Math.round(b.x), 2, 2, MARKS - 4);
    ctx.globalAlpha = 0.22;
    ctx.fillRect(Math.round(b.x), 2, b.w, MARKS - 4);
    ctx.globalAlpha = 1;
    ctx.save();
    ctx.beginPath();
    ctx.rect(b.x, 0, b.w, MARKS);
    ctx.clip();
    ctx.fillStyle = C.onClip;
    ctx.fillText(b.text, b.x + 5, MARKS / 2);
    ctx.restore();
  }
  ctx.restore();
}

/// Type a new value for an item (Enter sets it).
function editMark(it: K.Item) {
  const b = markBoxes.find((o) => o.kind === it.kind && o.bar === it.bar);
  const x = Math.max(HEAD, b ? b.x : xOfBar(it.bar));
  textBox(x, 0, it.kind === "marker" ? 140 : 70, it.text, (typed) => {
    const l = K.setLine(it.kind, it.bar, typed, it.ramp);
    if (l) send([l]);
    else showError(it.kind === "tempo" ? "Type a tempo from 40 to 300." : it.kind === "signature" ? "Type a time signature like 7/8." : "Type a name.");
  });
}
/// Add a tempo change, a time signature or a marker at a bar.
function addMark(kind: K.Kind, bar: number) {
  if (!song) return;
  const it = { kind, bar, text: K.valueAt(song, kind, bar) };
  textBox(Math.max(HEAD, xOfBar(bar)), 0, kind === "marker" ? 140 : 70, it.text, (typed) => {
    const l = K.setLine(kind, bar, typed);
    if (l) send([l]);
    else showError(kind === "tempo" ? "Type a tempo from 40 to 300." : kind === "signature" ? "Type a time signature like 7/8." : "Type a name.");
  }, true);
}
function addMarkMenu(bar: number, x: number, y: number) {
  if (!song) return;
  const has = (k: K.Kind) => K.items(song!).some((o) => o.kind === k && o.bar === bar);
  menu(
    (["tempo", "signature", "marker"] as K.Kind[]).map((k) => ({ label: K.KIND_LABEL[k], off: has(k) || bar < K.firstBar(k), run: () => addMark(k, bar) })),
    x,
    y,
  );
}
function markMenu(it: K.Item, x: number, y: number) {
  menu(
    [
      { label: "Change", run: () => editMark(it) },
      ...(it.kind === "tempo" ? [{ label: it.ramp ? "No ramp" : "Ramp", run: () => send([K.rampLine(it)!]) }] : []),
      { label: "Remove", run: () => send([K.removeLine(it)]) },
    ],
    x,
    y,
  );
}

function sectionMenu(name: string | null, bar: number, x: number, y: number) {
  if (!song) return;
  if (!name) {
    menu([{ label: "Add section", off: !M.newSectionBars(song, bar), run: () => addSection(bar) }], x, y);
    return;
  }
  menu(
    [
      { label: "Rename", run: () => renameSection(name, 0) },
      { label: "Loop", run: () => { const s = song!.song.sections.find((s) => s.name === name)!; invoke("set_loop", { a: frameOf(uOf(s.bars[0])), b: frameOf(uOf(s.bars[1] + 1)) }); } },
      "-",
      { label: "Delete section", run: () => send([`section remove ${M.quote(name)}`]) },
    ],
    x,
    y,
  );
}

// ------------------------------------------------------------------ for main.ts and the menus
/// A new song from the player (or the same song, changed).
export function setSong(s: Song | null, version: number) {
  const old = song;
  sampleEditorSong(s);
  const was = old?.song.name;
  // the selection follows the clips: the same indexes after our own edit, else by what they are
  let keep: number[] = [];
  if (s && old && was === s.song.name) {
    if (selectAfter?.same) keep = selectAfter.same.filter((i) => i < s.clips.length);
    else if (selectAfter?.from != null) keep = s.clips.map((_, i) => i).filter((i) => i >= selectAfter!.from!);
    else keep = remap(old, s, [...sel]);
  }
  selectAfter = null;
  song = s;
  fillPatterns();
  songVersion = version;
  if (pending && pending.version !== version) pending = null;
  if (!s) return clear();
  loadLaneParams(s);
  if (s.song.name !== was) {
    sel.clear();
    loadView();
    fitted = false;
  }
  sel = new Set(keep);
  build();
  fitView();
}
function remap(a: Song, b: Song, ids: number[]): number[] {
  const key = (c: Clip) => `${c.track}|${M.clipStart(c)}|${M.clipLen(c)}|${c.sample}|${c.start}|${c.gain_db}|${c.notes}`;
  const want = new Map<string, number>();
  for (const i of ids) if (a.clips[i]) want.set(key(a.clips[i]), (want.get(key(a.clips[i])) || 0) + 1);
  const out: number[] = [];
  b.clips.forEach((c, i) => {
    const k = key(c), n = want.get(k);
    if (n) {
      out.push(i);
      want.set(k, n - 1);
    }
  });
  return out;
}

export function setState(s: State) {
  st = s;
  if (song) barFrames = (240 / M.tempo(song)) * st.sr;
  // keep the playhead in view while playing
  if (follow && st.playing && st.pos != null && song && !drag && !scrolling) {
    const b = barOfFrame(st.pos), vis = lanesW() / ppb;
    if (b > x0 + vis * 0.95 || b < x0) x0 = b - vis * 0.05;
  }
}

export function clear() {
  song = null;
  rows = [];
  boxes = [];
  spans = new Map();
  closed = new Set();
  trackSel = new Set();
  sel = new Set();
  fitted = false;
  yScroll = 0;
  lastLanesW = 0;
  drag = null;
  pending = null;
}

/// Fit the whole song to the timeline's width, once per song (and on View > Whole song).
export function fitView(force = false) {
  if (!song || (fitted && !force) || lanesW() <= 0) return;
  ppb = lanesW() / songEnd();
  x0 = 1;
  fitted = true;
}

export function zoom(f: number) {
  if (!song) return;
  // around the playhead when it is in view, else around the middle
  const vis = lanesW() / ppb, b = st.pos != null ? barOfFrame(st.pos) : 1;
  const at = b >= x0 && b <= x0 + vis ? b : x0 + vis / 2;
  const px = (at - x0) * ppb;
  ppb *= f;
  clampView();
  x0 = at - px / ppb;
}

export function zoomToSelection() {
  if (!song || !sel.size) return;
  const ids = [...sel].filter((i) => song!.clips[i]);
  const a = Math.min(...ids.map((i) => M.clipStart(song!.clips[i], T))), b = Math.max(...ids.map((i) => M.clipEnd(song!.clips[i], T)));
  const pad = (b - a) * 0.05 + 0.25;
  ppb = lanesW() / ((b - a + 2 * pad) / 4);
  clampView();
  x0 = 1 + (a - pad) / 4;
  const rs = ids.map((i) => rowOfTrack(song!.clips[i].track)).filter((r) => r >= 0);
  if (rs.length) {
    const top = boxes[Math.min(...rs)].top, vis = cv.clientHeight - TOP;
    if (top < yScroll || top > yScroll + vis * 0.8) yScroll = top - 10;
  }
}

/// Scroll to what the picked change log entry changed, when it is out of view.
export function showPicked(p: Picked) {
  if (!song) return;
  const names = new Set([...p.tracks, ...p.removed.map((g) => g.track)]);
  const rowI = rows.findIndex((r) => r.tracks.some((t) => names.has(t)));
  if (rowI >= 0) {
    const y = boxes[rowI].top, vis = cv.clientHeight - TOP;
    if (y < yScroll || y + boxes[rowI].h > yScroll + vis) yScroll = Math.max(0, y - vis / 3);
  }
  const bars: number[] = [];
  for (const r of rows) for (const t of r.tracks) for (const c of spans.get(t) || []) if (p.clips.includes(c.i)) bars.push(c.a);
  bars.push(...p.removed.map((g) => g.a));
  for (const s of song.song.sections) if (p.sections.includes(s.name)) bars.push(uOf(s.bars[0]));
  if (bars.length) {
    const a = Math.min(...bars), vis = lanesW() / ppb;
    if (a < x0 || a > x0 + vis * 0.95) x0 = a - vis * 0.1;
  }
}

const selIds = () => (song ? [...sel].filter((i) => song!.clips[i]) : []);
/// The lane row of the picked automation point, or -1.
const pointRow = () =>
  pointSel ? rows.findIndex((r) => r.lane?.key === pointSel!.lane && pointSel!.i < (pointSel!.clip == null ? r.lane.points.length : (song?.automation_clips?.[pointSel!.clip]?.points.length ?? 0))) : -1;

/// The time selection, while it is inside the song (a song made shorter drops it).
const timeSel = () => (song && tsel && tsel.b <= song.song.bars + 1 ? tsel : null);
/// Copy the time selection's clips (cut at its edges, by `time clips`) to the clipboard.
function copyTime(): Promise<boolean> {
  const ts = timeSel();
  if (!ts) return Promise.resolve(false);
  return invoke<{ ok: boolean; output: string[] | string }>("edit", { lines: [M.timeLine("clips", ts)] }).then(
    (r) => {
      const cp = r.ok ? M.copiedOfTime(r.output) : null;
      if (!cp) {
        showError(errorLine(r.output));
        return false;
      }
      clipboard = cp;
      return true;
    },
    (err) => {
      showError(String(err));
      return false;
    },
  );
}
/// One `time` action on the time selection.
function timeEdit(what: "delete" | "insert" | "split" | "clear"): Promise<boolean> {
  const ts = timeSel();
  if (!ts) return Promise.resolve(false);
  sel.clear();
  return send([M.timeLine(what, ts)]).then((ok) => {
    if (ok) tsel = M.timeSelAfter(what, ts);
    return ok;
  });
}

/// The Edit menu.
export const edits = {
  hasSelection: () => selIds().length > 0 || pointRow() >= 0 || !!timeSel(),
  /// A selected automation clip can only be deleted; Cut and Copy don't take one.
  canDelete: () => edits.hasSelection() || aclipSel != null,
  canPaste: () => !!clipboard && !!song,
  canSplit: () => !!song && selIds().some((i) => M.clipStart(song!.clips[i]) < playBeat() - 1e-6 && M.clipEnd(song!.clips[i]) > playBeat() + 1e-6),
  /// Audio clips are selected (Consolidate; the command refuses clips on several tracks).
  canConsolidate: () => !!song && selIds().length > 0 && selIds().every((i) => !song!.clips[i].notes),
  consolidate() {
    if (song) send([M.consolidateLine(selIds())]);
  },
  hasClips: () => !!song && song.clips.length > 0,
  /// A time selection (a ruler drag) is on.
  hasTime: () => !!timeSel(),
  copy() {
    if (!song) return;
    // no clips picked: the time selection's clips, cut at its edges
    if (!selIds().length && timeSel()) {
      copyTime();
      return;
    }
    clipboard = M.copyOf(song, selIds());
  },
  cut() {
    if (!song) return;
    const ts = timeSel();
    if (!selIds().length && ts) {
      copyTime().then((ok) => ok && timeEdit("clear"));
      return;
    }
    if (!selIds().length) return;
    clipboard = M.copyOf(song, selIds());
    edits.del();
  },
  /// Delete time, Insert time and Split at selection (Edit menu): one `time` line each.
  deleteTime: () => timeEdit("delete"),
  insertTime: () => timeEdit("insert"),
  splitTime: () => timeEdit("split"),
  paste() {
    if (!song || !clipboard) return;
    // at the playhead, on the grid
    const p = M.snapDown(playBeat(), snap, false, T);
    send(M.pasteLines(song, clipboard, p, M.selectedTrack(song, selIds())), null, { from: song.clips.length });
  },
  duplicate() {
    if (song) send(M.duplicateLines(song, selIds(), snap), null, { from: song.clips.length });
  },
  del() {
    if (!song) return;
    const pr = pointRow();
    if (aclipSel != null && !selIds().length) {
      const c = song.automation_clips?.[aclipSel];
      const r = c ? rows.find((q) => q.lane?.key === A.laneKey({ track: c.track, param: c.param, fx: c.fx })) : null;
      const i = aclipSel;
      aclipSel = null;
      if (c && r?.lane) send([A.clipDeleteLine(r.lane.target, c, i)]);
      return;
    }
    if (pr >= 0 && !selIds().length) return removePointAt(pointSel!.clip == null ? laneEdit(pr) : clipEdit(pr, pointSel!.clip), pointSel!.i);
    // no clips picked: the clips in the time selection go (cut at its edges)
    if (!selIds().length && timeSel()) return void timeEdit("clear");
    const ids = selIds();
    sel.clear();
    send(M.removeLines(song, ids));
  },
  split() {
    if (song) send(M.splitLines(song, selIds(), playBeat()));
  },
  selectAll() {
    if (song) sel = new Set(song.clips.map((_, i) => i));
  },
  /// A clip or a time selection is selected (Loop selection needs one; an automation point is
  /// not enough).
  hasClipSelection: () => selIds().length > 0 || !!timeSel(),
  /// Loop the bars of the selected clips, else the time selection (Play > Loop selection).
  loopSelection() {
    const ts = timeSel();
    const r = song && (selIds().length ? M.selectionLoop(song, selIds()) : ts ? [ts.a, ts.b] : null);
    if (r) invoke("set_loop", { a: frameOf(uOf(r[0])), b: frameOf(uOf(r[1])) });
  },
  /// The clip keys (Ctrl+X, C, V, D, E, A and Del) belong to the timeline unless the last click
  /// was in another panel.
  live: () => !elsewhere,
};

/// For main.ts: frames and bar positions of the song (1-based bars, fractional).
export const view = {
  following: () => follow,
  setFollow: (on: boolean) => (follow = on),
  frameOf: (bar: number) => frameOf(uOf(bar)),
  barOfFrame: (f: number) => barOfU(barOfFrame(f)),
  songEnd: () => (song ? song.song.bars + 1 : 2),
  /// The bar the playhead is in and the beat in that bar (both from 1, whole).
  playPlace(): [number, number] | null {
    if (st.pos == null || !song) return null;
    if (T.steady) {
      const beats = st.pos / (barFrames / 4);
      return [Math.floor(beats / 4) + 1, Math.floor(beats % 4) + 1];
    }
    const p = playBeat(), bar = Math.floor(T.barAtBeat(p + 1e-9));
    return [bar, Math.floor(p - T.beatAt(bar) + 1e-9) + 1];
  },
};

/// Resolves when the edits sent so far have answered.
export const settled = () => Promise.all([...busy]).then(() => {});

/// Where a sample dropped at a client point would land, for the browser panel (browser/drops.ts):
/// the plain track under the point, or the space under the last track (a new track then), at the
/// snapped beat. `x`, `y` and `h` are the client position and height of the clip's start line.
/// Null anywhere else (a group, the headers, past the song's end).
export function timelineSpotAt(clientX: number, clientY: number): Placed | null {
  if (!song) return null;
  const r = cv.getBoundingClientRect();
  const x = clientX - r.left, y = clientY - r.top;
  if (x < HEAD || x > r.width || y < TOP || y > r.height) return null;
  const p = Math.max(0, M.snapDown(beatAt(x), snap, false, T));
  if (p >= T.beatAt(song.song.bars + 1)) return null;
  const bar = T.steady ? Math.floor(p / 4) + 1 : Math.floor(T.barAtBeat(p + 1e-9));
  const at = { bar, beat: Math.round((p - T.beatAt(bar)) * 10000) / 10000 + 1, x: r.left + xOfBeat(p) };
  const row = M.rowAt(boxes, y - TOP + yScroll);
  if (row >= 0) {
    if (!plainRow(row)) return null;
    return { ...at, track: rows[row].tracks[0], row, below: false, y: r.top + rowY(row), h: boxes[row].h };
  }
  const end = boxes.length ? boxes[boxes.length - 1].top + boxes[boxes.length - 1].h : 0;
  return { ...at, track: "", row: rows.length, below: true, y: r.top + TOP + end - yScroll, h: ROW_H };
}

/// Place a song sample (or slice, `name.3`) where the mouse is, for drops from the browser panel.
/// `before` runs first in the same batch (for example `sample kick kick_56` to add a library
/// sample to the song), so the drop is one undo step. Over a plain track's lane the clip goes on
/// that track at the snapped place; below the last track a new track is added for it. Returns false
/// (nothing sent) anywhere else.
export function dropOnTimeline(sampleRef: string, clientX: number, clientY: number, before: string[] = []): Promise<boolean> {
  if (!song) return Promise.resolve(false);
  const r = cv.getBoundingClientRect();
  const x = clientX - r.left, y = clientY - r.top;
  if (x < HEAD || x > r.width || y < TOP || y > r.height) return Promise.resolve(false);
  const p = Math.max(0, M.snapDown(beatAt(x), snap, false, T));
  const row = M.rowAt(boxes, y - TOP + yScroll);
  const len = M.dropLen(song, sampleSec(sampleRef), p, snap);
  const clip = { ...emptyClip(sampleRef), beats: len };
  let lines: string[];
  if (row >= 0) {
    if (!plainRow(row)) return Promise.resolve(false);
    lines = [...before, M.addLine(clip, rows[row].tracks[0], p, T)];
  } else {
    const name = M.freeName(song, M.cleanName(sampleRef.split(".")[0].replace(/[^A-Za-z0-9_-]/g, "_")) || "track");
    lines = [...before, `track add ${name}`, M.addLine(clip, name, p, T)];
  }
  return send(lines, null, { from: song.clips.length });
}
/// Where files dropped from Explorer land: the snapped place under the point and the plain tracks
/// from the row under it down (none below the last track: new tracks then). Null over a group,
/// the headers or outside the lanes.
function fileSpot(clientX: number, clientY: number): { p: number; bar: number; tracks: string[]; mark: { x: number; y: number; h: number } } | null {
  if (!song) return null;
  const r = cv.getBoundingClientRect();
  const view = { x0, ppb, head: HEAD, top: TOP, yScroll, width: r.width, height: r.height };
  const at = M.fileDropAt(song, rows, boxes, view, clientX - r.left, clientY - r.top, snap, ROW_H);
  if (!at) return null;
  const row = at.row;
  const tracks = row >= rows.length ? [] : [...new Set(rows.slice(row).filter((_, k) => plainRow(row + k)).map((r) => r.tracks[0]))];
  return { p: at.p, bar: at.bar, tracks, mark: { x: at.x, y: at.y, h: at.h } };
}
/// The line that shows where files dragged in from Explorer will land (canvas px), or none.
let fileMark: { x: number; y: number; h: number } | null = null;
/// Files dragged from Explorer are over client point (x, y), or gone (null): show where they land.
export function showFileDrop(clientX: number | null, clientY = 0) {
  fileMark = clientX == null ? null : fileSpot(clientX, clientY)?.mark ?? null;
}
/// Whether files dropped at a client point would land on the playlist.
export const filesLandAt = (clientX: number, clientY: number) => !!fileSpot(clientX, clientY);

/// Audio files dropped from Explorer: copy them into the project and add them as samples (as
/// Import audio does), then a clip of each where they were dropped, the next ones on the tracks
/// below (new tracks past the last). One batch, so one undo step. False when the point is not on
/// the playlist.
export async function dropFilesOnTimeline(paths: string[], clientX: number, clientY: number): Promise<boolean> {
  const spot = fileSpot(clientX, clientY);
  if (!spot || !song) return false;
  const files = await invoke<M.Imported[]>("project_import_lines", { files: paths });
  if (!files.length || !song) return false;
  return send(M.fileDropLines(song, files, spot.tracks, spot.p, snap), null, { from: song.clips.length });
}

/// A .mid file dropped from Explorer: its notes as one note clip on the track under the point,
/// from the bar it was dropped in (as Import MIDI file does).
export async function dropMidiOnTimeline(path: string, clientX: number, clientY: number): Promise<boolean> {
  const spot = fileSpot(clientX, clientY);
  if (!spot) return false;
  if (!spot.tracks.length) {
    showError("Drop a MIDI file on a track with an instrument.");
    return true;
  }
  await invoke("midi_import_file", { track: spot.tracks[0], path, atBar: spot.bar });
  return true;
}

/// What the timeline shows, for driving the app in tests (tests/playlist_app.mjs).
(window as unknown as { __playlist: unknown }).__playlist = {
  clips: () => shown.map((b) => ({ ...b, track: song?.clips[b.i]?.track })),
  rows: () => rows.map((r, k) => ({ name: r.name, group: r.group, plain: plainRow(k), depth: r.depth, color: r.color, solo: soloed(r.name), y: rowY(k), h: boxes[k].h })),
  selected: () => [...sel].sort((a, b) => a - b),
  lanes: () => rows.flatMap((r, k) => (r.lane ? [{ key: r.lane.key, label: r.lane.target.label, editable: r.lane.target.editable, points: r.lane.points, y: rowY(k), h: boxes[k].h }] : [])),
  song: () => song,
  version: () => songVersion,
  snap: () => snap,
  tool: () => tool,
  drag: () => (drag ? { ...drag, ids: "ids" in drag ? [...drag.ids] : undefined } : null),
  view: () => ({ x0, ppb, yScroll, head: HEAD, top: TOP }),
};

const emptyClip = (sample: string): Clip => ({
  track: "", bars: [1, 1], sample, beat: 1, beats: null, notes: null, start: 0, loop: false, reverse: false, gain_db: 0, fade_in_ms: 2, fade_out_ms: 2,
});
