// The clip menu on an audio clip's top-left icon (docs/editor.md, "Clip menu"): which items it
// has and the command lines each one sends. A whole item is one batch, so one undo step. No DOM,
// so `npm test` runs it in plain Node (tests/clip_menu.test.ts). Right-click on a clip still
// deletes it, as in FL Studio; the menu has Delete too.
import { clipEnd, clipStart, consolidateLine, duplicateLines, isPattern, patternTrim, pointText, quote, removeLines, setLine, splitLine, timingOf, type Snap, type Song } from "./model.ts";

export type ClipAction =
  | "editor" | "rename" | "colour" | "reverse" | "loop" | "normalize" | "split" | "duplicate" | "unique" | "consolidate" | "delete";

export type ClipItem = { id: ClipAction; label: string; off?: boolean; on?: boolean };

/** The longest clip name the song file takes. */
export const NAME_MAX = 64;

/** The sample a clip plays without its slice: `bass.3` -> `bass`. */
export const baseOf = (sample: string) => sample.split(".")[0];

/** The slice part of a clip's sample (`.3`), kept when the clip is pointed at a copy. */
export const sliceOf = (sample: string) => (sample.includes(".") ? sample.slice(sample.indexOf(".")) : "");

/** A name as the song file keeps it: one line, at most NAME_MAX characters. */
export function cleanName(typed: string): string {
  // eslint-disable-next-line no-control-regex
  return typed.replace(/[\u0000-\u001f\u007f-\u009f]/g, " ").trim().slice(0, NAME_MAX).trim();
}

/** How many places in the song play the sample `base` (or a slice of it): clips, pattern rows,
 *  instruments. Its own entry in `samples` doesn't count. */
export function usesOf(song: Song, base: string): number {
  let n = 0;
  const walk = (v: unknown) => {
    if (typeof v === "string") {
      if (v === base || (v.startsWith(`${base}.`) && /^\d+$/.test(v.slice(base.length + 1)))) n++;
    } else if (Array.isArray(v)) v.forEach(walk);
    else if (v && typeof v === "object") Object.values(v).forEach(walk);
  };
  const { samples: _ignore, ...rest } = song as unknown as Record<string, unknown>;
  void _ignore;
  walk(rest);
  return n;
}

/** A sample name the song doesn't have: `base`, else `base_2`, `base_3` ... */
export function freeSample(song: Song, base: string): string {
  const have = new Set(Object.keys(song.samples && !Array.isArray(song.samples) ? song.samples : {}));
  if (!have.has(base)) return base;
  for (let n = 2; ; n++) if (!have.has(`${base}_${n}`)) return `${base}_${n}`;
}

/** Where Split cuts clip i: the playhead when it is inside the clip, else the middle of the clip
 *  (on a quarter beat). Null when the clip is too short to cut. */
export function splitPoint(song: Song, i: number, playhead: number): number | null {
  const c = song.clips[i], t = timingOf(song);
  const a = clipStart(c, t), b = clipEnd(c, t);
  if (playhead > a + 1e-6 && playhead < b - 1e-6) return playhead;
  const mid = Math.round(((a + b) / 2) * 4) / 4;
  return mid > a + 1e-6 && mid < b - 1e-6 ? mid : null;
}

/** The items of clip i's menu. `playhead`: the play position in beats. */
export function clipMenuItems(song: Song, i: number, playhead: number): ClipItem[] {
  const c = song.clips[i];
  // a pattern clip has no sample: it loops, gets its own copy of the pattern, and is cut, copied or removed
  if (isPattern(c)) {
    return [
      { id: "loop", label: "Loop", on: !!c.loop },
      { id: "unique", label: "Make unique" },
      { id: "split", label: "Split", off: splitPoint(song, i, playhead) === null },
      { id: "duplicate", label: "Duplicate" },
      { id: "delete", label: "Delete" },
    ];
  }
  return [
    { id: "editor", label: "Sample editor" },
    { id: "rename", label: "Rename" },
    { id: "colour", label: "Colour" },
    { id: "reverse", label: "Reverse", on: c.reverse },
    { id: "loop", label: "Loop", on: c.loop },
    { id: "normalize", label: "Normalize" },
    { id: "split", label: "Split", off: splitPoint(song, i, playhead) === null },
    { id: "duplicate", label: "Duplicate" },
    { id: "unique", label: "Make unique" },
    { id: "consolidate", label: "Consolidate" },
    { id: "delete", label: "Delete" },
  ];
}

/** Rename: `clip set ... name=`. An empty name takes the name off. */
export function renameLines(song: Song, i: number, typed: string): string[] {
  const n = cleanName(typed);
  return [setLine(song, i, n ? `name=${quote(n)}` : "name=")];
}

/** Colour: `#rrggbb`, or "" for the track's colour. */
export function colourLines(song: Song, i: number, hex: string): string[] {
  return [setLine(song, i, `color=${hex}`)];
}

export const reverseLines = (song: Song, i: number): string[] => [setLine(song, i, song.clips[i].reverse ? "noreverse" : "reverse")];
/** Loop: `clip set ... loop|noloop`; on a pattern clip `pattern trim ... loop=on|off`. */
export const loopLines = (song: Song, i: number): string[] => {
  const c = song.clips[i];
  if (isPattern(c)) return [patternTrim(song, i, `loop=${c.loop ? "off" : "on"}`)];
  return [setLine(song, i, c.loop ? "noloop" : "loop")];
};

/** Make unique: a copy of the clip's sample (with its edits) under a new name, and the clip plays it. */
export function uniqueLines(song: Song, i: number, more = ""): string[] {
  const c = song.clips[i];
  // a pattern clip gets its own copy of the pattern
  if (isPattern(c)) return [`pattern unique ${quote(c.track)} ${pointText(clipStart(c, timingOf(song)), timingOf(song))} clip=${i}`];
  const base = baseOf(c.sample);
  const copy = freeSample(song, `${base}_copy`);
  return [`sample ${copy} ${base}${more ? ` ${more}` : ""}`, setLine(song, i, `sample=${copy}${sliceOf(c.sample)}`)];
}

/** Normalize: peak to -1 dB as a sample edit. A sample only this clip plays gets it in place; one
 *  others play too is copied first, so they keep their sound. */
export function normalizeLines(song: Song, i: number): string[] {
  const base = baseOf(song.clips[i].sample);
  if (usesOf(song, base) <= 1) return [`sample ${base} + normalize`];
  return uniqueLines(song, i, "normalize");
}

/** Split at the playhead (or the middle). */
export function splitLines(song: Song, i: number, playhead: number): string[] {
  const p = splitPoint(song, i, playhead);
  return p === null ? [] : [splitLine(song, i, p)];
}

export const duplicateClipLines = (song: Song, i: number, snap: Snap): string[] => duplicateLines(song, [i], snap);
export const consolidateClipLines = (i: number): string[] => [consolidateLine([i])];
export const deleteLines = (song: Song, i: number): string[] => removeLines(song, [i]);
