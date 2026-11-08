// The mixer view's logic with no page in it (so node can test it): the strips in song order, the
// fader taper, the meter ballistics and the command lines each gesture sends. The panel itself is
// mixer.ts.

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
};
export type SongFile = { tracks: SongTrack[] };

/** The timeline's track colors (main.ts PALETTE): a strip has the color of its track's row. */
export const PALETTE = ["#5b8def", "#e0864a", "#56b37f", "#c46fd1", "#d4b13f", "#4fb6c4", "#e06374", "#8f9bd8", "#9bc25a", "#c99567"];

export type Insert = { name: string; text: string; bypass: boolean };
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
  /** The player mixes this strip's sound as its own output: it has a meter and can be soloed. A
   *  track inside a group is mixed inside the group's output. */
  output: boolean;
};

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
    output: depth === 0,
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
  inserts: [], sends: [], sidechain: null, output: true,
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
  return { name: w[0] || "", text: text.trim(), bypass };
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

/** Whether `from` feeds `to`, through its output group or a send (a strip feeds itself). */
export function feeds(list: Strip[], from: string, to: string): boolean {
  const seen = new Set<string>();
  const walk = (n: string): boolean => {
    if (n === to) return true;
    if (seen.has(n)) return false;
    seen.add(n);
    const s = list.find((x) => x.name === n);
    return !!s && [...(s.group ? [s.group] : []), ...s.sends.map((x) => x.to)].some(walk);
  };
  return walk(from);
}

/** What `name` can still send to: the returns, and the groups that don't feed back into it (a send
 *  that would make a loop is refused by the model). */
export function freeTargets(list: Strip[], name: string): string[] {
  const me = list.find((s) => s.name === name);
  if (!me || me.kind === "return" || me.kind === "master") return [];
  const has = new Set(me.sends.map((s) => s.to));
  return list.filter((s) => (s.kind === "return" || (s.kind === "group" && !feeds(list, s.name, name))) && !has.has(s.name)).map((s) => s.name);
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
