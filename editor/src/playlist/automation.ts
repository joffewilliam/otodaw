// Automation lanes in the playlist (docs/editor.md part 11, "Automation lanes"): which parameters
// a track can automate, how a value sits in a lane's height, the point edits and the `automate`
// line each edit sends. No drawing, no DOM and no Tauri here, so the tests run in node
// (tests/automation.test.ts). An edit sends the lane's whole new point list as one `automate`
// line (or `automate ... off` when the last point goes), the same command the agent uses.
import { dbToPos, posToDb, SILENT_DB } from "../mixer/model.ts";
import type { Automation, Song } from "./model.ts";
import { num, quote } from "./model.ts";

/// One effect parameter `automate` takes (the `effect_params` command lists them).
export type ParamInfo = { name: string; lo: number; hi: number; unit: string };
export type EffectInfo = { name: string; params: ParamInfo[] };

/// What a lane draws: the track's volume or pan, or a parameter of the effect at `fx` (1-based).
export type Target = {
  track: string;
  /// the param as the song file names it (volume_db, pan, an effect's param, a plugin's id)
  param: string;
  fx: number | string | null;
  label: string;
  kind: "volume" | "pan" | "fx" | "other";
  lo: number;
  hi: number;
  unit: string;
  /// false for lanes the editor can show but not edit (plugin parameters, effects named in the file)
  editable: boolean;
};
export type Point = [number, number];

export const laneKey = (t: { track: string; param: string; fx?: unknown }) => `${t.track}|${t.param}|${t.fx ?? ""}`;

const firstWord = (spec: string) => spec.trim().split(/\s+/)[0] ?? "";

/// Every parameter of `track` a lane can draw: volume, pan, then each automatable parameter of each
/// built-in effect in its chain, in chain order.
export function targets(song: Song, track: string, effects: EffectInfo[]): Target[] {
  const t = song.tracks.find((x) => x.name === track);
  if (!t) return [];
  const out: Target[] = [
    { track, param: "volume_db", fx: null, label: "Volume", kind: "volume", lo: SILENT_DB, hi: 12, unit: "dB", editable: true },
    { track, param: "pan", fx: null, label: "Pan", kind: "pan", lo: -1, hi: 1, unit: "", editable: true },
  ];
  (t.fx || []).forEach((spec, j) => {
    const name = firstWord(spec);
    const e = effects.find((x) => x.name === name);
    if (!e) return;
    for (const p of e.params) {
      out.push({ track, param: p.name, fx: j + 1, label: `${j + 1} ${name} ${p.name}`, kind: "fx", lo: p.lo, hi: p.hi, unit: p.unit, editable: true });
    }
  });
  return out;
}

/// The lane for a lane in the song file: its target from `targets`, or a shown-only lane (a plugin
/// parameter, or an effect the file names instead of numbering) scaled to its own points.
export function targetOf(song: Song, a: Automation, effects: EffectInfo[]): Target {
  const fx = a.fx == null ? null : (a.fx as number | string);
  const hit = targets(song, a.track, effects).find((t) => t.param === a.param && t.fx === fx);
  if (hit) return hit;
  const vs = a.points.map((p) => p[1]);
  let lo = Math.min(...vs), hi = Math.max(...vs);
  if (!(hi > lo)) {
    lo -= 1;
    hi += 1;
  }
  const label = fx === "instrument" ? `instrument ${a.param}` : fx != null ? `${fx} ${a.param}` : a.param;
  return { track: a.track, param: a.param, fx, label, kind: "other", lo, hi, unit: "", editable: false };
}

/// The lanes under a track, in order: the song's lanes on it, then the ones opened by hand that
/// have no points yet (`open`: lane keys), minus the hidden ones.
export function lanesOf(song: Song, track: string, effects: EffectInfo[], open: string[], hidden: Set<string>): { target: Target; points: Point[] }[] {
  const out: { target: Target; points: Point[] }[] = [];
  const seen = new Set<string>();
  for (const a of song.automation || []) {
    if (a.track !== track) continue;
    const t = targetOf(song, a, effects);
    const k = laneKey(t);
    seen.add(k);
    if (!hidden.has(k)) out.push({ target: t, points: a.points.map((p) => [p[0], p[1]] as Point) });
  }
  const all = targets(song, track, effects);
  for (const k of open) {
    if (seen.has(k) || hidden.has(k)) continue;
    const t = all.find((x) => laneKey(x) === k);
    if (t) {
      seen.add(k);
      out.push({ target: t, points: [] });
    }
  }
  return out;
}

// ------------------------------------------------------------------ values in the lane's height
const logScale = (t: Target) => t.unit === "Hz" && t.lo > 0;

/// A value to a height in the lane, 0 (bottom) to 1 (top). Volume follows the mixer's fader.
export function toPos(t: Target, v: number): number {
  if (t.kind === "volume") return dbToPos(v);
  if (!(t.hi > t.lo)) return 0.5;
  const f = logScale(t) ? Math.log(Math.max(v, t.lo) / t.lo) / Math.log(t.hi / t.lo) : (v - t.lo) / (t.hi - t.lo);
  return Math.min(1, Math.max(0, f));
}

/// A height in the lane (0 to 1) to the value the song gets, rounded as the lane shows it.
export function fromPos(t: Target, pos: number): number {
  pos = Math.min(1, Math.max(0, pos));
  if (t.kind === "volume") {
    const db = posToDb(pos);
    return !isFinite(db) || db <= SILENT_DB ? SILENT_DB : Math.round(db * 10) / 10;
  }
  if (t.kind === "pan") {
    const v = t.lo + pos * (t.hi - t.lo);
    return Math.abs(v) < 0.02 ? 0 : Math.round(v * 100) / 100;
  }
  const v = logScale(t) ? t.lo * Math.pow(t.hi / t.lo, pos) : t.lo + pos * (t.hi - t.lo);
  return roundTo(t, v);
}

function roundTo(t: Target, v: number): number {
  v = Math.min(t.hi, Math.max(t.lo, v));
  if (t.unit === "Hz") return v >= 1000 ? Math.round(v / 10) * 10 : Math.round(v);
  const step = Math.pow(10, Math.floor(Math.log10(Math.max(1e-9, t.hi - t.lo))) - 3);
  return Math.round(v / step) * step;
}

/// The value as the lane's tag shows it.
export function valueText(t: Target, v: number): string {
  if (t.kind === "volume") return v <= SILENT_DB ? "-inf dB" : `${v > 0 ? "+" : ""}${v.toFixed(1)} dB`;
  if (t.kind === "pan") {
    const p = Math.round(Math.abs(v) * 100);
    return p === 0 ? "C" : (v < 0 ? "L" : "R") + p;
  }
  if (t.unit === "Hz") return v >= 1000 ? `${num(Math.round(v / 10) / 100)} kHz` : `${Math.round(v)} Hz`;
  if (t.unit === "frac") return `${num(Math.round(v * 1000) / 10)}%`;
  if (t.unit === "dB" || t.unit === "ms") return `${num(Math.round(v * 100) / 100)} ${t.unit}`;
  return num(Math.round(v * 1000) / 1000);
}

// ------------------------------------------------------------------ point edits
/// The bars a point can be at: from the song start to the end of the last bar.
export const clampBar = (song: Song, bar: number) => Math.min(song.song.bars + 1, Math.max(1, bar));

/// Add a point at `bar`, after any at the same bar. Returns the new list and the point's index.
export function addPoint(points: Point[], bar: number, v: number): { points: Point[]; i: number } {
  let i = points.findIndex((p) => p[0] > bar);
  if (i < 0) i = points.length;
  const out = points.map((p) => [p[0], p[1]] as Point);
  out.splice(i, 0, [bar, v]);
  return { points: out, i };
}

/// Move point i to (bar, v); it stays between its neighbours, so the order holds.
export function movePoint(points: Point[], i: number, bar: number, v: number): Point[] {
  const lo = i > 0 ? points[i - 1][0] : -Infinity, hi = i < points.length - 1 ? points[i + 1][0] : Infinity;
  const out = points.map((p) => [p[0], p[1]] as Point);
  out[i] = [Math.min(hi, Math.max(lo, bar)), v];
  return out;
}

export const removePoint = (points: Point[], i: number): Point[] => points.filter((_, k) => k !== i).map((p) => [p[0], p[1]] as Point);

/// The value the lane plays at `bar` (straight lines; the first value before, the last after).
export function valueAt(points: Point[], bar: number): number | null {
  if (!points.length) return null;
  if (bar <= points[0][0]) return points[0][1];
  for (let k = 1; k < points.length; k++) {
    const [b1, v1] = points[k];
    if (bar < b1) {
      const [b0, v0] = points[k - 1];
      return b1 > b0 ? v0 + ((v1 - v0) * (bar - b0)) / (b1 - b0) : v1;
    }
  }
  return points[points.length - 1][1];
}

/// The point nearest (x, y) within `r` px, by the lane's own drawing: `xy(point) -> [x, y]`.
export function pointAt(points: Point[], xy: (p: Point) => [number, number], x: number, y: number, r = 6): number {
  let best = -1, bd = r * r;
  points.forEach((p, k) => {
    const [px, py] = xy(p);
    const d = (px - x) ** 2 + (py - y) ** 2;
    if (d <= bd) {
      bd = d;
      best = k;
    }
  });
  return best;
}

// ------------------------------------------------------------------ the command
/// The param as `automate` takes it.
const paramWord = (t: Target) => (t.kind === "volume" ? "volume" : t.param);

/// The `automate` line that gives the lane these points; `automate ... off` with none.
export function automateLine(t: Target, points: Point[]): string {
  const fx = t.kind === "fx" ? ` fx=${t.fx}` : "";
  const head = `automate ${quote(t.track)} ${quote(paramWord(t))}`;
  if (!points.length) return `${head} off${fx}`;
  return `${head} ${points.map(([b, v]) => `${num(b)}:${num(v)}`).join(" ")}${fx}`;
}
