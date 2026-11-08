// Chord inversions and riffs for the piano roll (docs/editor.md part 11). No DOM, so the tests run
// in plain Node (tests/chords.test.ts). The chord types are CHORD_TYPES in model.ts. view.ts puts
// this on screen and sends the lines.
//
// Inversions work on the selected notes that start together (a chord): up lifts the lowest note
// above the highest, down drops the highest below the lowest. Both are a single `roll set ... note=` line, so one
// undo step.
//
// A riff is the selected notes kept under a name. It is saved in the user's settings of this
// window (localStorage, as the theme and the snap are), not in the song: a riff is something to
// reuse in other songs, and nothing in the song file changes, so a song that uses no riff saves
// and renders as before. A riff keeps each note's place and length relative to the first note, its
// pitch as semitones from the first note, and, when the song had a key and every note was in it,
// as scale steps too. Stamped in a song with a key, such a riff follows the key: the same steps
// from the clicked note. Stamping is a batch of `roll add` lines (one undo step).
import { gestureLine, inScale, scaleStep, snapToScale, type ClipAt, type Key, type Note } from "./model.ts";

const MIDI_MAX = 127;

// ------------------------------------------------------------------ inversions
export type Direction = 1 | -1;

/** A chord's pitches (low to high) one inversion up (the lowest note goes up by octaves to just
 * above the highest) or down (the highest goes down to just below the lowest). The two undo each
 * other for any chord whose second note is within an octave of the lowest, and so for all the
 * chord types in root position. */
export function invert(midis: number[], dir: Direction): number[] {
  const m = [...midis].sort((a, b) => a - b);
  if (m.length < 2) return m;
  if (dir === 1) {
    let n = m[0] + 12;
    while (n <= m[m.length - 1]) n += 12;
    return [...m.slice(1), n];
  }
  let n = m[m.length - 1] - 12;
  while (n >= m[0]) n -= 12;
  return [n, ...m.slice(0, -1)];
}

/** The chords among the notes `ids`: groups of two or more that start together, as ids low to high. */
export function chordsOf(notes: Note[], ids: number[]): number[][] {
  const by = new Map<number, number[]>();
  for (const i of ids) if (notes[i]) by.set(notes[i].start, [...(by.get(notes[i].start) ?? []), i]);
  return [...by.values()].filter((g) => g.length >= 2).map((g) => g.sort((a, b) => notes[a].midi - notes[b].midi));
}

/** One step of inversion on every chord among the selected notes: the notes that move (`ids`, with
 * their new pitches in `midis`) and the notes after the move. null when nothing can move (no
 * chord selected, or the result would leave the MIDI range). */
export function invertNotes(notes: Note[], ids: number[], dir: Direction): { ids: number[]; midis: number[]; next: Note[] } | null {
  const out = { ids: [] as number[], midis: [] as number[], next: notes.map((n) => ({ ...n })) };
  for (const g of chordsOf(notes, ids)) {
    const before = g.map((i) => notes[i].midi);
    const after = invert(before, dir);
    if (after[0] < 0 || after[after.length - 1] > MIDI_MAX) continue;
    // the moved note is the one whose pitch left the set; it keeps its id, so only it changes
    const gone = before.find((m) => !after.includes(m))!;
    const added = after.find((m) => !before.includes(m))!;
    const i = g.find((k) => notes[k].midi === gone)!;
    out.ids.push(i);
    out.midis.push(added);
    out.next[i].midi = added;
  }
  return out.ids.length ? out : null;
}

// ------------------------------------------------------------------ riffs
export type RiffNote = { at: number; len: number; semis: number; step: number | null; vel: number };
/** `len`: ticks from the first note's start to the last note's end. `inKey`: every note was in the song's key. */
export type Riff = { name: string; len: number; inKey: boolean; notes: RiffNote[] };

export const RIFF_NAME_MAX = 40;
export const RIFF_MAX = 200;

/** A riff name as kept: trimmed, one line, at most 40 characters; "" for none. */
export const cleanRiffName = (s: string) => s.replace(/\s+/g, " ").trim().slice(0, RIFF_NAME_MAX);

/** Scale steps from `a` up to `b` (negative down); both must be in the key. */
function stepsBetween(key: Key, a: number, b: number): number {
  let n = 0, m = a;
  const dir = b >= a ? 1 : -1;
  while (m !== b) {
    m += dir;
    if (inScale(key, m)) n += dir;
  }
  return n;
}

/** Keep the notes `ids` as a riff called `name`. Null for no name or no notes. */
export function makeRiff(name: string, notes: Note[], ids: number[], key: Key | null): Riff | null {
  const nm = cleanRiffName(name);
  const picked = ids.filter((i) => notes[i]).map((i) => notes[i]);
  if (!nm || !picked.length) return null;
  const sorted = [...picked].sort((a, b) => a.start - b.start || a.midi - b.midi);
  const first = sorted[0];
  const inKey = !!key && picked.every((n) => inScale(key, n.midi));
  const out = sorted.map((n) => ({
    at: n.start - first.start, len: n.len, semis: n.midi - first.midi, step: inKey ? stepsBetween(key!, first.midi, n.midi) : null, vel: n.vel,
  }));
  return { name: nm, len: Math.max(...out.map((n) => n.at + n.len)), inKey, notes: out };
}

/** The notes of a riff stamped with its first note at `root`, starting at tick `at`, cut to a clip
 * `limit` ticks long (notes that start past it are left out, a note that runs past it is cut).
 * In a key, a riff saved in a key moves by scale steps from the root snapped into the key. Null
 * when a pitch would leave the MIDI range or nothing fits. */
export function stampRiff(riff: Riff, at: number, root: number, key: Key | null, limit: number): Note[] | null {
  const follow = riff.inKey && !!key;
  const anchor = follow ? snapToScale(key!, root) : root;
  const out: Note[] = [];
  for (const n of riff.notes) {
    const midi = follow ? scaleStep(key!, anchor, n.step ?? 0) : anchor + n.semis;
    if (midi < 0 || midi > MIDI_MAX) return null;
    const start = at + n.at;
    if (start >= limit) continue;
    out.push({ start, len: Math.min(n.len, limit - start), midi, vel: n.vel, pan: 0, fine: 0, rel: 0, mute: false, slide: false });
  }
  return out.length ? out : null;
}

/** The `roll add` lines that put notes in a clip: notes that start together with the same length
 * and velocity are one line (a chord). */
export function addLines(c: ClipAt, notes: Note[]): string[] {
  const groups = new Map<string, { at: number; len: number; vel: number; midis: number[] }>();
  for (const n of notes) {
    const k = `${n.start}/${n.len}/${n.vel}`;
    const g = groups.get(k) ?? { at: n.start, len: n.len, vel: n.vel, midis: [] };
    g.midis.push(n.midi);
    groups.set(k, g);
  }
  return [...groups.values()]
    .sort((a, b) => a.at - b.at)
    .map((g) => gestureLine(c, { kind: "add", at: g.at, midis: g.midis.sort((a, b) => a - b), len: g.len, vel: g.vel })!);
}

// ------------------------------------------------------------------ the saved list
/** What a riff store needs of localStorage. */
export type Store = { getItem(k: string): string | null; setItem(k: string, v: string): void };
export const RIFF_KEY = "piano.riffs";

const isRiff = (x: unknown): x is Riff => {
  const r = x as Riff;
  return !!r && typeof r.name === "string" && !!cleanRiffName(r.name) && Number.isFinite(r.len) && typeof r.inKey === "boolean" && Array.isArray(r.notes) && r.notes.length > 0 &&
    r.notes.every((n) => Number.isFinite(n.at) && Number.isFinite(n.len) && n.len > 0 && Number.isFinite(n.semis) && Number.isFinite(n.vel) && (n.step === null || Number.isFinite(n.step)));
};

/** The saved riffs, oldest first; anything unreadable is left out. */
export function loadRiffs(s: Store): Riff[] {
  try {
    const v = JSON.parse(s.getItem(RIFF_KEY) ?? "[]");
    return Array.isArray(v) ? v.filter(isRiff) : [];
  } catch {
    return [];
  }
}

/** Save a riff: one with the same name (any case) is replaced. Returns the list now saved. */
export function saveRiff(s: Store, riff: Riff): Riff[] {
  const list = loadRiffs(s).filter((r) => r.name.toLowerCase() !== riff.name.toLowerCase());
  list.push(riff);
  const kept = list.slice(-RIFF_MAX);
  s.setItem(RIFF_KEY, JSON.stringify(kept));
  return kept;
}

export function deleteRiff(s: Store, name: string): Riff[] {
  const kept = loadRiffs(s).filter((r) => r.name.toLowerCase() !== name.toLowerCase());
  s.setItem(RIFF_KEY, JSON.stringify(kept));
  return kept;
}
