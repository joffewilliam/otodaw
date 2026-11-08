// The sample editor's maths and command lines (src/sample_editor.ts draws and listens). No DOM and
// no imports from the page, so `npm test` runs it in plain Node (tests/sample_editor.test.ts).
// Every operation is one `sample <name> + <edit>` line, so the edits stay non-destructive and one
// undo step; Apply is `apply` and a `clip set` in the same batch.

/** The part of the sample in view: `start` frame and `len` frames. */
export type View = { start: number; len: number };
/** A selection in frames, `a` before `b`. */
export type Sel = { a: number; b: number };

/** The fewest frames the view shows. */
export const MIN_VIEW = 32;

/** The view that shows the whole sample. */
export const whole = (frames: number): View => ({ start: 0, len: Math.max(1, frames) });

/** `v` kept inside a sample of `frames` frames, no shorter than MIN_VIEW (or the sample). */
export function clampView(v: View, frames: number): View {
  const len = Math.min(Math.max(1, frames), Math.max(Math.min(MIN_VIEW, frames), v.len));
  return { start: Math.max(0, Math.min(frames - len, v.start)), len };
}

/** The frame under pixel `x` of a view drawn `width` pixels wide (not rounded). */
export const frameAt = (v: View, width: number, x: number) => v.start + (x / Math.max(1, width)) * v.len;

/** The pixel of a frame. */
export const xAt = (v: View, width: number, frame: number) => ((frame - v.start) / v.len) * width;

/** Zoom by `factor` (above 1 zooms in) keeping the frame under pixel `x` where it is. */
export function zoomAt(v: View, frames: number, width: number, x: number, factor: number): View {
  const f = frameAt(v, width, x);
  const len = v.len / factor;
  const c = clampView({ start: f - (x / Math.max(1, width)) * len, len }, frames);
  return { start: Math.round(c.start), len: Math.round(c.len) };
}

/** Move the view by `px` pixels (positive: later). */
export function panBy(v: View, frames: number, width: number, px: number): View {
  return clampView({ start: Math.round(v.start + (px / Math.max(1, width)) * v.len), len: v.len }, frames);
}

/** The view that shows `s` with a little room, or the whole sample for no selection. */
export function viewOf(s: Sel | null, frames: number): View {
  if (!s) return whole(frames);
  const pad = Math.round((s.b - s.a) * 0.05);
  return clampView({ start: s.a - pad, len: s.b - s.a + 2 * pad }, frames);
}

/** A selection from two frames (a drag, either way), rounded and kept inside the sample.
 *  Null when it is empty. */
export function select(from: number, to: number, frames: number): Sel | null {
  const a = Math.max(0, Math.min(frames, Math.round(Math.min(from, to))));
  const b = Math.max(0, Math.min(frames, Math.round(Math.max(from, to))));
  return b > a ? { a, b } : null;
}

/** The selection with one edge moved to frame `f` (the other stays; the edges may cross). */
export function moveEdge(s: Sel, edge: "a" | "b", f: number, frames: number): Sel | null {
  return edge === "a" ? select(f, s.b, frames) : select(s.a, f, frames);
}

/** The selection after the sample was trimmed or changed to `frames` frames: kept when it still fits. */
export function keepSel(s: Sel | null, frames: number): Sel | null {
  return s && s.a < frames ? select(s.a, Math.min(s.b, frames), frames) : null;
}

/** Which edge of `s` is within `px` pixels of pixel `x`, else null. */
export function edgeAt(s: Sel, v: View, width: number, x: number, px = 5): "a" | "b" | null {
  const da = Math.abs(xAt(v, width, s.a) - x), db = Math.abs(xAt(v, width, s.b) - x);
  if (Math.min(da, db) > px) return null;
  return da <= db ? "a" : "b";
}

/** A time in seconds as an edit writes it: a frame count over the rate, to the frame. */
export function secText(frame: number, sr: number): string {
  const t = (frame / sr).toFixed(7).replace(/0+$/, "").replace(/\.$/, "");
  return `${t === "" ? "0" : t}s`;
}

/** `1.250 s` for the info line. */
export function shown(frame: number, sr: number): string {
  return `${(frame / sr).toFixed(3)} s`;
}

export type Op = "trim" | "fadein" | "fadeout" | "reverse" | "normalize" | "gain" | "silence" | "tune";

/** The range an operation works on, as the two times of its edit: the selection, else the whole
 *  sample (0 to end). */
function span(s: Sel | null, sr: number): [string, string] {
  return s ? [secText(s.a, sr), secText(s.b, sr)] : ["0", "end"];
}

/** Whether `op` can run now: Trim and Silence need a selection. */
export function can(op: Op, s: Sel | null): boolean {
  return (op !== "trim" && op !== "silence") || !!s;
}

/** The edit text for `op` (what follows `sample <name> +`), or null when it can't run.
 *  `value`: the gain in dB, or the note for Tune. */
export function editOf(op: Op, s: Sel | null, sr: number, value?: number | string): string | null {
  if (!can(op, s)) return null;
  const [a, b] = span(s, sr);
  switch (op) {
    case "trim":
      return `trim ${a} ${b}`;
    case "silence":
      return `silence ${a} ${b}`;
    case "fadein":
      return `part ${a} ${b} fade in`;
    case "fadeout":
      return `part ${a} ${b} fade out`;
    case "reverse":
      return s ? `part ${a} ${b} reverse` : "reverse";
    case "normalize":
      return s ? `part ${a} ${b} normalize` : "normalize";
    case "gain": {
      const g = typeof value === "number" ? value : Number(value);
      if (!Number.isFinite(g) || g < -96 || g > 24 || g === 0) return null;
      const t = `${Math.round(g * 100) / 100}`;
      return s ? `part ${a} ${b} gain ${t}` : `gain ${t}`;
    }
    case "tune":
      return typeof value === "string" && /^[A-G][#b]?-?\d$/.test(value) ? `tune ${value}` : null;
  }
}

/** The `sample` line that adds edit `e` to song sample `name`. */
export const sampleLine = (name: string, e: string) => `sample ${name} + ${e}`;

/** The note names Tune offers: C0 to B5. */
export const NOTES: string[] = (() => {
  const n = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
  const out: string[] = [];
  for (let o = 0; o <= 5; o++) for (const k of n) out.push(`${k}${o}`);
  return out;
})();

/** The sample name `base` gives a song that has `taken` (a name that is free). */
export function freeName(taken: Iterable<string>, base: string): string {
  const t = new Set(taken);
  if (!t.has(base)) return base;
  for (let n = 2; ; n++) if (!t.has(`${base}_${n}`)) return `${base}_${n}`;
}

/** The lines of Apply: `apply <name> <new>` writes the edits to a new file and sample, then the
 *  clip (`pointAt`, a `clip set` line built for the new sample name) plays it. */
export function applyLines(name: string, taken: Iterable<string>, pointAt: (sample: string) => string): { lines: string[]; sample: string } {
  const sample = freeName(taken, `${name}_applied`);
  return { lines: [`apply ${name} ${sample}`, pointAt(sample)], sample };
}
