// The channel rack's logic (docs/editor.md, "Channel rack"): step lines, hit timing, hit testing,
// painting, and the command lines each gesture sends. No DOM and no runtime imports (only types), so
// the tests run in plain Node (tests/rack.test.ts). rack.ts puts it on screen. The only import is
// the shared song timing (playlist/timing.ts), which has no DOM either.
//
// The step line and the timing mirror editor/model/src/pattern.rs: a hit plays from its step (plus
// the swing delay on every second step) to the next hit of its row; its velocity is the clip's
// gain, 127 = 0 dB.

import { Timing, type SigMark, type TempoMark } from "../playlist/timing.ts";

export type Grid = { id: string; perBar: number };
export const GRIDS: Grid[] = [
  { id: "1/4", perBar: 4 }, { id: "1/8", perBar: 8 }, { id: "1/16", perBar: 16 }, { id: "1/32", perBar: 32 },
  { id: "1/4T", perBar: 6 }, { id: "1/8T", perBar: 12 }, { id: "1/16T", perBar: 24 }, { id: "1/32T", perBar: 48 },
];
export const DEFAULT_STEP = "1/16";
export const MAX_BARS = 64;
export const SWING_MIN = 50, SWING_MAX = 80;
export const FULL = 127;

export type PatternRow = { track: string; sample: string; steps: string };
export type Pattern = { name: string; bars: number; step: string; swing: number; placed: number[]; rows: PatternRow[] };
export type Track = { name: string; kind: string; group: string; volume_db: number; pan: number; mute: boolean };
export type Clip = { track: string; bars: [number, number]; sample: string; beat: number; beats: number | null; gain_db: number; notes: string | null };
export type RackSong = {
  name: string; bpm: number; bars: number;
  /** `[[tempo]]` and `[[signature]]` rows, sorted by bar; empty in most songs. */
  tempo: TempoMark[]; signature: SigMark[];
  tracks: Track[]; clips: Clip[]; patterns: Pattern[]; samples: string[];
};

export const perBar = (step: string): number => GRIDS.find((g) => g.id === step)?.perBar ?? 16;
export const stepCount = (p: Pick<Pattern, "bars" | "step">): number => p.bars * perBar(p.step);
/** Steps in one beat (4 beats a bar). */
export const perBeat = (step: string): number => perBar(step) / 4;

// ---------------------------------------------------------------- the step line
/** A row's step line -> a velocity per step (0 = no hit). `x`, `x@80`, `-`; `|` is ignored. */
export function parseSteps(text: string, want: number): number[] {
  const out: number[] = [];
  for (const tk of text.replace(/\|/g, " ").split(/\s+/).filter(Boolean)) {
    if (tk === "-") out.push(0);
    else if (tk === "x") out.push(FULL);
    else {
      const m = /^x@(\d+)$/.exec(tk);
      const v = m ? Number(m[1]) : 0;
      if (!m || v < 1 || v > 127) throw new Error(`bad step '${tk}'`);
      out.push(v);
    }
  }
  if (out.length !== want) throw new Error(`the row has ${out.length} steps; the pattern has ${want}`);
  return out;
}

/** A velocity per step -> the step line, one bar per `|`. */
export function fmtSteps(vel: number[], per: number): string {
  const bars: string[] = [];
  for (let i = 0; i < vel.length; i += per) {
    bars.push(vel.slice(i, i + per).map((v) => (v <= 0 ? "-" : v >= FULL ? "x" : `x@${v}`)).join(" "));
  }
  return bars.join(" | ");
}

export const emptyVel = (p: Pick<Pattern, "bars" | "step">): number[] => new Array(stepCount(p)).fill(0);

/** The rows of a pattern as velocities. A row the file has wrong decodes as all rests. */
export function rowVel(p: Pattern, r: PatternRow): number[] {
  try {
    return parseSteps(r.steps, stepCount(p));
  } catch {
    return emptyVel(p);
  }
}

// ---------------------------------------------------------------- timing
/** The swing delay of a step in beats: every second step plays `swing` percent through its pair. */
export function delayOf(p: Pick<Pattern, "step" | "swing">, step: number): number {
  if (step % 2 === 0) return 0;
  const len = 4 / perBar(p.step);
  return ((p.swing - 50) / 100) * 2 * len;
}

export type Hit = { step: number; start: number; len: number; vel: number };

/** The hits of a row: start and length in beats from the pattern's start. */
export function hitsOf(p: Pattern, vel: number[]): Hit[] {
  const len = 4 / perBar(p.step);
  const end = p.bars * 4;
  const on = vel.map((v, i) => (v > 0 ? i : -1)).filter((i) => i >= 0);
  return on.map((i, k) => {
    const start = i * len + delayOf(p, i);
    const stop = k + 1 < on.length ? on[k + 1] * len + delayOf(p, on[k + 1]) : end;
    return { step: i, start, len: stop - start, vel: vel[i] };
  });
}

/** The gain a velocity stands for, in dB (rounded as the model rounds it). */
export const gainOf = (vel: number): number => Math.round(20 * Math.log10(vel / 127) * 100) / 100;
/** The velocity a clip's gain stands for. */
export const velOf = (gainDb: number): number => Math.min(127, Math.max(1, Math.round(127 * Math.pow(10, gainDb / 20))));

/** How many clips a pattern makes at one placement. */
export function clipCount(p: Pattern): number {
  return p.rows.reduce((n, r) => n + hitsOf(p, rowVel(p, r)).length, 0);
}

// ---------------------------------------------------------------- hit testing
export type Metrics = { cellW: number; rowH: number; steps: number; rows: number };

/** The cell under a point in the grid area (x, y from the grid's top left), and how far down the
 * cell the point is (0 at the top, 1 at the bottom). */
export function cellAt(m: Metrics, x: number, y: number): { row: number; step: number; fy: number } | null {
  if (x < 0 || y < 0) return null;
  const step = Math.floor(x / m.cellW), row = Math.floor(y / m.rowH);
  if (step >= m.steps || row >= m.rows) return null;
  return { row, step, fy: (y - row * m.rowH) / m.rowH };
}

/** The same, for a drag that left the grid: the nearest step, so a drag past the end still paints
 * the last cell. The row is not changed by a drag, so only the step is clamped. */
export function stepNear(m: Metrics, x: number): number {
  return Math.min(m.steps - 1, Math.max(0, Math.floor(x / m.cellW)));
}

/** A velocity from how far down a cell the pointer is: top is 127. */
export const velAtFy = (fy: number): number => Math.min(127, Math.max(1, Math.round(127 * (1 - fy))));

/** Where the beat lines go: every step that starts a beat, and every one that starts a bar. */
export function lineKind(p: Pick<Pattern, "step">, step: number): "bar" | "beat" | "step" {
  const per = perBar(p.step);
  if (step % per === 0) return "bar";
  return step % perBeat(p.step) === 0 ? "beat" : "step";
}

// ---------------------------------------------------------------- painting
/** What a drag does to every cell it crosses. */
export type Mode = { kind: "set"; vel: number } | { kind: "erase" } | { kind: "vel" };

/** The mode a press starts: the right button erases; the velocity mode (or Alt) sets velocity from
 * the pointer's height; else the press toggles the cell under it and the drag does the same. */
export function modeFor(cur: number, button: number, velMode: boolean): Mode {
  if (button === 2) return { kind: "erase" };
  if (velMode) return { kind: "vel" };
  return cur > 0 ? { kind: "erase" } : { kind: "set", vel: FULL };
}

/** `vel` with the mode applied to one step. Returns the same array when nothing changes. */
export function paint(vel: number[], step: number, mode: Mode, fy: number): number[] {
  if (step < 0 || step >= vel.length) return vel;
  const to = mode.kind === "erase" ? 0 : mode.kind === "set" ? mode.vel : velAtFy(fy);
  if (vel[step] === to) return vel;
  const out = vel.slice();
  out[step] = to;
  return out;
}

/** Paint every step between two steps of a drag (the pointer can skip cells). */
export function paintRange(vel: number[], from: number, to: number, mode: Mode, fy: number): number[] {
  let out = vel;
  const [a, b] = from <= to ? [from, to] : [to, from];
  for (let i = a; i <= b; i++) out = paint(out, i, mode, fy);
  return out;
}

// ---------------------------------------------------------------- names
export const nameOk = (s: string): boolean => /^[A-Za-z0-9_-]+$/.test(s);

/** A name that fits the song file, from any text. */
export function cleanName(text: string, fallback = "row"): string {
  const base = text.replace(/\\/g, "/").split("/").pop()!.replace(/\.[A-Za-z0-9]{1,5}$/, "");
  const s = base.replace(/[^A-Za-z0-9_-]+/g, "_").replace(/^_+|_+$/g, "");
  return s || fallback;
}

/** `base`, or `base_2`, `base_3`... when taken. */
export function uniqueName(base: string, taken: Iterable<string>): string {
  const set = new Set(taken);
  if (!set.has(base)) return base;
  let n = 2;
  while (set.has(`${base}_${n}`)) n++;
  return `${base}_${n}`;
}

/** One command argument, quoted when it needs it (the command line is shell-like). */
export function q(s: string): string {
  if (/^[A-Za-z0-9_\-./:=@]+$/.test(s)) return s;
  return `"${s.replace(/\\/g, "\\\\").replace(/"/g, '\\"')}"`;
}

/** A sample reference as a command argument: forward slashes, quoted when needed. */
export const refArg = (ref: string): string => q(ref.replace(/\\/g, "/"));

// ---------------------------------------------------------------- command lines
export const rowLine = (pattern: string, track: string, steps: string): string => `pattern row ${pattern} ${track} ${q(steps)}`;

/** The edit of one row after a gesture: one line. */
export function setRowSteps(p: Pattern, track: string, vel: number[]): string {
  return rowLine(p.name, track, fmtSteps(vel, perBar(p.step)));
}

export const setSwing = (p: string, swing: number): string => `pattern set ${p} swing=${swing}`;
export const setBars = (p: string, bars: number): string => `pattern set ${p} bars=${bars}`;
export const setStep = (p: string, step: string): string => `pattern set ${p} step=${step}`;

/** A new pattern with the rows (tracks and samples) of `like`, all rests. */
export function newPattern(name: string, like?: Pattern): string[] {
  const lines = [`pattern new ${name}${like ? ` step=${like.step}` : ""}`];
  for (const r of like?.rows ?? []) lines.push(`pattern row ${name} ${r.track} sample=${r.sample}`);
  return lines;
}

export const clonePattern = (from: string, to: string): string[] => [`pattern clone ${from} ${to}`];
export const renamePattern = (from: string, to: string): string[] => [`pattern rename ${from} ${to}`];
export const deletePattern = (name: string): string[] => [`pattern remove ${name} clips`];
export const placePattern = (name: string, bar: number, times: number): string[] => [`pattern place ${name} ${bar}${times > 1 ? ` times=${times}` : ""}`];
export const unplacePattern = (name: string, bar: number): string[] => [`pattern unplace ${name} ${bar}`];

/** What the sample browser drags. */
export type { SamplePayload } from "../browser/model";

export type AddRow = { lines: string[]; track: string; sample: string; pattern: string };

/** Add a row from a sample: the song sample's name, or a library id or a file (then it is added to
 * the song first). The track is new. Every pattern gets the row (empty); a song with no pattern
 * gets `pattern_1`. */
export function addRowFromSample(song: RackSong, ref: string, name?: string): AddRow {
  const lines: string[] = [];
  let sample = ref;
  if (!song.samples.includes(ref)) {
    sample = uniqueName(cleanName(name ?? ref, "sample"), [...song.samples, ...song.tracks.map((t) => t.name)]);
    lines.push(`sample ${sample} ${refArg(ref)}`);
  }
  const track = uniqueName(cleanName(sample), song.tracks.map((t) => t.name));
  lines.push(`track add ${track}`);
  const names = song.patterns.map((p) => p.name);
  if (!names.length) {
    names.push("pattern_1");
    lines.push("pattern new pattern_1");
  }
  for (const n of names) lines.push(`pattern row ${n} ${track} sample=${sample}`);
  return { lines, track, sample, pattern: names[0] };
}

/** Clone a row: a new track with the same settings, and the same steps in every pattern. */
export function cloneRow(song: RackSong, track: string): { lines: string[]; track: string } {
  const t = song.tracks.find((x) => x.name === track)!;
  const name = uniqueName(`${track}_copy`, song.tracks.map((x) => x.name));
  const opts = [`vol=${t.volume_db}`, `pan=${t.pan}`];
  if (t.group) opts.push(`group=${t.group}`);
  if (t.mute) opts.push("mute");
  const lines = [`track add ${name} ${opts.join(" ")}`];
  for (const p of song.patterns) {
    const r = p.rows.find((x) => x.track === track);
    if (r) lines.push(`pattern row ${p.name} ${name} sample=${r.sample} ${q(r.steps)}`);
  }
  return { lines, track: name };
}

/** Delete a row from every pattern. The track goes too when only placed clips are on it. */
export function deleteRow(song: RackSong, track: string): { lines: string[]; trackKept: boolean } {
  const lines: string[] = [];
  let made = 0;
  for (const p of song.patterns) {
    const r = p.rows.find((x) => x.track === track);
    if (!r) continue;
    lines.push(`pattern row ${p.name} ${track} remove`);
    made += hitsOf(p, rowVel(p, r)).length * p.placed.length;
  }
  const own = song.clips.filter((c) => c.track === track).length;
  const keep = own > made;
  if (!keep) lines.push(`track remove ${track}`);
  return { lines, trackKept: keep };
}

export const setVolume = (track: string, db: number): string => `track set ${track} vol=${db}`;
export const setPan = (track: string, pan: number): string => `track set ${track} pan=${pan}`;
export const setMute = (track: string, mute: boolean): string => `track set ${track} ${mute ? "mute" : "unmute"}`;
export const setRoute = (track: string, group: string): string => `track set ${track} group=${group || "none"}`;
export const renameTrack = (from: string, to: string): string => `track rename ${from} ${to}`;

/** Round a knob value the way the song file keeps it. */
export const round = (v: number, digits: number): number => Math.round(v * 10 ** digits) / 10 ** digits;

// ---------------------------------------------------------------- knobs
export type Knob = { min: number; max: number; home: number };
export const VOLUME: Knob = { min: -60, max: 12, home: 0 };
export const PAN: Knob = { min: -1, max: 1, home: 0 };

/** A knob value after a vertical drag of `dy` px (up is more): full range over 160 px. */
export function dragKnob(k: Knob, start: number, dy: number, fine: boolean): number {
  const span = k.max - k.min;
  const v = start - (dy / (fine ? 800 : 160)) * span;
  return Math.min(k.max, Math.max(k.min, v));
}

/** The knob's pointer angle in degrees from -135 to 135. */
export const knobAngle = (k: Knob, v: number): number => -135 + ((v - k.min) / (k.max - k.min)) * 270;

// ---------------------------------------------------------------- rows' routing and colors
/** The groups a row can be routed to (every group track), for the routing menu. */
export const routes = (tracks: Track[], self: string): string[] => tracks.filter((t) => t.kind === "group" && t.name !== self).map((t) => t.name);

export const PALETTE = ["#5b8def", "#e0864a", "#56b37f", "#c46fd1", "#d4b13f", "#4fb6c4", "#e06374", "#8f9bd8", "#9bc25a", "#c99567"];

/** The timeline's color for each track: top-level tracks take the palette in the timeline's
 * order, and a track in a group takes its group's. */
export function trackColors(tracks: Track[]): Map<string, string> {
  const idx = new Map(tracks.map((t, i) => [t.name, i]));
  const kids = new Map<string, Track[]>();
  for (const t of tracks) if (t.group && idx.has(t.group)) kids.set(t.group, [...(kids.get(t.group) ?? []), t]);
  const first = new Map<string, number>();
  const firstOf = (n: string): number => {
    const got = first.get(n);
    if (got !== undefined) return got;
    const v = Math.min(idx.get(n)!, ...(kids.get(n) ?? []).map((k) => firstOf(k.name)));
    first.set(n, v);
    return v;
  };
  const out = new Map<string, string>();
  const paintTree = (t: Track, color: string) => {
    out.set(t.name, color);
    for (const k of kids.get(t.name) ?? []) paintTree(k, color);
  };
  tracks
    .filter((t) => !t.group || !idx.has(t.group))
    .sort((a, b) => firstOf(a.name) - firstOf(b.name))
    .forEach((t, i) => paintTree(t, PALETTE[i % PALETTE.length]));
  return out;
}

// ---------------------------------------------------------------- from the song JSON
type Raw = Record<string, unknown>;

/** Tempo or signature rows that have a bar and the right fields, sorted by bar. */
function marks<T extends { bar: number }>(v: unknown, pick: (r: Raw) => T | null): T[] {
  if (!Array.isArray(v)) return [];
  const out: T[] = [];
  for (const r of v as Raw[]) {
    if (r && typeof r === "object" && typeof r.bar === "number" && Number.isFinite(r.bar)) {
      const m = pick(r);
      if (m) out.push(m);
    }
  }
  return out.sort((a, b) => a.bar - b.bar);
}

/** The rack's view of the song JSON the app reads (`song` command). Missing parts read as empty. */
export function fromJson(j: unknown): RackSong | null {
  if (!j || typeof j !== "object") return null;
  const o = j as Raw;
  const info = (o.song ?? {}) as Raw;
  const arr = (v: unknown): Raw[] => (Array.isArray(v) ? (v as Raw[]) : []);
  const num = (v: unknown, d: number): number => (typeof v === "number" && Number.isFinite(v) ? v : d);
  const str = (v: unknown): string => (typeof v === "string" ? v : "");
  const samples = o.samples && typeof o.samples === "object" && !Array.isArray(o.samples) ? Object.keys(o.samples as Raw) : [];
  return {
    name: str(info.name),
    bpm: num(info.bpm, 0),
    bars: num(info.bars, 1),
    tempo: marks(o.tempo, (r) => typeof r.bpm === "number" ? { bar: r.bar as number, bpm: r.bpm } : null),
    signature: marks(o.signature, (r) => typeof r.num === "number" && typeof r.den === "number" ? { bar: r.bar as number, num: r.num, den: r.den } : null),
    samples,
    tracks: arr(o.tracks).map((t) => ({
      name: str(t.name), kind: str(t.kind) || "track", group: str(t.group),
      volume_db: num(t.volume_db, 0), pan: num(t.pan, 0), mute: t.mute === true,
    })),
    clips: arr(o.clips).map((c) => ({
      track: str(c.track), bars: (Array.isArray(c.bars) ? c.bars : [1, 1]) as [number, number], sample: str(c.sample),
      beat: num(c.beat, 1), beats: typeof c.beats === "number" ? c.beats : null, gain_db: num(c.gain_db, 0),
      notes: typeof c.notes === "string" ? c.notes : null,
    })),
    patterns: arr(o.patterns).map((p) => ({
      name: str(p.name), bars: num(p.bars, 1), step: str(p.step) || DEFAULT_STEP, swing: num(p.swing, 50),
      placed: (Array.isArray(p.placed) ? p.placed : []).filter((b): b is number => typeof b === "number"),
      rows: arr(p.rows).map((r) => ({ track: str(r.track), sample: str(r.sample), steps: str(r.steps) })),
    })),
  };
}

/** The bar the playhead is in (1-based), for placing a pattern there. Follows the song's tempo
 * changes and time signatures. */
export function barAtFrame(frame: number, bpm: number, sr: number, tempo: TempoMark[] = [], signature: SigMark[] = []): number {
  const t = new Timing(bpm || 120, tempo, signature);
  return Math.max(1, Math.floor(t.timeBar(Math.max(0, frame) / sr)));
}
