// The mixer view's logic with no page in it (so node can test it): the strips in song order, the
// fader taper, the meter ballistics and the command lines each gesture sends. The panel itself is
// mixer.ts.

import { KINDS, current, valueOf, type Info, type InstSong } from "../rack/instrument_model.ts";

export type SongTrack = {
  name: string;
  kind: string;
  group: string;
  volume_db: number;
  pan: number;
  mute: boolean;
  frozen?: string;
  /** A level in dB, or `{ db, pre: true }` for a send taken before the fader. */
  sends?: Record<string, number | { db: number; pre?: boolean }>;
  sidechain?: Record<string, unknown> | null;
  fx?: string[];
  polarity?: boolean;
  stereo_sep?: number;
  output_of?: { plugin?: string; bus?: number } | null;
  instrument?: string;
  layer?: { track: string }[];
};
export type SongPlugin = {
  name?: string; format?: string; multi_out?: boolean; key_from?: string;
  /** A built-in instrument's id (`builtin:synth`), preset, samples and the values set on it. */
  id?: string; preset?: string; samples?: string[]; state?: string; params?: { id: number; name?: string; value: number }[];
};
export type SongFile = { tracks: SongTrack[]; plugins?: Record<string, SongPlugin> };

/** The timeline's track colors (main.ts PALETTE): a strip has the color of its track's row. */
export const PALETTE = ["#5b8def", "#e0864a", "#56b37f", "#c46fd1", "#d4b13f", "#4fb6c4", "#e06374", "#8f9bd8", "#9bc25a", "#c99567"];

export type Insert = { name: string; text: string; bypass: boolean; key?: string };
/** A plugin on a strip: `at` is the word the commands use for it (`instrument` or the effect's number). */
/** A plugin on a strip. `keyable` is false for a built-in instrument, which has no side-chain input. */
export type PluginUse = { key: string; name: string; at: string; multi: boolean; keyFrom: string; keyable: boolean };
export type Send = { to: string; db: number; pre: boolean };
export type Sidechain = { from: string; depth_db?: number; attack_ms?: number; release_ms?: number };

export type Strip = {
  name: string;
  kind: "track" | "group" | "return" | "master";
  /** 0 for a strip outside any group; a track inside a group is one deeper. */
  depth: number;
  color: string;
  volume_db: number;
  pan: number;
  mute: boolean;
  frozen: boolean;
  group: string;
  inserts: Insert[];
  sends: Send[];
  sidechain: Sidechain | null;
  polarity: boolean;
  stereo_sep: number;
  plugins: PluginUse[];
  /** The tracks this strip takes a key from: its sidechain, its comp or gate, its plugins. */
  keysFrom: string[];
  /** The track whose plugin this strip plays an extra output of ("" for any other strip). */
  outputFrom: string;
  /** The player mixes this strip's sound as its own output: it has a meter and can be soloed. A
   *  track inside a group is mixed inside the group's output. */
  output: boolean;
  /** The instrument the track plays, as the strip's instrument slot shows it; null for none. */
  inst: InstSlot | null;
};

// ------------------------------------------------------------------ the instrument slot

/** What a strip's instrument slot shows: the instrument's name and, under `detail`, the synth's
 *  preset or the sampler's sample. */
export type InstSlot = { kind: "synth" | "drums" | "sampler" | "plugin" | "instrument"; name: string; detail: string };

/** The instrument slot of `track`, or null when the track plays samples or is a layer of other
 *  tracks (it has no instrument of its own). */
export function instSlot(song: SongFile | null, track: string): InstSlot | null {
  const c = current(song as InstSong | null, track);
  if (c.kind === "samples" || c.kind === "layer") return null;
  if (c.kind === "plugin") {
    const key = song?.tracks.find((x) => x.name === track)?.instrument ?? "";
    return { kind: "plugin", name: c.name || key, detail: "" };
  }
  // an instrument by name (docs/instrument_files.md)
  if (c.kind === "instrument") return { kind: "instrument", name: c.name || c.id, detail: "" };
  const k = KINDS.find((x) => x.kind === c.kind);
  if (!k) return null;
  const detail = c.kind === "synth" ? c.preset || "Default" : c.kind === "sampler" ? c.samples[0] ?? "" : "";
  return { kind: c.kind, name: k.label, detail };
}

/** What a click on the slot opens: the synth's window, the plugin's own window, or the instrument
 *  panel (drum sampler and sampler). */
export type SlotAction = "synth window" | "plugin window" | "instrument panel";

export function slotAction(s: InstSlot): SlotAction {
  return s.kind === "synth" ? "synth window" : s.kind === "plugin" ? "plugin window" : "instrument panel";
}

/** How much room the instrument part takes on every strip, so the parts under it line up across
 *  strips: `wave` when a strip shows a synth (picture and row), `row` when strips show only a row,
 *  `none` when no strip has an instrument. */
export function slotSpace(list: Strip[]): "wave" | "row" | "none" {
  if (list.some((s) => s.inst?.kind === "synth")) return "wave";
  return list.some((s) => s.inst) ? "row" : "none";
}

/** The synth parameters that draw oscillator A, by name (instruments/src/synth/mod.rs). */
export const OSC_A = { mode: "A mode", shape: "A shape", table: "A table", pos: "A position", pw: "A pulse width" } as const;
export type OscA = { mode: number; shape: number; table: number; pos: number; pw: number };

/** Oscillator A of a synth track as it plays now: the values set on the track, else the preset's,
 *  else the defaults (`info` is `builtin_instrument` for the track's preset). Null for a track that
 *  doesn't play the synth or an `info` without those parameters. */
export function oscA(song: SongFile | null, track: string, info: Info): OscA | null {
  const c = current(song as InstSong | null, track);
  if (c.kind !== "synth") return null;
  const out: Partial<OscA> = {};
  for (const [k, name] of Object.entries(OSC_A) as [keyof OscA, string][]) {
    const p = info.params.find((q) => q.name === name);
    if (!p) return null;
    out[k] = valueOf(c, info, p);
  }
  return out as OscA;
}

/** An SVG path of `points` (one cycle, -1 to 1) drawn `cycles` times across a `w` by `h` box, the
 *  top of the box +1. */
export function wavePath(points: number[], w: number, h: number, cycles = 2): string {
  const n = points.length;
  if (!n) return "";
  const r = (x: number) => String(Math.round(x * 10) / 10);
  const mid = h / 2;
  const amp = h * 0.4;
  const parts: string[] = [];
  const total = n * cycles;
  for (let i = 0; i <= total; i++) {
    const v = Math.max(-1, Math.min(1, points[i % n] || 0));
    parts.push(`${i ? "L" : "M"}${r((i / total) * w)} ${r(mid - v * amp)}`);
  }
  return parts.join("");
}

// ------------------------------------------------------------------ strips

/** Strips in song order: groups with their tracks under them, then the returns, then the master. */
export function strips(song: SongFile | null): Strip[] {
  if (!song) return [];
  const t = song.tracks;
  const idx = new Map(t.map((x, i) => [x.name, i]));
  const kids = new Map<string, SongTrack[]>();
  for (const x of t) if (x.group && idx.has(x.group)) kids.set(x.group, [...(kids.get(x.group) || []), x]);
  const first = new Map<string, number>();
  const firstOf = (n: string): number => {
    const seen = first.get(n);
    if (seen != null) return seen;
    first.set(n, idx.get(n)!); // a loop of groups can't come back round to here
    const v = Math.min(idx.get(n)!, ...(kids.get(n) || []).map((k) => firstOf(k.name)));
    first.set(n, v);
    return v;
  };
  const byFirst = (a: SongTrack, b: SongTrack) => firstOf(a.name) - firstOf(b.name);
  const top = t.filter((x) => !x.group || !idx.has(x.group)).sort(byFirst);
  const out: Strip[] = [];
  const returns: Strip[] = [];
  const pluginWord = (spec: string) => {
    const w = spec.trim().split(/\s+/);
    return w[0] === "plugin" ? w[1] || "" : "";
  };
  const usesOf = (x: SongTrack): PluginUse[] => {
    const use = (key: string, at: string): PluginUse[] => {
      const p = song.plugins?.[key];
      return p ? [{ key, name: p.name || key, at, multi: p.multi_out === true, keyFrom: p.key_from || "", keyable: p.format !== "builtin" }] : [];
    };
    return [...(x.instrument ? use(x.instrument, "instrument") : []), ...(x.fx || []).flatMap((f, i) => (pluginWord(f) ? use(pluginWord(f), String(i + 1)) : []))];
  };
  const outputFrom = (x: SongTrack): string => {
    const p = x.output_of?.plugin;
    return (p && t.find((o) => usesOf(o).some((u) => u.key === p))?.name) || "";
  };
  const keysOf = (x: SongTrack): string[] => {
    const sc = sidechainOf(x.sidechain);
    return [...(sc ? [sc.from] : []), ...(x.fx || []).flatMap((f) => insert(f).key ?? []), ...usesOf(x).flatMap((u) => u.keyFrom || [])];
  };
  const make = (x: SongTrack, depth: number, color: string): Strip => ({
    name: x.name,
    kind: x.kind === "group" || x.kind === "return" ? x.kind : "track",
    depth,
    color,
    volume_db: x.volume_db,
    pan: x.pan,
    mute: x.mute,
    frozen: !!x.frozen,
    group: x.group && idx.has(x.group) ? x.group : "",
    inserts: (x.fx || []).map(insert),
    sends: Object.entries(x.sends || {}).map(([to, v]) => (typeof v === "object" && v ? { to, db: Number(v.db), pre: v.pre === true } : { to, db: Number(v), pre: false })),
    sidechain: sidechainOf(x.sidechain),
    polarity: x.polarity === true,
    stereo_sep: x.stereo_sep ?? 0,
    plugins: usesOf(x),
    keysFrom: keysOf(x),
    outputFrom: outputFrom(x),
    output: depth === 0,
    inst: x.kind === "group" || x.kind === "return" ? null : instSlot(song, x.name),
  });
  const add = (x: SongTrack, depth: number, color: string, into: Strip[], seen: Set<string>) => {
    if (seen.has(x.name)) return;
    seen.add(x.name);
    into.push(make(x, depth, color));
    for (const k of (kids.get(x.name) || []).sort(byFirst)) add(k, depth + 1, color, into, seen);
  };
  const seen = new Set<string>();
  top.forEach((x, i) => add(x, 0, PALETTE[i % PALETTE.length], x.kind === "return" ? returns : out, seen));
  return [...out, ...returns, MASTER];
}

export const MASTER: Strip = {
  name: "Master", kind: "master", depth: 0, color: "#c9ced6", volume_db: 0, pan: 0, mute: false, frozen: false, group: "",
  inserts: [], sends: [], sidechain: null, polarity: false, stereo_sep: 0, plugins: [], keysFrom: [], outputFrom: "", output: true, inst: null,
};

function sidechainOf(sc: SongTrack["sidechain"]): Sidechain | null {
  if (!sc || typeof sc.from !== "string" || !sc.from) return null;
  const n = (v: unknown) => (typeof v === "number" ? v : undefined);
  return { from: sc.from, depth_db: n(sc.depth_db), attack_ms: n(sc.attack_ms), release_ms: n(sc.release_ms) };
}

// ------------------------------------------------------------------ sidechain values

/** A sidechain value the strip can drag: its song key, label, range, unit, default and scale. */
export type DuckValue = { key: "depth_db" | "attack_ms" | "release_ms"; label: string; lo: number; hi: number; unit: string; def: number; log: boolean };

/** The song's ranges and defaults (model/src/song.rs, `SIDECHAIN_DEFAULTS` and the checks). */
export const DUCK_VALUES: DuckValue[] = [
  { key: "depth_db", label: "Depth", lo: 0, hi: 48, unit: "dB", def: 6, log: false },
  { key: "attack_ms", label: "Attack", lo: 0.1, hi: 100, unit: "ms", def: 1, log: true },
  { key: "release_ms", label: "Release", lo: 5, hi: 2000, unit: "ms", def: 120, log: true },
];

/** The value a sidechain has, or its default. */
export function duckValue(sc: Sidechain, v: DuckValue): number {
  return sc[v.key] ?? v.def;
}

/** Position 0 to 1 on the rail; attack and release on a log scale. */
export function duckToPos(v: DuckValue, x: number): number {
  const c = Math.min(v.hi, Math.max(v.lo, x));
  return v.log ? Math.log(c / v.lo) / Math.log(v.hi / v.lo) : (c - v.lo) / (v.hi - v.lo);
}

/** The value at a rail position, rounded as the strip shows it. */
export function posToDuck(v: DuckValue, p: number): number {
  const q = Math.min(1, Math.max(0, p));
  const x = v.log ? v.lo * Math.pow(v.hi / v.lo, q) : v.lo + q * (v.hi - v.lo);
  const step = x < 1 ? 0.1 : x < 20 ? 0.5 : 1;
  return Math.min(v.hi, Math.max(v.lo, Math.round(Math.round(x / step) * step * 10) / 10));
}

export function duckText(v: DuckValue, x: number): string {
  return `${Math.round(x * 10) / 10} ${v.unit}`;
}

/** An effect chain entry (`ott 35% bypass`): its name, and whether it is bypassed. */
export function insert(text: string): Insert {
  const w = text.trim().split(/\s+/);
  const bypass = w.length > 1 && w[w.length - 1] === "bypass";
  const key = w.find((x) => x.startsWith("key="))?.slice(4);
  return { name: w[0] || "", text: text.trim(), bypass, ...(key && key !== "none" ? { key } : {}) };
}

/** The groups track `name` can be routed to: not itself, nothing below it, and none for a return. */
export function routes(list: Strip[], name: string): string[] {
  const me = list.find((s) => s.name === name);
  if (!me || me.kind === "return" || me.kind === "master") return [];
  const below = new Set<string>([name]);
  for (let grew = true; grew; ) {
    grew = false;
    for (const s of list) if (s.group && below.has(s.group) && !below.has(s.name)) below.add(s.name), (grew = true);
  }
  return list.filter((s) => s.kind === "group" && !below.has(s.name)).map((s) => s.name);
}

/** The tracks that can key a sidechain on `name`: any other track or group (a return can't key). */
export function keys(list: Strip[], name: string): string[] {
  return list.filter((s) => (s.kind === "track" || s.kind === "group") && s.name !== name).map((s) => s.name);
}

/** The returns `name` has no send to yet. */
export function freeReturns(list: Strip[], name: string): string[] {
  const me = list.find((s) => s.name === name);
  if (!me || me.kind === "return" || me.kind === "master") return [];
  const has = new Set(me.sends.map((s) => s.to));
  return list.filter((s) => s.kind === "return" && !has.has(s.name)).map((s) => s.name);
}

/** The tracks that can key an effect on `name`: a keyed effect takes letters, digits, `_` and `-`
 *  in a track name, and a track that `name` feeds would make a loop. */
export function effectKeys(list: Strip[], name: string): string[] {
  return keys(list, name).filter((k) => /^[A-Za-z0-9_-]{1,64}$/.test(k) && !feeds(list, name, k));
}

/** Whether `from` feeds `to`, through its output group, a send, a key or a plugin output (a strip
 *  feeds itself). */
export function feeds(list: Strip[], from: string, to: string): boolean {
  const seen = new Set<string>();
  const walk = (n: string): boolean => {
    if (n === to) return true;
    if (seen.has(n)) return false;
    seen.add(n);
    const s = list.find((x) => x.name === n);
    const next = list.filter((x) => x.keysFrom.includes(n) || x.outputFrom === n).map((x) => x.name);
    return !!s && [...(s.group ? [s.group] : []), ...s.sends.map((x) => x.to), ...next].some(walk);
  };
  return walk(from);
}

/** What `name` can still send to: every other track that doesn't feed back into it (a send that
 *  would make a loop is refused by the model). */
export function freeTargets(list: Strip[], name: string): string[] {
  const me = list.find((s) => s.name === name);
  if (!me || me.kind === "master") return [];
  const has = new Set(me.sends.map((s) => s.to));
  return list.filter((s) => s.kind !== "master" && !feeds(list, s.name, name) && !has.has(s.name)).map((s) => s.name);
}

// ------------------------------------------------------------------ faders

export const FADER_MIN_DB = -60; // at the bottom the fader reads -inf and the track is at -120 dB
export const FADER_MAX_DB = 6;
export const UNITY = 0.75; // where 0 dB sits on the fader, 0 (bottom) to 1 (top)
const CURVE = 1.8;
export const SILENT_DB = -120;

/** dB to a fader position, 0 (bottom) to 1 (top): a steep run down from 0 dB, +6 dB at the top. */
export function dbToPos(db: number): number {
  if (!(db > FADER_MIN_DB)) return 0;
  if (db >= FADER_MAX_DB) return 1;
  if (db >= 0) return UNITY + ((1 - UNITY) * db) / FADER_MAX_DB;
  return UNITY * (1 - Math.pow(-db / -FADER_MIN_DB, 1 / CURVE));
}

/** A fader position to dB: -inf at the bottom. */
export function posToDb(p: number): number {
  if (!(p > 0)) return -Infinity;
  if (p >= 1) return FADER_MAX_DB;
  if (p >= UNITY) return ((p - UNITY) / (1 - UNITY)) * FADER_MAX_DB;
  return FADER_MIN_DB * Math.pow(1 - p / UNITY, CURVE);
}

/** The dB the song gets for a fader value: to 0.1 dB, and -120 for the bottom. */
export function commitDb(db: number): number {
  if (!isFinite(db) || db <= SILENT_DB) return SILENT_DB;
  return Math.round(Math.min(FADER_MAX_DB, db) * 10) / 10;
}

/** The fader position while dragging: `start` plus the pointer's move, a tenth as far when fine. */
export function dragPos(start: number, move: number, fine: boolean): number {
  return Math.min(1, Math.max(0, start + (fine ? move / 10 : move)));
}

export function dbText(db: number): string {
  if (!isFinite(db) || db <= SILENT_DB) return "-inf";
  const r = Math.round(db * 10) / 10;
  return (r > 0 ? "+" : "") + r.toFixed(1);
}

/** Where the master volume slider's level is kept on this PC. It is a listening level, not part of any song. */
export const LISTEN_KEY = "master.listen_db";

/** The listening level from what was stored: 0 dB (the song as it is) unless it is a number inside the fader's range. */
export function parseListen(stored: string | null): number {
  const n = stored == null || stored.trim() === "" ? NaN : Number(stored);
  if (!isFinite(n)) return 0;
  return n <= SILENT_DB ? SILENT_DB : Math.min(FADER_MAX_DB, n);
}

export const stereoToPos = (percent: number) => (percent + 100) / 200;
export const posToStereo = (p: number) => Math.round(p * 200 - 100);
export const stereoText = (percent: number) => `${percent > 0 ? "+" : ""}${Math.round(percent)}%`;

export function panText(pan: number): string {
  const p = Math.round(Math.abs(pan) * 100);
  return p === 0 ? "C" : (pan < 0 ? "L" : "R") + p;
}

/** A pan value from a drag: to 0.01, with a small hold at the center unless fine. */
export function commitPan(pan: number, fine = false): number {
  const c = Math.min(1, Math.max(-1, pan));
  if (!fine && Math.abs(c) < 0.03) return 0;
  return Math.round(c * 100) / 100;
}

// ------------------------------------------------------------------ meters

export const METER_MIN_DB = -60;
export const METER_MAX_DB = 6;
/** How fast a meter falls, in dB per second, and how long the peak line holds, in seconds. */
export const FALL_DB_S = 24;
export const HOLD_S = 1.5;

export function ampToDb(a: number): number {
  return a > 0 ? 20 * Math.log10(a) : -Infinity;
}

/** 0 to 1 along a meter from -60 dB to +6 dB. */
export function meterPos(db: number): number {
  if (!(db > METER_MIN_DB)) return 0;
  return Math.min(1, (db - METER_MIN_DB) / (METER_MAX_DB - METER_MIN_DB));
}

/** One meter's state: it jumps up to a new peak and falls back; a line holds the highest peak. */
export class Meter {
  db = -Infinity;
  hold = -Infinity;
  /** Went over 0 dB since the last `reset`; the page shows it until the strip is clicked. */
  clip = false;
  private age = 0;

  /** `peak` is the highest sample (linear) since the last call and `dt` the seconds since then. */
  update(peak: number, dt: number) {
    const now = ampToDb(peak);
    this.db = Math.max(now, this.db - FALL_DB_S * dt);
    if (this.db < METER_MIN_DB - 20) this.db = -Infinity;
    if (peak > 1) this.clip = true;
    this.age += dt;
    if (now >= this.hold) {
      this.hold = now;
      this.age = 0;
    } else if (this.age > HOLD_S) {
      this.hold = Math.max(this.db, this.hold - FALL_DB_S * dt);
    }
  }

  reset() {
    this.clip = false;
    this.hold = -Infinity;
  }
}

export function lufsText(lufs: number | null): string {
  return lufs == null || !isFinite(lufs) ? "-inf" : lufs.toFixed(1);
}

// ------------------------------------------------------------------ commands

/** A command word as the command line needs it: names with spaces or quotes get quoted. */
export function word(s: string): string {
  return /^[^\s"'\\]+$/.test(s) ? s : `"${s.replace(/(["\\])/g, "\\$1")}"`;
}

const g = (n: number) => String(Math.round(n * 1000) / 1000);

export const cmd = {
  volume: (track: string, db: number) => `track set ${word(track)} vol=${g(commitDb(db))}`,
  pan: (track: string, pan: number) => `track set ${word(track)} pan=${g(pan)}`,
  mute: (track: string, on: boolean) => `track set ${word(track)} ${on ? "mute" : "unmute"}`,
  polarity: (track: string, on: boolean) => `track set ${word(track)} polarity=${on ? "on" : "off"}`,
  stereo: (track: string, percent: number) => `track set ${word(track)} stereo=${g(Math.round(percent))}`,
  /** `at` is the effect's number or `instrument`; no key takes it off. */
  fxKey: (track: string, at: string | number, key: string | null) => `fx ${word(track)} key ${at} ${key ? word(key) : "off"}`,
  outputs: (track: string, at: string, on: boolean) => `outputs ${word(track)} ${at} ${on ? "on" : "off"}`,
  route: (track: string, group: string) => `track set ${word(track)} group=${group ? word(group) : "none"}`,
  send: (track: string, to: string, db: number | null) =>
    `send ${word(track)} ${word(to)} ${db == null ? "off" : g(Math.min(6, Math.max(-120, Math.round(db * 10) / 10)))}`,
  /** Before the fader (`pre`) or after it; the level stays. */
  sendMode: (track: string, to: string, pre: boolean) => `send ${word(track)} ${word(to)} ${pre ? "pre" : "post"}`,
  /** Keeps the depth, attack and release the track has: setting a sidechain replaces them all. */
  sidechain: (track: string, from: string | null, keep: Sidechain | null = null) => {
    if (!from) return `sidechain ${word(track)} off`;
    const v: string[] = [];
    if (keep?.depth_db != null) v.push(`depth=${g(keep.depth_db)}dB`);
    if (keep?.attack_ms != null) v.push(`attack=${g(keep.attack_ms)}ms`);
    if (keep?.release_ms != null) v.push(`release=${g(keep.release_ms)}ms`);
    return `sidechain ${word(track)} from ${word(from)}${v.length ? " " + v.join(" ") : ""}`;
  },
  /** One sidechain value changed, the others kept: still one `sidechain` line. */
  sidechainValue: (track: string, sc: Sidechain, key: DuckValue["key"], value: number) =>
    cmd.sidechain(track, sc.from, { ...sc, [key]: value }),
  /** `n` counts from 1, as the chain lists them. */
  fxAdd: (track: string, effect: string) => `fx ${word(track)} add ${word(effect)}`,
  fxRemove: (track: string, n: number) => `fx ${word(track)} remove ${n}`,
  fxBypass: (track: string, n: number, bypass: boolean) => `fx ${word(track)} ${bypass ? "bypass" : "enable"} ${n}`,
  fxMove: (track: string, from: number, to: number) => `fx ${word(track)} move ${from} to ${to}`,
};

/** Where an effect goes when it is dropped in gap `gap` (0 is above the first effect, `length`
 *  below the last) of a chain of `length`: its new place counting from 1, or null if it stays. */
export function moveTarget(from: number, gap: number, length: number): number | null {
  const g0 = Math.min(length, Math.max(0, gap));
  const to = g0 > from ? g0 - 1 : g0;
  return to === from ? null : to + 1;
}
