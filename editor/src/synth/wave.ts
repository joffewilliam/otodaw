// One cycle of what a synth oscillator setting sounds like, for the synth window's wave screens
// and the mixer's instrument slot. `oscPoints` has no page in it (tests/synth.test.ts runs it in
// Node); `loadTables` reads the wavetables from the engine once.
import { invoke } from "@tauri-apps/api/core";

/** The synth's wavetables (`synth_tables`), in the order of the table choices: up to 16 frames
 * of 96 samples each, every sample in -1..1. */
export type Tables = { name: string; frames: number[][] }[];

/** A classic shape at phase q (0..1), as the engine plays it (editor/instruments/src/synth/mod.rs,
 * `classic`): 0 sine, 1 triangle, 2 saw, 3 square with pulse width `pw`. The square is shown
 * without the offset the engine takes off it, which is not heard, so it stays in -1..1. */
export function classicAt(shape: number, pw: number, q: number): number {
  switch (Math.round(shape)) {
    case 0:
      return Math.sin(2 * Math.PI * q);
    case 1:
      return q < 0.5 ? 4 * q - 1 : 3 - 4 * q;
    case 2:
      return 2 * q - 1;
    default:
      return q < pw ? 1 : -1;
  }
}

/** One frame of a table at phase q (0..1), read with straight lines between its samples. */
function frameAt(frame: number[], q: number): number {
  const n = frame.length;
  if (!n) return 0;
  const x = q * n;
  const i = Math.floor(x) % n;
  const t = x - Math.floor(x);
  return frame[i] + (frame[(i + 1) % n] - frame[i]) * t;
}

/** A table at position `pos` (0..1) and phase q: the two frames around the position mixed, as
 * the engine reads its frames (`Wavetable::read`). */
export function tableAt(frames: number[][], pos: number, q: number): number {
  if (!frames.length) return 0;
  const fp = Math.min(1, Math.max(0, pos)) * (frames.length - 1);
  const f0 = Math.min(frames.length - 1, Math.floor(fp));
  const f1 = Math.min(frames.length - 1, f0 + 1);
  const t = fp - f0;
  const a = frameAt(frames[f0], q);
  return t > 0 ? a + (frameAt(frames[f1], q) - a) * t : a;
}

/**
 * `n` values in -1..1 of one cycle of an oscillator setting: `mode` 0 classic or 1 wavetable,
 * `shape` (0 sine, 1 triangle, 2 saw, 3 square), `table` (an index into `tables`), the table
 * position `pos` (0..1) and the pulse width `pw` (0.02..0.98), as the parameters hold them. A
 * table that isn't loaded gives silence.
 */
export function oscPoints(mode: number, shape: number, table: number, pos: number, pw: number, tables: Tables, n: number): number[] {
  const out: number[] = [];
  const t = Math.round(mode) === 1 ? tables[Math.round(table)] : null;
  const w = Math.min(0.98, Math.max(0.02, pw));
  for (let i = 0; i < n; i++) {
    const q = i / n;
    const v = Math.round(mode) === 1 ? (t ? tableAt(t.frames, pos, q) : 0) : classicAt(shape, w, q);
    out.push(Math.max(-1, Math.min(1, v)));
  }
  return out;
}

let cached: Promise<Tables> | null = null;

/** The synth's wavetables, read from the engine once. An empty list when it can't give them (the
 * next call asks again). */
export function loadTables(): Promise<Tables> {
  if (!cached) {
    cached = invoke<Tables>("synth_tables").then(
      (t) => (Array.isArray(t) ? t : []),
      () => {
        cached = null;
        return [];
      },
    );
  }
  return cached;
}
