// A clip's warp map on the page (a copy of editor/model/src/warp.rs, docs/model.md "Clip warp"):
// seconds of the sample against beats, beat 0 at the sample's first frame. No drawing and no DOM,
// so the tests run in node (tests/warp.test.ts).

export type WarpClip = { start: number; warp?: boolean; warp_bpm?: number; warp_markers?: [number, number][] };

/// How far a stretch of the map can run from the clip's tempo, as a speed (WARP_SPEED_RANGE).
export const SPEED_MAX = 16;

export const isWarped = (c: WarpClip) => !!c.warp && (c.warp_bpm ?? 0) > 0;

function points(c: WarpClip): [number, number][] {
  return [[0, 0], ...(c.warp_markers ?? [])];
}

/// Seconds of the sample at `beat`.
export function sampleAt(c: WarpClip, beat: number): number {
  const p = points(c), per = 60 / (c.warp_bpm || 120);
  let k = 0;
  while (k < p.length && p[k][1] <= beat) k++;
  if (k === 0) return beat * per;
  const a = p[k - 1], b = p[k];
  return b ? a[0] + ((b[0] - a[0]) * (beat - a[1])) / (b[1] - a[1]) : a[0] + (beat - a[1]) * per;
}

/// The beat of `sample` seconds of the sample.
export function beatAt(c: WarpClip, sample: number): number {
  const p = points(c), per = 60 / (c.warp_bpm || 120);
  let k = 0;
  while (k < p.length && p[k][0] <= sample) k++;
  if (k === 0) return sample / per;
  const a = p[k - 1], b = p[k];
  return b ? a[1] + ((b[1] - a[1]) * (sample - a[0])) / (b[0] - a[0]) : a[1] + (sample - a[0]) / per;
}

/// The beat of the map at the clip's start.
export const firstBeat = (c: WarpClip) => beatAt(c, c.start);

/// The `start` a clip gets when its left edge moves `beats` later along its map.
export const startAfter = (c: WarpClip, beats: number) => Math.max(0, sampleAt(c, firstBeat(c) + beats));

/// The beats marker k can sit on: its neighbours and the longest stretch from the clip's tempo
/// set the range, a little inside so the song file's check passes.
export function markerRange(c: WarpClip, k: number): [number, number] {
  const p = points(c), m = k + 1, rate = (c.warp_bpm || 120) / 60, eps = 1e-3;
  const [lo0, hi0] = [
    p[m - 1][1] + ((p[m][0] - p[m - 1][0]) * rate) / SPEED_MAX,
    p[m - 1][1] + (p[m][0] - p[m - 1][0]) * rate * SPEED_MAX,
  ];
  let [lo, hi] = [lo0, hi0];
  const n = p[m + 1];
  if (n) {
    lo = Math.max(lo, n[1] - (n[0] - p[m][0]) * rate * SPEED_MAX);
    hi = Math.min(hi, n[1] - ((n[0] - p[m][0]) * rate) / SPEED_MAX);
  }
  return [lo + eps, hi - eps];
}

/// The clip with marker k moved to `beat`, kept in its range.
export function withMarker(c: WarpClip, k: number, beat: number): [number, number][] {
  const [lo, hi] = markerRange(c, k);
  return (c.warp_markers ?? []).map((m, j) => (j === k ? [m[0], Math.min(hi, Math.max(lo, beat))] : m));
}

/// The markers that fall inside a clip of `len` beats: [marker index, beats from the clip start].
export function shownMarkers(c: WarpClip, len: number): [number, number][] {
  const first = firstBeat(c);
  return (c.warp_markers ?? []).map((m, k): [number, number] => [k, m[1] - first]).filter(([, d]) => d > 0 && d < len);
}

/// The clip's marker at `d` beats from its start, as `[sample seconds, beat]`.
export function markerAt(c: WarpClip, d: number): [number, number] {
  const beat = firstBeat(c) + d;
  return [sampleAt(c, beat), beat];
}

const n6 = (v: number) => String(Math.round(v * 1e6) / 1e6);

/// The text of a clip's markers for `warp_markers=`.
export const markersText = (m: [number, number][]) => m.map(([s, b]) => `${n6(s)}:${n6(b)}`).join(",");

/// `clip warp` arguments for marker k moved to `beat`.
export const moveArgs = (k: number, beat: number) => `move ${k + 1} ${n6(beat)}`;
/// `clip warp` arguments for a new marker pinning `sample` to `beat`.
export const addArgs = (sample: number, beat: number) => `add ${n6(sample)}s ${n6(beat)}`;

/// A clip's transpose as it shows: "+3.25", "-12", "0".
export function pitchText(v: number): string {
  if (!v) return "0";
  return `${v > 0 ? "+" : ""}${Math.round(v * 100) / 100}`;
}

/// A typed pitch: semitones, a number from -24 to 24. Null when it doesn't read.
export function pitchOf(typed: string): number | null {
  const v = Number(typed.trim().replace(/st$/i, ""));
  if (!typed.trim() || !Number.isFinite(v) || Math.abs(v) > 24) return null;
  return Math.round(v * 100) / 100;
}
