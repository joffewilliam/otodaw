// Recording knob moves into automation lanes: what needs no page (docs/editor.md, "Recording knob
// moves"). The recorder itself is in the Rust core (core/src/autorec.rs); the window tells it
// which lane a control writes and how finely.

/** A lane as `automate` names it: volume, pan, an effect parameter (fx = its place) or a plugin
 *  parameter id (fx = its place, or "instrument"). */
export interface RecLane {
  track: string;
  param: string;
  fx: string | null;
}

/** The fader's sweep in dB, for the thinning tolerance (core/src/midi.rs VOLUME_RANGE). */
export const VOLUME_SWEEP: [number, number] = [-60, 6];

/** Recorded points closer than this to the line through the kept ones are left out: half a
 *  percent of the control's range. */
export function tolFor(lo: number, hi: number): number {
  return Math.abs(hi - lo) * 0.005;
}

export function volumeLane(track: string): RecLane {
  return { track, param: "volume", fx: null };
}

export function panLane(track: string): RecLane {
  return { track, param: "pan", fx: null };
}

/** An effect parameter of effect `place` (1-based), or a plugin parameter by id. */
export function fxLane(track: string, param: string | number, place: number | "instrument"): RecLane {
  return { track, param: String(param), fx: String(place) };
}
