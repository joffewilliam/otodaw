// The slice editor's math (docs/editor.md, "Slice editor"): where a slice start is drawn, which
// line or slice a click is on, how far a dragged line may go, and the `slice` command lines. No
// drawing and no Tauri here, so the tests run in node (tests/slices.test.ts).
import { word } from "./instrument_model.ts";

/** The shortest slice, in seconds (the `slice` command refuses closer starts). */
export const MIN_GAP_S = 0.001;
/** Pixels from a line that still grab it. */
export const GRAB_PX = 4;
/** Two presses this close in time (ms) and place (px) are a double-click: the second one only
 *  adds a line, it doesn't play the slice again. */
export const DOUBLE_CLICK_MS = 500;
export const DOUBLE_CLICK_PX = 4;

/** Whether a press at (`t` ms, `x` px) is the second press of a double-click after `prev`. */
export function isRepeatPress(prev: { t: number; x: number } | null, t: number, x: number): boolean {
  return prev !== null && t - prev.t <= DOUBLE_CLICK_MS && t >= prev.t && Math.abs(x - prev.x) <= DOUBLE_CLICK_PX;
}

/** Slice starts in frames from the peak cache's slices: 0 first, then each slice's start. */
export function startsOf(slices: [number, number][]): number[] {
  const s = slices.map((x) => x[0]);
  if (s[0] !== 0) s.unshift(0);
  return s;
}

export const frameToX = (f: number, frames: number, width: number) => (frames > 0 ? (f / frames) * width : 0);

export function xToFrame(x: number, frames: number, width: number): number {
  if (width <= 0) return 0;
  return Math.round(Math.max(0, Math.min(1, x / width)) * frames);
}

/** The start line within GRAB_PX of `x` (the nearest), or -1. Slice 0's line at 0 can't be grabbed. */
export function lineAt(starts: number[], frames: number, width: number, x: number): number {
  let best = -1, bestD = GRAB_PX + 1e-9;
  for (let i = 1; i < starts.length; i++) {
    const d = Math.abs(frameToX(starts[i], frames, width) - x);
    if (d <= bestD) {
      best = i;
      bestD = d;
    }
  }
  return best;
}

/** The slice under `x`. */
export function sliceAt(starts: number[], frames: number, width: number, x: number): number {
  const f = xToFrame(x, frames, width);
  let i = 0;
  while (i + 1 < starts.length && starts[i + 1] <= f) i++;
  return i;
}

/** Where line `i` may go: between its neighbours, `gap` frames from each, and inside the sample. */
export function clampMove(starts: number[], i: number, f: number, frames: number, gap: number): number {
  const lo = starts[i - 1] + gap;
  const hi = (i + 1 < starts.length ? starts[i + 1] : frames) - gap;
  return Math.max(lo, Math.min(hi, f));
}

/** True when a new start at `f` is inside the sample and at least `gap` frames from every start. */
export function canAdd(starts: number[], f: number, frames: number, gap: number): boolean {
  return f > 0 && f < frames && starts.every((s) => Math.abs(s - f) >= gap);
}

/** A frame as seconds for a command: up to 6 decimals (as the model stores it), no trailing zeros. */
export function secText(f: number, sr: number): string {
  const t = (f / sr).toFixed(6).replace(/0+$/, "").replace(/\.$/, "");
  return t === "" || t === "-0" ? "0" : t;
}

export function addLine(sample: string, f: number, sr: number): string {
  return `slice ${word(sample)} add ${secText(f, sr)}s`;
}

export function moveLine(sample: string, i: number, f: number, sr: number): string {
  return `slice ${word(sample)} move ${i} ${secText(f, sr)}s`;
}

export function removeLine(sample: string, i: number): string {
  return `slice ${word(sample)} remove ${i}`;
}

export function autoLine(sample: string, how: "onsets" | number): string {
  return how === "onsets" ? `slice ${word(sample)} onsets` : `slice ${word(sample)} equal ${how}`;
}

/** A slice's own settings as the song file keeps them (`slices` on the sample); a missing key is the default. */
export type SliceSetting = { slice: number; pitch?: number; gain_db?: number; reverse?: boolean };
export type SliceValues = { pitch: number; gain: number; reverse: boolean };
export const PITCH_RANGE: [number, number] = [-24, 24];
export const GAIN_RANGE: [number, number] = [-60, 12];

/** The values slice `i` plays with: its entry in the song, else the defaults. */
export function valuesOf(list: SliceSetting[] | undefined, i: number): SliceValues {
  const e = list?.find((x) => x.slice === i);
  return { pitch: e?.pitch ?? 0, gain: e?.gain_db ?? 0, reverse: e?.reverse ?? false };
}

/** A typed number inside `[lo, hi]`, or null (empty, not a number, outside). */
export function fieldValue(text: string, [lo, hi]: [number, number]): number | null {
  const t = text.trim();
  if (t === "") return null;
  const v = Number(t);
  return Number.isFinite(v) && v >= lo && v <= hi ? v : null;
}

const numText = (v: number) => String(Math.round(v * 1e6) / 1e6);

/** `slice <sample> set <n> pitch= gain= reverse|forward`: all three, so the slice plays exactly these. */
export function setLine(sample: string, i: number, v: SliceValues): string {
  return `slice ${word(sample)} set ${i} pitch=${numText(v.pitch)} gain=${numText(v.gain)} ${v.reverse ? "reverse" : "forward"}`;
}
