// The playlist's edit logic (docs/editor.md part 11): clip places in beats, snapping, hit-testing
// and the command lines each gesture sends. No drawing, no DOM and no Tauri here, so the tests run
// in node (tests/playlist.test.ts). Every edit is a list of command lines from docs/guide;
// the timeline sends them as one batch (`edit`), and the command layer makes a batch from the
// window one undo step.
//
// Places follow the song's tempo changes and time signatures through `timing.ts` (a copy of the
// model's timing math): pass the song's timing (`timingOf(song)`) to the helpers that take a
// clip or a place alone; without it they count plain 4/4 bars.
import { firstBeat, isWarped, markersText, startAfter } from "./warp.ts";
import { PLAIN, timingOf, type Timing, type TempoMark, type SigMark, type Marker } from "./timing.ts";
import { barStarts, hitsOf, rowSteps, type Pattern } from "../rack/rack_model.ts";
import { COMMON, NOTE_STEPS, meterBarAt, meterLen, meterStart, type Meter } from "../pianoroll/model.ts";
export { timingOf, PLAIN };
export type { Timing, TempoMark, SigMark, Marker };

export type Section = { name: string; bars: [number, number]; key?: string };
export type Track = { name: string; kind: string; group: string; volume_db: number; pan: number; mute: boolean; color?: string; fx?: string[]; instrument?: string; frozen?: string; sends?: Record<string, unknown> };
export type Clip = {
  track: string; bars: [number, number]; sample: string; beat: number; beats: number | null; notes: string | null;
  start: number; loop: boolean; reverse: boolean; gain_db: number; fade_in_ms: number; fade_out_ms: number;
  octave?: number; glide_ms?: number; velocity?: number; release_ms?: number; mute?: boolean;
  /** A note clip's swing (50 straight), velocity scales a step, and its own key. */
  swing?: number; accent?: number[]; key?: string;
  /** An audio clip plays its sample this many times as long, pitch kept (none: 1). */
  stretch?: number;
  /** An audio clip's pitch shift in semitones, length kept (none: 0). */
  transpose?: number;
  /** An audio clip keeps its beats through tempo changes: on or off, its sample's tempo, its markers as [sample seconds, beat]. */
  warp?: boolean; warp_bpm?: number; warp_markers?: [number, number][];
  /** An audio clip's fades: "linear" (none) or "equal_power" (a crossfade's quarter sine). */
  fade_curve?: string;
  /** The loop recording pass this clip is a take of, and which take it is (none: not a take). */
  take_group?: string; take?: number;
  /** A pattern clip: the pattern it plays as one block, and the beat of the pattern where it starts. */
  pattern?: string; pattern_start?: number;
  /** An audio clip's name and colour (`#rrggbb`) on the timeline (none: the sample's name and the track's colour). */
  name?: string; color?: string;
  /** A note clip's pitch bend: [beat from the clip start, semitones, curve | "hold"] and its range in semitones (none: 2). */
  bend?: [number, number, (number | "hold")?][]; bend_range?: number;
};
/// A lane as the song file has it: points are [bar, value] or [bar, value, curve -1..1 | "hold"].
export type Automation = {
  track: string; param: string; fx?: unknown; points: [number, number, (number | "hold")?][];
  /** Set: the lane is an LFO (`automate ... lfo`) and has no points. */
  lfo?: Record<string, unknown>;
};
/// A piece of automation placed on the playlist (`automate clip ...`, docs/model.md): `points` are
/// [bars from the clip's point 0, value, curve | "hold"]; it plays them from `offset` for `len` bars.
export type AutomationClip = {
  track: string; param: string; fx?: unknown; start: number; len: number; offset?: number;
  points: [number, number, (number | "hold")?][];
};
export type Song = {
  song: { name: string; bpm: number; key: string; bars: number; sections: Section[] };
  tracks: Track[]; clips: Clip[]; automation?: Automation[]; automation_clips?: AutomationClip[];
  /** `[[tempo]]`, `[[signature]]` and `[[marker]]`, sorted by bar; none in most songs. */
  tempo?: TempoMark[]; signature?: SigMark[]; marker?: Marker[];
  patterns?: Pattern[];
  /** The song's samples by name (an empty table may come as a list). */
  samples?: Record<string, { from: string; edits?: string[] }> | unknown[];
};

/// A song with no BPM yet plays and draws at this tempo (song.rs DEFAULT_BPM).
export const DEFAULT_BPM = 120;
export const tempo = (s: Song) => s.song.bpm || DEFAULT_BPM;
/// Seconds a beat.
export const beatSec = (s: Song) => 60 / tempo(s);
/// Seconds a beat at place p (the tempo there): what a clip starting at p plays its sample at.
export const beatSecAt = (s: Song, p: number) => (timingOf(s).steady ? beatSec(s) : 60 / timingOf(s).bpmAtBeat(p));

// ------------------------------------------------------------------ places in beats
// A place is beats from the song start: bar 1 beat 1 is 0, bar 2 is 4 (in 4/4). The song file says
// `bars = [first, last]`, `beat` (quarter notes from the bar start, 1 on) and `beats` (the length;
// none = to the end of `last`).

export const clipStart = (c: Clip, t: Timing = PLAIN) => t.beatAt(c.bars[0]) + (c.beat - 1);
export const clipLen = (c: Clip, t: Timing = PLAIN) =>
  c.beats != null ? c.beats : t.steady ? (c.bars[1] - c.bars[0] + 1) * 4 - (c.beat - 1) : t.beatAt(c.bars[1] + 1) - clipStart(c, t);
export const clipEnd = (c: Clip, t: Timing = PLAIN) => clipStart(c, t) + clipLen(c, t);
export const isNote = (c: Clip) => c.notes != null;
/** A pattern clip: one block that plays a pattern. */
export const isPattern = (c: Clip) => !!c.pattern;
/** An audio clip: fades, gain, stretch and a waveform apply to it, not to a note or pattern clip. */
export const isAudio = (c: Clip) => c.notes == null && !c.pattern;

/** The pattern's length in beats; 0 when the song has no such pattern. */
export function patternBeats(song: Song, name: string): number {
  const p = song.patterns?.find((x) => x.name === name);
  return p ? barStarts(p)[p.bars] : 0;
}

/** A pattern clip to paint: one pass of the pattern, looping when stretched longer. */
export function patternBrush(song: Song, track: string, name: string): Clip {
  const len = patternBeats(song, name);
  return { track, bars: [1, 1], sample: "", beat: 1, beats: len, notes: null, start: 0, loop: true, reverse: false, gain_db: 0, fade_in_ms: 2, fade_out_ms: 2, pattern: name };
}

export type PatternMark = { at: number; len: number; y: number };

/** What a pattern clip plays, for its preview: each hit and note in beats from the clip's start, `y`
 * its height from 0 (bottom) to 1, through trim and repeats. Rows sit above notes. */
export function patternPreview(song: Song, c: Clip, len: number): PatternMark[] {
  const p = song.patterns?.find((x) => x.name === c.pattern);
  if (!p) return [];
  const L = barStarts(p)[p.bars];
  const from = c.pattern_start ?? 0;
  const end = c.loop ? len : Math.min(len, L - from);
  const out: PatternMark[] = [];
  const add = (start: number, sl: number, y: number, held = false) => {
    for (let k = 0; k * L < from + end; k++) {
      const a = start + k * L - from, b = Math.min(end, a + sl);
      // a hit before the left edge does not play; a note held across it starts there
      if ((a >= -1e-9 || (held && b > 1e-9)) && a < end) out.push({ at: Math.max(a, 0), len: b - Math.max(a, 0), y });
      if (!c.loop) break;
    }
  };
  const parts = (p.notes ?? []).length ? (p.notes ?? []).map((n) => noteShapes(n.notes)) : [];
  const pitches = parts.flat().map((s) => s.pitch);
  const lo = pitches.length ? Math.min(...pitches) : 0, hi = pitches.length ? Math.max(...pitches) : 0;
  const hasRows = p.rows.length > 0, hasNotes = pitches.length > 0;
  p.rows.forEach((r, i) => {
    const y = hasNotes ? 0.62 + (0.33 * (i + 0.5)) / p.rows.length : (i + 0.5) / p.rows.length;
    for (const h of hitsOf(p, rowSteps(p, r).vel)) add(h.start, Math.min(h.len, 0.2), y);
  });
  for (const part of parts) {
    for (const s of part) {
      const y = 0.08 + (((s.pitch - lo + 0.5) / (hi - lo + 1)) * (hasRows ? 0.5 : 0.84));
      add(s.at / 12, s.len / 12, y, true);
    }
  }
  return out;
}

/// A clip of audio plays its sample at its natural speed, so under tempo changes its waveform is
/// drawn in pieces, one for each tempo it crosses. `a`..`b` are beats, `sec0` the seconds of the
/// clip before `a`, `secPerBar` the seconds of a bar at that piece's tempo. Over a tempo ramp the
/// pieces are a sixteenth note long, each with the seconds it really lasts.
export type WavePiece = { a: number; b: number; sec0: number; secPerBar: number };
const RAMP_PIECE = 0.25;
export function wavePieces(t: Timing, p: number, len: number): WavePiece[] {
  const cuts = [p, ...t.tempoBreaks(p, p + len), p + len];
  const ramps = t.ramps().filter(([a, b]) => a < p + len && b > p);
  const inRamp = (x: number, y: number) => ramps.some(([a, b]) => x >= a - 1e-9 && y <= b + 1e-9);
  if (ramps.length) {
    for (const [a, b] of ramps) {
      for (let x = Math.max(a, p) + RAMP_PIECE; x < Math.min(b, p + len) - 1e-9; x += RAMP_PIECE) if (x > p + 1e-9) cuts.push(x);
    }
    cuts.sort((x, y) => x - y);
  }
  const out: WavePiece[] = [];
  for (let i = 0; i + 1 < cuts.length; i++) {
    const [a, b] = [cuts[i], cuts[i + 1]];
    const secPerBar = ramps.length && inRamp(a, b) ? (4 * (t.beatTime(b) - t.beatTime(a))) / (b - a) : 240 / t.bpmAtBeat(a);
    out.push({ a, b, sec0: t.beatTime(a) - t.beatTime(p), secPerBar });
  }
  return out;
}
/// Seconds a clip at place `p`, `len` beats long, lasts.
export const clipSeconds = (t: Timing, p: number, len: number) => t.beatTime(p + len) - t.beatTime(p);
/// The beat `sec` seconds after place `p`.
export const beatAfter = (t: Timing, p: number, sec: number) => t.timeBeat(t.beatTime(p) + sec);


const round6 = (x: number) => Math.round(x * 1e6) / 1e6;
/// Numbers as the commands take them: up to 6 decimals, no trailing zeros.
export const num = (x: number) => String(round6(x) === 0 ? 0 : round6(x));

/// Beats from the start -> `bar` or `bar:beat` (the model's `at`: rounded to a millionth).
export function pointText(p: number, t: Timing = PLAIN): string {
  p = Math.max(0, round6(p));
  let [bar, beat] = t.at(p);
  if (beat >= t.barBeats(bar) + 1 - 1e-9) {
    bar += 1;
    beat = 1;
  }
  return beat === 1 ? String(bar) : `${bar}:${num(beat)}`;
}
/// The bar a place is in (1-based).
export const barOf = (p: number, t: Timing = PLAIN) => t.at(p)[0];

// ------------------------------------------------------------------ snap
export type Snap = "bar" | "beat" | "1/4T" | "1/2" | "1/8T" | "1/4" | "1/16T" | "1/8" | "1/16" | "1/32" | "none";
export const SNAPS: { id: Snap; label: string }[] = [
  { id: "bar", label: "Bar" },
  { id: "beat", label: "Beat" },
  { id: "1/4T", label: "1/4T (2/3 beat)" },
  { id: "1/2", label: "1/2 beat" },
  { id: "1/8T", label: "1/8T (1/3 beat)" },
  { id: "1/4", label: "1/4 beat" },
  { id: "1/16T", label: "1/16T (1/6 beat)" },
  { id: "1/8", label: "1/8 beat" },
  { id: "1/16", label: "1/16 beat" },
  { id: "1/32", label: "1/32 beat" },
  { id: "none", label: "None" },
];
/// The grid step as a fraction of a beat, [numerator, denominator] ([0, 1] for none). Places are
/// computed as n * num / den so a triplet line (4/3) is the nearest float to the exact value, not
/// a sum of rounded thirds.
const STEPS: Record<Snap, [number, number]> = {
  bar: [4, 1], beat: [1, 1], "1/4T": [2, 3], "1/2": [1, 2], "1/8T": [1, 3], "1/4": [1, 4], "1/16T": [1, 6],
  "1/8": [1, 8], "1/16": [1, 16], "1/32": [1, 32], none: [0, 1],
};
/// The grid step in beats (0 for none).
export function snapStep(s: Snap): number {
  const [n, d] = STEPS[s] ?? STEPS.none;
  return n / d;
}
/// Grid lines in a span of `len` beats from its start: line k is at k * num / den. Use this for
/// drawing and walking the grid so triplets do not collect rounding.
export const gridAt = (s: Snap, k: number) => (k * STEPS[s][0]) / STEPS[s][1] + 0; // + 0: no -0
/// Whole steps in 4 beats (a bar of 4/4): 0 for none.
export const stepsPerBar = (s: Snap) => (STEPS[s][0] ? Math.round((4 * STEPS[s][1]) / STEPS[s][0]) : 0);
/// The song file keeps places to a millionth of a beat, so a stored triplet is off its line by up to this.
export const STORED = 2e-6;
/// The bar p is in under timing t: its first beat and its length in beats.
function barSpan(t: Timing, p: number): [number, number] {
  const bar = Math.floor(t.barAtBeat(p + 1e-9));
  return [t.beatAt(bar), t.barBeats(bar)];
}
/// The place on the grid nearest to p (p itself with no snap, or with Alt held: `off`). With
/// tempo changes or signatures (`t`), the grid starts again at each bar line.
export function snapTo(p: number, s: Snap, off = false, t: Timing = PLAIN): number {
  const g = snapStep(s);
  if (off || !g) return p;
  if (t.steady) return gridAt(s, Math.round(p / g));
  const [b0, len] = barSpan(t, p);
  if (s === "bar") return p - b0 < len / 2 ? b0 : b0 + len;
  // the nearest line in this bar, or the next bar line when that is nearer
  const q = Math.min(b0 + len, b0 + gridAt(s, Math.round((p - b0) / g)));
  return b0 + len - p < Math.abs(p - q) ? b0 + len : q;
}
/// The grid line at or before p (where a click on the grid places a clip). A place stored a
/// millionth short of its line (a triplet the file rounded) counts as on the line.
export function snapDown(p: number, s: Snap, off = false, t: Timing = PLAIN): number {
  const g = snapStep(s);
  if (off || !g) return p;
  if (t.steady) return gridAt(s, Math.floor((p + STORED) / g));
  const [b0] = barSpan(t, p);
  if (s === "bar") return b0;
  return b0 + gridAt(s, Math.floor((p - b0 + STORED) / g));
}
/// The shortest clip a trim leaves: one grid step, or 1/16 beat with no snap. With signatures a
/// bar grid has bars of several lengths: the shortest bar a signature can make.
export const minLen = (s: Snap, off = false, t: Timing = PLAIN) => (!off && s === "bar" && !t.steady ? 0.125 : (off ? 0 : snapStep(s)) || 0.0625);

/// A drag of `raw` beats that puts the grabbed place `anchor` on the grid. The delta is the whole
/// distance from where the clip is stored to the line, so the grabbed clip lands on the line each
/// time and repeated moves do not add up the file's rounding; clips moved with it keep their
/// offsets from it.
export function snapDelta(anchor: number, raw: number, s: Snap, off = false, t: Timing = PLAIN): number {
  return snapTo(anchor + raw, s, off, t) - anchor;
}

/// The places a paint drag from `at` to `to` puts copies of a clip `len` beats long at, end to end.
/// A place within the file's rounding of a grid line goes on the line, so a clip a third of a beat
/// long (stored as 0.333333) paints thirds, not thirds that slide.
export function paintPlaces(at: number, to: number, len: number, s: Snap, t: Timing = PLAIN, max = 512): number[] {
  const out: number[] = [];
  if (!(len > 0)) return [at];
  const fix = (p: number, k: number) => {
    const g = snapTo(p, s, false, t);
    return Math.abs(g - p) <= STORED * (k + 1) ? g : p;
  };
  if (to >= at) for (let k = 0; at + k * len <= to && out.length < max; k++) out.push(fix(at + k * len, k));
  else for (let k = 0; at - k * len >= Math.max(0, to - len) && out.length < max; k++) out.push(fix(at - k * len, k));
  return out.length ? out : [at];
}

/// The loop a ruler drag between places `x` and `y` (beats) sets: both ends on the snap grid (any
/// place with Alt or no snap), inside the song (`end` beats), at least one grid step long.
export function loopRange(x: number, y: number, s: Snap, off: boolean, end: number, t: Timing = PLAIN): [number, number] {
  const lo = Math.max(0, Math.min(x, y)), hi = Math.min(end, Math.max(x, y));
  let a = Math.min(end, snapTo(lo, s, off, t)), b = Math.min(end, snapTo(hi, s, off, t));
  if (b - a < minLen(s, off, t) - 1e-9) {
    // too short: widen to one step, to the right unless the song ends
    b = Math.min(end, snapTo(a + minLen(s, off, t), s, off, t));
    if (b - a < minLen(s, off, t) - 1e-9) a = Math.max(0, snapTo(b - minLen(s, off, t), s, off, t));
  }
  return [a, b];
}

// ------------------------------------------------------------------ rows
/// One row of the timeline: a track, or a group (closed: it stands for every track under it).
/// A row of the timeline: a track, a group, or an automation lane under its track (`lane`, with
/// no `tracks`).
export type Row = {
  name: string; depth: number; group: boolean; kind: string; color: string; mute: boolean; tracks: string[];
  lane?: { key: string; target: import("./automation.ts").Target; points: import("./automation.ts").Point[]; lfo?: import("./automation.ts").Lfo };
};
export type RowBox = { top: number; h: number };

/// The rows' tops and heights (px from the first row's top) from each row's height.
export function rowBoxes(rows: Row[], heightOf: (r: Row) => number): RowBox[] {
  const out: RowBox[] = [];
  let y = 0;
  for (const r of rows) {
    const h = heightOf(r);
    out.push({ top: y, h });
    y += h;
  }
  return out;
}
/// The row at y (px from the first row's top), or -1 past the last one.
export function rowAt(boxes: RowBox[], y: number): number {
  if (y < 0) return -1;
  let lo = 0, hi = boxes.length - 1;
  while (lo <= hi) {
    const m = (lo + hi) >> 1;
    const b = boxes[m];
    if (y < b.top) hi = m - 1;
    else if (y >= b.top + b.h) lo = m + 1;
    else return m;
  }
  return -1;
}

// ------------------------------------------------------------------ hit-testing
export type View = {
  /// first visible bar (1 = the song start), pixels a bar, the lanes' left edge in px
  x0: number; ppb: number; left: number;
};
export const xOfBeat = (v: View, p: number) => v.left + (1 + p / 4 - v.x0) * v.ppb;
export const beatAtX = (v: View, x: number) => ((x - v.left) / v.ppb + v.x0 - 1) * 4;

/// What the mouse is on in a clip.
export type Part = "body" | "left" | "right" | "fadein" | "fadeout" | "gain" | "menu";
/// The edges take this many px (less on a narrow clip), the fade handles a square this size.
export const EDGE = 6, HANDLE = 8;
/// The menu icon at an audio or pattern clip's top-left corner is a square this size; a clip shows
/// it when it is at least MENU_MIN_W wide and MENU_MIN_H tall.
export const MENU = 14, MENU_MIN_W = 40, MENU_MIN_H = 18;
export const hasMenu = (w: number, h: number, menu: boolean) => menu && w >= MENU_MIN_W && h >= MENU_MIN_H;
/// Whether a clip has the menu icon: audio and pattern clips do, note clips do not.
export const clipHasMenu = (c: Clip) => isAudio(c) || isPattern(c);

/// Which part of a clip drawn at [x, x + w] x [y, y + h] the point (px, py) is on. `audio`: the
/// clip has fade and gain handles (they show when the clip is tall and wide enough); `hasIcon`: the
/// clip has the menu icon (an audio clip does; so does a pattern clip, which has no handles).
export function clipPart(x: number, w: number, y: number, h: number, px: number, py: number, audio: boolean, hasIcon = audio): Part | null {
  if (px < x || px > x + w || py < y || py > y + h) return null;
  const handles = audio && h >= 24 && w >= 4 * HANDLE;
  // the menu icon is the corner; the fade-in handle sits just right of it
  const menu = hasMenu(w, h, hasIcon);
  if (menu && px <= x + MENU && py <= y + MENU) return "menu";
  if (handles && py <= y + HANDLE) {
    if (px <= x + (menu ? MENU + HANDLE : HANDLE)) return "fadein";
    if (px >= x + w - HANDLE) return "fadeout";
    if (Math.abs(px - (x + w / 2)) <= HANDLE / 2 + 1) return "gain";
  }
  const e = Math.min(EDGE, w / 4);
  if (px <= x + e) return "left";
  if (px >= x + w - e) return "right";
  return "body";
}

/// Clips whose drawn box meets the rectangle (rubber band), from their boxes.
export function inBand(boxes: { i: number; x: number; w: number; y: number; h: number }[], x0: number, y0: number, x1: number, y1: number): number[] {
  const [ax, bx] = x0 < x1 ? [x0, x1] : [x1, x0];
  const [ay, by] = y0 < y1 ? [y0, y1] : [y1, y0];
  return boxes.filter((b) => b.x <= bx && b.x + b.w >= ax && b.y <= by && b.y + b.h >= ay).map((b) => b.i);
}

// ------------------------------------------------------------------ command lines
/// A value in a command line: quoted when it has a space, a quote or a #.
export function quote(s: string): string {
  if (s !== "" && !/[\s"'#]/.test(s)) return s;
  return `"${s.replace(/"/g, "'")}"`;
}

/// Group clip indexes by track (in index order inside each group), tracks in first-index order.
function byTrack(song: Song, ids: number[]): Map<string, number[]> {
  const m = new Map<string, number[]>();
  for (const i of [...new Set(ids)].sort((a, b) => a - b)) {
    const c = song.clips[i];
    if (!c) continue;
    m.set(c.track, [...(m.get(c.track) || []), i]);
  }
  return m;
}

/// The `consolidate` line for the clips `ids`: one new sample of them, one clip in their place.
export function consolidateLine(ids: number[]): string {
  return `consolidate clip=${[...ids].sort((a, b) => a - b).join(",")}`;
}

/// `<first place>-<last start bar>`: the place every clip in `ids` starts at or after, through the
/// bar the last one starts in. With clip= the command takes exactly those clips.
function span(song: Song, ids: number[]): { where: string; origin: number } {
  const t = timingOf(song);
  const starts = ids.map((i) => clipStart(song.clips[i], t));
  const origin = Math.min(...starts);
  const last = Math.max(...ids.map((i) => song.clips[i].bars[0]));
  const head = pointText(origin, t);
  return { where: barOf(origin, t) === last ? head : `${head}-${last}`, origin };
}

/// Move (or copy) clips `ids` by `delta` beats, each to `dest(track)` (the same track, or the one
/// the drag moved it to). One line per source and destination track.
export function moveLines(song: Song, ids: number[], delta: number, dest: (track: string) => string, copy = false): string[] {
  const out: string[] = [];
  const groups = new Map<string, number[]>();
  for (const [t, list] of byTrack(song, ids)) {
    for (const i of list) {
      const key = `${t}\u0000${dest(t)}`;
      groups.set(key, [...(groups.get(key) || []), i]);
    }
  }
  for (const [key, list] of groups) {
    const [from, to] = key.split("\u0000");
    if (Math.abs(delta) < 1e-9 && from === to) continue;
    const { where, origin } = span(song, list);
    const target = origin + delta;
    if (target < -1e-9) continue;
    out.push(`clip ${copy ? "copy" : "move"} ${quote(from)} ${where} to ${pointText(target, timingOf(song))} clip=${list.join(",")}${to !== from ? ` track=${quote(to)}` : ""}`);
  }
  return out;
}

/// The `clip crossfade` lines for clips `ids` after `moveLines` moved (or copied) them by `delta`
/// beats to `dest(track)`: one for each moved audio clip that now overlaps another audio clip on
/// its track, as the command pairs them (the clip before it that runs into its start, else the
/// clip that starts inside it). A clip that lies inside the other, or shares a start with
/// another clip, gets none: the command would refuse it. Send them after the move lines.
export function crossfadeLines(song: Song, ids: number[], delta: number, dest: (track: string) => string, copy = false): string[] {
  const t = timingOf(song);
  const EPS = 1e-6;
  const moved = new Set(ids.filter((i) => song.clips[i] && isAudio(song.clips[i])));
  type Box = { track: string; a: number; b: number; i: number; moved: boolean };
  const boxes: Box[] = [];
  song.clips.forEach((c, i) => {
    if (!isAudio(c)) return;
    const a = clipStart(c, t), b = clipEnd(c, t);
    if (moved.has(i)) {
      const to = dest(c.track);
      if ((Math.abs(delta) < 1e-9 && to === c.track) || a + delta < -1e-9) boxes.push({ track: c.track, a, b, i, moved: false });
      else {
        boxes.push({ track: to, a: a + delta, b: b + delta, i, moved: true });
        if (copy) boxes.push({ track: c.track, a, b, i, moved: false });
      }
    } else boxes.push({ track: c.track, a, b, i, moved: false });
  });
  const out: string[] = [];
  for (const m of boxes.filter((x) => x.moved)) {
    const others = boxes.filter((o) => o !== m && o.track === m.track);
    if (others.some((o) => Math.abs(o.a - m.a) < EPS)) continue;
    const before = others.filter((o) => o.a < m.a - EPS && o.b > m.a + EPS).sort((p, q) => q.a - p.a)[0];
    const after = others.filter((o) => o.a > m.a + EPS && o.a < m.b - EPS).sort((p, q) => p.a - q.a)[0];
    const ok = before ? before.b <= m.b + EPS : after ? m.b <= after.b + EPS : false;
    if (ok) out.push(`clip crossfade ${quote(m.track)} ${pointText(m.a, t)}`);
  }
  return out;
}

/// Remove clips `ids`: one line per track. A line drops clips from the list, so the indexes in the
/// lines after it are the ones after that line ran.
export function removeLines(song: Song, ids: number[]): string[] {
  const out: string[] = [];
  const gone: number[] = [];
  for (const [t, list] of byTrack(song, ids)) {
    const shifted = list.map((i) => i - gone.filter((g) => g < i).length);
    const a = Math.min(...list.map((i) => song.clips[i].bars[0]));
    const b = Math.max(...list.map((i) => song.clips[i].bars[0]));
    out.push(`clip remove ${quote(t)} ${a === b ? a : `${a}-${b}`} clip=${shifted.join(",")}`);
    gone.push(...list);
  }
  return out;
}

/// `clip set` for one clip, named by its place and index.
export function setLine(song: Song, i: number, opts: string): string {
  const c = song.clips[i];
  const t = timingOf(song);
  return `clip set ${quote(c.track)} ${pointText(clipStart(c, t), t)} ${opts} clip=${i}`;
}

/// Split clip i at place p. A split replaces the clip with its parts at the same index, so lines for
/// several clips go from the highest index down.
export function splitLine(song: Song, i: number, p: number): string {
  const c = song.clips[i], t = timingOf(song);
  // a note clip splits on the model's 1/12-beat grid
  if (isNote(c)) {
    // on its 1/12-beat grid when p is on it (thirds and sixths of a beat), else the nearest quarter beat
    const d = (p - clipStart(c, t)) * 12;
    p = clipStart(c, t) + (Math.abs(d - Math.round(d)) < 1e-4 ? Math.round(d) / 12 : Math.round(d / 3) / 4);
  }
  return `clip split ${quote(c.track)} ${pointText(p, t)} clip=${i}`;
}

/// Split every clip in `ids` that plays across p, highest index first.
export function splitLines(song: Song, ids: number[], p: number): string[] {
  const t = timingOf(song);
  return [...new Set(ids)]
    .filter((i) => song.clips[i] && clipStart(song.clips[i], t) < p - 1e-6 && clipEnd(song.clips[i], t) > p + 1e-6)
    .sort((a, b) => b - a)
    .map((i) => splitLine(song, i, p));
}

/// Move the right edge of clip i to `end` (beats from the start).
export function trimRightLine(song: Song, i: number, end: number): string | null {
  const c = song.clips[i], t = timingOf(song);
  const len = round6(end - clipStart(c, t));
  if (len <= 0 || Math.abs(len - clipLen(c, t)) < 1e-6) return null;
  if (isPattern(c)) return patternTrim(song, i, `beats=${num(len)}`);
  return setLine(song, i, `beats=${num(len)}`);
}

/// How far left the left edge of clip i can go (beats, <= 0): an audio clip that does not loop can
/// show the part of its sample before `start`; others only shrink.
export function leftRoom(song: Song, i: number): number {
  const c = song.clips[i], p = clipStart(c, timingOf(song));
  if (isPattern(c)) return c.loop ? -p : 0 - Math.min(p, c.pattern_start ?? 0);
  if (isNote(c) || c.loop) return 0;
  if (isWarped(c)) return 0 - Math.min(p, firstBeat(c));
  return 0 - Math.min(p, c.start / beatSecAt(song, p));
}

/// The clip's `start` with its left edge `d` beats later (at place p): along the warp map for a
/// warped clip, else in seconds of the sample at the tempo there.
export function startMoved(song: Song, c: Clip, d: number, p: number): number {
  return isWarped(c) ? startAfter(c, d) : Math.max(0, c.start + d * beatSecAt(song, p));
}

/// Move the left edge of clip i by d beats (positive: shorter), keeping what plays where it plays.
/// Shorter: split at the new edge and remove the part before it. Longer (audio that doesn't loop):
/// move the clip and start that much earlier in the sample.
export function trimLeftLines(song: Song, i: number, d: number): string[] {
  const c = song.clips[i], t = timingOf(song);
  const p0 = clipStart(c, t);
  if (Math.abs(d) < 1e-6) return [];
  if (isPattern(c)) {
    if (d >= clipLen(c, t) - 1e-6) return [];
    d = Math.max(d, leftRoom(song, i));
    return Math.abs(d) < 1e-6 ? [] : [patternTrim(song, i, `left=${num(d)}`)];
  }
  if (d > 0) {
    if (d >= clipLen(c, t) - 1e-6) return [];
    return [splitLine(song, i, p0 + d), `clip remove ${quote(c.track)} ${c.bars[0]} clip=${i}`];
  }
  d = Math.max(d, leftRoom(song, i));
  if (Math.abs(d) < 1e-6) return [];
  const p1 = p0 + d;
  const start = startMoved(song, c, d, p0);
  return [
    `clip move ${quote(c.track)} ${pointText(p0, t)} to ${pointText(p1, t)} clip=${i}`,
    `clip set ${quote(c.track)} ${pointText(p1, t)} beats=${num(clipLen(c, t) - d)} start=${num(start)} clip=${i}`,
  ];
}

/// Slide what an audio clip plays inside it by d beats (positive: later), the clip stays put.
export function slipLine(song: Song, i: number, d: number): string | null {
  const c = song.clips[i];
  if (isPattern(c)) {
    const L = patternBeats(song, c.pattern!);
    if (!L) return null;
    return patternTrim(song, i, `start=${num(round6(((((c.pattern_start ?? 0) - d) % L) + L) % L))}`);
  }
  if (isNote(c)) return null;
  const start = round6(startMoved(song, c, -d, clipStart(c, timingOf(song))));
  if (Math.abs(start - c.start) < 1e-6) return null;
  return setLine(song, i, `start=${num(start)}`);
}

// ------------------------------------------------------------------ the drop marker
/// The playlist's view for placing points: the first bar shown (place units, 1 + beats / 4), px a
/// bar, the lanes' left edge and top, the rows' scroll, and the canvas size, all in CSS px.
export type DropView = { x0: number; ppb: number; head: number; top: number; yScroll: number; width: number; height: number };

/// Where files dragged from Explorer land at canvas point (x, y), CSS px (Tauri's positions are
/// physical px: divide by devicePixelRatio first): the snapped place (beats) and its bar, the row
/// under the point (rows.length below the last track, where the new tracks go), and the drop
/// marker: a line at x from y down h px on that row. Null over the headers, a group or a lane,
/// outside the lanes, or past the song's end.
export function fileDropAt(
  song: Song, rows: Row[], boxes: RowBox[], v: DropView, x: number, y: number, s: Snap, rowH: number,
): { p: number; bar: number; row: number; x: number; y: number; h: number } | null {
  if (x < v.head || x > v.width || y < v.top || y > v.height) return null;
  const t = timingOf(song);
  const p = Math.max(0, snapDown((v.x0 + (x - v.head) / v.ppb - 1) * 4, s, false, t));
  if (p >= t.beatAt(song.song.bars + 1)) return null;
  const bar = barOf(p, t);
  const lx = v.head + (1 + p / 4 - v.x0) * v.ppb;
  const row = rowAt(boxes, y - v.top + v.yScroll);
  if (row >= 0) {
    const r = rows[row];
    if (r.group || r.lane || r.tracks.length !== 1) return null;
    return { p, bar, row, x: lx, y: v.top + boxes[row].top - v.yScroll, h: boxes[row].h };
  }
  const end = boxes.length ? boxes[boxes.length - 1].top + boxes[boxes.length - 1].h : 0;
  return { p, bar, row: rows.length, x: lx, y: v.top + end - v.yScroll, h: rowH };
}

// ------------------------------------------------------------------ stretch
// Shift+drag on an audio clip's edge stretches what it plays instead of trimming it: one
// `clip stretch` line, which sets the clip's `stretch` from the new length in seconds (so it
// follows tempo changes) and keeps what plays at the clip start there.

/// The shortest and longest a clip's stretch makes its sample (song.rs STRETCH_RANGE).
export const STRETCH_RANGE: [number, number] = [0.25, 4];
export const stretchOf = (c: Clip) => (isNote(c) ? 1 : c.stretch ?? 1);
/// How a clip's stretch shows on it: none at 1, else "1.5x".
export const stretchText = (c: Clip) => (stretchOf(c) === 1 ? "" : `${num(Math.round(stretchOf(c) * 1000) / 1000)}x`);

/// The stretch clip i gets with its `side` edge at place `edge` (beats): its stretch times the new
/// length over the old, both in seconds. Null when the clip would be shorter than 1/64 beat.
export function stretchAt(song: Song, i: number, side: "left" | "right", edge: number): number | null {
  if (isPattern(song.clips[i])) return null;
  const c = song.clips[i], t = timingOf(song);
  const p0 = clipStart(c, t), p1 = clipEnd(c, t);
  const [n0, n1] = side === "right" ? [p0, edge] : [edge, p1];
  if (n1 - n0 < 1 / 64 - 1e-9) return null;
  return round6((stretchOf(c) * (t.beatTime(n1) - t.beatTime(n0))) / (t.beatTime(p1) - t.beatTime(p0)));
}

/// Where a stretch drag of `raw` beats puts clip i's `side` edge: snapped to the grid (none with
/// Alt: `off`), the clip at least the shortest trim long. Null when that stretch is out of range
/// (the drag then keeps its last edge).
export function stretchEdge(song: Song, i: number, side: "left" | "right", raw: number, s: Snap, off = false): number | null {
  const c = song.clips[i], t = timingOf(song);
  const ml = minLen(s, off, t);
  let e = snapTo((side === "right" ? clipEnd(c, t) : clipStart(c, t)) + raw, s, off, t);
  e = side === "right" ? Math.max(e, clipStart(c, t) + ml) : Math.max(0, Math.min(e, clipEnd(c, t) - ml));
  const r = stretchAt(song, i, side, e);
  if (r == null || r < STRETCH_RANGE[0] - 1e-9 || r > STRETCH_RANGE[1] + 1e-9) return null;
  return e;
}

/// The `clip stretch` line for clip i with its `side` edge at `edge`; null when nothing changes.
export function stretchLine(song: Song, i: number, side: "left" | "right", edge: number): string | null {
  const c = song.clips[i], t = timingOf(song);
  if (!isAudio(c)) return null;
  if (Math.abs(edge - (side === "right" ? clipEnd(c, t) : clipStart(c, t))) < 1e-6) return null;
  return `clip stretch ${quote(c.track)} ${pointText(clipStart(c, t), t)} ${side === "right" ? "to" : "from"} ${pointText(edge, t)} clip=${i}`;
}

/// Clip i as a stretch drag shows it: its place and length in beats and the clip with its new
/// stretch and start (what `clip stretch` will make of it).
export function stretchPreview(song: Song, i: number, side: "left" | "right", edge: number): { p: number; len: number; clip: Clip } {
  const c = song.clips[i], t = timingOf(song);
  const p0 = clipStart(c, t), p1 = clipEnd(c, t);
  const r = stretchAt(song, i, side, edge);
  if (r == null) return { p: p0, len: p1 - p0, clip: c };
  const [n0, n1] = side === "right" ? [p0, edge] : [edge, p1];
  if (isWarped(c)) {
    const k = (n1 - n0) / (p1 - p0);
    return { p: n0, len: n1 - n0, clip: { ...c, stretch: r, warp_bpm: c.warp_bpm! / k, warp_markers: c.warp_markers?.map(([s, b]) => [s, b * k]) } };
  }
  return { p: n0, len: n1 - n0, clip: { ...c, stretch: r, start: (c.start * r) / stretchOf(c) } };
}

/// A fade in's gain `u` (0..1) of the way through it: a straight line, or a quarter sine for an
/// equal-power fade (a crossfade), where a fade out and a fade in over the same time keep the power.
/// A fade out is `fadeGain(curve, 1 - u)`. The engine plays the same curve (engine clip.rs).
export function fadeGain(curve: string | undefined, u: number): number {
  return curve === "equal_power" ? Math.sin((u * Math.PI) / 2) : u;
}

/// The longest fade a clip takes, in ms (its whole length).
export function maxFadeMs(song: Song, i: number): number {
  const c = song.clips[i], t = timingOf(song);
  if (t.steady) return clipLen(c) * beatSec(song) * 1000;
  return (t.beatTime(clipEnd(c, t)) - t.beatTime(clipStart(c, t))) * 1000;
}

export function fadeLine(song: Song, i: number, which: "in" | "out", ms: number): string | null {
  if (isPattern(song.clips[i])) return null;
  const c = song.clips[i];
  if (isNote(c)) return null;
  const v = Math.round(Math.max(0, Math.min(ms, maxFadeMs(song, i))) * 10) / 10;
  const old = which === "in" ? c.fade_in_ms : c.fade_out_ms;
  if (Math.abs(v - old) < 0.05) return null;
  return setLine(song, i, `fade_${which}=${num(v)}ms`);
}

/// Clip gain is kept in -60 .. +24 dB, in tenths.
export const clampGain = (db: number) => Math.round(Math.max(-60, Math.min(24, db)) * 10) / 10;
/// Mute or unmute clips: one line per clip whose mute changes.
export function muteLines(song: Song, ids: number[], on: boolean): string[] {
  return ids.filter((i) => song.clips[i] && !!song.clips[i].mute !== on).map((i) => setLine(song, i, on ? "mute" : "unmute"));
}

/// A track color line: `#rrggbb`, or "" for the default color.
export function colorLine(track: string, color: string): string {
  return `track set ${quote(track)} color=${color || "none"}`;
}

export function gainLine(song: Song, i: number, db: number): string | null {
  if (isPattern(song.clips[i])) return null;
  const v = clampGain(db);
  if (Math.abs(v - song.clips[i].gain_db) < 0.05) return null;
  return setLine(song, i, `gain=${num(v)}`);
}

/// A new clip like `c` (all it plays, its length) at place p on `track`: the `clip` line that adds
/// it. Draw and paste use it.
/// `t`: the song's timing; `len`: the clip's length in beats (as `c` has it in its own song).
/// `pattern trim` for clip i: left=, beats=, start= or loop=.
export function patternTrim(song: Song, i: number, opts: string): string {
  const c = song.clips[i], t = timingOf(song);
  return `pattern trim ${quote(c.track)} ${pointText(clipStart(c, t), t)} ${opts} clip=${i}`;
}

export function addLine(c: Clip, track: string, p: number, t: Timing = PLAIN, len = clipLen(c, t)): string {
  if (isPattern(c)) {
    const parts = ["pattern clip", quote(c.pattern!), quote(track), pointText(p, t), `beats=${num(len)}`];
    if (c.loop) parts.push("loop");
    if (c.pattern_start) parts.push(`start=${num(c.pattern_start)}`);
    if (c.mute) parts.push("mute");
    return parts.join(" ");
  }
  const parts = ["clip", quote(track), pointText(p, t), quote(c.sample)];
  if (c.notes != null) {
    parts.push("notes", quote(c.notes));
    if (c.octave != null && c.octave !== 1) parts.push(`octave=${c.octave}`);
    if (c.glide_ms) parts.push(`glide=${num(c.glide_ms)}ms`);
    if (c.velocity != null && c.velocity !== 127) parts.push(`vel=${c.velocity}`);
    if (c.release_ms != null && c.release_ms !== 30) parts.push(`release=${num(c.release_ms)}ms`);
    if (c.swing != null) parts.push(`swing=${num(c.swing)}`);
    if (c.accent?.length) parts.push(`accent=${quote(c.accent.map(num).join(" "))}`);
    if (c.key) parts.push(`key=${quote(c.key)}`);
  } else {
    if (c.loop) parts.push("loop");
    if (c.reverse) parts.push("reverse");
    if (c.start) parts.push(`start=${num(c.start)}`);
    if (c.fade_in_ms !== 2) parts.push(`fade_in=${num(c.fade_in_ms)}ms`);
    if (c.fade_out_ms !== 2) parts.push(`fade_out=${num(c.fade_out_ms)}ms`);
    if (stretchOf(c) !== 1) parts.push(`stretch=${num(stretchOf(c))}`);
    if (c.fade_curve && c.fade_curve !== "linear") parts.push(`fade_curve=${c.fade_curve}`);
    if (c.transpose) parts.push(`transpose=${num(c.transpose)}`);
    if (c.warp && c.warp_bpm) parts.push(`warp=${num(c.warp_bpm)}`);
    if (c.warp_markers?.length) parts.push(`warp_markers=${markersText(c.warp_markers)}`);
  }
  parts.push(`beats=${num(len)}`);
  if (c.gain_db) parts.push(`gain=${num(c.gain_db)}`);
  if (c.mute) parts.push("mute");
  return parts.join(" ");
}

/// Copied clips: each clip's data, its track and its place from the first one's start.
/// `beats`: each clip's length in beats when copied.
export type Copied = { clips: { clip: Clip; track: string; at: number; beats?: number }[]; len: number };
export function copyOf(song: Song, ids: number[]): Copied | null {
  const list = [...new Set(ids)].filter((i) => song.clips[i]).sort((a, b) => a - b);
  if (!list.length) return null;
  const t = timingOf(song);
  const origin = Math.min(...list.map((i) => clipStart(song.clips[i], t)));
  const end = Math.max(...list.map((i) => clipEnd(song.clips[i], t)));
  return {
    clips: list.map((i) => ({ clip: { ...song.clips[i] }, track: song.clips[i].track, at: clipStart(song.clips[i], t) - origin, beats: clipLen(song.clips[i], t) })),
    len: end - origin,
  };
}
/// The selected track: the plain track every selected clip is on, else null (nothing selected, or
/// clips on several tracks).
export function selectedTrack(song: Song, ids: number[]): string | null {
  const tracks = new Set(ids.filter((i) => song.clips[i]).map((i) => song.clips[i].track));
  const only = tracks.size === 1 ? [...tracks][0] : null;
  return only != null && song.tracks.some((t) => t.name === only && t.kind === "track") ? only : null;
}
/// Paste at place p. Clips copied from one track go on `onto` (the selected track) when it is a
/// plain track; clips from several tracks keep their own tracks. A track that is gone or no longer
/// plain is left out.
export function pasteLines(song: Song, cp: Copied, p: number, onto: string | null = null): string[] {
  const plain = new Set(song.tracks.filter((t) => t.kind === "track").map((t) => t.name));
  const one = new Set(cp.clips.map((x) => x.track)).size === 1;
  const to = (t: string) => (onto != null && one && plain.has(onto) ? onto : t);
  const t = timingOf(song);
  // a pasted clip is added at the end of the song's clips, so its index is known for the bend line
  let next = song.clips.length;
  const out: string[] = [];
  for (const x of cp.clips) {
    if (!plain.has(to(x.track))) continue;
    out.push(addLine(x.clip, to(x.track), p + x.at, t, x.beats ?? clipLen(x.clip, t)));
    const b = bendLine(x.clip, to(x.track), p + x.at, next, t);
    if (b) out.push(b);
    next++;
  }
  return out;
}

/// The `roll ... bend` line that gives the clip at index `index` (just added at place p on
/// `track`) the bend curve and range of `c`. Null for a clip with the default range and no bend.
export function bendLine(c: Clip, track: string, p: number, index: number, t: Timing = PLAIN): string | null {
  const pts = c.notes != null ? c.bend ?? [] : [];
  const range = c.notes != null && c.bend_range ? c.bend_range : DEFAULT_BEND_RANGE;
  if (!pts.length && range === DEFAULT_BEND_RANGE) return null;
  const head = `roll ${quote(track)} ${pointText(p, t)} clip=${index} bend`;
  const rangeText = range !== DEFAULT_BEND_RANGE ? ` range=${range}` : "";
  if (!pts.length) return `${head}${rangeText}`;
  return `${head} points ${pts.map(([b, v, s]) => `${num(b)},${num(v)}${s === "hold" ? ",hold" : typeof s === "number" && s !== 0 ? `,${num(s)}` : ""}`).join(" ")}${rangeText}`;
}
/// The bend range a note clip has when the song file says none.
export const DEFAULT_BEND_RANGE = 2;
/// Duplicate: copies of the clips right after them, on the grid (whole bars when the clips span bars).
export function duplicateLines(song: Song, ids: number[], s: Snap): string[] {
  const cp = copyOf(song, ids);
  if (!cp) return [];
  const g = snapStep(s) || 0, t = timingOf(song);
  let step = g ? Math.max(g, gridAt(s, Math.ceil((cp.len - STORED) / g))) : cp.len;
  if (s === "bar" && !t.steady) {
    // whole bars from the first clip's place: the first bar count that clears the clips
    const origin = Math.min(...ids.filter((i) => song.clips[i]).map((i) => clipStart(song.clips[i], t)));
    const at = t.barAtBeat(origin);
    let k = 1;
    while (t.beatAt(at + k) - origin < cp.len - 1e-9 && k < 10000) k++;
    step = t.beatAt(at + k) - origin;
  }
  return moveLines(song, ids, step, (tr) => tr, true);
}

/// The bars Loop selection plays: from the bar the first selected clip starts in through the bar the
/// last one ends in, as `[first bar, bar after the last]` (the loop's own form), kept inside the
/// song. Null with no clips selected.
export function selectionLoop(song: Song, ids: number[]): [number, number] | null {
  const list = [...new Set(ids)].filter((i) => song.clips[i]);
  if (!list.length) return null;
  const t = timingOf(song);
  const a = Math.min(...list.map((i) => clipStart(song.clips[i], t)));
  const b = Math.max(...list.map((i) => clipEnd(song.clips[i], t)));
  const first = t.steady ? Math.floor(a / 4 + 1e-9) + 1 : Math.floor(t.barAtBeat(a + 1e-9));
  const after = t.steady ? Math.ceil(b / 4 - 1e-9) + 1 : Math.ceil(t.barAtBeat(b - 1e-9));
  const end = song.song.bars + 1;
  if (first >= end) return null;
  return [first, Math.max(first + 1, Math.min(after, end))];
}

// ------------------------------------------------------------------ time selection
/// A time selection: whole bars across every track, from the start of bar `a` to the start of
/// bar `b` (b > a), the `time` command's range (editor/model/src/commands/time.rs).
export type TimeSel = { a: number; b: number };

/// The bars a ruler drag between bar positions `x` and `y` (1-based, fractional) selects: from
/// the bar the left end is in to the bar line at or after the right end, inside the song.
export function timeSel(x: number, y: number, bars: number): TimeSel {
  const a = Math.max(1, Math.min(bars, Math.floor(Math.min(x, y) + 1e-9)));
  const b = Math.min(bars + 1, Math.ceil(Math.max(x, y) - 1e-9));
  return { a, b: Math.max(a + 1, b) };
}

/// The `time` line of an action on a time selection: one command, so one undo step.
export function timeLine(what: "delete" | "insert" | "split" | "clear" | "clips", s: TimeSel): string {
  return what === "insert" ? `time insert ${s.a} bars=${s.b - s.a}` : `time ${what} ${s.a} to ${s.b}`;
}

/// The clips `time clips` printed (the range's clips cut at its edges) as a clipboard: each clip
/// keeps its track and its place from the start of the range, and the range's length goes with
/// it. Null when the output has no clip list.
export function copiedOfTime(out: string[] | string): Copied | null {
  const lines = (Array.isArray(out) ? out : [out]).flatMap((l) => l.split("\n"));
  const line = lines.find((l) => l.includes('{"len"'));
  if (!line) return null;
  let j: { len: number; clips: { at: number; beats: number; clip: Clip }[] };
  try {
    j = JSON.parse(line.slice(line.indexOf("{")));
  } catch {
    return null;
  }
  return { clips: j.clips.map((x) => ({ clip: x.clip, track: x.clip.track, at: x.at, beats: x.beats })), len: j.len };
}

/// The time selection after a `time` action: delete leaves none (its bars are gone), the others
/// keep it (insert: the new empty bars).
export const timeSelAfter = (what: "delete" | "insert" | "split" | "clear", s: TimeSel): TimeSel | null => (what === "delete" ? null : s);

// ------------------------------------------------------------------ files dropped from Explorer
/// The length of a dropped sample's clip: the sample's length at the tempo where it lands,
/// rounded up to the snap step (4 beats when the length is not known).
export function dropLen(song: Song, sec: number | null, p: number, s: Snap): number {
  const step = snapStep(s) || 0.0625;
  return sec ? Math.max(minLen(s), Math.ceil((sec / beatSecAt(song, p) - STORED) / step) * step) : 4;
}

/// One imported audio file (core/src/project.rs `Imported`): its sample name, the `sample` line
/// that adds it and its length in seconds.
export type Imported = { name: string; line: string; seconds: number };

/// The lines of a drop of audio files on the playlist at place p, as one batch (one undo step):
/// the `sample` lines, then a clip of each file. The first goes on `tracks[0]`, the next on
/// `tracks[1]` and so on (the plain tracks from the drop row down); past them each gets a new
/// track named after its sample.
export function fileDropLines(song: Song, files: Imported[], tracks: string[], p: number, s: Snap): string[] {
  const t = timingOf(song);
  const out = files.map((f) => f.line);
  const taken = new Set(song.tracks.map((x) => x.name));
  files.forEach((f, k) => {
    let track = tracks[k];
    if (track == null) {
      const base = cleanName(f.name) || "track";
      track = base;
      for (let n = 2; taken.has(track); n++) track = `${base}_${n}`;
      taken.add(track);
      out.push(`track add ${track}`);
    }
    const clip: Clip = {
      track, bars: [1, 1], sample: f.name, beat: 1, beats: null, notes: null, start: 0, loop: false, reverse: false, gain_db: 0, fade_in_ms: 2, fade_out_ms: 2,
    };
    out.push(addLine(clip, track, p, t, dropLen(song, f.seconds, p, s)));
  });
  return out;
}

const MIDI_EXT = ["mid", "midi"];
const AUDIO_EXT = ["wav", "flac", "aif", "aiff", "mp3", "ogg"];
/// What a drop of files from Explorer is: all audio, one MIDI file, or something else (a project).
export function dropKind(paths: string[]): "audio" | "midi" | "other" {
  const ext = (p: string) => (p.split(/[\\/]/).pop() || "").split(".").pop()!.toLowerCase();
  if (paths.length && paths.every((p) => AUDIO_EXT.includes(ext(p)))) return "audio";
  if (paths.length === 1 && MIDI_EXT.includes(ext(paths[0]))) return "midi";
  return "other";
}

// ------------------------------------------------------------------ tracks and sections
/// A typed name as the song takes names (letters, digits, `_` and `-`): spaces become `_`. Null
/// when something else is left.
export function cleanName(typed: string): string | null {
  const n = typed.trim().replace(/\s+/g, "_");
  return /^[A-Za-z0-9_-]+$/.test(n) ? n : null;
}

/// A track name not taken yet: `track_2`, `track_3` ...
export function freeName(song: Song, base = "track"): string {
  const taken = new Set(song.tracks.map((t) => t.name));
  if (!taken.has(base)) return base;
  for (let n = 2; ; n++) if (!taken.has(`${base}_${n}`)) return `${base}_${n}`;
}

/// Move a section to start at bar `a`, keeping its length; or set its bars.
export const sectionLine = (name: string, a: number, b: number) => `section ${quote(name)} ${a}-${b}`;
export function renameSectionLines(s: Section, to: string): string[] {
  const line = sectionLine(to, s.bars[0], s.bars[1]);
  return [`section remove ${quote(s.name)}`, s.key ? `${line} key=${quote(s.key)}` : line];
}

/// Where a new section goes when you add one at bar `at`: up to 8 bars, not into the next section.
export function newSectionBars(song: Song, at: number): [number, number] | null {
  const secs = song.song.sections;
  if (secs.some((s) => at >= s.bars[0] && at <= s.bars[1])) return null;
  const next = Math.min(song.song.bars + 1, ...secs.filter((s) => s.bars[0] > at).map((s) => s.bars[0]));
  return [at, Math.min(at + 7, next - 1)];
}
/// A section name not taken yet.
export function freeSection(song: Song): string {
  const taken = new Set(song.song.sections.map((s) => s.name));
  for (let n = 1; ; n++) if (!taken.has(`part${n}`)) return `part${n}`;
}

// ------------------------------------------------------------------ note previews
const NOTE_TOKEN = /^(~?)(n|[b#]*)(\d+)(['’,]*)(?:v\d+)?(?:p[+-]?\d+)?(?:c[+-]?\d+)?(?:r\d+)?m?$/;
/// The bars of one voice of note text: each a list of tokens. Null when a bar is empty or has a
/// step count the text does not allow: one that divides the bar it lands on (`meter`), or one of
/// the old NOTE_STEPS, which a song saved before bars followed the signature can have.
function voiceBars(voice: string, meter: Meter): string[][] | null {
  const bars = voice.split("|");
  if (bars.length && !bars[bars.length - 1].trim()) bars.pop();
  const out: string[][] = [];
  for (const b of bars) {
    const tk = b.trim().split(/\s+/).filter(Boolean);
    const L = meterLen(meter, out.length);
    if (!tk.length || (L % tk.length !== 0 && !NOTE_STEPS.includes(tk.length))) return null;
    out.push(tk);
  }
  return out;
}

/// Note text -> notes as (step from the clip start, steps it lasts, pitch), where a step is 1/12
/// beat (48 steps a 4/4 bar; a place can be a fraction when a bar has more than 48 tokens), pitch
/// in scale steps (7 an octave). Each bar of the text spans the bar it lands on (`meter`; a
/// pattern's notes are 4/4). Reads every form `roll.rs` does: voices (`;`) that play together, any
/// token count a bar can have, `.` to hold a note and `-` to end it, and the marks after a pitch
/// (velocity, pan, fine pitch, release, mute, slide). Text that does not read gives none.
export function noteShapes(text: string, meter: Meter = COMMON): { at: number; len: number; pitch: number }[] {
  const out: { at: number; len: number; pitch: number }[] = [];
  for (const voice of text.split(";")) {
    const bars = voiceBars(voice, meter);
    if (!bars) return [];
    let cur: { at: number; len: number; pitch: number } | null = null;
    let b0 = 0;
    bars.forEach((tk, bi) => {
      const L = meterLen(meter, bi), n = tk.length, start = b0;
      // ticks (192 a 4/4 bar) -> steps; a step that doesn't fall on a tick starts on the nearest
      const place = (s: number) => (start + (L % n === 0 ? (s * L) / n : Math.floor((2 * s * L + n) / (2 * n)))) / 4;
      b0 += L;
      tk.forEach((t, si) => {
        const at = place(si), end = place(si + 1);
        if (t === ".") {
          if (cur) cur.len = end - cur.at;
          return;
        }
        const m = t === "-" ? null : t.match(NOTE_TOKEN);
        if (!m || Number(m[3]) < 1) {
          cur = null;
          return;
        }
        const acc = m[2];
        const alter = acc === "n" ? 0 : [...acc].reduce((a, ch) => a + (ch === "#" ? 0.5 : -0.5), 0);
        const oct = [...m[4]].reduce((a, ch) => a + (ch === "," ? -1 : 1), 0);
        cur = { at, len: end - at, pitch: Number(m[3]) - 1 + oct * 7 + alter };
        out.push(cur);
      });
    });
  }
  return out;
}
/// The bars of the note text. Every voice has the same bars.
export const noteBars = (text: string) => text.split(";")[0].split("|").filter((b, i, a) => i < a.length - 1 || b.trim()).length;
/// The note text's length in steps (48 a 4/4 bar), on the bars it lands on.
export const noteSteps = (text: string, meter: Meter = COMMON) => meterStart(meter, noteBars(text)) / 4;

/// Where a place of the text's first pass (steps from the clip start) lies in pass `rep` of a text
/// of `bars` bars: on the bars that pass lands on, at the same share of its bar (`roll.rs`
/// `Text::played`). The end of the first pass is the end of pass `rep`.
export function placeInPass(meter: Meter, bars: number, rep: number, at: number): number {
  if (!meter.marks.length) return rep * bars * 48 + at;
  const [k, inBar] = meterBarAt(meter, at * 4);
  if (k >= bars) return meterStart(meter, (rep + 1) * bars) / 4;
  const L0 = meterLen(meter, k), L1 = meterLen(meter, rep * bars + k);
  return (meterStart(meter, rep * bars + k) + (L0 === L1 ? inBar : (inBar * L1) / L0)) / 4;
}

// ------------------------------------------------------------------ groups
/// The tracks a Group gesture puts in the new group: the plain tracks and groups of `names` in
/// song order, leaving out returns and any whose group (or a group above it) is in `names` too.
export function groupMembers(song: Song, names: string[]): string[] {
  const want = new Set(names);
  const by = new Map(song.tracks.map((t) => [t.name, t]));
  const above = (n: string): boolean => {
    const seen = new Set<string>();
    for (let g = by.get(n)?.group; g && !seen.has(g); g = by.get(g)?.group) {
      if (want.has(g)) return true;
      seen.add(g);
    }
    return false;
  };
  return song.tracks.filter((t) => want.has(t.name) && t.kind !== "return" && !above(t.name)).map((t) => t.name);
}

/// The lines that make a group of `names` (`groupMembers`), named `name` (a free "group" name by
/// default). The new group feeds the group they all shared, else the master. One batch, so one
/// undo step. No lines when there is nothing to group.
export function groupLines(song: Song, names: string[], name = freeName(song, "group")): string[] {
  const kids = groupMembers(song, names);
  if (!kids.length) return [];
  const lines = [`group ${quote(name)} ${kids.map(quote).join(" ")}`];
  const parents = new Set(kids.map((k) => song.tracks.find((t) => t.name === k)!.group || ""));
  const [p] = [...parents];
  if (parents.size === 1 && p) lines.push(`track set ${quote(name)} group=${quote(p)}`);
  return lines;
}

/// The groups a track can move into from the menu: every group but the one it is in, itself and
/// the groups under it. Empty for a return.
export function groupTargets(song: Song, name: string): string[] {
  const t = song.tracks.find((x) => x.name === name);
  if (!t || t.kind === "return") return [];
  const under = (g: string): boolean => {
    const seen = new Set<string>();
    for (let n: string | undefined = g; n && !seen.has(n); n = song.tracks.find((x) => x.name === n)?.group) {
      if (n === name) return true;
      seen.add(n);
    }
    return false;
  };
  return song.tracks.filter((g) => g.kind === "group" && g.name !== t.group && !under(g.name)).map((g) => g.name);
}

/// The line that moves a track into a group (`""`: out of its group, to the master). One line, so
/// one undo step.
export const moveToGroupLine = (name: string, group: string) => `track set ${quote(name)} group=${group ? quote(group) : "none"}`;

/// The line that takes a group's tracks out to where it fed and removes it.
export const ungroupLine = (group: string) => `ungroup ${quote(group)}`;

// ------------------------------------------------------------------ takes
/// One take of a loop recording: its number and the places it plays (beats from the song start,
/// its unmuted clips joined where they touch; none: it is muted).
export type TakeInfo = { take: number; plays: [number, number][] };
/// The takes of one pass of a loop recording on a track.
export type TakeGroup = { track: string; group: string; takes: TakeInfo[] };

/// The take groups on a track, in the order their first clip appears, each with its takes.
export function takeGroups(song: Song, track: string): TakeGroup[] {
  const t = timingOf(song);
  const out: TakeGroup[] = [];
  for (const c of song.clips) {
    if (c.track !== track || !c.take_group || !c.take) continue;
    let g = out.find((x) => x.group === c.take_group);
    if (!g) out.push((g = { track, group: c.take_group, takes: [] }));
    let k = g.takes.find((x) => x.take === c.take);
    if (!k) g.takes.push((k = { take: c.take, plays: [] }));
    if (c.mute) continue;
    const a = clipStart(c, t);
    const b = clipEnd(c, t);
    k.plays.push([a, b]);
  }
  for (const g of out) {
    g.takes.sort((x, y) => x.take - y.take);
    for (const k of g.takes) {
      k.plays.sort((x, y) => x[0] - y[0]);
      const joined: [number, number][] = [];
      for (const [a, b] of k.plays) {
        const l = joined[joined.length - 1];
        if (l && a <= l[1] + 1e-6) l[1] = Math.max(l[1], b);
        else joined.push([a, b]);
      }
      k.plays = joined;
    }
  }
  return out;
}

/// The places a whole group covers: from its earliest clip start to its latest clip end.
export function takeRange(song: Song, g: TakeGroup): [number, number] {
  const t = timingOf(song);
  const cs = song.clips.filter((c) => c.track === g.track && c.take_group === g.group);
  return [Math.min(...cs.map((c) => clipStart(c, t))), Math.max(...cs.map((c) => clipEnd(c, t)))];
}

/// Whether a take is the only one that plays, across the whole range of its group.
export function takeIsPicked(song: Song, g: TakeGroup, take: number): boolean {
  const [a, b] = takeRange(song, g);
  const k = g.takes.find((x) => x.take === take);
  const others = g.takes.some((x) => x.take !== take && x.plays.length);
  return !!k && !others && k.plays.length === 1 && k.plays[0][0] <= a + 1e-6 && k.plays[0][1] >= b - 1e-6;
}

/// `clip take ...`: this take plays the whole range of its group and the others mute. One command,
/// so one undo step.
export const takeLine = (g: TakeGroup, take: number) => `clip take ${quote(g.track)} ${quote(g.group)} ${take}`;

/// A comp: this take plays from place `a` to place `b` (beats) and the others mute there. The
/// command splits the takes at both places and only changes mutes after that.
export function compLine(g: TakeGroup, take: number, a: number, b: number, t: Timing = PLAIN): string {
  return `${takeLine(g, take)} ${pointText(a, t)} to ${pointText(b, t)}`;
}
