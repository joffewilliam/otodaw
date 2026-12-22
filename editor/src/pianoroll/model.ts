// The piano roll's logic (docs/editor.md part 11): the note text read into notes, keys and
// scales, the grid and its snap values, hit testing, quantize, chord stamps, and the `roll`
// command lines a gesture sends. No DOM and no imports, so the tests run in plain Node
// (tests/pianoroll.test.ts). view.ts puts it on screen.
//
// The note text format is editor/model/src/roll.rs: a note's place and length are ticks of
// 1/48 beat (192 a 4/4 bar); tokens are scale degrees with marks (v90 velocity, p-40 pan, c15
// fine pitch in cents, m muted, ~ slide, n natural) and ';' separates voices. Each bar of the
// text spans the song bar it lands on, at that bar's length (`Meter`). This file only reads it;
// the model writes it.

export const TPB = 48;
/** Ticks in a 4/4 bar. */
export const TPBAR = 192;
/** The step counts a 4/4 bar takes. A saved text also loads with one of them in a bar it doesn't
 * divide; each step then starts on the nearest tick (roll.rs `Fit::Loaded`). */
export const NOTE_STEPS = [1, 2, 3, 4, 6, 8, 12, 16, 24, 32, 48, 64, 96, 192];

// ------------------------------------------------------------------ the bars a text lands on
/** The bars a note clip's text lands on (roll.rs `Meter`): clip bar k is song bar `first + k`, as
 * long as the song's time signature makes it. `first` 0 is 4/4 throughout (a pattern's notes). */
export type Meter = { first: number; marks: { bar: number; num: number; den: number }[] };
export const COMMON: Meter = { first: 0, marks: [] };

/** The bars of a clip that starts at song bar `first`, in a song with these signatures. */
export function meterOf(first: number, sigs: { bar: number; num: number; den: number }[] | undefined): Meter {
  return { first, marks: [...(sigs ?? [])].sort((a, b) => a.bar - b.bar) };
}

/** Ticks in a bar of `num`/`den` (a beat is a quarter note, so 7/8 is 168). */
export const sigTicks = (num: number, den: number) => (num * TPBAR) / den;

/** The step counts a bar of `len` ticks takes: the counts that divide it, smallest first. */
export function stepsFor(len: number): number[] {
  const out: number[] = [];
  for (let n = 1; n <= len; n++) if (len % n === 0) out.push(n);
  return out;
}

/** The time signature of clip bar `k`. */
export function meterSig(m: Meter, k: number): [number, number] {
  let sig: [number, number] = [4, 4];
  for (const s of m.marks) if (s.bar <= m.first + k) sig = [s.num, s.den];
  return sig;
}

/** Ticks in clip bar `k`. */
export const meterLen = (m: Meter, k: number) => sigTicks(...meterSig(m, k));

/** Ticks from the start of clip bar 0 to the start of clip bar `k`. */
export function meterStart(m: Meter, k: number): number {
  if (k <= 0) return 0;
  let at = 0, t = 0;
  for (const s of m.marks) {
    const c = s.bar - m.first;
    if (c <= 0) continue;
    if (c >= k) break;
    t += (c - at) * meterLen(m, at);
    at = c;
  }
  return t + (k - at) * meterLen(m, at);
}

/** The clip bar that holds `tick` and the ticks into it. */
export function meterBarAt(m: Meter, tick: number): [number, number] {
  tick = Math.max(0, tick);
  let at = 0, t = 0;
  for (const s of m.marks) {
    const c = s.bar - m.first;
    if (c <= 0) continue;
    const end = t + (c - at) * meterLen(m, at);
    if (tick < end) break;
    at = c;
    t = end;
  }
  const l = meterLen(m, at);
  return [at + Math.floor((tick - t) / l), (tick - t) % l];
}

/** Tick where step `s` of `n` starts in a bar of `len` ticks: exact when `n` divides `len`, else
 * the nearest tick (a half rounds up). */
const stepTick = (s: number, len: number, n: number) => Math.floor((2 * s * len + n) / (2 * n));
const MAJOR = [0, 2, 4, 5, 7, 9, 11];
const NAMES = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

export type Pitch = { degree: number; alter: number; octave: number; explicit: boolean };
/** pan: -100 (left) to 100 (right); fine: cents, -100 to 100; rel: release velocity 1 to 127, 0 is the default. */
export type Note = { start: number; len: number; midi: number; vel: number; pan: number; fine: number; rel: number; mute: boolean; slide: boolean };
export type Roll = { bars: number; notes: Note[] };
export type Key = { root: number; steps: number[] };

// ------------------------------------------------------------------ keys
export const SCALES: Record<string, number[]> = {
  major: [0, 2, 4, 5, 7, 9, 11], ionian: [0, 2, 4, 5, 7, 9, 11], dorian: [0, 2, 3, 5, 7, 9, 10],
  phrygian: [0, 1, 3, 5, 7, 8, 10], lydian: [0, 2, 4, 6, 7, 9, 11], mixolydian: [0, 2, 4, 5, 7, 9, 10],
  minor: [0, 2, 3, 5, 7, 8, 10], aeolian: [0, 2, 3, 5, 7, 8, 10], locrian: [0, 1, 3, 5, 6, 8, 10],
  harmonic_minor: [0, 2, 3, 5, 7, 8, 11], melodic_minor: [0, 2, 3, 5, 7, 9, 11],
  major_pentatonic: [0, 2, 4, 7, 9], minor_pentatonic: [0, 3, 5, 7, 10], blues: [0, 3, 5, 6, 7, 10],
  phrygian_dominant: [0, 1, 4, 5, 7, 8, 10],
  lydian_dominant: [0, 2, 4, 6, 7, 9, 10],
  harmonic_major: [0, 2, 4, 5, 7, 8, 11],
  double_harmonic: [0, 1, 4, 5, 7, 8, 11],
  hungarian_minor: [0, 2, 3, 6, 7, 8, 11],
  neapolitan_minor: [0, 1, 3, 5, 7, 8, 11],
  altered: [0, 1, 3, 4, 6, 8, 10],
  whole_tone: [0, 2, 4, 6, 8, 10],
  diminished: [0, 2, 3, 5, 6, 8, 9, 11],
  major_blues: [0, 2, 3, 4, 7, 9],
  hirajoshi: [0, 2, 3, 7, 8],
  in_sen: [0, 1, 5, 7, 10],
};

/** "D# minor" -> the root pitch class and the scale. null for no key or one this doesn't know. */
/** The key a note clip's scale degrees read against: its own, else the section it starts in, else the song's. */
export function clipKey(song: { song: { key: string; sections: { bars: [number, number]; key?: string }[] } }, c: { bars: [number, number]; key?: string }): string {
  if (c.key) return c.key;
  return song.song.sections.find((s) => s.key && s.bars[0] <= c.bars[0] && c.bars[0] <= s.bars[1])?.key ?? song.song.key;
}

export function parseKey(text: string): Key | null {
  const m = /^\s*([A-G])([#b]?)\s+([a-z_ ]+?)\s*$/.exec(text || "");
  if (!m) return null;
  const steps = SCALES[m[3].replace(/ /g, "_")];
  if (!steps) return null;
  const root = (MAJOR[["C", "D", "E", "F", "G", "A", "B"].indexOf(m[1])] + (m[2] === "#" ? 1 : m[2] === "b" ? -1 : 0) + 12) % 12;
  return { root, steps };
}

/** The MIDI note of a pitch in a clip of base octave `octave` (plan.degree_pitch). */
export function midiOf(key: Key, p: Pitch, octave: number): number {
  const oct = octave + p.octave;
  if (!p.explicit) {
    const n = key.steps.length;
    const o = Math.floor((p.degree - 1) / n), k = (((p.degree - 1) % n) + n) % n;
    return 12 * (oct + 1 + o) + key.root + key.steps[k];
  }
  const o = Math.floor((p.degree - 1) / 7), k = (((p.degree - 1) % 7) + 7) % 7;
  return 12 * (oct + 1 + o) + key.root + MAJOR[k] + p.alter;
}

export const inScale = (key: Key, midi: number) => key.steps.includes((((midi - key.root) % 12) + 12) % 12);

/** The nearest note in the scale, looking 0, -1, +1, -2, +2 away (compose Scale.snap). */
export function snapToScale(key: Key, midi: number): number {
  for (const d of [0, -1, 1, -2, 2]) if (inScale(key, midi + d)) return midi + d;
  return midi;
}

/** The scale note `steps` scale steps from `midi` (which is snapped into the scale first). */
export function scaleStep(key: Key, midi: number, steps: number): number {
  let m = snapToScale(key, midi);
  const dir = Math.sign(steps);
  for (let i = 0; i < Math.abs(steps); i++) {
    m += dir;
    while (!inScale(key, m)) m += dir;
  }
  return m;
}

export const noteName = (m: number) => `${NAMES[((m % 12) + 12) % 12]}${Math.floor(m / 12) - 1}`;
export const isBlack = (m: number) => [1, 3, 6, 8, 10].includes(((m % 12) + 12) % 12);

// ------------------------------------------------------------------ the note text
const TOKEN = /^(~?)(n|[b#]*)(\d+)(['’,]*)(?:v(\d+))?(?:p([+-]?\d+))?(?:c([+-]?\d+))?(?:r(\d+))?(m?)$/;

/** One note token -> its pitch and marks. Throws with roll.rs's message. */
export function parseToken(tok: string): { pitch: Pitch; vel: number; pan: number; fine: number; rel: number; mute: boolean; slide: boolean } {
  const m = TOKEN.exec(tok);
  if (!m) throw new Error(`bad note token '${tok}'`);
  const degree = Number(m[3]);
  if (degree < 1) throw new Error(`bad note token '${tok}': scale degrees start at 1`);
  const acc = m[2];
  const alter = [...acc].filter((c) => c === "#").length - [...acc].filter((c) => c === "b").length;
  const octave = [...m[4]].reduce((a, c) => a + (c === "," ? -1 : 1), 0);
  const vel = m[5] == null ? 127 : Number(m[5]);
  if (!(vel >= 1 && vel <= 127)) throw new Error(`bad note token '${tok}': velocity runs 1 to 127`);
  const pan = m[6] == null ? 0 : Number(m[6]);
  if (!(pan >= -100 && pan <= 100)) throw new Error(`bad note token '${tok}': pan runs -100 to 100`);
  const fine = m[7] == null ? 0 : Number(m[7]);
  if (!(fine >= -100 && fine <= 100)) throw new Error(`bad note token '${tok}': fine pitch runs -100 to 100 cents`);
  const rel = m[8] == null ? 0 : Number(m[8]);
  if (m[8] != null && !(rel >= 1 && rel <= 127)) throw new Error(`bad note token '${tok}': release velocity runs 1 to 127`);
  return { pitch: { degree, alter, octave, explicit: acc.length > 0 }, vel, pan, fine, rel, mute: m[9] === "m", slide: m[1] === "~" };
}

/** Note text -> notes with MIDI pitches, in the order roll.rs reads them (voice by voice): the
 * text once, each bar on the clip bar it lands on (`meter`). A bar's step count divides its
 * length, or is one of the old NOTE_STEPS (a song saved before bars followed the signature). */
export function parseNotes(text: string, key: Key, octave: number, meter: Meter = COMMON): Roll {
  if (!text || !text.trim()) throw new Error("note text is empty");
  const notes: Note[] = [];
  let bars0 = 0;
  text.split(";").forEach((voice, vi) => {
    const bars = voice.split("|");
    if (bars.length && !bars[bars.length - 1].trim()) bars.pop();
    let cur: Note | null = null;
    let b0 = 0;
    bars.forEach((bar, bi) => {
      const toks = bar.split(/\s+/).filter(Boolean);
      const L = meterLen(meter, bi), n = toks.length;
      if (!n || (L % n !== 0 && !NOTE_STEPS.includes(n))) {
        const [num, den] = meterSig(meter, bi);
        throw new Error(`bar ${bi + 1} has ${n} steps; a ${num}/${den} bar takes ${stepsFor(L).join(", ")}`);
      }
      toks.forEach((tok, si) => {
        const t = b0 + stepTick(si, L, n), e = b0 + stepTick(si + 1, L, n);
        if (tok === ".") {
          if (cur) cur.len = e - cur.start;
        } else if (tok === "-") {
          cur = null;
        } else {
          const p = parseToken(tok);
          cur = { start: t, len: e - t, midi: midiOf(key, p.pitch, octave), vel: p.vel, pan: p.pan, fine: p.fine, rel: p.rel, mute: p.mute, slide: p.slide };
          notes.push(cur);
        }
      });
      b0 += L;
    });
    if (vi === 0) bars0 = bars.length;
    else if (bars.length !== bars0) throw new Error(`voice ${vi + 1} has ${bars.length} bars; voice 1 has ${bars0}`);
  });
  return { bars: bars0, notes };
}

/** Notes in the order the `roll` command numbers them: by start, then low to high (stable). */
export function sortNotes(notes: Note[]): Note[] {
  return notes.map((n, i) => ({ n, i })).sort((a, b) => a.n.start - b.n.start || a.n.midi - b.n.midi || a.i - b.i).map((x) => x.n);
}

/** The text repeated over `len` ticks from its start (the clip plays it this way). `r` is the
 * text's first pass on `meter`; each later pass lies on the bars it lands on, so a note keeps its
 * place in its bar as a share of the bar (roll.rs `Text::played`). */
export function repeats(r: Roll, len: number, meter: Meter = COMMON): { note: Note; rep: number }[] {
  const out: { note: Note; rep: number }[] = [];
  const nb = r.bars;
  if (nb <= 0 || meterStart(meter, nb) <= 0) return out;
  for (let rep = 0; meterStart(meter, rep * nb) < len; rep++) {
    // a tick of the first pass -> the same place in this pass
    const place = (t: number) => {
      const [k, inBar] = meterBarAt(meter, t);
      if (k >= nb) return meterStart(meter, (rep + 1) * nb);
      const L0 = meterLen(meter, k), L1 = meterLen(meter, rep * nb + k);
      return meterStart(meter, rep * nb + k) + (L0 === L1 ? inBar : Math.round((inBar * L1) / L0));
    };
    for (const n of r.notes) {
      const s = place(n.start);
      if (s >= len) continue;
      const e = place(n.start + n.len);
      out.push({ note: { ...n, start: s, len: Math.min(e - s, len - s) }, rep });
    }
  }
  return out;
}

// ------------------------------------------------------------------ grid and view
/** Snap values in ticks. */
export const SNAPS: { label: string; ticks: number }[] = [
  { label: "Bar", ticks: 192 }, { label: "Beat", ticks: 48 }, { label: "1/2 beat", ticks: 24 },
  { label: "1/3 beat", ticks: 16 }, { label: "1/4 beat", ticks: 12 }, { label: "1/6 beat", ticks: 8 },
  { label: "1/8 beat", ticks: 6 }, { label: "1/12 beat", ticks: 4 }, { label: "None", ticks: 1 },
];

export function snapTick(t: number, grid: number, mode: "round" | "floor" = "round"): number {
  const g = Math.max(1, grid);
  return (mode === "floor" ? Math.floor(t / g) : Math.round(t / g)) * g;
}

/** Where the grid is on screen: `x0` is the tick at the left edge of the grid, `ppt` pixels a
 * tick; `top` is the MIDI note of the top row, `rowH` its height; the grid starts at `left`. */
export type View = { left: number; x0: number; ppt: number; top: number; rowH: number; gridTop: number };

export const xOf = (v: View, t: number) => v.left + (t - v.x0) * v.ppt;
export const tickAt = (v: View, x: number) => v.x0 + (x - v.left) / v.ppt;
export const yOf = (v: View, midi: number) => v.gridTop + (v.top - midi) * v.rowH;
export const midiAt = (v: View, y: number) => v.top - Math.floor((y - v.gridTop) / v.rowH);

/** Which grid lines to draw: the finest of bar, beat and the snap that stays 6 px apart. */
export function gridStep(ppt: number, snap: number): number {
  for (const t of [snap, 12, 24, 48, 96, 192, 384, 768]) if (t >= snap && t * ppt >= 6) return t;
  return 768;
}

export type Hit = { i: number; zone: "body" | "end" };

/** The note under (x, y), the last drawn first; `end` within 6 px of its right edge (or the
 * right third of a short note). */
export function hitNote(notes: Note[], v: View, x: number, y: number): Hit | null {
  const m = midiAt(v, y);
  for (let i = notes.length - 1; i >= 0; i--) {
    const n = notes[i];
    if (n.midi !== m) continue;
    const a = xOf(v, n.start), b = xOf(v, n.start + n.len);
    if (x >= a && x < Math.max(b, a + 3)) {
      const edge = Math.min(6, (b - a) / 3);
      return { i, zone: x >= b - edge ? "end" : "body" };
    }
  }
  return null;
}

/** Notes that a box from (x1, y1) to (x2, y2) touches. */
export function notesInBox(notes: Note[], v: View, x1: number, y1: number, x2: number, y2: number): number[] {
  const [l, r] = [Math.min(x1, x2), Math.max(x1, x2)], [t, b] = [Math.min(y1, y2), Math.max(y1, y2)];
  const out: number[] = [];
  notes.forEach((n, i) => {
    const a = xOf(v, n.start), e = xOf(v, n.start + n.len), y = yOf(v, n.midi);
    if (e >= l && a <= r && y + v.rowH >= t && y <= b) out.push(i);
  });
  return out;
}

// ------------------------------------------------------------------ edits as the model does them
/** roll.rs quantize: starts to the grid (by strength), lengths kept unless `ends`. */
export function quantize(notes: Note[], ids: number[], grid: number, strength: number, ends: boolean, limit = Infinity): Note[] {
  // Rust's round: halves away from zero (Math.round takes -1.5 to -1)
  const round = (x: number) => Math.sign(x) * Math.round(Math.abs(x));
  const snap = (t: number) => t + round((round(t / grid) * grid - t) * strength);
  return notes.map((n, i) => {
    if (!ids.includes(i)) return n;
    const end = n.start + n.len;
    let start = snap(n.start), len = n.len;
    if (ends) len = Math.max(snap(end) - start, strength >= 1 ? grid : 1);
    start = Math.max(0, start);
    len = Math.max(1, Math.min(len, limit - start));
    return { ...n, start, len };
  });
}

/** The chord types, by the steps above the root in semitones (add9 and 9 reach past the octave). */
export const CHORD_TYPES: { id: string; label: string; steps: number[] }[] = [
  { id: "major", label: "Major", steps: [0, 4, 7] }, { id: "minor", label: "Minor", steps: [0, 3, 7] },
  { id: "7", label: "7", steps: [0, 4, 7, 10] }, { id: "maj7", label: "Major 7", steps: [0, 4, 7, 11] }, { id: "m7", label: "Minor 7", steps: [0, 3, 7, 10] },
  { id: "sus2", label: "Sus2", steps: [0, 2, 7] }, { id: "sus4", label: "Sus4", steps: [0, 5, 7] },
  { id: "dim", label: "Dim", steps: [0, 3, 6] }, { id: "aug", label: "Aug", steps: [0, 4, 8] },
  { id: "add9", label: "Add9", steps: [0, 4, 7, 14] }, { id: "6", label: "6", steps: [0, 4, 7, 9] }, { id: "m6", label: "Minor 6", steps: [0, 3, 7, 9] },
  { id: "9", label: "9", steps: [0, 4, 7, 10, 14] },
];

export const CHORDS: { label: string; steps: number[] | null }[] = [
  { label: "No chord", steps: [] },
  ...CHORD_TYPES.map((c) => ({ label: c.label, steps: c.steps })),
  // stacked thirds of the song's scale from the clicked note
  { label: "In key", steps: null },
];

/** The notes of a chord stamp on `midi` (low to high). "In key" stacks scale thirds. */
export function chordNotes(c: { steps: number[] | null }, midi: number, key: Key | null): number[] {
  if (c.steps === null) {
    if (!key) return [midi, midi + 4, midi + 7];
    const r = snapToScale(key, midi);
    return [r, scaleStep(key, r, 2), scaleStep(key, r, 4)];
  }
  return c.steps.length ? c.steps.map((s) => midi + s) : [midi];
}

// ------------------------------------------------------------------ the lane under the notes
/** The lane under the notes edits one of these per note (a double-click sets the default), or
 * the clip's pitch bend curve ("bend": points of its own, see the bend lane below). */
export type LaneId = "vel" | "pan" | "fine" | "rel" | "bend" | "ctl";
export const LANES: { id: LaneId; label: string; min: number; max: number; def: number }[] = [
  { id: "vel", label: "Velocity", min: 1, max: 127, def: 127 },
  { id: "pan", label: "Pan", min: -100, max: 100, def: 0 },
  { id: "fine", label: "Fine pitch", min: -100, max: 100, def: 0 },
  { id: "rel", label: "Release", min: 0, max: 127, def: 0 },
  { id: "bend", label: "Pitch bend", min: -2, max: 2, def: 0 },
  { id: "ctl", label: "Controller", min: 0, max: 127, def: 0 },
];
export const lane = (id: LaneId) => LANES.find((l) => l.id === id)!;

/** A lane value as a height in the lane, 0 (bottom) to 1 (top). Velocity starts at the bottom;
 * pan and fine pitch have 0 in the middle. */
export function laneFrac(id: LaneId, v: number): number {
  return id === "vel" || id === "rel" || id === "ctl" ? v / 127 : (v + 100) / 200;
}

/** The value at height `frac` (0 bottom, 1 top), whole and inside the lane's range. */
export function laneValue(id: LaneId, frac: number): number {
  const l = lane(id);
  const v = id === "vel" || id === "rel" || id === "ctl" ? frac * 127 : frac * 200 - 100;
  return Math.max(l.min, Math.min(l.max, Math.round(v)));
}

// ------------------------------------------------------------------ command lines
/** Ticks as beats for a command: 0.25, 1, 0.020833. */
export function beats(t: number): string {
  return String(Math.round((t / TPB) * 1e6) / 1e6);
}

/** Ticks from the clip start as bar:beat in the clip (1:1 is its start), on the clip's bars. */
export function atText(t: number, meter: Meter = COMMON): string {
  if (t < 0 || meter.marks.length === 0) {
    const bar = Math.floor(t / TPBAR) + 1;
    return `${bar}:${beats(t - (bar - 1) * TPBAR + TPB)}`;
  }
  const [k, inBar] = meterBarAt(meter, t);
  return `${k + 1}:${beats(inBar + TPB)}`;
}

/** 0-based note numbers -> `1,3-5` (1-based, as the roll list numbers them). */
export function idsText(ids: number[]): string {
  const s = [...new Set(ids)].sort((a, b) => a - b).map((i) => i + 1);
  const parts: string[] = [];
  for (let i = 0; i < s.length; ) {
    let j = i;
    while (j + 1 < s.length && s[j + 1] === s[j] + 1) j++;
    parts.push(j > i + 1 ? `${s[i]}-${s[j]}` : j === i + 1 ? `${s[i]},${s[j]}` : `${s[i]}`);
    i = j + 1;
  }
  return parts.join(",");
}

/** The clip a line names: its track and where it starts (`25` or `25:2.5`), and clip=<index>
 * when several clips on the track start there. `meter`: the bars its text lands on, for bar:beat. */
export type ClipAt = { track: string; where: string; index?: number; meter?: Meter };

/** How a key of the piano roll sounds: through the track's instrument (a built-in instrument or
 *  a plugin, played by the live engine), else the clip's sample. */
export function auditionWay(song: { tracks: { name: string; instrument?: string; layer?: unknown[] }[] } | null, track: string): "instrument" | "sample" {
  const t = song?.tracks.find((x) => x.name === track);
  return t?.instrument || t?.layer?.length ? "instrument" : "sample";
}

export function rollLine(c: ClipAt, rest: string): string {
  return `roll ${c.track} ${c.where}${c.index != null ? ` clip=${c.index}` : ""} ${rest}`;
}

export type Gesture =
  | { kind: "add"; at: number; midis: number[]; len: number; vel: number; slide?: boolean }
  | { kind: "move" | "copy"; ids: number[]; by: number; pitch: number }
  | { kind: "notes"; ids: number[]; midis: number[] }
  | { kind: "len"; ids: number[]; lens: number[] }
  | { kind: "vel"; ids: number[]; vels: number[] }
  | { kind: "pan" | "fine" | "rel"; ids: number[]; vals: number[] }
  | { kind: "remove"; ids: number[] }
  | { kind: "slice"; ids: number[]; at: number }
  | { kind: "flag"; ids: number[]; flag: "mute" | "unmute" | "slide" | "noslide" }
  | { kind: "quantize"; ids: number[] | "all"; grid: number; strength: number; ends: boolean }
  | { kind: "chop"; ids: number[] | "all"; parts?: number; grid?: number }
  | { kind: "arp"; ids: number[] | "all"; dir: ArpDir; rate: number; seed?: number }
  | { kind: "strum"; ids: number[] | "all"; by: number; dir: "up" | "down" }
  | { kind: "legato"; ids: number[] | "all" }
  | { kind: "humanize"; ids: number[] | "all"; time: number; vel: number; seed: number }
  | { kind: "transpose"; ids: number[] | "all"; semis: number; octs: number }
  | { kind: "flip"; ids: number[] | "all"; axis: "pitch" | "time" }
  | { kind: "bars"; bars: number }
  | { kind: "bend"; points: BendPoint[] }
  | { kind: "ctl"; lane: string; points: BendPoint[] }
  | { kind: "bendrange"; range: number };

const list = (xs: (string | number)[]) => (xs.every((x) => x === xs[0]) ? String(xs[0]) : xs.join(","));

/** The one command line for a gesture (one undo step), or null when it changes nothing. */
export function gestureLine(c: ClipAt, g: Gesture): string | null {
  switch (g.kind) {
    case "add":
      return rollLine(c, `add ${atText(g.at, c.meter)} ${g.midis.map(noteName).join(",")} len=${beats(g.len)}${g.vel !== 127 ? ` vel=${g.vel}` : ""}${g.slide ? " slide" : ""}`);
    case "move":
    case "copy": {
      if (!g.ids.length || (g.kind === "move" && !g.by && !g.pitch)) return null;
      const opts = [g.by ? `by=${beats(g.by)}` : "", g.pitch ? `pitch=${g.pitch}` : ""].filter(Boolean);
      if (!opts.length) opts.push("by=0");
      return rollLine(c, `${g.kind} ${idsText(g.ids)} ${opts.join(" ")}`);
    }
    case "notes":
      return g.ids.length ? rollLine(c, `set ${ordered(g.ids, g.midis.map(noteName))}`) : null;
    case "len":
      return g.ids.length ? rollLine(c, `set ${ordered(g.ids, g.lens.map(beats), "len")}`) : null;
    case "vel":
      return g.ids.length ? rollLine(c, `set ${ordered(g.ids, g.vels.map(String), "vel")}`) : null;
    case "pan":
    case "fine":
    case "rel":
      return g.ids.length ? rollLine(c, `set ${ordered(g.ids, g.vals.map(String), g.kind === "rel" ? "release" : g.kind)}`) : null;
    case "remove":
      return g.ids.length ? rollLine(c, `remove ${idsText(g.ids)}`) : null;
    case "slice":
      return g.ids.length ? rollLine(c, `slice ${idsText(g.ids)} ${atText(g.at, c.meter)}`) : null;
    case "flag":
      return g.ids.length ? rollLine(c, `set ${idsText(g.ids)} ${g.flag}`) : null;
    case "quantize":
      return rollLine(c, `quantize ${g.ids === "all" ? "all" : idsText(g.ids)} grid=${beats(g.grid)}b${g.strength < 1 ? ` strength=${Math.round(g.strength * 100)}%` : ""}${g.ends ? " len" : ""}`);
    case "chop":
      return rollLine(c, `chop ${which(g.ids)} ${g.grid != null ? `grid=${beats(g.grid)}b` : `parts=${g.parts ?? 2}`}`);
    case "arp":
      return rollLine(c, `arp ${which(g.ids)} dir=${g.dir} rate=${beats(g.rate)}b${g.dir === "random" && g.seed != null ? ` seed=${g.seed}` : ""}`);
    case "strum":
      return rollLine(c, `strum ${which(g.ids)} by=${beats(g.by)} dir=${g.dir}`);
    case "legato":
      return rollLine(c, `legato ${which(g.ids)}`);
    case "humanize":
      return rollLine(c, `humanize ${which(g.ids)} time=${beats(g.time)} vel=${g.vel} seed=${g.seed}`);
    case "transpose":
      if (!g.semis && !g.octs) return null;
      return rollLine(c, `transpose ${which(g.ids)}${g.semis ? ` pitch=${g.semis}` : ""}${g.octs ? ` oct=${g.octs}` : ""}`);
    case "flip":
      return rollLine(c, `flip ${which(g.ids)} ${g.axis}`);
    case "bars":
      return rollLine(c, `bars ${g.bars}`);
    case "bend":
      return bendLine(c, g.points);
    case "ctl":
      return ctlLine(c, g.lane, g.points);
    case "bendrange":
      return rollLine(c, `bend range=${g.range}`);
  }
}

/** The notes a tool works on: the selected ones, or `all` when none is. */
const which = (ids: number[] | "all") => (ids === "all" ? "all" : idsText(ids));

/** `set` with one value per note: the ids in order with their values in the same order. */
function ordered(ids: number[], vals: string[], key = "note"): string {
  const pairs = ids.map((id, k) => ({ id, v: vals[k] })).sort((a, b) => a.id - b.id);
  return `${idsText(pairs.map((p) => p.id))} ${key}=${list(pairs.map((p) => p.v))}`;
}

// ------------------------------------------------------------------ the bend lane
// A note clip's pitch bend curve (song file `bend`, editor/model/src/song.rs BendPoint): points
// of beats from the clip start and semitones within +-`bend_range`, each with the shape of the
// segment after it (a line, a curve -1..1 or a hold), held before the first and after the last.

export type BendShape = "line" | "hold" | number;
export type BendPoint = { beat: number; semis: number; shape: BendShape };
/** The bend as the song file has it. */
export type BendRaw = [number, number, (number | "hold")?][];
/** Where the bend lane is on screen: its top and height (the value runs 3 px in from each edge),
 * and the clip's bend range in semitones. `low`: a controller lane, values run from 0 to `range`
 * in whole steps. */
export type BendLane = { top: number; h: number; range: number; low?: boolean };

/** The song file's points as bend points. */
export function readBend(raw: BendRaw | undefined | null): BendPoint[] {
  return (raw ?? []).map(([beat, semis, s]) => ({ beat, semis, shape: s === "hold" ? "hold" : typeof s === "number" && s !== 0 ? s : "line" }));
}

/** The automation curve (the engine's Shape::Curve): x 0..1 -> x^(8^t). */
export const bendCurve = (x: number, t: number) => Math.pow(x, Math.pow(8, t));

/** The curve's value at `beat`, in semitones, as Rust's `bend_at`. */
export function bendAt(points: BendPoint[], beat: number): number {
  if (!points.length) return 0;
  if (beat < points[0].beat) return points[0].semis;
  let k = 0;
  while (k < points.length && points[k].beat <= beat) k++;
  const a = points[k - 1], b = points[k];
  if (!b) return a.semis;
  const span = b.beat - a.beat;
  if (span <= 0) return b.semis;
  const x = Math.max(0, Math.min(1, (beat - a.beat) / span));
  const f = a.shape === "line" ? x : a.shape === "hold" ? 0 : bendCurve(x, a.shape);
  return a.semis + (b.semis - a.semis) * f;
}

/** Semitones as a height in the lane, 0 (bottom) to 1 (top); 0 in the middle. */
export const bendFrac = (semis: number, range: number) => (semis + range) / (2 * range);
/** The semitones at height `frac`, inside the range, to 0.01; `whole` snaps to whole semitones. */
export function bendValue(frac: number, range: number, whole = false): number {
  const v = Math.max(-range, Math.min(range, frac * 2 * range - range));
  const r = whole ? Math.round(v) : Math.round(v * 100) / 100;
  return r === 0 ? 0 : r;
}
/** Screen y of a value, and the value at a screen y. */
export const bendY = (l: BendLane, semis: number) => l.top + l.h - 3 - (l.low ? semis / l.range : bendFrac(semis, l.range)) * (l.h - 6);
export function bendValueAt(l: BendLane, y: number, whole = false): number {
  const frac = (l.top + l.h - 3 - y) / (l.h - 6);
  if (l.low) return Math.max(0, Math.min(l.range, Math.round(frac * l.range)));
  return bendValue(frac, l.range, whole);
}
/** Screen x of a beat from the clip start, and the beat at a screen x (ticks are 1/48 beat). */
export const bendX = (v: View, beat: number) => xOf(v, beat * TPB);
export const bendBeatAt = (v: View, x: number) => tickAt(v, x) / TPB;

/** The nearest point within `r` px of (x, y), or -1. */
export function bendHit(points: BendPoint[], v: View, l: BendLane, x: number, y: number, r = 5): number {
  let best = -1, bd = Infinity;
  points.forEach((p, i) => {
    const d = Math.hypot(bendX(v, p.beat) - x, bendY(l, p.semis) - y);
    if (d <= r && d < bd) [best, bd] = [i, d];
  });
  return best;
}

/** The points in beat order with `p` put in (a point at the same beat is replaced). -> the
 * points and the new point's index. */
export function bendAdd(points: BendPoint[], p: BendPoint): { points: BendPoint[]; i: number } {
  const out = points.filter((q) => Math.abs(q.beat - p.beat) > 1e-9);
  let i = 0;
  while (i < out.length && out[i].beat <= p.beat) i++;
  out.splice(i, 0, p);
  return { points: out, i };
}

/** Point `i` moved to `beat` and `semis`, its shape kept. -> the points and its new index. */
export function bendMove(points: BendPoint[], i: number, beat: number, semis: number): { points: BendPoint[]; i: number } {
  return bendAdd(points.filter((_, k) => k !== i), { ...points[i], beat, semis });
}

export const bendRemove = (points: BendPoint[], i: number): BendPoint[] => points.filter((_, k) => k !== i);

/** Point `i`'s segment switched: a line (or curve) becomes a hold, a hold a line. */
export const bendToggleHold = (points: BendPoint[], i: number): BendPoint[] =>
  points.map((p, k) => (k === i ? { ...p, shape: p.shape === "hold" ? "line" : "hold" } : p));

/** The widest bend range a clip can have, in semitones (the model's BEND_RANGE_MAX). */
export const BEND_RANGE_MAX = 48;
/** The range a typed value means: a whole number of semitones, 1 to 48; null for anything else. */
export function bendRangeOf(text: string): number | null {
  const n = Number(text.trim());
  return text.trim() !== "" && Number.isFinite(n) ? Math.max(1, Math.min(BEND_RANGE_MAX, Math.round(n))) : null;
}

/** The middle of segment `k` (from point k to point k+1): its beat and the curve's value there. */
export function bendMid(points: BendPoint[], k: number): { beat: number; semis: number } | null {
  const a = points[k], b = points[k + 1];
  if (!a || !b || b.beat <= a.beat) return null;
  const beat = (a.beat + b.beat) / 2;
  return { beat, semis: bendAt(points, beat) };
}

/** The segment whose middle handle is within `r` px of (x, y), or -1. */
export function bendMidHit(points: BendPoint[], v: View, l: BendLane, x: number, y: number, r = 5): number {
  let best = -1, bd = Infinity;
  for (let k = 0; k + 1 < points.length; k++) {
    const m = bendMid(points, k);
    if (!m) continue;
    const d = Math.hypot(bendX(v, m.beat) - x, bendY(l, m.semis) - y);
    if (d <= r && d < bd) [best, bd] = [k, d];
  }
  return best;
}

/** The segment a beat is in (from point k to point k+1), or -1 before the first point, after the
 * last and across a gap of no length. */
export function bendSegAt(points: BendPoint[], beat: number): number {
  for (let k = 0; k + 1 < points.length; k++) {
    if (beat >= points[k].beat && beat <= points[k + 1].beat && points[k + 1].beat > points[k].beat) return k;
  }
  return -1;
}

/** The shape that puts segment `k`'s middle at `mid` semitones (a drag of its handle): a curve
 * -1..1 to 0.01, a line near straight. A hold becomes a curve when dragged. */
export function bendShapeFor(points: BendPoint[], k: number, mid: number): BendShape {
  const v0 = points[k].semis, v1 = points[k + 1].semis;
  if (v0 === v1) return "line";
  const f = Math.min(0.9999, Math.max(0.0001, (mid - v0) / (v1 - v0)));
  // f = 0.5 ** (8 ** t)  =>  t = log8(ln f / ln 0.5)
  const t = Math.log(Math.log(f) / Math.log(0.5)) / Math.log(8);
  const r = Math.round(Math.min(1, Math.max(-1, t)) * 100) / 100;
  return Math.abs(r) < 0.03 ? "line" : r;
}

/** Segment `k` with this shape. */
export const bendSetShape = (points: BendPoint[], k: number, shape: BendShape): BendPoint[] =>
  points.map((p, i) => (i === k ? { ...p, shape } : p));

/** Same points: places, values and shapes. */
export const bendSame = (a: BendPoint[], b: BendPoint[]) =>
  a.length === b.length && a.every((p, i) => p.beat === b[i].beat && p.semis === b[i].semis && p.shape === b[i].shape);

const fixed = (x: number, d: number) => {
  const r = Math.round(x * d) / d;
  return String(r === 0 ? 0 : r);
};

const pointsText = (points: BendPoint[]) =>
  points.map((p) => `${fixed(p.beat, 1e6)},${fixed(p.semis, 1e4)}${p.shape === "line" ? "" : p.shape === "hold" ? ",hold" : `,${fixed(p.shape, 1e4)}`}`).join(" ");

/** The whole curve as one command line (one undo step): `bend points ...` with beats from the
 * clip start, or `bend clear` when no point is left. */
export function bendLine(c: ClipAt, points: BendPoint[]): string {
  if (!points.length) return rollLine(c, "bend clear");
  return rollLine(c, `bend points ${pointsText(points)}`);
}

// ------------------------------------------------------------------ controller lanes
// A note clip's controller lanes (song file `controllers`, editor/model/src/song.rs CtlLane):
// points of beats from the clip start and values 0 to 127, drawn and edited like the bend curve.
export type CtlRaw = { lane: string; points: BendRaw };

/** The controllers with a name of their own, in the order the list shows them. */
const CTL_NAMES: [number, string][] = [[1, "Mod wheel"], [2, "Breath"], [4, "Foot"], [7, "Volume"], [10, "Pan"], [11, "Expression"], [64, "Sustain"], [71, "Resonance"], [74, "Brightness"]];
const PER_NOTE: [string, string][] = [["pressure", "Pressure"], ["expression", "Expression"], ["brightness", "Brightness"], ["vibrato", "Vibrato"]];

/** What the list calls a lane. */
export function ctlLabel(name: string): string {
  if (name === "pressure") return "Pressure";
  const [kind, key] = name.split(":");
  if (key !== undefined) return `${PER_NOTE.find((p) => p[0] === kind)?.[1] ?? kind} ${noteName(Number(key))}`;
  const cc = Number(name.slice(2));
  return CTL_NAMES.find((c) => c[0] === cc)?.[1] ?? `CC ${cc}`;
}

/** The list of lanes: the named controllers and pressure; then lanes the clip has; then the
 * per-note lanes of `key` (the selected note); then every other CC. `current` is always in it. */
export function ctlChoices(lanes: string[], key: number | null, current: string): { name: string; label: string }[] {
  const names = ["cc1", "pressure", ...CTL_NAMES.slice(1).map((c) => `cc${c[0]}`), ...lanes];
  if (key != null) names.push(...PER_NOTE.map((p) => `${p[0]}:${key}`));
  names.push(current);
  for (let cc = 0; cc < 128; cc++) names.push(`cc${cc}`);
  return [...new Set(names)].map((name) => ({ name, label: ctlLabel(name) }));
}

/** One lane's points from the clip's lanes (none: no points). */
export const readCtl = (lanes: CtlRaw[] | undefined | null, name: string): BendPoint[] => readBend(lanes?.find((l) => l.lane === name)?.points);

/** A drawn stroke over the points: what it passed over is replaced by the stroke's own points
 * (for a beat passed twice, the last value). */
export function ctlStroke(base: BendPoint[], stroke: { beat: number; semis: number }[]): BendPoint[] {
  if (!stroke.length) return base;
  const beats = stroke.map((s) => s.beat);
  const lo = Math.min(...beats), hi = Math.max(...beats);
  const by = new Map(stroke.map((s) => [s.beat, s.semis]));
  const out = base.filter((p) => p.beat < lo || p.beat > hi);
  for (const [beat, semis] of by) out.push({ beat, semis, shape: "line" });
  return out.sort((a, b) => a.beat - b.beat);
}

/** One lane's whole curve as one command line (one undo step). */
export function ctlLine(c: ClipAt, name: string, points: BendPoint[]): string {
  if (!points.length) return rollLine(c, `lane ${name} clear`);
  return rollLine(c, `lane ${name} points ${pointsText(points)}`);
}

// ------------------------------------------------------------------ the note tools
// chop, arp, strum, legato, humanize, transpose and flip: each is one `roll` command
// (editor/model/src/commands/roll/tools.rs) on the selected notes, or on all when none is.

export type ArpDir = "up" | "down" | "updown" | "random";
/** Strum offset and humanize size for the Amount list: ticks of start, and velocity. */
export const AMOUNTS: { label: string; strum: number; time: number; vel: number }[] = [
  { label: "Low", strum: 3, time: 1, vel: 5 },
  { label: "Mid", strum: 6, time: 2, vel: 10 },
  { label: "High", strum: 12, time: 4, vel: 20 },
];

export type ToolCtx = { ids: number[] | "all"; grid: number; amount: number; seed: number };
/** The entries of the Tools list, in order. */
export const NOTE_TOOLS: { label: string; gesture: (c: ToolCtx) => Gesture }[] = [
  { label: "Chop in 2", gesture: (c) => ({ kind: "chop", ids: c.ids, parts: 2 }) },
  { label: "Chop in 4", gesture: (c) => ({ kind: "chop", ids: c.ids, parts: 4 }) },
  { label: "Chop in 8", gesture: (c) => ({ kind: "chop", ids: c.ids, parts: 8 }) },
  { label: "Chop by snap", gesture: (c) => ({ kind: "chop", ids: c.ids, grid: c.grid }) },
  { label: "Arp up", gesture: (c) => ({ kind: "arp", ids: c.ids, dir: "up", rate: c.grid }) },
  { label: "Arp down", gesture: (c) => ({ kind: "arp", ids: c.ids, dir: "down", rate: c.grid }) },
  { label: "Arp up-down", gesture: (c) => ({ kind: "arp", ids: c.ids, dir: "updown", rate: c.grid }) },
  { label: "Arp random", gesture: (c) => ({ kind: "arp", ids: c.ids, dir: "random", rate: c.grid, seed: c.seed }) },
  { label: "Strum up", gesture: (c) => ({ kind: "strum", ids: c.ids, by: AMOUNTS[c.amount].strum, dir: "up" }) },
  { label: "Strum down", gesture: (c) => ({ kind: "strum", ids: c.ids, by: AMOUNTS[c.amount].strum, dir: "down" }) },
  { label: "Legato", gesture: (c) => ({ kind: "legato", ids: c.ids }) },
  { label: "Humanize", gesture: (c) => ({ kind: "humanize", ids: c.ids, time: AMOUNTS[c.amount].time, vel: AMOUNTS[c.amount].vel, seed: c.seed }) },
  { label: "Up a semitone", gesture: (c) => ({ kind: "transpose", ids: c.ids, semis: 1, octs: 0 }) },
  { label: "Down a semitone", gesture: (c) => ({ kind: "transpose", ids: c.ids, semis: -1, octs: 0 }) },
  { label: "Up an octave", gesture: (c) => ({ kind: "transpose", ids: c.ids, semis: 0, octs: 1 }) },
  { label: "Down an octave", gesture: (c) => ({ kind: "transpose", ids: c.ids, semis: 0, octs: -1 }) },
  { label: "Flip pitch", gesture: (c) => ({ kind: "flip", ids: c.ids, axis: "pitch" }) },
  { label: "Flip time", gesture: (c) => ({ kind: "flip", ids: c.ids, axis: "time" }) },
];

/** Where the picked notes are after a tool that keeps every note (legato, transpose, flip), so
 *  the selection can follow them. Other tools make or move notes: null (the selection clears). */
export function followTool(notes: Note[], ids: number[], g: Gesture): { start: number; midi: number }[] | null {
  const picked = ids.map((i) => notes[i]).filter(Boolean);
  if (!picked.length) return null;
  switch (g.kind) {
    case "legato":
      return picked.map((n) => ({ start: n.start, midi: n.midi }));
    case "transpose":
      return picked.map((n) => ({ start: n.start, midi: n.midi + g.semis + 12 * g.octs }));
    case "flip": {
      if (g.axis === "pitch") {
        const lo = Math.min(...picked.map((n) => n.midi)), hi = Math.max(...picked.map((n) => n.midi));
        return picked.map((n) => ({ start: n.start, midi: lo + hi - n.midi }));
      }
      const lo = Math.min(...picked.map((n) => n.start)), hi = Math.max(...picked.map((n) => n.start + n.len));
      return picked.map((n) => ({ start: lo + hi - (n.start + n.len), midi: n.midi }));
    }
    default:
      return null;
  }
}
