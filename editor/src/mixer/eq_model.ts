// The multi-band eq without the page (docs/editor.md, "The eq graph"): the bands read from the
// effect's values, the response curve (the same filters the engine runs, dsp/src/eq.rs and
// dsp/src/biquad.rs), the graph's geometry, what a drag or the wheel changes and the command
// lines an edit sends. The panel is eq_panel.ts.
import type { EffectParam } from "./knobs_model.ts";
import { num } from "./knobs_model.ts";
import { word } from "./model.ts";

export const BANDS = 8;
/** The sample rate the engine renders at; the curve is the digital filters' at this rate. */
export const SR = 48000;
export const F_LO = 20;
export const F_HI = 20000;
export const G_LO = -24;
export const G_HI = 18;
export const Q_LO = 0.1;
export const Q_HI = 10;

export type Mode = "bell" | "lowshelf" | "highshelf" | "lowcut" | "highcut" | "notch";
/** The band types in the order the type list shows them. */
export const MODES: Mode[] = ["bell", "lowshelf", "highshelf", "lowcut", "highcut", "notch"];
export const MODE_LABEL: Record<Mode, string> = {
  bell: "Bell", lowshelf: "Low shelf", highshelf: "High shelf", lowcut: "Low cut", highcut: "High cut", notch: "Notch",
};
/** Cut slopes in dB per octave. */
export const SLOPES = [12, 24, 48];

export const isCut = (m: Mode) => m === "lowcut" || m === "highcut";
/** The band's gain moves its curve (bell and shelves). */
export const hasGain = (m: Mode) => m === "bell" || m === "lowshelf" || m === "highshelf";
/** The band's Q shapes its curve (a cut's shape is its slope). */
export const hasQ = (m: Mode) => !isCut(m);

export type Band = {
  /** From 1 to 8. */
  n: number;
  /** 0 to 1; 1 is on. */
  on: number;
  mode: Mode;
  freq: number;
  gain: number;
  q: number;
  slope: number;
  /** The band is part of the graph: it is on, or its type, frequency, gain, Q or slope is not the default. */
  used: boolean;
};

/** The name of band `n`'s value `name` in the effect: band 1 has the bare names, band 2 on `b2_`. */
export function bandKey(n: number, name: string): string {
  return n === 1 ? name : `b${n}_${name}`;
}

const FIELDS = ["mode", "freq", "gain", "q", "slope", "on"] as const;

/** The eight bands from an eq's values (`knob_params`). */
export function bandsOf(params: EffectParam[]): Band[] {
  const by = new Map(params.map((p) => [p.name, p]));
  const out: Band[] = [];
  for (let n = 1; n <= BANDS; n++) {
    const v: Record<string, number | string> = {};
    let moved = false;
    for (const f of FIELDS) {
      const p = by.get(bandKey(n, f));
      v[f] = p ? p.value : f === "mode" ? "bell" : 0;
      if (p && f !== "on" && p.value !== p.default) moved = true;
    }
    const on = Number(v.on);
    out.push({
      n, on, mode: v.mode as Mode, freq: Number(v.freq), gain: Number(v.gain), q: Number(v.q), slope: Number(v.slope),
      used: on > 0 || moved,
    });
  }
  return out;
}

/** The first band that is not in use, or null when all eight are. */
export function freeBand(bands: Band[]): number | null {
  return bands.find((b) => !b.used)?.n ?? null;
}

// ---------------------------------------------------------------- the response

type Coef = { b0: number; b1: number; b2: number; a1: number; a2: number };
type Kind = "lp" | "hp" | "bell" | "lowshelf" | "highshelf" | "notch";

function norm(b: number[], a: number[]): Coef {
  return { b0: b[0] / a[0], b1: b[1] / a[0], b2: b[2] / a[0], a1: a[1] / a[0], a2: a[2] / a[0] };
}

/** dsp/src/biquad.rs `rbj`: the RBJ cookbook filter. */
export function rbj(kind: Kind, f: number, gainDb: number, q: number, sr: number): Coef {
  f = Math.min(sr * 0.49, Math.max(5, f));
  q = Math.max(q, 0.05);
  const a = 10 ** (gainDb / 40);
  const w = (2 * Math.PI * f) / sr;
  const cw = Math.cos(w);
  const sw = Math.sin(w);
  const al = sw / (2 * q);
  switch (kind) {
    case "lp":
      return norm([(1 - cw) / 2, 1 - cw, (1 - cw) / 2], [1 + al, -2 * cw, 1 - al]);
    case "hp":
      return norm([(1 + cw) / 2, -(1 + cw), (1 + cw) / 2], [1 + al, -2 * cw, 1 - al]);
    case "bell":
      return norm([1 + al * a, -2 * cw, 1 - al * a], [1 + al / a, -2 * cw, 1 - al / a]);
    case "notch":
      return norm([1, -2 * cw, 1], [1 + al, -2 * cw, 1 - al]);
    case "lowshelf": {
      const sq = 2 * Math.sqrt(a) * al;
      return norm(
        [a * (a + 1 - (a - 1) * cw + sq), 2 * a * (a - 1 - (a + 1) * cw), a * (a + 1 - (a - 1) * cw - sq)],
        [a + 1 + (a - 1) * cw + sq, -2 * (a - 1 + (a + 1) * cw), a + 1 + (a - 1) * cw - sq],
      );
    }
    case "highshelf": {
      const sq = 2 * Math.sqrt(a) * al;
      return norm(
        [a * (a + 1 + (a - 1) * cw + sq), -2 * a * (a - 1 + (a + 1) * cw), a * (a + 1 + (a - 1) * cw - sq)],
        [a + 1 - (a - 1) * cw + sq, 2 * (a - 1 - (a + 1) * cw), a + 1 - (a - 1) * cw - sq],
      );
    }
  }
}

/** dsp/src/biquad.rs `butter_q`: the Q of section `k` of a Butterworth filter of `sections` sections. */
export function butterQ(sections: number, k: number): number {
  const n = 2 * sections;
  return 1 / (2 * Math.sin(((2 * k + 1) * Math.PI) / (2 * n)));
}

/** The sections a band runs through (dsp/src/eq.rs `update_band`). */
export function sections(b: Pick<Band, "mode" | "freq" | "gain" | "q" | "slope">, sr = SR): Coef[] {
  if (isCut(b.mode)) {
    const n = Math.min(4, Math.max(1, Math.round(b.slope / 12)));
    const kind: Kind = b.mode === "lowcut" ? "hp" : "lp";
    return Array.from({ length: n }, (_, k) => rbj(kind, b.freq, 0, butterQ(n, k), sr));
  }
  return [rbj(b.mode as Kind, b.freq, b.gain, b.q, sr)];
}

type Cx = [number, number];
const mul = (a: Cx, b: Cx): Cx => [a[0] * b[0] - a[1] * b[1], a[0] * b[1] + a[1] * b[0]];

/** A section's response at `f` Hz. */
function respond(c: Coef, f: number, sr: number): Cx {
  const w = (2 * Math.PI * f) / sr;
  const c1 = Math.cos(w);
  const s1 = Math.sin(w);
  const c2 = Math.cos(2 * w);
  const s2 = Math.sin(2 * w);
  const n: Cx = [c.b0 + c.b1 * c1 + c.b2 * c2, -(c.b1 * s1 + c.b2 * s2)];
  const d: Cx = [1 + c.a1 * c1 + c.a2 * c2, -(c.a1 * s1 + c.a2 * s2)];
  const m = d[0] * d[0] + d[1] * d[1];
  return [(n[0] * d[0] + n[1] * d[1]) / m, (n[1] * d[0] - n[0] * d[1]) / m];
}

/** A band's response at `f` Hz as the engine applies it: the band's sections, mixed in by `on`. */
export function bandResponse(b: Band, f: number, sr = SR): Cx {
  let h: Cx = [1, 0];
  for (const c of sections(b, sr)) h = mul(h, respond(c, f, sr));
  const on = Math.min(1, Math.max(0, b.on));
  return [1 + (h[0] - 1) * on, h[1] * on];
}

const toDb = (h: Cx) => 10 * Math.log10(Math.max(1e-30, h[0] * h[0] + h[1] * h[1]));

/** One band's gain in dB at `f` Hz. */
export function bandDb(b: Band, f: number, sr = SR): number {
  return toDb(bandResponse(b, f, sr));
}

/** The whole eq's gain in dB at `f` Hz: the bands that are on, in series. */
export function totalDb(bands: Band[], f: number, sr = SR): number {
  let h: Cx = [1, 0];
  for (const b of bands) if (b.on > 0) h = mul(h, bandResponse(b, f, sr));
  return toDb(h);
}

/** `n` frequencies from 20 Hz to 20 kHz, evenly spaced on the log axis. */
export function logFreqs(n: number): number[] {
  return Array.from({ length: n }, (_, i) => F_LO * (F_HI / F_LO) ** (i / (n - 1)));
}

// ---------------------------------------------------------------- the graph

export type View = { w: number; h: number; dbLo: number; dbHi: number };
/** The graph shows 30 dB below flat to 24 dB above (a band goes from -24 to +18 dB). */
export const DB_LO = -30;
export const DB_HI = 24;
export const view = (w: number, h: number): View => ({ w, h, dbLo: DB_LO, dbHi: DB_HI });

/** The grid: frequencies with a line, and dB with a line. */
export const GRID_HZ = [50, 100, 200, 500, 1000, 2000, 5000, 10000];
export const GRID_DB = [-24, -18, -12, -6, 0, 6, 12, 18];

export const xOf = (f: number, v: View) => (Math.log(f / F_LO) / Math.log(F_HI / F_LO)) * v.w;
export const fOf = (x: number, v: View) => F_LO * (F_HI / F_LO) ** (Math.min(v.w, Math.max(0, x)) / v.w);
export const yOf = (db: number, v: View) => ((v.dbHi - db) / (v.dbHi - v.dbLo)) * v.h;
export const dbOf = (y: number, v: View) => v.dbHi - (Math.min(v.h, Math.max(0, y)) / v.h) * (v.dbHi - v.dbLo);

/** Where a band's handle sits: its frequency across, its gain up (a band with no gain sits on 0 dB). */
export function handle(b: Band, v: View): [number, number] {
  return [xOf(b.freq, v), yOf(hasGain(b.mode) ? b.gain : 0, v)];
}

/** The band whose handle is within `r` px of (x, y), the nearest first, a band that is on before one
 *  that is off; null when none is. */
export function hit(bands: Band[], x: number, y: number, v: View, r = 10): number | null {
  let best: number | null = null;
  let bestD = Infinity;
  for (const b of bands) {
    if (!b.used) continue;
    const [hx, hy] = handle(b, v);
    const d = Math.hypot(hx - x, hy - y) + (b.on > 0 ? 0 : 0.5);
    if (d <= r && d < bestD) {
      best = b.n;
      bestD = d;
    }
  }
  return best;
}

const sig = (x: number, digits: number) => Number(x.toPrecision(digits));

/** What a drag to (x, y) sets: the frequency, and the gain of a band that has one. Frequency is kept to
 *  4 significant digits, gain to 0.1 dB. */
export function dragTo(b: Band, x: number, y: number, v: View): { freq: number; gain?: number } {
  const freq = sig(Math.min(F_HI, Math.max(F_LO, fOf(x, v))), 4);
  if (!hasGain(b.mode)) return { freq };
  const gain = Math.round(Math.min(G_HI, Math.max(G_LO, dbOf(y, v))) * 10) / 10;
  return { freq, gain: gain === 0 ? 0 : gain };
}

/** The Q after the wheel turned `dy` (positive is down): 8 steps of 100 double or halve it. Up is a
 *  higher Q (a narrower band). */
export function wheelQ(q: number, dy: number): number {
  return sig(Math.min(Q_HI, Math.max(Q_LO, q * 2 ** (-dy / 800))), 3);
}

/** The band a click on empty space adds: a bell at the click's frequency and gain. */
export function newBand(x: number, y: number, v: View): { mode: Mode; freq: number; gain: number } {
  const d = dragTo({ mode: "bell" } as Band, x, y, v);
  return { mode: "bell", freq: d.freq, gain: d.gain ?? 0 };
}

/** The curve as points on the graph, `steps` across. */
export function curvePoints(bands: Band[], v: View, steps = 200, sr = SR): [number, number][] {
  return logFreqs(steps).map((f) => [xOf(f, v), yOf(Math.min(v.dbHi, Math.max(v.dbLo, totalDb(bands, f, sr))), v)]);
}

// ---------------------------------------------------------------- text and commands

/** A frequency as the graph shows it. */
export function freqText(f: number): string {
  return f >= 1000 ? `${sig(f / 1000, 3)} kHz` : `${sig(f, 3)} Hz`;
}

/** A band as its readout shows it. */
export function bandText(b: Band): string {
  const parts = [MODE_LABEL[b.mode], freqText(b.freq)];
  if (hasGain(b.mode)) parts.push(`${b.gain > 0 ? "+" : ""}${b.gain.toFixed(1)} dB`);
  if (hasQ(b.mode)) parts.push(`Q ${sig(b.q, 3)}`);
  else parts.push(`${b.slope} dB/oct`);
  return parts.join(", ");
}

/** The command lines of an edit: all at eq `place` on `track`. */
export const eqLine = {
  add: (track: string, place: number, m: { mode: Mode; freq: number; gain: number }) =>
    `eq ${word(track)} add ${m.mode} ${num(m.freq)}Hz${hasGain(m.mode) ? ` ${num(m.gain)}dB` : ""} fx=${place}`,
  move: (track: string, place: number, n: number, m: { freq: number; gain?: number }) =>
    `eq ${word(track)} set ${n} freq=${num(m.freq)}Hz${m.gain == null ? "" : ` gain=${num(m.gain)}dB`} fx=${place}`,
  q: (track: string, place: number, n: number, q: number) => `eq ${word(track)} set ${n} q=${num(q)} fx=${place}`,
  mode: (track: string, place: number, n: number, mode: Mode) => `eq ${word(track)} set ${n} mode=${mode} fx=${place}`,
  slope: (track: string, place: number, n: number, slope: number) => `eq ${word(track)} set ${n} slope=${slope} fx=${place}`,
  on: (track: string, place: number, n: number, on: boolean) => `eq ${word(track)} ${on ? "on" : "off"} ${n} fx=${place}`,
  remove: (track: string, place: number, n: number) => `eq ${word(track)} remove ${n} fx=${place}`,
};

/** The place in the chain of the first spectrum analyser on a track, from its effect strings; null when
 *  it has none. */
export function analyserPlace(fx: string[] | undefined): number | null {
  const i = (fx ?? []).findIndex((s) => s.trim().split(/\s+/)[0] === "spectrum");
  return i < 0 ? null : i + 1;
}

/** The analyser's floor in dB from its effect string (-90 when the string leaves it out). */
export function analyserFloor(spec: string): number {
  const m = /\bfloor=(-?\d+(?:\.\d+)?)dB\b/.exec(spec);
  return m ? Number(m[1]) : -90;
}
