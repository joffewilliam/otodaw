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

/** `swing`: this row's own swing in percent, used instead of the pattern's; missing: it follows the pattern. */
export type PatternRow = { track: string; sample: string; steps: string; swing?: number };
/** One track's notes in a pattern; `sample` is empty on a track with an instrument. */
export type PatternNotes = { track: string; sample?: string; notes: string; octave?: number };
/** `sig`: the time signature of each bar ("3/4", "7/8"); empty or missing means 4/4 throughout, and a
 * short list repeats its last. */
export type Pattern = { name: string; bars: number; step: string; swing: number; sig?: string[]; placed: number[]; rows: PatternRow[]; notes?: PatternNotes[] };
/** What the step grid of a pattern depends on. */
export type Shape = Pick<Pattern, "bars" | "step"> & { sig?: string[] };
export type Track = { name: string; kind: string; group: string; volume_db: number; pan: number; mute: boolean; instrument?: string; layer?: unknown[] };
export type Clip = { track: string; bars: [number, number]; sample: string; beat: number; beats: number | null; gain_db: number; notes: string | null };
export type RackSong = {
  name: string; bpm: number; bars: number;
  /** `[[tempo]]` and `[[signature]]` rows, sorted by bar; empty in most songs. */
  tempo: TempoMark[]; signature: SigMark[];
  tracks: Track[]; clips: Clip[]; patterns: Pattern[]; samples: string[];
};

/** Steps of a grid in a 4/4 bar. */
export const perBar = (step: string): number => GRIDS.find((g) => g.id === step)?.perBar ?? 16;
/** Steps in one beat. */
export const perBeat = (step: string): number => perBar(step) / 4;

/** "3/4" -> [3, 4]; anything else is 4/4. */
export function parseSig(text: string | undefined): [number, number] {
  const m = /^(\d+)\/(\d+)$/.exec(text ?? "");
  return m && Number(m[1]) > 0 && Number(m[2]) > 0 ? [Number(m[1]), Number(m[2])] : [4, 4];
}

/** The signature of bar `k` (0-based) of the pattern. */
export function sigOf(p: Pick<Shape, "sig">, k: number): [number, number] {
  const s = p.sig ?? [];
  return s.length === 0 ? [4, 4] : parseSig(s[Math.min(k, s.length - 1)]);
}

/** Quarter-note beats in bar `k` of the pattern. */
export function barLen(p: Pick<Shape, "sig">, k: number): number {
  const [n, d] = sigOf(p, k);
  return (4 * n) / d;
}

/** Steps of a grid in a bar of `len` beats; 0 when a whole number does not fit. */
export function stepsIn(step: string, len: number): number {
  const x = (len * perBar(step)) / 4;
  return Math.abs(x - Math.round(x)) < 1e-9 && Math.round(x) >= 1 ? Math.round(x) : 0;
}

/** Steps in each bar of the pattern: 16 sixteenths in 4/4, 12 in 3/4 and 6/8, 14 in 7/8. */
export const layout = (p: Shape): number[] => Array.from({ length: p.bars }, (_, k) => stepsIn(p.step, barLen(p, k)));
export const stepCount = (p: Shape): number => layout(p).reduce((a, b) => a + b, 0);

/** Beat where each bar starts (from the pattern's start), and the end after the last. */
export function barStarts(p: Shape): number[] {
  const out = [0];
  for (let k = 0; k < p.bars; k++) out.push(out[k] + barLen(p, k));
  return out;
}

/** The second step of a pair in its bar: the one swing delays. */
export const isOdd = (p: Shape, step: number): boolean => stepAt(p, step).j % 2 === 1;

/** Where a step is: its bar, its place in the bar, and its beat in the bar. */
export function stepAt(p: Shape, step: number): { bar: number; j: number; beat: number } {
  const l = layout(p);
  let left = step;
  for (let bar = 0; bar < l.length; bar++) {
    if (left < l[bar]) return { bar, j: left, beat: (left * 4) / perBar(p.step) };
    left -= l[bar];
  }
  return { bar: l.length, j: left, beat: (left * 4) / perBar(p.step) };
}

// ---------------------------------------------------------------- the step line
/** A row's steps: a velocity per step (0 = no hit), and for a hit its pan (percent, -100 to 100),
 * pitch (semitones, -24 to 24, two decimals), low-pass cutoff (Hz, 20 to 19999; 0 is no filter) and
 * resonance (Q, 0.5 to 12; 0 is the default, and only a step with a cutoff has one). */
export type RowSteps = { vel: number[]; pan: number[]; pit: number[]; cut: number[]; res: number[] };

export const PAN_MAX = 100;
export const PITCH_MAX = 24;
export const CUT_MIN = 20, CUT_OPEN = 20000;
export const RES_MIN = 0.5, RES_MAX = 12, RES_DEFAULT = 0.7;

const STEP_RE = /^x(?:@(\d+))?(?:p([+-]?\d+))?(?:t([+-]?\d+(?:\.\d{1,2})?))?(?:f(\d+))?(?:q(\d+(?:\.\d)?))?$/;

const emptyRow = (n: number): RowSteps => ({ vel: new Array(n).fill(0), pan: new Array(n).fill(0), pit: new Array(n).fill(0), cut: new Array(n).fill(0), res: new Array(n).fill(0) });

/** A row's step line -> a step each. `x`, `x@80`, `-`, and after a hit the marks `p-40` (pan), `t7`
 * (pitch), `f800` (low-pass cutoff in Hz) and `q4` (its resonance, needs an f): `x@80p-40t7f800q4`;
 * `|` is ignored. Mirrors pattern.rs. */
export function parseRow(text: string, want: number): RowSteps {
  const out = emptyRow(0);
  for (const tk of text.replace(/\|/g, " ").split(/\s+/).filter(Boolean)) {
    if (tk === "-") {
      out.vel.push(0), out.pan.push(0), out.pit.push(0), out.cut.push(0), out.res.push(0);
      continue;
    }
    const m = tk.startsWith("x@") || tk.startsWith("x") ? STEP_RE.exec(tk) : null;
    const v = m ? (m[1] === undefined ? FULL : Number(m[1])) : 0;
    const pan = m && m[2] !== undefined ? Number(m[2]) + 0 : 0;
    const pit = m && m[3] !== undefined ? Number(m[3]) + 0 : 0;
    let cut = m && m[4] !== undefined ? Number(m[4]) : 0;
    let res = m && m[5] !== undefined ? Number(m[5]) : 0;
    if (!m || v < 1 || v > 127 || Math.abs(pan) > PAN_MAX || Math.abs(pit) > PITCH_MAX) throw new Error(`bad step '${tk}'`);
    if ((cut !== 0 && (cut < CUT_MIN || cut > CUT_OPEN)) || (res !== 0 && (res < RES_MIN || res > RES_MAX || cut === 0))) throw new Error(`bad step '${tk}'`);
    if (cut >= CUT_OPEN) cut = 0;
    if (res === RES_DEFAULT) res = 0;
    out.vel.push(v), out.pan.push(pan), out.pit.push(pit), out.cut.push(cut), out.res.push(res);
  }
  if (out.vel.length !== want) throw new Error(`the row has ${out.vel.length} steps; the pattern has ${want}`);
  return out;
}

/** A row's step line -> a velocity per step. */
export function parseSteps(text: string, want: number): number[] {
  return parseRow(text, want).vel;
}

/** A semitone count as the line writes it: `7`, `-3.5`, `1.05`. */
const pitchText = (v: number): string => String(Math.round(v * 100) / 100);

/** The per-step marks a step line carries besides its velocity. */
export type Marks = Pick<RowSteps, "pan" | "pit"> & Partial<Pick<RowSteps, "cut" | "res">>;

/** A velocity per step -> the step line, one bar per `|`, `per` steps in every bar. With `marks`,
 * a hit also writes its pan and pitch (the arrays run alongside `vel`). */
export function fmtSteps(vel: number[], per: number, marks?: Marks, from = 0): string {
  const bars: string[] = [];
  for (let i = 0; i < vel.length; i += per) {
    bars.push(
      vel
        .slice(i, i + per)
        .map((v, k) => {
          if (v <= 0) return "-";
          let t = v >= FULL ? "x" : `x@${v}`;
          const pan = marks?.pan[from + i + k] ?? 0;
          const pit = marks?.pit[from + i + k] ?? 0;
          if (pan) t += `p${pan}`;
          if (pit) t += `t${pitchText(pit)}`;
          const cut = marks?.cut?.[from + i + k] ?? 0;
          const res = marks?.res?.[from + i + k] ?? 0;
          if (cut) t += `f${cut}`;
          if (cut && res) t += `q${res}`;
          return t;
        })
        .join(" "),
    );
  }
  return bars.join(" | ");
}

/** The same with each bar of the pattern's own length. */
export function fmtBars(vel: number[], lay: number[], marks?: Marks): string {
  const bars: string[] = [];
  let at = 0;
  for (const n of lay) {
    bars.push(fmtSteps(vel.slice(at, at + n), Math.max(1, n), marks, at));
    at += n;
  }
  return bars.join(" | ");
}

/** A row's steps as its step line. */
export const fmtRow = (r: RowSteps, lay: number[]): string => fmtBars(r.vel, lay, r);

export const emptyVel = (p: Shape): number[] => new Array(stepCount(p)).fill(0);

/** The rows of a pattern as velocities. A row the file has wrong decodes as all rests. */
export function rowVel(p: Pattern, r: PatternRow): number[] {
  return rowSteps(p, r).vel;
}

/** A row of a pattern with its pan and pitch. A row the file has wrong decodes as all rests. */
export function rowSteps(p: Pattern, r: PatternRow): RowSteps {
  try {
    return parseRow(r.steps, stepCount(p));
  } catch {
    return emptyRow(stepCount(p));
  }
}

// ---------------------------------------------------------------- timing
/** The swing delay of step `step` of a bar, in beats: every second step plays `swing` percent
 * through its pair. */
export function delayOf(p: Pick<Pattern, "step" | "swing">, step: number): number {
  if (step % 2 === 0) return 0;
  const len = 4 / perBar(p.step);
  return ((p.swing - 50) / 100) * 2 * len;
}

export type Hit = { step: number; start: number; len: number; vel: number };

/** The swing a row plays with: its own, else the pattern's. */
export const swingOf = (p: Pick<Pattern, "swing">, r?: Pick<PatternRow, "swing">): number => r?.swing ?? p.swing;

/** The pattern as one of its rows plays it: with the row's swing in place of its own. */
export const forRow = (p: Pattern, r?: Pick<PatternRow, "swing">): Pattern => (r?.swing === undefined || r.swing === p.swing ? p : { ...p, swing: r.swing });

/** The hits of a row: start and length in beats from the pattern's start. Pass the pattern through
 * `forRow` for a row with a swing of its own. */
export function hitsOf(p: Pattern, vel: number[]): Hit[] {
  const len = 4 / perBar(p.step);
  const starts = barStarts(p);
  const end = starts[p.bars];
  const when = (i: number): number => {
    const a = stepAt(p, i);
    return starts[a.bar] + a.j * len + delayOf(p, a.j);
  };
  const on = vel.map((v, i) => (v > 0 ? i : -1)).filter((i) => i >= 0);
  return on.map((i, k) => {
    const start = when(i);
    const stop = k + 1 < on.length ? when(on[k + 1]) : end;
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
export function lineKind(p: Shape, step: number): "bar" | "beat" | "step" {
  const a = stepAt(p, step);
  if (a.j === 0) return "bar";
  return Math.abs(a.beat - Math.round(a.beat)) < 1e-9 ? "beat" : "step";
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
/** Give the pattern notes on a track (rests to start with); a track with no instrument plays `sample`. */
export const notesLine = (pattern: string, track: string, sample = ""): string => `pattern notes ${pattern} ${track}${sample ? ` sample=${sample}` : ""}`;
export const dropNotesLine = (pattern: string, track: string): string => `pattern notes ${pattern} ${track} remove`;
/** Tracks that can take a note part: plain tracks with an instrument or a layer. */
export const noteTracks = (s: RackSong, p: Pattern): string[] =>
  s.tracks.filter((t) => t.kind === "track" && (t.instrument || t.layer?.length) && !(p.notes ?? []).some((n) => n.track === t.name)).map((t) => t.name);

/** The edit of one row after a gesture: one line. */
export function setRowSteps(p: Pattern, track: string, vel: number[], marks?: Marks): string {
  return rowLine(p.name, track, fmtBars(vel, layout(p), marks));
}

// ---------------------------------------------------------------- the graph
/** What the graph edits: bars for each step's velocity, pan, pitch, filter cutoff and resonance. */
export type Lane = "vel" | "pan" | "pit" | "cut" | "res";
export const LANES: { id: Lane; label: string }[] = [
  { id: "vel", label: "Velocity" },
  { id: "pan", label: "Pan" },
  { id: "pit", label: "Pitch" },
  { id: "cut", label: "Cutoff" },
  { id: "res", label: "Resonance" },
];

/** The cutoff lane's top share that is a cutoff (above it the step has none), and the share at the
 * bottom of the resonance lane that sticks to the default. */
const CUT_TOP = 0.96;
const RES_STICK = 0.04;

/** A lane's value from how far down the lane the pointer is (0 top, 1 bottom). Velocity as in a
 * cell; pan and pitch run from the top (right, up) through the middle (0) to the bottom, in whole
 * percent and whole semitones, and stick to 0 near the middle. */
export function laneAtFy(lane: Lane, fy: number): number {
  const f = Math.min(1, Math.max(0, fy));
  if (lane === "vel") return velAtFy(f);
  // cutoff: a log scale from 20 Hz at the bottom up to none at the top
  if (lane === "cut") {
    const x = 1 - f;
    if (x >= CUT_TOP) return 0;
    return Math.min(CUT_OPEN - 1, Math.max(CUT_MIN, Math.round(CUT_MIN * Math.pow(CUT_OPEN / CUT_MIN, x / CUT_TOP))));
  }
  // resonance: 0.5 at the bottom to 12 at the top in tenths; near the bottom it is the default
  if (lane === "res") {
    const x = 1 - f;
    if (x < RES_STICK) return 0;
    const q = Math.round((RES_MIN + x * (RES_MAX - RES_MIN)) * 10) / 10;
    return q === RES_DEFAULT ? 0 : q;
  }
  const x = 1 - 2 * f;
  if (Math.abs(x) < 0.04) return 0;
  return Math.round(x * (lane === "pan" ? PAN_MAX : PITCH_MAX)) + 0;
}

/** Where a lane's value sits, 0 at the top to 1 at the bottom. */
export function laneFy(lane: Lane, v: number): number {
  if (lane === "vel") return 1 - v / 127;
  if (lane === "cut") return v === 0 ? 0 : 1 - (CUT_TOP * Math.log(v / CUT_MIN)) / Math.log(CUT_OPEN / CUT_MIN);
  if (lane === "res") return 1 - ((v || RES_DEFAULT) - RES_MIN) / (RES_MAX - RES_MIN);
  return 0.5 - v / (2 * (lane === "pan" ? PAN_MAX : PITCH_MAX));
}

/** The row with one step's lane value set. Only a hit has a lane value; a rest is left alone. A
 * resonance needs a cutoff, so a step with none keeps its resonance at none; taking the cutoff away
 * takes the resonance with it. Returns the same row when nothing changes. */
export function setLane(r: RowSteps, lane: Lane, step: number, v: number): RowSteps {
  if (step < 0 || step >= r.vel.length || r.vel[step] <= 0 || r[lane][step] === v) return r;
  if (lane === "res" && v !== 0 && r.cut[step] === 0) return r;
  const out: RowSteps = { vel: r.vel, pan: r.pan, pit: r.pit, cut: r.cut, res: r.res };
  out[lane] = r[lane].slice();
  out[lane][step] = v;
  if (lane === "cut" && v === 0 && r.res[step] !== 0) {
    out.res = r.res.slice();
    out.res[step] = 0;
  }
  return out;
}

/** `setLane` over every step from one to another, as `paintRange` does for cells. */
export function setLaneRange(r: RowSteps, lane: Lane, from: number, to: number, v: number): RowSteps {
  let out = r;
  const [a, b] = from <= to ? [from, to] : [to, from];
  for (let i = a; i <= b; i++) out = setLane(out, lane, i, v);
  return out;
}

export const setSwing = (p: string, swing: number): string => `pattern set ${p} swing=${swing}`;
/** One row's own swing (percent), or `null` to follow the pattern again. */
export const setRowSwing = (p: string, track: string, swing: number | null): string => `pattern row ${p} ${track} swing=${swing === null ? "none" : swing}`;
/** The swings the row control offers, in percent. */
export const ROW_SWINGS = [50, 54, 58, 62, 66.7, 70, 75, 80];
export const setBars = (p: string, bars: number): string => `pattern set ${p} bars=${bars}`;
export const setStep = (p: string, step: string): string => `pattern set ${p} step=${step}`;
export const setSig = (p: string, sig: string[]): string => `pattern set ${p} sig=${sig.join(",")}`;

/** The song's signature of each of `n` bars from `bar` on, as "3/4". */
export function songSigs(song: Pick<RackSong, "bpm" | "tempo" | "signature">, bar: number, n: number): string[] {
  const t = new Timing(song.bpm || 120, song.tempo, song.signature);
  return Array.from({ length: n }, (_, k) => t.sigAtBar(bar + k)).map(([a, b]) => `${a}/${b}`);
}

/** A new pattern with the rows (tracks and samples) of `like`, all rests. `sig`: the song's signature
 * where the pattern will go (one bar); a pattern made like another keeps that one's. */
export function newPattern(name: string, like?: Pattern, sig = "4/4"): string[] {
  const [n, d] = parseSig(sig);
  const step = like && stepsIn(like.step, (4 * n) / d) > 0 ? like.step : DEFAULT_STEP;
  const args = `${like && step === like.step ? ` step=${step}` : ""}${sig !== "4/4" ? ` sig=${sig}` : ""}`;
  const lines = [`pattern new ${name}${args}`];

  for (const r of like?.rows ?? []) lines.push(`pattern row ${name} ${r.track} sample=${r.sample}`);
  return lines;
}

export const clonePattern = (from: string, to: string): string[] => [`pattern clone ${from} ${to}`];
export const renamePattern = (from: string, to: string): string[] => [`pattern rename ${from} ${to}`];
export const deletePattern = (name: string): string[] => [`pattern remove ${name} clips`];
export const placePattern = (name: string, bar: number, times: number): string[] => [`pattern place ${name} ${bar}${times > 1 ? ` times=${times}` : ""}`];

/** Place a pattern at a bar. A pattern that is not placed anywhere takes the song's signatures at
 * that bar first, so it can go under 3/4 or 7/8; one that is placed keeps its own, and the model
 * says where they differ. */
export function placeLines(p: Pattern, song: Pick<RackSong, "bpm" | "tempo" | "signature">, bar: number, times: number): string[] {
  const want = songSigs(song, bar, p.bars);
  const have = Array.from({ length: p.bars }, (_, k) => sigOf(p, k).join("/"));
  const lines: string[] = [];
  if (p.placed.length === 0 && want.some((w, k) => w !== have[k])) lines.push(setSig(p.name, want));
  return [...lines, ...placePattern(p.name, bar, times)];
}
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
      instrument: str(t.instrument), layer: Array.isArray(t.layer) ? t.layer : [],
    })),
    clips: arr(o.clips).map((c) => ({
      track: str(c.track), bars: (Array.isArray(c.bars) ? c.bars : [1, 1]) as [number, number], sample: str(c.sample),
      beat: num(c.beat, 1), beats: typeof c.beats === "number" ? c.beats : null, gain_db: num(c.gain_db, 0),
      notes: typeof c.notes === "string" ? c.notes : null,
    })),
    patterns: arr(o.patterns).map((p) => ({
      name: str(p.name), bars: num(p.bars, 1), step: str(p.step) || DEFAULT_STEP, swing: num(p.swing, 50),
      sig: (Array.isArray(p.sig) ? p.sig : []).filter((x): x is string => typeof x === "string"),
      placed: (Array.isArray(p.placed) ? p.placed : []).filter((b): b is number => typeof b === "number"),
      rows: arr(p.rows).map((r) => ({ track: str(r.track), sample: str(r.sample), steps: str(r.steps), ...(typeof r.swing === "number" && Number.isFinite(r.swing) ? { swing: r.swing } : {}) })),
      notes: arr(p.notes).map((n) => ({ track: str(n.track), sample: str(n.sample), notes: str(n.notes), octave: num(n.octave, 1) })),
    })),
  };
}

/** The bar the playhead is in (1-based), for placing a pattern there. Follows the song's tempo
 * changes and time signatures. */
export function barAtFrame(frame: number, bpm: number, sr: number, tempo: TempoMark[] = [], signature: SigMark[] = []): number {
  const t = new Timing(bpm || 120, tempo, signature);
  return Math.max(1, Math.floor(t.timeBar(Math.max(0, frame) / sr)));
}
