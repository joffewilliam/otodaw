// The value knobs of an insert or a plugin instrument, without the page (docs/editor.md, "Effect
// and plugin knobs"): what `knob_params` returns, each knob's range and text, the drag, the
// automation lane it records into and the command line a change sends. The panel is knobs.ts.
import { fxLane, type RecLane } from "./autorec_model.ts";
import { word } from "./model.ts";

/** A built-in effect's value (fx.rs): a number in lo..hi, or a choice. */
export type EffectParam = {
  name: string;
  lo: number | null;
  hi: number | null;
  unit: string;
  value: number | string;
  default: number | string;
  choices: string[];
  auto: boolean;
  /** The value takes whole numbers only (a stage count, look-ahead in ms): the knob snaps to them. */
  whole?: boolean;
  /** An on/off value (0 or 1), marked in the effect table: the panel shows a switch, not a knob. */
  switch?: boolean;
};
/** A hosted plugin's value, plain (`set`: the song sets it). */
export type PluginParam = {
  id: number;
  name: string;
  min: number;
  max: number;
  unit: string;
  steps: number;
  group: string;
  value: number;
  set: boolean;
};
export type EffectKnobs = { kind: "effect"; name: string; params: EffectParam[] };
export type PluginKnobs = { kind: "plugin"; key: string; name: string; open: boolean; params: PluginParam[] };
export type Knobs = EffectKnobs | PluginKnobs;
/** Where the values are: an effect's place in the chain (from 1), or the track's instrument. */
export type Place = number | "instrument";

/** One knob, whichever kind of value it turns. */
export type Dial = {
  /** What the command line names it by: an effect value's name, a plugin value's id. */
  key: string;
  label: string;
  lo: number;
  hi: number;
  /** Where a double-click puts it; null: the plugin's own value (the song's value goes). */
  home: number | null;
  steps: number;
  unit: string;
  value: number;
  set: boolean;
};

/** The number knobs of an effect (choices are a list, a pattern is a line, a switch is a switch). */
export function effectDials(k: EffectKnobs): Dial[] {
  return k.params
    .filter((p) => !p.switch && p.unit !== "choice" && p.lo != null && p.hi != null && typeof p.value === "number")
    .map((p) => ({
      key: p.name, label: p.name, lo: p.lo!, hi: p.hi!, home: typeof p.default === "number" ? p.default : null,
      steps: p.whole ? Math.round(p.hi! - p.lo!) : 0, unit: p.unit,
      value: p.value as number, set: true,
    }));
}

/** One on/off value of an effect. */
export type Switch = {
  /** What the command line names it by. */
  key: string;
  /** The name without its group: `solo` for `b1_solo`; the whole name when it has no group. */
  label: string;
  on: boolean;
  /** It takes an automation lane. */
  auto: boolean;
};
/** The switches that sit together: the ones whose names start with the same word before the first
 *  `_` (`b1` for `b1_solo` and `b1_bypass`, `note` for the twelve notes); "" for a name with no `_`. */
export type SwitchRow = { group: string; switches: Switch[] };

/** The effect's on/off values (the ones the effect table marks as switches), in the table's order, as
 *  rows by the first word of the name. A value at or above half is on (the eq's `on` can sit between). */
export function effectSwitches(k: EffectKnobs): SwitchRow[] {
  const rows: SwitchRow[] = [];
  for (const p of k.params) {
    if (!p.switch || typeof p.value !== "number") continue;
    const cut = p.name.indexOf("_");
    const group = cut < 0 ? "" : p.name.slice(0, cut);
    let row = rows.find((r) => r.group === group);
    if (!row) rows.push((row = { group, switches: [] }));
    row.switches.push({ key: p.name, label: cut < 0 ? p.name : p.name.slice(cut + 1), on: p.value >= 0.5, auto: p.auto });
  }
  return rows;
}

/** The one line a click on a switch sends: it sets the opposite, 1 or 0. */
export function switchLine(track: string, place: Place, s: Switch): string {
  return `fx ${word(track)} set ${place} ${s.key}=${s.on ? 0 : 1}`;
}

/** The lane a click records into while automation record is on; null for a switch with no lane. */
export function switchLane(track: string, place: Place, s: Switch): RecLane | null {
  return s.auto ? fxLane(track, s.key, place) : null;
}

/** The knobs of a plugin's values in `group`. */
export function pluginDials(k: PluginKnobs, group: string | null = null): Dial[] {
  return k.params
    .filter((p) => group == null || p.group === group)
    .map((p) => ({
      key: String(p.id), label: p.name, lo: p.min, hi: p.max, home: null, steps: p.steps, unit: p.unit,
      value: p.value, set: p.set,
    }));
}

/** A plugin's value groups in order, "" for the ungrouped ones. */
export function pluginGroups(k: PluginKnobs): string[] {
  const out: string[] = [];
  for (const p of k.params) if (!out.includes(p.group)) out.push(p.group);
  return out;
}

/** A value after a vertical drag of `dy` px (up is more): the whole range over 160 px, a fifth
 *  as fast when fine. Stepped values take whole steps. */
export function dragValue(d: Dial, start: number, dy: number, fine: boolean): number {
  const span = d.hi - d.lo;
  const v = Math.min(d.hi, Math.max(d.lo, start - (dy / (fine ? 800 : 160)) * span));
  return snap(d, v);
}

export function snap(d: Dial, v: number): number {
  if (d.steps > 0 && d.hi > d.lo) {
    const step = (d.hi - d.lo) / d.steps;
    return d.lo + Math.round((v - d.lo) / step) * step;
  }
  return v;
}

/** The pointer's angle in degrees, -135 (lo) to 135 (hi). */
export function dialAngle(d: Dial, v: number): number {
  if (!(d.hi > d.lo)) return -135;
  return -135 + (Math.min(d.hi, Math.max(d.lo, v)) - d.lo) / (d.hi - d.lo) * 270;
}

/** A number for a command line: up to 6 decimals, no trailing zeros. */
export function num(v: number): string {
  const t = v.toFixed(6).replace(/\.?0+$/, "");
  return t === "-0" ? "0" : t;
}

const sig = (v: number) => {
  const a = Math.abs(v);
  return a >= 100 ? v.toFixed(0) : a >= 10 ? v.toFixed(1) : v.toFixed(2);
};

/** A value as the knob shows it. */
export function valueText(d: Dial, v: number): string {
  switch (d.unit) {
    case "frac":
      return `${Math.round(v * 100)}%`;
    case "Hz":
      return v >= 1000 ? `${sig(v / 1000)} kHz` : `${sig(v)} Hz`;
    case "":
      return sig(v);
    default:
      return `${sig(v)} ${d.unit}`;
  }
}

/** The `fx` line that sets a value (null: back to the plugin's own value). */
export function setLine(track: string, place: Place, d: Dial, v: number | null): string {
  return `fx ${word(track)} set ${place} ${d.key}=${v == null ? "default" : num(v)}`;
}

/** The `fx` line that sets an effect's choice. */
export function choiceLine(track: string, place: number, name: string, choice: string): string {
  return `fx ${word(track)} set ${place} ${name}=${choice}`;
}

/** The `fx` line that sets a step pattern (`x` plays, `-` is off). */
export function patternLine(track: string, place: number, name: string, pattern: string): string {
  return `fx ${word(track)} set ${place} ${name}=${pattern}`;
}

/** Whether `text` is a step pattern the song takes: 1 to 32 of `x` and `-`. */
export function patternOk(text: string): boolean {
  return /^[x-]{1,32}$/.test(text);
}

/** The lane a knob records into while automation record is on; null for an effect value that
 *  has no lane. */
export function dialLane(track: string, place: Place, k: Knobs, d: Dial): RecLane | null {
  if (k.kind === "effect") {
    const p = k.params.find((x) => x.name === d.key);
    return p?.auto ? fxLane(track, d.key, place) : null;
  }
  return fxLane(track, d.key, place);
}

/** The MIDI-learn arguments for a knob: an effect value by name, a plugin value by id. */
export function dialLearn(place: Place, d: Dial): { control: string; fx: string } {
  return { control: d.key, fx: String(place) };
}

/** What the insert's open knobs show of the song: a change to it (undo, the agent) fills them again. */
export function followKey(song: { tracks: { name: string; fx?: string[] }[]; plugins?: unknown } | null, track: string): string {
  return JSON.stringify([song?.tracks.find((t) => t.name === track)?.fx ?? [], song?.plugins ?? null]);
}

/** The analyser's bands as points on a `w` by `h` canvas: left to right 20 Hz to 20 kHz, `floor` dB
 *  at the bottom edge and 0 dB at the top. Values outside that range stop at the edges. */
export function spectrumPoints(bands: number[], floor: number, w: number, h: number): [number, number][] {
  const span = Math.max(1, -floor);
  return bands.map((db, i) => {
    const v = Number.isFinite(db) ? Math.min(1, Math.max(0, (db - floor) / span)) : 0;
    return [((i + 0.5) / bands.length) * w, (1 - v) * h];
  });
}
