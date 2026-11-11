// Automation lanes in the playlist (docs/editor.md part 11, "Automation lanes"): which parameters
// a track can automate, how a value sits in a lane's height, the point edits and the `automate`
// line each edit sends. No drawing, no DOM and no Tauri here, so the tests run in node
// (tests/automation.test.ts). An edit sends the lane's whole new point list as one `automate`
// line (or `automate ... off` when the last point goes), the same command the agent uses.
// A point's optional third element shapes the segment after it: a curve -1..1 (0 = straight) or
// "hold" (editor/model/src/song.rs `AutoPoint`; the same values as editor/engine/src/automation.rs).
import { dbToPos, posToDb, SILENT_DB } from "../mixer/model.ts";
import type { Automation, AutomationClip, Song } from "./model.ts";
import { num, quote } from "./model.ts";

/// One effect parameter `automate` takes (the `effect_params` command lists them).
export type ParamInfo = { name: string; lo: number; hi: number; unit: string };
export type EffectInfo = { name: string; params: ParamInfo[] };

/// One parameter of a plugin on a track (the `lane_params` command): `fx` is the effect's place
/// (1-based) or "instrument"; `id` is what the song file names the lane by.
export type PluginParam = { fx: number | "instrument"; plugin: string; id: number; name: string; min: number; max: number; unit: string; steps: number };

/// What a lane draws: the track's volume or pan, a parameter of the effect at `fx` (1-based), or a
/// plugin parameter (`fx` = the plugin's place or "instrument", `param` = its id).
export type Target = {
  track: string;
  /// the param as the song file names it (volume_db, pan, an effect's param, a plugin's id)
  param: string;
  fx: number | string | null;
  label: string;
  kind: "volume" | "pan" | "fx" | "plugin" | "other";
  lo: number;
  hi: number;
  unit: string;
  /// the steps a plugin parameter or a switch (polarity: 1) has between lo and hi (0 = continuous)
  steps?: number;
  /// the plugin's name, for a plugin parameter
  plugin?: string;
  /// false for lanes the editor can show but not edit (plugin parameters, effects named in the file)
  editable: boolean;
};
/// The shape of the segment after a point: a curve -1..1 (0 is straight) or "hold".
export type Bend = number | "hold";
/// [bar, value] or [bar, value, bend].
export type Point = [number, number, Bend?];

/// The point's bend (0 for a straight line).
export const bendOf = (p: Point): Bend => (p.length > 2 && p[2] !== undefined ? p[2] : 0);
/// The point with this bend; a straight line is written as a plain [bar, value].
export const withBend = (p: Point, b: Bend): Point => (b === 0 ? [p[0], p[1]] : [p[0], p[1], b]);
const copy = (p: Point): Point => withBend(p, bendOf(p));
/// Points as the song file has them (`[bar, value]` or `[bar, value, bend]`).
export const pointsOf = (a: { points: unknown[][] }): Point[] =>
  a.points.map((p) => withBend([Number(p[0]), Number(p[1])], p[2] === "hold" ? "hold" : typeof p[2] === "number" ? p[2] : 0));

export const laneKey = (t: { track: string; param: string; fx?: unknown }) => `${t.track}|${t.param}|${t.fx ?? ""}`;

const firstWord = (spec: string) => spec.trim().split(/\s+/)[0] ?? "";

/// Every parameter of `track` a lane can draw: volume, pan, then each automatable parameter of each
/// built-in effect in its chain, in chain order, then the parameters of its plugins (`plugins`: the
/// `lane_params` list for the track).
export function targets(song: Song, track: string, effects: EffectInfo[], plugins: PluginParam[] = []): Target[] {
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
  for (const q of plugins) out.push(pluginTarget(track, q));
  out.push(
    { track, param: "polarity", fx: null, label: "Polarity", kind: "other", lo: 0, hi: 1, unit: "", steps: 1, editable: true },
    { track, param: "stereo_sep", fx: null, label: "Stereo", kind: "other", lo: -100, hi: 100, unit: "%", editable: true },
  );
  // a send's level is a lane in dB, drawn like the fader
  for (const r of Object.keys(t.sends || {})) {
    out.push({ track, param: `send:${r}`, fx: null, label: `Send to ${r}`, kind: "volume", lo: SILENT_DB, hi: 6, unit: "dB", editable: true });
  }
  return out;
}

/// The lane of a plugin parameter.
export function pluginTarget(track: string, q: PluginParam): Target {
  const at = q.fx === "instrument" ? "" : `${q.fx} `;
  return {
    track, param: String(q.id), fx: q.fx, label: `${at}${q.plugin} ${q.name}`, kind: "plugin",
    lo: q.min, hi: q.max, unit: q.unit, steps: q.steps, plugin: q.plugin, editable: q.max > q.min,
  };
}

/// The targets whose label has every word of `words` (any case), for the lane picker's search box.
export function filterTargets(list: Target[], words: string): Target[] {
  const ws = words.toLowerCase().split(/\s+/).filter(Boolean);
  return list.filter((t) => ws.every((w) => t.label.toLowerCase().includes(w)));
}

/// The lane for a lane in the song file: its target from `targets`, or a shown-only lane (a plugin
/// parameter, or an effect the file names instead of numbering) scaled to its own points.
export function targetOf(song: Song, a: Automation, effects: EffectInfo[], plugins: PluginParam[] = []): Target {
  const fx = a.fx == null ? null : (a.fx as number | string);
  const hit = targets(song, a.track, effects, plugins).find((t) => t.param === a.param && t.fx === fx);
  if (hit) return a.lfo ? { ...hit, label: `${hit.label} LFO` } : hit;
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
export function lanesOf(song: Song, track: string, effects: EffectInfo[], open: string[], hidden: Set<string>, plugins: PluginParam[] = []): { target: Target; points: Point[]; lfo?: Lfo }[] {
  const out: { target: Target; points: Point[]; lfo?: Lfo }[] = [];
  const seen = new Set<string>();
  for (const a of song.automation || []) {
    if (a.track !== track) continue;
    const t = targetOf(song, a, effects, plugins);
    const k = laneKey(t);
    seen.add(k);
    const lfo = lfoOf(a);
    if (!hidden.has(k)) out.push(lfo ? { target: t, points: [], lfo } : { target: t, points: pointsOf(a) });
  }
  // a clip's target shows as a lane too, when it has no lane of its own
  for (const c of song.automation_clips || []) {
    if (c.track !== track) continue;
    const t = targetOf(song, { track: c.track, param: c.param, fx: c.fx, points: c.points } as Automation, effects, plugins);
    const k = laneKey(t);
    if (seen.has(k)) continue;
    seen.add(k);
    if (!hidden.has(k)) out.push({ target: t, points: [] });
  }
  const all = targets(song, track, effects, plugins);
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
    return !isFinite(db) || db <= SILENT_DB ? SILENT_DB : Math.min(t.hi, Math.round(db * 10) / 10);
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
  if (t.steps && t.steps > 0) {
    const step = (t.hi - t.lo) / t.steps;
    return t.lo + Math.round((v - t.lo) / step) * step;
  }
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

/// Add a point at `bar`, after any at the same bar. Returns the new list and the point's index. The
/// new point takes the bend of the segment it splits, so both halves keep its shape's kind.
export function addPoint(points: Point[], bar: number, v: number): { points: Point[]; i: number } {
  let i = points.findIndex((p) => p[0] > bar);
  if (i < 0) i = points.length;
  const out = points.map(copy);
  const b = i > 0 && i < points.length ? bendOf(points[i - 1]) : 0;
  out.splice(i, 0, withBend([bar, v], b));
  return { points: out, i };
}

/// Move point i to (bar, v); it stays between its neighbours, so the order holds. Its bend stays.
export function movePoint(points: Point[], i: number, bar: number, v: number): Point[] {
  const lo = i > 0 ? points[i - 1][0] : -Infinity, hi = i < points.length - 1 ? points[i + 1][0] : Infinity;
  const out = points.map(copy);
  out[i] = withBend([Math.min(hi, Math.max(lo, bar)), v], bendOf(points[i]));
  return out;
}

export const removePoint = (points: Point[], i: number): Point[] => points.filter((_, k) => k !== i).map(copy);

/// How far from a segment's start value to its end value the curve is at x (0..1 along it): the
/// engine's shapes (editor/engine/src/automation.rs `Shape`): a curve t is x ** (8 ** t), so above 0
/// it starts slow and below 0 fast; hold stays at the start.
export function curveK(x: number, b: Bend): number {
  x = Math.min(1, Math.max(0, x));
  if (b === "hold") return 0;
  if (b === 0) return x;
  return Math.pow(x, Math.pow(8, b));
}

/// The value the lane plays at `bar` (the segments' shapes; the first value before, the last after).
export function valueAt(points: Point[], bar: number): number | null {
  if (!points.length) return null;
  if (bar < points[0][0]) return points[0][1];
  for (let k = 1; k < points.length; k++) {
    const [b1, v1] = points[k];
    if (bar < b1) {
      const [b0, v0] = points[k - 1];
      return b1 > b0 ? v0 + (v1 - v0) * curveK((bar - b0) / (b1 - b0), bendOf(points[k - 1])) : v1;
    }
  }
  return points[points.length - 1][1];
}

/// Bars and values to draw segment k (point k to k + 1) through: its two ends for a straight line,
/// a corner for a hold, `steps` pieces for a curve.
export function segmentPath(points: Point[], k: number, steps = 24): [number, number][] {
  const [b0, v0] = points[k], [b1, v1] = points[k + 1];
  const b = bendOf(points[k]);
  if (b === "hold") return [[b0, v0], [b1, v0], [b1, v1]];
  if (b === 0 || !(b1 > b0)) return [[b0, v0], [b1, v1]];
  const out: [number, number][] = [];
  for (let j = 0; j <= steps; j++) {
    const x = j / steps;
    out.push([b0 + (b1 - b0) * x, v0 + (v1 - v0) * curveK(x, b)]);
  }
  return out;
}

/// The middle of segment k: where its handle sits (bar half way, the value the curve has there).
export function segmentMid(points: Point[], k: number): [number, number] {
  const [b0, v0] = points[k], [b1, v1] = points[k + 1];
  return [(b0 + b1) / 2, v0 + (v1 - v0) * curveK(0.5, bendOf(points[k]))];
}

/// The segment whose middle handle is within `r` px of (x, y), or -1. Segments under `minW` px wide
/// have no handle (their points are in the way), nor do segments between equal values.
export function segmentAt(points: Point[], xy: (p: Point) => [number, number], x: number, y: number, r = 6, minW = 16): number {
  let best = -1, bd = r * r;
  for (let k = 0; k + 1 < points.length; k++) {
    if (points[k][1] === points[k + 1][1]) continue;
    const [x0] = xy(points[k]), [x1] = xy(points[k + 1]);
    if (Math.abs(x1 - x0) < minW) continue;
    const [hx, hy] = xy(segmentMid(points, k));
    const d = (hx - x) ** 2 + (hy - y) ** 2;
    if (d <= bd) {
      bd = d;
      best = k;
    }
  }
  return best;
}

/// The curve that puts segment k's middle at value `mid` (a drag of its handle): -1..1, rounded to
/// 0.01, 0 near straight. A hold becomes a curve when dragged.
export function bendFor(points: Point[], k: number, mid: number): number {
  const v0 = points[k][1], v1 = points[k + 1][1];
  if (v0 === v1) return 0;
  const f = Math.min(0.9999, Math.max(0.0001, (mid - v0) / (v1 - v0)));
  // f = 0.5 ** (8 ** t)  =>  t = log8(ln f / ln 0.5)
  const t = Math.log(Math.log(f) / Math.log(0.5)) / Math.log(8);
  const r = Math.round(Math.min(1, Math.max(-1, t)) * 100) / 100;
  return Math.abs(r) < 0.03 ? 0 : r;
}

/// Segment k with this bend (0 = straight, "hold").
export function bendSegment(points: Point[], k: number, b: Bend): Point[] {
  const out = points.map(copy);
  out[k] = withBend(out[k], b);
  return out;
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
const paramWord = (t: Target) => (t.param === "volume_db" ? "volume" : t.param);

/// `~0.5` or `~hold` after a point in the `automate` line; nothing for a straight line.
const bendWord = (p: Point) => {
  const b = bendOf(p);
  return b === "hold" ? "~hold" : b === 0 ? "" : `~${num(b)}`;
};

/// The `automate` line that gives the lane these points; `automate ... off` with none.
export function automateLine(t: Target, points: Point[]): string {
  const fx = t.kind === "fx" || t.kind === "plugin" ? ` fx=${t.fx}` : "";
  const head = `automate ${quote(t.track)} ${quote(paramWord(t))}`;
  if (!points.length) return `${head} off${fx}`;
  return `${head} ${points.map((p) => `${num(p[0])}:${num(p[1])}${bendWord(p)}`).join(" ")}${fx}`;
}

// ------------------------------------------------------------------ LFO lanes
// A lane can move by itself instead of following points: `automate ... lfo <shape> <rate>
// depth= center= phase=` (editor/model/src/song.rs `Lfo`; the same values as its `value_at`).

/// An automation lane's `lfo` table: `center + depth * wave`, the wave -1..1.
export type Lfo = { shape: string; rate?: string; hz?: number; depth: number; center: number; phase?: number; seed?: number };
/// The shapes and the synced rates (bars a cycle) the model takes, in its order.
export const LFO_SHAPES = ["sine", "triangle", "saw", "square", "random", "smooth"] as const;
export const LFO_RATES = ["1/16", "1/12", "1/8", "1/6", "1/4", "1/3", "1/2", "1", "2", "4"] as const;

/// The lane's LFO, or undefined for a lane of points.
export function lfoOf(a: { lfo?: Record<string, unknown> }): Lfo | undefined {
  const l = a.lfo;
  if (!l) return undefined;
  const n = (k: string) => (l[k] == null ? undefined : Number(l[k]));
  const out: Lfo = { shape: String(l.shape), depth: Number(l.depth), center: Number(l.center) };
  if (typeof l.rate === "string") out.rate = l.rate;
  if (n("hz") !== undefined) out.hz = n("hz");
  if (n("phase") !== undefined) out.phase = n("phase");
  if (n("seed") !== undefined) out.seed = n("seed");
  return out;
}

const M64 = (1n << 64n) - 1n;
/// The random shape's value for cycle k: splitmix64 of the seed and the cycle, -1..1 (the model's
/// `lfo_random`, bit for bit).
export function lfoRandom(seed: number, k: number): number {
  let z = (((BigInt(seed) << 32n) ^ BigInt.asUintN(64, BigInt(k))) + 0x9e3779b97f4a7c15n) & M64;
  z = ((z ^ (z >> 30n)) * 0xbf58476d1ce4e5b9n) & M64;
  z = ((z ^ (z >> 27n)) * 0x94d049bb133111ebn) & M64;
  z ^= z >> 31n;
  return (Number(z >> 11n) / 2 ** 53) * 2 - 1;
}

/// The wave (-1..1) x (0..1) of the way through cycle k.
export function lfoWave(l: Lfo, k: number, x: number): number {
  const seed = l.seed ?? 0;
  switch (l.shape) {
    case "sine":
      return Math.sin(2 * Math.PI * x);
    case "triangle":
      return x < 0.25 ? 4 * x : x < 0.75 ? 2 - 4 * x : 4 * x - 4;
    case "saw":
      return 2 * x - 1;
    case "square":
      return x < 0.5 ? 1 : -1;
    case "smooth": {
      const a = lfoRandom(seed, k);
      return a + (lfoRandom(seed, k + 1) - a) * (0.5 - 0.5 * Math.cos(Math.PI * x));
    }
    default:
      return lfoRandom(seed, k);
  }
}

/// Bars a cycle; `barS` is the length of a bar in seconds (for an Hz rate).
export function lfoCycleBars(l: Lfo, barS: number): number {
  if (l.rate) {
    const [a, b] = l.rate.split("/");
    return b ? Number(a) / Number(b) : Number(a);
  }
  return 1 / ((l.hz ?? 1) * barS);
}

/// The value the lane plays at a bar position. An Hz rate keeps its speed in seconds across tempo
/// changes and time signatures (`barTime`: seconds from the song start to a bar position; leave it
/// out for a song of one tempo in 4/4).
export function lfoValue(l: Lfo, bar: number, barS: number, barTime?: (bar: number) => number): number {
  if (l.hz != null && barTime) {
    bar = 1 + barTime(bar);
    barS = 1;
  }
  const c = (bar - 1) / lfoCycleBars(l, barS) + (l.phase ?? 0) / 360;
  const k = Math.floor(c);
  return l.center + l.depth * lfoWave(l, k, c - k);
}

/// The `automate ... lfo` line that gives the lane this LFO.
export function lfoLine(t: Target, l: Lfo): string {
  const fx = t.kind === "fx" || t.kind === "plugin" ? ` fx=${t.fx}` : "";
  const rate = l.rate ?? `${num(l.hz ?? 1)}Hz`;
  let s = `automate ${quote(t.track)} ${quote(paramWord(t))} lfo ${l.shape} ${rate} depth=${num(l.depth)} center=${num(l.center)}`;
  if (l.phase) s += ` phase=${num(l.phase)}`;
  if (l.seed) s += ` seed=${num(l.seed)}`;
  return s + fx;
}

/// A depth or center rounded as the lane shows values.
export function roundLfo(t: Target, v: number): number {
  if (t.kind === "volume") return Math.round(v * 10) / 10;
  if (t.kind === "pan") return Math.round(v * 100) / 100;
  if (t.steps) return v;
  const step = Math.pow(10, Math.floor(Math.log10(Math.max(1e-9, t.hi - t.lo))) - 3);
  return Math.round(v / step) * step;
}

/// The LFO a lane of points becomes: a sine a bar long around the lane's first value (the
/// parameter's middle on a lane with no points), swinging a quarter of the range each way (6 dB
/// on volume), kept inside the range.
export function lfoFrom(t: Target, points: Point[]): Lfo {
  const mid = t.kind === "volume" ? -6 : t.kind === "pan" ? 0 : fromPos(t, 0.5);
  const center = points.length ? points[0][1] : mid;
  const want = t.kind === "volume" ? 6 : (t.hi - t.lo) / 4;
  const room = Math.min(t.hi - center, center - t.lo);
  return { shape: "sine", rate: "1", depth: roundLfo(t, Math.max(0, Math.min(want, room))), center };
}

/// The points a lane of an LFO becomes: flat at its center from bar 1.
export const pointsFrom = (l: Lfo): Point[] => [[1, l.center]];

export type LfoKey = "shape" | "rate" | "hz" | "depth" | "center" | "phase";
/// The LFO with one setting changed from the lane's panel: shape, rate (a synced rate or "Hz"),
/// hz, depth, center or phase. Switching the rate to Hz starts at 1 Hz; a synced rate drops hz.
/// A value that isn't a number leaves the LFO as it was.
export function lfoWith(l: Lfo, key: LfoKey, value: string): Lfo {
  const out: Lfo = { ...l };
  if (key === "shape") out.shape = value;
  else if (key === "rate") {
    if (value === "Hz") {
      if (out.hz == null) out.hz = 1;
      delete out.rate;
    } else {
      out.rate = value;
      delete out.hz;
    }
  } else {
    const v = Number(value);
    if (value.trim() === "" || !isFinite(v)) return l;
    if (key === "hz") {
      out.hz = Math.min(20, Math.max(0.01, v));
      delete out.rate;
    } else if (key === "phase") out.phase = ((v % 360) + 360) % 360;
    else if (key === "depth") out.depth = Math.max(0, v);
    else out.center = v;
  }
  return out;
}

// ------------------------------------------------------------------ automation clips
// A piece of automation placed on a lane (docs/model.md "Automation clips"). Editing one sends one
// `automate clip ...` line; the song draws it back. Trim keeps the points, stretch scales them
// (editor/model/src/autoclip.rs, the same arithmetic for the drag's picture).

/// A clip on a lane, with its place in the song's list (the `clip=` of the commands).
export type LaneClip = { i: number; clip: AutomationClip };

/// The clips on a lane.
export function clipsOnLane(song: Song, key: string): LaneClip[] {
  const out: LaneClip[] = [];
  (song.automation_clips || []).forEach((clip, i) => {
    if (laneKey({ track: clip.track, param: clip.param, fx: clip.fx }) === key) out.push({ i, clip });
  });
  return out;
}

export const clipEnd = (c: AutomationClip) => c.start + c.len;

/// What the clip plays, in song bars: a point at each edge and the points between.
export function clipWindow(c: AutomationClip): Point[] {
  const pts = pointsOf(c);
  const a = c.offset ?? 0, b = a + c.len;
  const d = c.start - a;
  const out: Point[] = [[c.start, valueAt(pts, a) ?? 0]];
  for (const p of pts) if (p[0] > a && p[0] < b) out.push(withBend([p[0] + d, p[1]], bendOf(p)));
  out.push([c.start + c.len, valueAt(pts, b) ?? 0]);
  return out;
}

/// Bars and values to draw the clip through: its window with `steps` pieces between the edges.
export function clipPath(c: AutomationClip, steps = 64): [number, number][] {
  const pts = pointsOf(c);
  const a = c.offset ?? 0;
  const out: [number, number][] = [];
  const marks = new Set<number>();
  for (let j = 0; j <= steps; j++) marks.add(a + (c.len * j) / steps);
  for (const p of pts) if (p[0] > a && p[0] < a + c.len) marks.add(p[0]);
  for (const m of [...marks].sort((x, y) => x - y)) out.push([c.start + (m - a), valueAt(pts, m) ?? 0]);
  return out;
}

export type ClipPart = "body" | "left" | "right";

/// The clip and the part of it under `x` (the one that starts later is on top); `xOf` is the
/// lane's own bar-to-px. The edges are `edge` px wide, inside the clip.
export function clipAt(clips: LaneClip[], xOf: (bar: number) => number, x: number, edge = 6): { i: number; part: ClipPart } | null {
  const order = [...clips].sort((a, b) => b.clip.start - a.clip.start);
  for (const { i, clip } of order) {
    const xa = xOf(clip.start), xb = xOf(clipEnd(clip));
    if (x < xa || x > xb) continue;
    const e = Math.min(edge, (xb - xa) / 3);
    return { i, part: x <= xa + e ? "left" : x >= xb - e ? "right" : "body" };
  }
  return null;
}

const round6 = (v: number) => Math.round(v * 1e6) / 1e6;

// The points inside a clip edit as a lane's do: the lane's functions (addPoint, movePoint,
// removePoint, bendSegment, pointAt, segmentAt) work on the clip's points in song bars, and the
// result goes back relative to the clip. Points past a trimmed edge are in the list, out of reach.
const clipShift = (c: AutomationClip) => c.start - (c.offset ?? 0);

/// All the clip's points in song bars.
export const clipBarPoints = (c: AutomationClip): Point[] => pointsOf(c).map((p) => withBend([round6(p[0] + clipShift(c)), p[1]], bendOf(p)));

/// Points in song bars as the clip keeps them: bars from its point 0.
export const clipRelPoints = (c: AutomationClip, points: Point[]): Point[] => points.map((p) => withBend([round6(p[0] - clipShift(c)), p[1]], bendOf(p)));

/// A bar brought inside the clip's bars, where a point can go.
export const clipClampBar = (c: AutomationClip, bar: number) => Math.min(clipEnd(c), Math.max(c.start, bar));

/// A lane's bar-to-px for the clip's points: those outside its bars have no place on screen, so
/// pointAt and segmentAt pass over them.
export const clipXY = (c: AutomationClip, xy: (p: Point) => [number, number]) => (p: Point): [number, number] =>
  p[0] < c.start - 1e-9 || p[0] > clipEnd(c) + 1e-9 ? [NaN, NaN] : xy(p);

/// What a press at (x, y) means on a lane's clips. In this order: a point (`point`), a segment's
/// middle (`seg`), an edge (`part`), the clip's line (`line`), the body. `part` is always the edge
/// or body under the press, for Ctrl and Shift, which only ever act on the clip.
export type ClipHit = { i: number; part: ClipPart; point: number; seg: number; line: boolean };

export function clipHit(clips: LaneClip[], xOf: (bar: number) => number, xy: (p: Point) => [number, number], x: number, y: number, edge = 6, r = 6): ClipHit | null {
  const under = clipAt(clips, xOf, x, edge);
  // a point on an edge reaches a little past the clip; the clip on top is asked first
  for (const { i, clip } of [...clips].sort((a, b) => b.clip.start - a.clip.start)) {
    const xa = xOf(clip.start), xb = xOf(clipEnd(clip));
    const pts = clipBarPoints(clip), at = clipXY(clip, xy);
    if (x >= xa - r && x <= xb + r) {
      const point = pointAt(pts, at, x, y, r);
      if (point >= 0) return { i, part: under?.i === i ? under.part : x < xa ? "left" : "right", point, seg: -1, line: false };
    }
    if (under?.i !== i) continue;
    const seg = segmentAt(pts, at, x, y, r);
    if (seg >= 0) return { ...under, point: -1, seg, line: false };
    return { ...under, point: -1, seg: -1, line: under.part === "body" && clipLineNear(clip, xy, x, y, r) };
  }
  return null;
}

/// Whether (x, y) is within `r` px of the line the clip draws, measured straight up or down.
function clipLineNear(c: AutomationClip, xy: (p: Point) => [number, number], x: number, y: number, r: number): boolean {
  const path = clipPath(c).map((q) => xy(q));
  for (let k = 0; k + 1 < path.length; k++) {
    const [x0, y0] = path[k], [x1, y1] = path[k + 1];
    if (x < x0 || x > x1) continue;
    const ly = x1 > x0 ? y0 + ((y1 - y0) * (x - x0)) / (x1 - x0) : y0;
    return Math.abs(ly - y) <= r;
  }
  return false;
}

/// The clip with its start moved to `to`.
export const clipMoved = (c: AutomationClip, to: number): AutomationClip => ({ ...c, start: round6(to) });

/// The clip with its end (`end`) or start moved to `at`, the points left where they are.
export function clipTrimmed(c: AutomationClip, end: boolean, at: number): AutomationClip {
  if (end) return { ...c, len: round6(Math.max(1e-3, at - c.start)) };
  const d = at - c.start;
  const o = (c.offset ?? 0) + d;
  if (o < 0) return { ...c, start: round6(at), len: round6(c.len - d), offset: 0, points: c.points.map((p) => [round6(p[0] - o), p[1], ...(p.length > 2 ? [p[2]] : [])] as AutomationClip["points"][number]) };
  return { ...c, start: round6(at), len: round6(c.len - d), offset: round6(o) };
}

/// The clip with its end (`end`) or start moved to `at`, the points scaled with it.
export function clipStretched(c: AutomationClip, end: boolean, at: number): AutomationClip {
  const newLen = end ? at - c.start : clipEnd(c) - at;
  const f = newLen / c.len;
  return { ...c, start: end ? c.start : round6(at), len: round6(newLen), offset: round6((c.offset ?? 0) * f), points: c.points.map((p) => [round6(p[0] * f), p[1], ...(p.length > 2 ? [p[2]] : [])] as AutomationClip["points"][number]) };
}

const fxWord = (t: Target) => (t.kind === "fx" || t.kind === "plugin" ? ` fx=${t.fx}` : "");
const pointWord = (p: Point) => `${num(p[0])}:${num(p[1])}${bendWord(p)}`;

/// The `automate clip new` line: with points, a drawn clip; with none, the lane's range made into one.
export function clipNewLine(t: Target, from: number, to: number, points: Point[] | null = null): string {
  const pts = points?.length ? ` ${points.map(pointWord).join(" ")}` : "";
  return `automate clip new ${quote(t.track)} ${quote(paramWord(t))} ${num(from)} ${num(to)}${pts}${fxWord(t)}`;
}

/// A new clip to draw: a flat line across the range at this value.
export const flatClipPoints = (from: number, to: number, v: number): Point[] => [[from, v], [to, v]];

const clipHead = (word: string, t: Target, c: AutomationClip) => `automate clip ${word} ${quote(t.track)} ${quote(paramWord(t))} ${num(c.start)}`;
/// Options that name another target for a `move` or `copy`.
const retarget = (from: Target, to: Target | null) => {
  if (!to || (to.track === from.track && to.param === from.param && to.fx === from.fx)) return "";
  const param = to.param === from.param ? "" : ` param=${quote(paramWord(to))}`;
  const track = to.track === from.track ? "" : ` track=${quote(to.track)}`;
  const toFx = to.kind === "fx" || to.kind === "plugin" ? ` to_fx=${to.fx}` : "";
  return `${track}${param}${toFx}`;
};

/// `automate clip move` (or copy) to a new start, on this lane or on another (`to`).
export function clipMoveLine(t: Target, c: AutomationClip, i: number, start: number, copy: boolean, to: Target | null = null): string {
  return `${clipHead(copy ? "copy" : "move", t, c)} to ${num(start)} clip=${i}${fxWord(t)}${retarget(t, to)}`;
}

/// `automate clip trim` (or stretch): `end` moves the end, else the start.
export function clipEdgeLine(t: Target, c: AutomationClip, i: number, end: boolean, at: number, stretch: boolean): string {
  return `${clipHead(stretch ? "stretch" : "trim", t, c)} ${end ? "to" : "from"} ${num(at)} clip=${i}${fxWord(t)}`;
}

/// `automate clip points`: the clip's whole point list, bars from its point 0.
export function clipPointsLine(t: Target, c: AutomationClip, i: number, points: Point[]): string {
  return `${clipHead("points", t, c)} ${points.map(pointWord).join(" ")} clip=${i}${fxWord(t)}`;
}

export const clipDeleteLine = (t: Target, c: AutomationClip, i: number) => `${clipHead("delete", t, c)} clip=${i}${fxWord(t)}`;
