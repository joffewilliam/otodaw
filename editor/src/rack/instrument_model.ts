// The instrument panel's logic with no page in it (so node can test it): which instrument a track
// plays, the command lines that choose one, set a preset, a sample, a pad or a value, and how
// values show. The panel is instrument.ts; the commands are in docs/guide/synth.md
// ("Built-in instruments").

import { fxLane, type RecLane } from "../mixer/autorec_model.ts";

export type Kind ="synth" | "drums" | "sampler";
export const KINDS: { kind: Kind; label: string }[] = [
  { kind: "synth", label: "Synth" },
  { kind: "drums", label: "Drums" },
  { kind: "sampler", label: "Sampler" },
];
export const PADS = 16;

/**
 * An instrument that loads by name; `id` is its song id without `builtin:` (`inst:grand_piano`).
 * A synth preset is one too: its `id` is `synth` and `preset` is the preset.
 */
export type Named = { name: string; id: string; preset?: string };
/** The named instruments of one family (`named_instruments`), families and names in name order. */
export type Family = { family: string; items: Named[] };

export type Param = { id: number; name: string; unit: string; min: number; max: number; default: number; steps: number; group: string };
/** `preset_groups`: the presets by group, in the instrument's order (the synth has them). */
export type Info = { params: Param[]; presets: string[]; values: number[]; preset_groups?: { group: string; presets: string[] }[] };

type PluginTable = { name?: string; id?: string; format?: string; state?: string; preset?: string; samples?: string[]; params?: { id: number; name?: string; value: number }[] };
/** A layer link as the song file holds it: keys at their defaults are left out. */
export type LinkSong = { track: string; db?: number; low?: number; high?: number; vel_low?: number; vel_high?: number };
export type ArpSong = { mode?: string; rate?: string; gate?: number; octaves?: number; seed?: number };
export type InstSong = {
  tracks: { name: string; kind?: string; instrument?: string; frozen?: unknown; layer?: LinkSong[]; arp?: ArpSong }[];
  plugins?: Record<string, PluginTable>;
  samples?: Record<string, unknown> | string[];
};

/** What a track plays its note clips with. */
export type Current =
  | { kind: "samples" }
  | { kind: "layer" }
  | { kind: "plugin"; name: string; state: string }
  | { kind: Kind; preset: string; samples: string[]; set: Map<number, number> }
  | { kind: "instrument"; id: string; name: string; preset: string; samples: string[]; set: Map<number, number> };

export function current(song: InstSong | null, track: string): Current {
  const t = song?.tracks.find((x) => x.name === track);
  if (t?.layer?.length) return { kind: "layer" };
  const p = t?.instrument ? song?.plugins?.[t.instrument] : undefined;
  if (!p) return { kind: "samples" };
  if (p.format !== "builtin") return { kind: "plugin", name: p.name ?? "", state: p.state ?? "" };
  const id = (p.id ?? "").replace(/^builtin:/, "");
  const rest = { preset: p.preset ?? "", samples: [...(p.samples ?? [])], set: new Map((p.params ?? []).map((q) => [q.id, q.value])) };
  // an instrument with a name: every built-in id that is not one of the three kinds
  if (!KINDS.some((k) => k.kind === id)) return { kind: "instrument", id, name: p.name ?? "", ...rest };
  return { kind: id as Kind, ...rest };
}

/** What `builtin_instrument` is asked for: the kind word, or a named instrument's id. */
export function infoKind(cur: Current): string {
  return cur.kind === "instrument" ? cur.id : cur.kind;
}

/** A family as the list shows it: `piano` -> `Piano`. */
export function familyLabel(family: string): string {
  return family ? family[0].toUpperCase() + family.slice(1) : "Other";
}

/**
 * The instrument list's groups: the families, and the track's own instrument first on its own when
 * it is not among them (it is not installed), so the list still shows what the track has.
 */
export function nameGroups(families: Family[], cur: Current): { label: string; items: Named[] }[] {
  const out = families.filter((f) => f.items.length).map((f) => ({ label: familyLabel(f.family), items: f.items }));
  // an SFZ file is not in the list: the SFZ button shows it
  if (cur.kind === "instrument" && sfzPath(cur) == null && !families.some((f) => f.items.some((n) => n.id === cur.id))) {
    out.unshift({ label: "Not installed", items: [{ name: cur.name || cur.id, id: cur.id }] });
  }
  return out;
}

/** `n` is what the track plays now: the instrument with that id, or the synth on that preset. */
export function isCurrent(n: Named, cur: Current): boolean {
  if (n.preset) return cur.kind === "synth" && n.id === "synth" && cur.preset === n.preset;
  return cur.kind === "instrument" && cur.id === n.id;
}

/**
 * The preset list's groups: the instrument's own groups, with any preset they leave out after
 * them, or one group without a label when the instrument has no groups.
 */
export function presetGroups(info: Info): { label: string; items: string[] }[] {
  const out = (info.preset_groups ?? []).filter((g) => g.presets.length).map((g) => ({ label: g.group, items: g.presets }));
  if (!out.length) return info.presets.length ? [{ label: "", items: info.presets }] : [];
  const rest = info.presets.filter((p) => !out.some((g) => g.items.includes(p)));
  if (rest.length) out.push({ label: "Other", items: rest });
  return out;
}

/** The SFZ file the track plays (`builtin:sfz:<path>`), or null when it plays something else. */
export function sfzPath(cur: Current): string | null {
  return cur.kind === "instrument" && cur.id.startsWith("sfz:") ? cur.id.slice(4) : null;
}

/** The folder of an SFZ file's path: where the file picker starts. */
export function sfzFolder(path: string): string {
  const i = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  return i > 0 ? path.slice(0, i) : "";
}

/** Play the SFZ file at `path` (a full path; backslashes are kept as forward slashes). */
export function sfzLine(track: string, path: string): string {
  return `track set ${word(track)} instrument=sfz:"${path.replace(/\\/g, "/").replace(/"/g, '\\"')}"`;
}

/** Choose an instrument by its name. */
export function nameLine(track: string, name: string): string {
  return `track set ${word(track)} instrument="${name.replace(/"/g, '\\"')}"`;
}

/**
 * What the open panel shows for `track`: the instrument, its preset, samples and set values and the
 * song's sample names. The panel builds itself again when this changes (another panel, the agent or
 * undo changed the song), and not for other changes.
 */
export function panelKey(song: InstSong | null, track: string): string {
  const c = current(song, track);
  const sets = c.kind === "samples" || c.kind === "plugin" || c.kind === "layer" ? [] : [...c.set].sort((a, b) => a[0] - b[0]);
  // the sampler's slice settings: a change to them (here, undo, the agent) builds the panel again
  const smp = c.kind === "sampler" ? c.samples[0] ?? "" : "";
  const d = song?.samples;
  const slices = smp && d && !Array.isArray(d) ? ((d[smp] as { slices?: unknown } | undefined)?.slices ?? []) : [];
  return JSON.stringify([c.kind, "id" in c ? c.id : "", "preset" in c ? c.preset : "", "samples" in c ? c.samples : [], "name" in c ? c.name : "", "state" in c ? c.state : "", sets, sampleNames(song), slices, links(song, track), arpOf(song, track), layerChoices(song, track)]);
}

/** The song's sample names. */
export function sampleNames(song: InstSong | null): string[] {
  const s = song?.samples;
  if (!s) return [];
  return Array.isArray(s) ? s : Object.keys(s);
}

/** A command word: quoted when it has a space. */
export function word(s: string): string {
  return /[\s"=]/.test(s) ? `"${s.replace(/"/g, '\\"')}"` : s;
}

/** Choose what the track plays: samples, or a built-in instrument (a new one starts clean). */
export function chooseLine(track: string, kind: Kind | "samples"): string {
  return `track set ${word(track)} instrument=${kind === "samples" ? "none" : kind}`;
}

export function presetLine(track: string, preset: string): string {
  return `fx ${word(track)} set instrument preset=${word(preset || "none")}`;
}

export function sampleLine(track: string, sample: string): string {
  return `fx ${word(track)} set instrument sample=${word(sample || "none")}`;
}

/** Pad `i` (0-based) gets `sample` ("" = empty). */
export function padLine(track: string, i: number, sample: string): string {
  return `fx ${word(track)} set instrument pad${i + 1}=${word(sample || "none")}`;
}

/** Set a value, or back to the preset's with `null`. */
export function valueLine(track: string, p: Param, v: number | null): string {
  return `fx ${word(track)} set instrument ${word(p.name)}=${v == null ? "default" : num(v)}`;
}

/** The automation lane a built-in instrument value records into (`automate <track> <id> ... fx=instrument`). */
export function instrumentLane(track: string, p: Param): RecLane {
  return fxLane(track, p.id, "instrument");
}

/** A number as the command takes it: up to 6 significant digits. */
export function num(v: number): string {
  return String(Number(v.toPrecision(6)));
}

/** The value a parameter has now: set on the track, else the preset's, else its default. */
export function valueOf(cur: Current, info: Info, p: Param): number {
  if (cur.kind === "samples" || cur.kind === "plugin" || cur.kind === "layer") return p.default;
  return cur.set.get(p.id) ?? info.values[p.id] ?? p.default;
}

/** Clamp to the range and snap to whole steps. */
export function snap(p: Param, v: number): number {
  const c = Math.min(p.max, Math.max(p.min, v));
  if (p.steps > 0) {
    const step = (p.max - p.min) / p.steps;
    return p.min + Math.round((c - p.min) / step) * step;
  }
  return c;
}

/** Slider position 0..1 <-> value. Frequencies and times over a wide range move on a log scale. */
function logScale(p: Param): boolean {
  return p.steps === 0 && p.min > 0 && p.max / p.min >= 100;
}
export function toPos(p: Param, v: number): number {
  if (p.max === p.min) return 0;
  if (logScale(p)) return Math.log(v / p.min) / Math.log(p.max / p.min);
  return (v - p.min) / (p.max - p.min);
}
export function fromPos(p: Param, pos: number): number {
  const x = Math.min(1, Math.max(0, pos));
  return snap(p, logScale(p) ? p.min * Math.pow(p.max / p.min, x) : p.min + x * (p.max - p.min));
}

/** How a value shows: a choice's label for a stepped parameter whose unit lists them. */
export function show(p: Param, v: number): string {
  const labels = p.unit.includes(",") ? p.unit.split(",").map((s) => s.trim()) : null;
  if (p.steps > 0 && labels && labels.length === p.steps + 1) return labels[Math.round(v - p.min)] ?? num(v);
  if (p.steps === 1 && p.min === 0 && p.max === 1 && !p.unit) return v >= 0.5 ? "On" : "Off";
  const r = Math.abs(v) >= 100 ? Math.round(v) : Math.abs(v) >= 10 ? Math.round(v * 10) / 10 : Math.round(v * 100) / 100;
  return p.unit && !labels ? `${r} ${p.unit}` : String(r);
}

/** The parameter groups in the order the instrument lists them. */
export function groups(info: Info): string[] {
  const out: string[] = [];
  for (const p of info.params) if (!out.includes(p.group)) out.push(p.group);
  return out;
}

// ---- layer and arpeggiator (docs/guide/layers.md)

export const ARP_MODES = ["up", "down", "updown", "random", "played"];
export const ARP_RATES = ["1/4", "1/8", "1/8t", "1/16", "1/16t", "1/32", "1/32t"];
export type Arp = { mode: string; rate: string; gate: number; octaves: number; seed: number };
export type Link = { track: string; db: number; low: number; high: number; velLow: number; velHigh: number };

/** The arpeggiator of a track with the song file's defaults filled in, or null when it is off. */
export function arpOf(song: InstSong | null, track: string): Arp | null {
  const a = song?.tracks.find((x) => x.name === track)?.arp;
  if (!a || Object.keys(a).length === 0) return null;
  return { mode: a.mode ?? "up", rate: a.rate ?? "1/16", gate: a.gate ?? 0.8, octaves: a.octaves ?? 1, seed: a.seed ?? 0 };
}

/** The children of a layer track with the song file's defaults filled in. */
export function links(song: InstSong | null, track: string): Link[] {
  const ls = song?.tracks.find((x) => x.name === track)?.layer ?? [];
  return ls.map((l) => ({ track: l.track, db: l.db ?? 0, low: l.low ?? 0, high: l.high ?? 127, velLow: l.vel_low ?? 1, velHigh: l.vel_high ?? 127 }));
}

/** The tracks a layer on `track` can still take: instrument tracks that are not frozen and not in it yet. */
export function layerChoices(song: InstSong | null, track: string): string[] {
  const have = new Set(links(song, track).map((l) => l.track));
  return (song?.tracks ?? []).filter((t) => t.name !== track && t.instrument && !t.frozen && !t.layer?.length && !have.has(t.name)).map((t) => t.name);
}

/** Turn the arpeggiator on, or change one setting of it (`mode` and the others keep their values). */
export function arpLine(track: string, change: { mode?: string; rate?: string; gate?: number; octaves?: number; seed?: number }): string {
  const bits = [change.mode ?? "", change.rate != null ? `rate=${change.rate}` : "", change.gate != null ? `gate=${num(change.gate)}` : "",
    change.octaves != null ? `octaves=${change.octaves}` : "", change.seed != null ? `seed=${change.seed}` : ""].filter(Boolean);
  return `track arp ${word(track)} ${bits.join(" ")}`;
}

export function arpOffLine(track: string): string {
  return `track arp ${word(track)} off`;
}

/** The line that adds a child to a layer track. */
export function layerAddLine(track: string, child: string): string {
  return `track layer ${word(track)} add ${word(child)}`;
}

export function layerRemoveLine(track: string, child: string): string {
  return `track layer ${word(track)} remove ${word(child)}`;
}

/** The level in dB, the keys and the velocities of one child; a field left out stays as it is. */
export function layerSetLine(track: string, child: string, change: { db?: number; keys?: [number, number]; vel?: [number, number] }): string {
  const bits = [change.db != null ? `db=${num(change.db)}` : "", change.keys ? `keys=${change.keys[0]}-${change.keys[1]}` : "", change.vel ? `vel=${change.vel[0]}-${change.vel[1]}` : ""].filter(Boolean);
  return `track layer ${word(track)} set ${word(child)} ${bits.join(" ")}`;
}

/** Make a track a layer track with `child` in it. A track with an instrument gives it up first. */
export function layerStartLines(song: InstSong | null, track: string, child: string): string[] {
  const t = song?.tracks.find((x) => x.name === track);
  return [...(t?.instrument ? [chooseLine(track, "samples")] : []), layerAddLine(track, child)];
}

/** Leave the layer: the track plays samples again (or the instrument is chosen by the next line). */
export function layerOffLine(track: string): string {
  return `track layer ${word(track)} off`;
}
