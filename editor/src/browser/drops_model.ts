// What a drop from the browser panel does, with no page in it (so node can test it): where on
// the timeline a drop lands, the command lines for a sample on a track and for an effect in a
// mixer insert chain. The wiring to the page is drops.ts.
import type { PluginPayload, SamplePayload } from "./model";

/** A command word as the command line needs it (the same rule as the mixer's word()). It is not
 * imported from there so that node can load this file without the bundler. */
function word(s: string): string {
  return /^[^\s"'\\]+$/.test(s) ? s : `"${s.replace(/(["\\])/g, "\\$1")}"`;
}

/** A song with no tempo yet plays at this tempo (song.py DEFAULT_BPM). */
const DEFAULT_BPM = 120;


/** Where a drop lands: a plain track (or, with `below`, a new track under the last one), a bar and
 * a beat in it (1 to 4, fractions when the timeline's snap is finer than a beat). */
export type Spot = { track: string; row: number; bar: number; beat: number; below: boolean };

/** A spot with the client position and height of the clip's start line, for the marker. The
 * timeline's `timelineSpotAt(clientX, clientY)` returns one, or null where nothing can drop. */
export type Placed = Spot & { x: number; y: number; h: number };

/** The song's samples by name, as the page reads them. */
export type SongSamples = Record<string, { from: string }>;

/** A name for a library sample in the song: the last part of its id, made safe, and numbered if
 * the song already has another sample by that name. */
export function sampleName(id: string, taken: Iterable<string>): string {
  const used = new Set(taken);
  const last = id.split(/[\\/]/).pop() ?? "";
  const base = last.replace(/[^A-Za-z0-9_-]/g, "_").replace(/^_+|_+$/g, "") || "sample";
  let name = base;
  for (let n = 2; used.has(name); n++) name = `${base}_${n}`;
  return name;
}

/** The lines for a sample dropped at `spot`: add it to the song (unless the song has it) and place
 * a clip of it. A loop is as many whole bars as it lasts at its own tempo, looped; a one-shot lasts
 * as many beats as it plays. A clip never runs past the end of the song. Under the last track, a
 * track named after the sample is added first. */
export function sampleDrop(
  p: SamplePayload,
  spot: Spot,
  song: { bars: number; bpm: number; samples: SongSamples; tracks: string[] },
): string[] {
  const lines: string[] = [];
  let name = Object.keys(song.samples).find((n) => song.samples[n].from === p.id);
  if (!name) {
    name = sampleName(p.id, Object.keys(song.samples));
    lines.push(`sample ${name} ${word(p.id)}`);
  }
  const tempo = song.bpm > 0 ? song.bpm : DEFAULT_BPM;
  let beats: number | null = null;
  if (p.length != null && p.length > 0) {
    if (p.kind === "loop") {
      const own = p.bpm != null && p.bpm > 0 ? p.bpm : tempo;
      beats = Math.max(1, Math.round((p.length * own) / 240)) * 4;
    } else {
      beats = Math.max(1, Math.ceil((p.length * tempo) / 60 - 1e-9));
    }
    beats = Math.round(Math.min(beats, (song.bars + 1 - spot.bar) * 4 - (spot.beat - 1)) * 10000) / 10000;
  }
  let track = spot.track;
  if (spot.below) {
    track = sampleName(name, song.tracks);
    lines.push(`track add ${track}`);
  }
  const where = spot.beat === 1 ? String(spot.bar) : `${spot.bar}:${spot.beat}`;
  const clip = ["clip", word(track), where, name];
  if (p.kind === "loop") clip.push("loop");
  if (beats != null) clip.push(`beats=${beats}`);
  lines.push(clip.join(" "));
  return lines;
}

/** Which gap in a chain a pointer at `y` is over: 0 above the first effect, `mids.length` below
 * the last. `mids` are the vertical middles of the effects' rows, top to bottom. */
export function gapAt(mids: number[], y: number): number {
  let g = 0;
  for (const m of mids) if (y > m) g++;
  return g;
}

/** The line for an effect dropped in gap `gap` of a chain of `length`. Only an effect goes in a
 * chain, and the song knows an effect by its name. */
export function pluginDrop(p: PluginPayload, track: string, gap: number, length: number): string | null {
  if (p.kind !== "effect") return null;
  const at = Math.min(length, Math.max(0, gap));
  return `fx ${word(track)} add ${word(p.name)}${at < length ? ` at=${at + 1}` : ""}`;
}

/** The message of a failed edit: the command's error line. */
export function errorLine(out: string[]): string {
  const e = out.map((l) => l.trim()).find((l) => l.startsWith("error:"));
  return e ? e.slice(6).trim() : out[out.length - 1] ?? "The change failed";
}
