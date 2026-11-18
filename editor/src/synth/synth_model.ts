// The synth window's logic with no page in it (tests/synth.test.ts runs it in Node): where every
// synth parameter sits on the screen and what control it is, how a knob turns, the curves the
// screens draw (filters, shaper, envelope, LFO, sub and noise), the keyboard and wheels, the
// track's colour and tempo, and the command lines. The window is synth.ts; docs/editor.md,
// "Synth window". The engine this follows is editor/instruments/src/synth/mod.rs.

import { fromPos, presetLine, show, snap, toPos, valueLine, type InstSong, type Param } from "../rack/instrument_model.ts";
import { PALETTE } from "../mixer/model.ts";
import { timingOf, type TempoMark, type SigMark } from "../playlist/timing.ts";

// ------------------------------------------------------------------ parameter ids (synth/mod.rs `p`)

export const OSC_N = 18;
export const O = { ON: 0, MODE: 1, SHAPE: 2, TABLE: 3, POS: 4, PW: 5, OCT: 6, SEMI: 7, FINE: 8, LEVEL: 9, PAN: 10, UNISON: 11, DETUNE: 12, SPREAD: 13, PHASE: 14, RANDOM: 15, FM_FROM: 16, FM: 17 } as const;
export const osc = (o: number, k: number) => o * OSC_N + k;
export const P = {
  SUB_LEVEL: 54, SUB_OCT: 55, SUB_SHAPE: 56, NOISE: 57, NOISE_COLOR: 58,
  F1_TYPE: 59, F1_CUT: 60, F1_RES: 61, F1_DRIVE: 62, F1_KEY: 63, F1_ENV: 64,
  F2_TYPE: 65, F2_CUT: 66, F2_RES: 67, F2_KEY: 68, ROUTING: 69,
  SHAPER: 70, SHAPER_DRIVE: 71, SHAPER_MIX: 72, GAIN: 73, AMP_PAN: 74, VEL_AMP: 75,
  MONO: 122, VOICES: 123, LEGATO: 124, GLIDE: 125, GLIDE_LEGATO: 126, BEND_RANGE: 127,
  VEL_FILTER: 130, TUNE: 131, MPE: 132, MPE_BEND_RANGE: 133,
} as const;
/** Envelope e (0 amp, 1, 2), stage k (0 attack, 1 decay, 2 sustain, 3 release). */
export const env = (e: number, k: number) => 76 + e * 4 + k;
/** LFO l (0, 1): 0 shape, 1 rate, 2 sync, 3 retrigger, 4 phase. */
export const lfo = (l: number, k: number) => 88 + l * 5 + k;
/** Mod matrix slot s (0..7): 0 source, 1 target, 2 amount. */
export const mm = (s: number, k: number) => 98 + s * 3 + k;
/** Retired ids the command no longer lists: pitch bend and the mod wheel are live controls now. */
export const RETIRED = [128, 129];

// ------------------------------------------------------------------ controls

export type Ctl = "knob" | "switch" | "choice" | "amount";

/** The labels of a choice: the unit's list, or the numbers of a stepped value with two of them. */
export function choiceLabels(p: Param): string[] | null {
  const labels = p.unit.includes(",") ? p.unit.split(",").map((s) => s.trim()) : null;
  if (p.steps > 0 && labels && labels.length === p.steps + 1) return labels;
  if (p.steps === 1 && !isSwitch(p)) return [show(p, p.min), show(p, p.max)];
  return null;
}

const isSwitch = (p: Param) => p.steps === 1 && p.min === 0 && p.max === 1 && !p.unit;

/** What control a parameter gets: on/off values a switch, choices a readout window with a list,
 * a mod amount a two-sided bar, everything else a knob. */
export function ctlOf(p: Param): Ctl {
  if (/^Mod \d+ amount$/.test(p.name)) return "amount";
  if (isSwitch(p)) return "switch";
  if (choiceLabels(p)) return "choice";
  return "knob";
}

/** The value of choice `i` (0-based) of a stepped parameter. */
export const choiceValue = (p: Param, i: number) => snap(p, p.min + (i * (p.max - p.min)) / Math.max(1, p.steps));
/** The choice a value is. */
export const choiceIndex = (p: Param, v: number) => Math.round(((v - p.min) * Math.max(1, p.steps)) / (p.max - p.min || 1));

// ------------------------------------------------------------------ the screen

export type Item = { id: number; size?: number };
export type DisplayKind = "osc" | "sub" | "filter" | "shaper" | "amp" | "voice" | "env" | "lfo";
export type Block =
  | { t: "display"; d: DisplayKind; n?: number; h: number }
  | { t: "row"; items: Item[]; cols?: number }
  /** The envelope knobs: the 4 stages of the envelope the section shows (all 3 are placed here). */
  | { t: "env" }
  /** The 8 slots of the mod matrix: source, target and amount of each. */
  | { t: "matrix" };
export type Section = { key: string; title: string; w: number; head: Item[]; blocks: Block[] };
/** The rows of the screen, top to bottom, with their heights in px: oscillators; filters, shaper,
 * amp and voice; envelopes, LFOs and the mod matrix. */
export type Row = { h: number; sections: Section[] };

const ids = (...xs: number[]): Item[] => xs.map((id) => ({ id }));
const sized = (size: number, ...xs: number[]): Item[] => xs.map((id) => ({ id, size }));

function oscSection(o: number): Section {
  const k = (x: number) => osc(o, x);
  return {
    key: `osc${o}`,
    title: `Osc ${"ABC"[o]}`,
    w: 300,
    head: ids(k(O.ON), k(O.RANDOM)),
    blocks: [
      { t: "display", d: "osc", n: o, h: 58 },
      { t: "row", items: ids(k(O.MODE), k(O.SHAPE), k(O.TABLE), k(O.FM_FROM)), cols: 4 },
      { t: "row", items: sized(28, k(O.OCT), k(O.SEMI), k(O.FINE), k(O.LEVEL), k(O.PAN), k(O.FM)), cols: 6 },
      { t: "row", items: sized(28, k(O.POS), k(O.PW), k(O.UNISON), k(O.DETUNE), k(O.SPREAD), k(O.PHASE)), cols: 6 },
    ],
  };
}

export const ROWS: Row[] = [
  {
    h: 272,
    sections: [
      oscSection(0), oscSection(1), oscSection(2),
      {
        key: "sub", title: "Sub, noise", w: 154, head: [],
        blocks: [
          { t: "display", d: "sub", h: 58 },
          { t: "row", items: ids(P.SUB_OCT, P.SUB_SHAPE), cols: 2 },
          { t: "row", items: sized(28, P.SUB_LEVEL, P.NOISE, P.NOISE_COLOR), cols: 3 },
        ],
      },
    ],
  },
  {
    h: 214,
    sections: [
      {
        key: "f1", title: "Filter 1", w: 250, head: ids(P.F1_TYPE),
        blocks: [{ t: "display", d: "filter", n: 0, h: 72 }, { t: "row", items: [{ id: P.F1_CUT, size: 42 }, { id: P.F1_RES, size: 34 }, ...sized(28, P.F1_DRIVE, P.F1_KEY, P.F1_ENV)], cols: 5 }],
      },
      {
        key: "shaper", title: "Shaper", w: 140, head: ids(P.SHAPER),
        blocks: [{ t: "display", d: "shaper", h: 72 }, { t: "row", items: sized(34, P.SHAPER_DRIVE, P.SHAPER_MIX), cols: 2 }],
      },
      {
        key: "f2", title: "Filter 2", w: 244, head: ids(P.F2_TYPE),
        blocks: [{ t: "display", d: "filter", n: 1, h: 72 }, { t: "row", items: [{ id: P.F2_CUT, size: 42 }, { id: P.F2_RES, size: 34 }, { id: P.F2_KEY, size: 28 }, { id: P.ROUTING }], cols: 4 }],
      },
      {
        key: "amp", title: "Amp", w: 150, head: [],
        blocks: [{ t: "display", d: "amp", h: 72 }, { t: "row", items: [{ id: P.GAIN, size: 34 }, ...sized(28, P.AMP_PAN, P.VEL_AMP)], cols: 3 }],
      },
      {
        key: "voice", title: "Voice", w: 270, head: [],
        blocks: [
          { t: "display", d: "voice", h: 40 },
          { t: "row", items: ids(P.MONO, P.LEGATO, P.GLIDE_LEGATO, P.MPE) },
          { t: "row", items: sized(28, P.VOICES, P.GLIDE, P.BEND_RANGE, P.VEL_FILTER, P.TUNE, P.MPE_BEND_RANGE), cols: 6 },
        ],
      },
    ],
  },
  {
    h: 212,
    sections: [
      { key: "env", title: "Envelope", w: 320, head: [], blocks: [{ t: "display", d: "env", h: 84 }, { t: "env" }] },
      ...[0, 1].map((l): Section => ({
        key: `lfo${l}`, title: `LFO ${l + 1}`, w: 185, head: [],
        blocks: [
          { t: "display", d: "lfo", n: l, h: 46 },
          { t: "row", items: ids(lfo(l, 0), lfo(l, 2)), cols: 2 },
          { t: "row", items: [...sized(30, lfo(l, 1), lfo(l, 4)), { id: lfo(l, 3) }], cols: 3 },
        ],
      })),
      { key: "mod", title: "Modulation", w: 364, head: [], blocks: [{ t: "matrix" }] },
    ],
  },
];

export const ENV_NAMES = ["Amp", "2", "3"];
export const FACE_W = 1180;

/** Every parameter id the screen has a control for, with the section it is in and, for the
 * envelope knobs, the envelope they belong to. */
export function placed(rows: Row[] = ROWS): { id: number; section: string; env?: number }[] {
  const out: { id: number; section: string; env?: number }[] = [];
  for (const r of rows) {
    for (const s of r.sections) {
      for (const it of s.head) out.push({ id: it.id, section: s.key });
      for (const b of s.blocks) {
        if (b.t === "row") for (const it of b.items) out.push({ id: it.id, section: s.key });
        if (b.t === "env") for (let e = 0; e < 3; e++) for (let k = 0; k < 4; k++) out.push({ id: env(e, k), section: s.key, env: e });
        if (b.t === "matrix") for (let m = 0; m < 8; m++) for (let k = 0; k < 3; k++) out.push({ id: mm(m, k), section: s.key });
      }
    }
  }
  return out;
}

/** A control's printed label: the parameter's name without its section's part ("A semitones" in
 * Osc A is "Semitones"). */
export function labelOf(section: string, name: string): string {
  const cut: Record<string, RegExp> = {
    osc0: /^A /, osc1: /^B /, osc2: /^C /, f1: /^Filter 1 /, f2: /^Filter (2 )?/, shaper: /^Shaper /, env: /^(Amp|Envelope [23]) /,
    lfo0: /^LFO 1 /, lfo1: /^LFO 2 /,
  };
  const re = cut[section];
  const s = re ? name.replace(re, "") : name;
  return s.charAt(0).toUpperCase() + s.slice(1);
}

// ------------------------------------------------------------------ knobs

/** Times from 0 ms over a wide range turn on a curve, so the short times most sounds use get most
 * of the turn (the linear scale gives 200 ms to each 1% of a 20 s attack). */
const timeCurve = (p: Param) => p.steps === 0 && p.min === 0 && p.unit === "ms" && p.max >= 1000;

/** Knob position 0..1 for a value. */
export function knobPos(p: Param, v: number): number {
  if (timeCurve(p)) return Math.cbrt(Math.min(1, Math.max(0, (v - p.min) / (p.max - p.min))));
  return Math.min(1, Math.max(0, toPos(p, v)));
}

/** The value at knob position `pos` (clamped to 0..1, snapped to whole steps). */
export function knobValue(p: Param, pos: number): number {
  const x = Math.min(1, Math.max(0, pos));
  if (timeCurve(p)) return snap(p, p.min + (p.max - p.min) * x * x * x);
  return fromPos(p, x);
}

/** Pixels of drag for a whole turn; Ctrl held turns ten times finer. */
export const TURN_PX = 200;
export const FINE = 10;

/** Knob position after dragging `dy` px (up is negative `dy`, and turns up). */
export const dragPos = (pos0: number, dy: number, fine: boolean) => Math.min(1, Math.max(0, pos0 - dy / (TURN_PX * (fine ? FINE : 1))));

/** One wheel notch: a step of a stepped value, else 1% of the turn (0.2% with Ctrl). `dir` is +1 up. */
export function wheelValue(p: Param, v: number, dir: number, fine: boolean): number {
  if (p.steps > 0) return snap(p, v + (dir * (p.max - p.min)) / p.steps);
  return knobValue(p, knobPos(p, v) + dir * (fine ? 0.002 : 0.01));
}

/** The pointer angle in degrees, -135 (bottom left) to 135 (bottom right). */
export const knobAngle = (pos: number) => -135 + 270 * Math.min(1, Math.max(0, pos));

/** A mod amount (-1..1) after dragging `dx` px across a bar `width` px wide (the bar is the
 * whole range); Ctrl held is ten times finer. */
export const amountDrag = (v0: number, dx: number, width: number, fine: boolean) => Math.min(1, Math.max(-1, v0 + (dx * 2) / Math.max(1, width) / (fine ? FINE : 1)));

/** The filled part of a two-sided amount bar, in % of its width: left edge and width. */
export function amountBar(v: number): { left: number; width: number } {
  const c = Math.min(1, Math.max(-1, v));
  return { left: 50 + Math.min(0, c) * 50, width: Math.abs(c) * 50 };
}

// ------------------------------------------------------------------ commands

/** The command a gesture sends: one line per value it changed (one batch, one undo step). */
export const valueLines = (track: string, changes: { p: Param; v: number | null }[]) => changes.map((c) => valueLine(track, c.p, c.v));

/** The presets in the order the arrows step through them: the defaults ("") first. */
export const presetList = (presets: string[]) => ["", ...presets];

/** The preset `dir` (+1 next, -1 previous) from `cur`, going round. */
export function presetStep(presets: string[], cur: string, dir: number): string {
  const all = presetList(presets);
  const i = Math.max(0, all.indexOf(cur));
  return all[(i + dir + all.length) % all.length];
}

export const presetName = (p: string) => p || "Default";

/** The line that picks a preset ("" = the defaults). */
export const presetChange = (track: string, preset: string) => presetLine(track, preset);

// ------------------------------------------------------------------ screens (viewBox 300 x 100)

/** `n` + 1 points of x from 0 to 300 and y from f(x): an SVG path. */
export function path(pts: [number, number][]): string {
  return pts.map((p, i) => `${i ? "L" : "M"}${p[0].toFixed(1)} ${p[1].toFixed(1)}`).join("");
}

/** Filter magnitude (linear) at `f` Hz for a filter type (`Mode` in editor/instruments/src/filter.rs:
 * 0 off, 1 low 12, 2 band 12, 3 high 12, 4 notch, 5 low 24, 6 high 24, 7 comb) with cutoff `fc` and
 * resonance `res`, at rate `sr`. The filters are the analog shapes through the bilinear transform,
 * which is what the engine's zero-delay filters are; drive bends loud signals only and isn't drawn.
 * The comb is a delay of one period of `fc` fed back: peaks at `fc` and its multiples. */
export function filterGain(type: number, fc: number, res: number, f: number, sr: number): number {
  const t = Math.round(type);
  if (t <= 0) return 1;
  if (t === 7) {
    const fb = 0.97 * Math.min(1, Math.max(0, res));
    const period = Math.max(2, sr / Math.min(Math.max(fc, 20), 0.49 * sr)) / sr;
    return Math.sqrt(1 - fb * fb) / Math.sqrt(1 - 2 * fb * Math.cos(2 * Math.PI * f * period) + fb * fb);
  }
  const g = Math.tan((Math.PI * Math.min(Math.max(fc, 5), 0.49 * sr)) / sr);
  const w = Math.tan((Math.PI * Math.min(Math.max(f, 0), 0.4999 * sr)) / sr) / g;
  const r = Math.min(1, Math.max(0, res));
  // the 2-pole section 1 / (s^2 + k s + 1) at s = jw: |D| and the parts on top
  const den = (k: number) => Math.hypot(1 - w * w, k * w);
  if (t === 5) {
    // the ladder: four one-poles in a loop with gain k, the pass band lifted by 1 + k/2
    const k = 3.9 * r;
    // G = 1 / (1 + jw); G^4 = 1 / (1 + jw)^4
    const [a, b] = cpow([1, w], 4); // (1 + jw)^4
    // H = comp * G^4 / (1 + k G^4) = comp / ((1 + jw)^4 + k)
    return (1 + 0.5 * k) / Math.hypot(a + k, b);
  }
  if (t === 6) {
    const k1 = 1.8478, k2 = 0.7654 * (1 - r) + 0.02 * r;
    return ((w * w) / den(k1)) * ((w * w) / den(k2));
  }
  const k = 2 - 1.98 * r;
  const d = den(k);
  if (t === 1) return 1 / d;
  if (t === 2) return (k * w) / d;
  if (t === 3) return (w * w) / d;
  return Math.abs(1 - w * w) / d;
}

function cpow([re, im]: [number, number], n: number): [number, number] {
  let a = 1, b = 0;
  for (let i = 0; i < n; i++) [a, b] = [a * re - b * im, a * im + b * re];
  return [a, b];
}

/** Frequencies on the filter screens: 20 Hz at the left, 20 kHz at the right. */
export const freqAt = (x: number) => 20 * Math.pow(1000, x);
export const xOfFreq = (f: number) => Math.log(Math.max(20, f) / 20) / Math.log(1000);
/** dB on the filter screens: +18 at the top, -42 at the bottom. */
export const yOfDb = (db: number) => ((18 - db) / 60) * 100;

/** The filter screen: the curve's path and the cutoff's x (0..300). */
export function filterCurve(type: number, fc: number, res: number, sr: number, n = 150): { d: string; cut: number } {
  // the comb's peaks are narrow and many: more points
  if (Math.round(type) === 7) n *= 4;
  const pts: [number, number][] = [];
  for (let i = 0; i <= n; i++) {
    const x = i / n;
    const db = 20 * Math.log10(Math.max(1e-6, filterGain(type, fc, res, freqAt(x), sr)));
    pts.push([x * 300, Math.min(104, Math.max(-4, yOfDb(db)))]);
  }
  return { d: path(pts), cut: xOfFreq(fc) * 300 };
}

/** The shaper's output for input x (-1..1): type (0 off, 1 soft, 2 hard, 3 fold, 4 asymmetric),
 * drive in dB and mix 0..1, as the engine's `shape_fn` and `mix`. */
export function shaperOut(type: number, driveDb: number, mix: number, x: number): number {
  const t = Math.round(type);
  if (t <= 0) return x;
  const y = x * Math.pow(10, driveDb / 20);
  let s: number;
  if (t === 1) s = Math.tanh(y);
  else if (t === 2) s = Math.min(1, Math.max(-1, y));
  else if (t === 3) s = Math.sin((y * Math.PI) / 2);
  else s = Math.tanh(y + 0.4) - 0.3799491;
  return x + (s - x) * mix;
}

export function shaperCurve(type: number, driveDb: number, mix: number, n = 120): string {
  const pts: [number, number][] = [];
  for (let i = 0; i <= n; i++) {
    const x = (i / n) * 2 - 1;
    pts.push([i * (300 / n), 50 - Math.max(-1.2, Math.min(1.2, shaperOut(type, driveDb, mix, x))) * 40]);
  }
  return path(pts);
}

// ---- envelope: attack is a straight rise; decay and release are curves aimed 0.1% past their
// target, so they arrive at the set time (editor/instruments/src/env.rs)

const OVERSHOOT = 0.001;
const CURVE = Math.log((1 + OVERSHOOT) / OVERSHOOT);
/** How far (0..1) a decay or release has gone at share u (0..1) of its time. */
export const fall = (u: number) => 1 - ((1 + OVERSHOOT) * Math.exp(-CURVE * u) - OVERSHOOT);

/** The envelope screen: x room for each stage (attack, decay, the held sustain, release). */
export const ENV = { x0: 6, a: 66, d: 66, hold: 56, r: 96, top: 14, base: 90 };
const yOfLevel = (l: number) => ENV.base - (ENV.base - ENV.top) * l;

export type EnvGeom = { xa: number; xd: number; xs: number; xr: number; ys: number };

/** Where the handles are for knob positions of attack, decay, release (0..1) and the sustain level. */
export function envGeom(ka: number, kd: number, s: number, kr: number): EnvGeom {
  const xa = ENV.x0 + ENV.a * ka;
  const xd = xa + ENV.d * kd;
  const xs = xd + ENV.hold;
  return { xa, xd, xs, xr: xs + ENV.r * kr, ys: yOfLevel(s) };
}

/** The envelope's path for its geometry and sustain level. */
export function envPath(g: EnvGeom, s: number, n = 24): string {
  const pts: [number, number][] = [[ENV.x0, ENV.base], [g.xa, ENV.top]];
  for (let i = 1; i <= n; i++) pts.push([g.xa + ((g.xd - g.xa) * i) / n, yOfLevel(1 - (1 - s) * fall(i / n))]);
  pts.push([g.xs, g.ys]);
  for (let i = 1; i <= n; i++) pts.push([g.xs + ((g.xr - g.xs) * i) / n, yOfLevel(s * (1 - fall(i / n)))]);
  return path(pts);
}

/** The four handles (attack top, decay end, sustain end, release end) as points. */
export const envHandles = (g: EnvGeom): [number, number][] => [[g.xa, ENV.top], [g.xd, g.ys], [g.xs, g.ys], [g.xr, ENV.base]];

/** Handle `h` dragged to (x, y) in screen units: the new knob positions (attack, decay, release)
 * and sustain level it gives. A handle changes only its own values: the attack handle the attack,
 * the decay handle the decay and the sustain, the sustain handle the sustain, the release handle
 * the release. */
export function envDrag(h: number, g: EnvGeom, x: number, y: number): { a?: number; d?: number; s?: number; r?: number } {
  const c = (v: number) => Math.min(1, Math.max(0, v));
  const s = c((ENV.base - y) / (ENV.base - ENV.top));
  if (h === 0) return { a: c((x - ENV.x0) / ENV.a) };
  if (h === 1) return { d: c((x - g.xa) / ENV.d), s };
  if (h === 2) return { s };
  return { r: c((x - g.xs) / ENV.r) };
}

// ---- LFOs (editor/instruments/src/lfo.rs)

/** The random values the random shapes step through on the screen, one per cycle. They show what
 * the shape does, as the engine's own values are drawn fresh on every cycle. */
const RANDOM = [0.62, -0.35, 0.9, -0.8, 0.15, -0.55, 0.4, -0.1];

/** An LFO shape's value (-1..1) at phase p (cycles from the start; the screen draws two):
 * 0 sine, 1 triangle, 2 saw up, 3 saw down, 4 square, 5 sample and hold, 6 smooth random. */
export function lfoValue(shape: number, p: number): number {
  const c = Math.floor(p);
  const q = p - c;
  switch (Math.round(shape)) {
    case 0:
      return Math.sin(2 * Math.PI * q);
    case 1: {
      const t = (q + 0.25) % 1;
      return t < 0.5 ? 4 * t - 1 : 3 - 4 * t;
    }
    case 2:
      return 2 * q - 1;
    case 3:
      return 1 - 2 * q;
    case 4:
      return q < 0.5 ? 1 : -1;
    case 5:
      return RANDOM[((c % RANDOM.length) + RANDOM.length) % RANDOM.length];
    default: {
      const a = RANDOM[((c % RANDOM.length) + RANDOM.length) % RANDOM.length];
      const b = RANDOM[(((c + 1) % RANDOM.length) + RANDOM.length) % RANDOM.length];
      return a + (b - a) * (0.5 - 0.5 * Math.cos(q * Math.PI));
    }
  }
}

export function lfoCurve(shape: number, n = 240): string {
  const pts: [number, number][] = [];
  for (let i = 0; i <= n; i++) pts.push([(i / n) * 300, 50 - lfoValue(shape, (i / n) * 2 - (i === n ? 1e-9 : 0)) * 36]);
  return path(pts);
}

/** The beats (quarter notes) a cycle of a tempo-synced rate takes, from its label ("1/8T", "2 bars"):
 * a bar is 4 beats, T is a triplet, D dotted. Null for "off" (the rate in Hz counts). */
export function syncBeats(label: string): number | null {
  const bars = /^(\d+) bars?$/.exec(label);
  if (bars) return Number(bars[1]) * 4;
  const n = /^1\/(\d+)([TD]?)$/.exec(label);
  if (!n) return null;
  return (4 / Number(n[1])) * (n[2] === "T" ? 2 / 3 : n[2] === "D" ? 1.5 : 1);
}

/** An LFO's rate in Hz: the rate knob, or the synced rate at `bpm`. */
export function lfoHz(rate: number, syncLabel: string, bpm: number): number {
  const b = syncBeats(syncLabel);
  return b == null ? rate : bpm / 60 / b;
}

// ---- sub and noise

/** The sub and noise screen over four cycles of the played note: the sub (one octave down: two
 * cycles, two down: one) and the noise at its colour, each at its level, added as the engine adds
 * them. The noise is a fixed run of random values through the engine's colour filter. */
export function subNoisePoints(subLevel: number, subOct: number, subShape: number, noise: number, color: number, n = 300): number[] {
  const out: number[] = [];
  let seed = 12345;
  let lp = 0;
  const cycles = 4 * Math.pow(2, Math.round(subOct));
  const g = Math.SQRT1_2;
  for (let i = 0; i < n; i++) {
    const q = ((i / n) * cycles) % 1;
    const sub = Math.round(subShape) === 1 ? (q < 0.5 ? 1 : -1) : Math.sin(2 * Math.PI * q);
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    const w = (seed / 4294967296) * 2 - 1;
    lp += 0.08 * (w - lp);
    const x = color < 0 ? w + (lp * 2.5 - w) * -color : w - lp * color;
    out.push((sub * subLevel + x * noise) * g);
  }
  return out;
}

// ---- keyboard and wheels

/** The keyboard: C2 to C7. */
export const KEY_LO = 36, KEY_HI = 96;
const BLACK = [1, 3, 6, 8, 10];
export const isBlack = (k: number) => BLACK.includes(((k % 12) + 12) % 12);

/** The white keys from `lo` to `hi`, and each black key's centre as a share of the width. */
export function keyLayout(lo = KEY_LO, hi = KEY_HI): { white: number[]; black: { key: number; x: number }[] } {
  const white: number[] = [];
  for (let k = lo; k <= hi; k++) if (!isBlack(k)) white.push(k);
  const black: { key: number; x: number }[] = [];
  for (let k = lo; k <= hi; k++) if (isBlack(k)) black.push({ key: k, x: white.filter((w) => w < k).length / white.length });
  return { white, black };
}

/** Velocity (1..127) for a press at share `y` (0 top, 1 bottom) down the key: lower is louder. */
export const velocityAt = (y: number) => Math.max(1, Math.min(127, Math.round(16 + 111 * Math.min(1, Math.max(0, y)))));

/** The pitch wheel after a drag of `dy` px from the middle (`half` px is all the way): -1..1. */
export const bendAt = (dy: number, half: number) => Math.min(1, Math.max(-1, -dy / Math.max(1, half)));
/** The mod wheel after a drag of `dy` px from `v0` (`span` px is the whole way): 0..1. */
export const wheelAt = (v0: number, dy: number, span: number) => Math.min(1, Math.max(0, v0 - dy / Math.max(1, span)));

// ------------------------------------------------------------------ the track

export type TrackRow = { name: string; group?: string; kind?: string; color?: string; instrument?: string };
export type SynthSong = InstSong & {
  tracks: (InstSong["tracks"][number] & TrackRow)[];
  song?: { bpm?: number };
  tempo?: TempoMark[];
  signature?: SigMark[];
};

/** A track's colour as the playlist shows it: its own, else its group's, else the palette's in the
 * order of the top-level rows (editor/src/playlist/timeline.ts, `build`). */
export function trackColour(song: SynthSong | null, track: string): string {
  const ts: TrackRow[] = song?.tracks ?? [];
  const idx = new Map(ts.map((t, i) => [t.name, i]));
  const kids = new Map<string, TrackRow[]>();
  for (const t of ts) if (t.group && idx.has(t.group)) kids.set(t.group, [...(kids.get(t.group) ?? []), t]);
  const first = new Map<string, number>();
  const firstOf = (n: string): number => {
    const got = first.get(n);
    if (got !== undefined) return got;
    first.set(n, idx.get(n)!);
    const v = Math.min(idx.get(n)!, ...(kids.get(n) ?? []).map((k) => firstOf(k.name)));
    first.set(n, v);
    return v;
  };
  let found = "";
  const seen = new Set<string>();
  const walk = (t: TrackRow, colour: string) => {
    if (seen.has(t.name)) return;
    seen.add(t.name);
    const c = t.color || colour;
    if (t.name === track) found = c;
    for (const k of kids.get(t.name) ?? []) walk(k, c);
  };
  ts.filter((t) => !t.group || !idx.has(t.group))
    .sort((a, b) => firstOf(a.name) - firstOf(b.name))
    .forEach((t, i) => walk(t, PALETTE[i % PALETTE.length]));
  return found || PALETTE[0];
}

/** The tempo at frame `pos` (rate `sr`): the song's tempo marks, else its BPM. */
export function bpmAt(song: SynthSong | null, pos: number, sr: number): number {
  const s = song?.song;
  if (!s) return 120;
  const t = timingOf({ song: { bpm: s.bpm || 120 }, tempo: song?.tempo, signature: song?.signature });
  return t.bpmAtBeat(t.beatOfFrame(Math.max(0, pos), sr));
}

/** The part of the song the window follows: the instrument's values and preset (`panelKey`), the
 * track's colour and the tempo. */
export const followKey = (instrument: string, colour: string, bpm: number) => `${instrument}|${colour}|${bpm}`;

/** The new name of `track` after a rename: the track list is the same but for the one name in its
 *  place. Null when the track is still there, was deleted, or more than its name changed. */
export function renamedTo(before: readonly string[], after: readonly string[], track: string): string | null {
  const i = before.indexOf(track);
  if (i < 0 || before.length !== after.length || after.includes(track)) return null;
  if (before.some((n, j) => j !== i && n !== after[j])) return null;
  return before.includes(after[i]) ? null : after[i];
}
