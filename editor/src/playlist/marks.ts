// The row above the playlist's ruler: the song's tempo changes, time signatures and markers
// (`[[tempo]]`, `[[signature]]`, `[[marker]]`). Each edit is one command line from
// `help tempo`, `help signature` and `help marker` (`tempo 17 150`, `signature 9 7/8`, `marker 9 Drop`, `... off`,
// `... move 9 to 13`), so it is one undo step. No drawing and no DOM here (tests/marks.test.ts).
import { quote, num, type Song } from "./model.ts";
import { timingOf } from "./timing.ts";

export type Kind = "tempo" | "signature" | "marker";
/// `ramp`: a tempo change that ramps there from the previous change's bar.
export type Item = { kind: Kind; bar: number; text: string; ramp?: boolean };
/// The order items at one bar show in, left to right.
const ORDER: Kind[] = ["tempo", "signature", "marker"];

/// Every change and marker, by bar, then tempo, signature, marker.
export function items(song: Song): Item[] {
  const out: Item[] = [
    ...(song.tempo || []).map((t) => ({ kind: "tempo" as const, bar: t.bar, text: num(t.bpm), ...(t.ramp ? { ramp: true } : {}) })),
    ...(song.signature || []).map((s) => ({ kind: "signature" as const, bar: s.bar, text: `${s.num}/${s.den}` })),
    ...(song.marker || []).map((m) => ({ kind: "marker" as const, bar: m.bar, text: m.name })),
  ];
  return out.sort((a, b) => a.bar - b.bar || ORDER.indexOf(a.kind) - ORDER.indexOf(b.kind));
}

/// Where each item draws: from its bar line on, items at one bar side by side. `xOfBar` gives a
/// bar line's x, `width` an item's width in px.
export type ItemBox = Item & { x: number; w: number };
export function layout(list: Item[], xOfBar: (bar: number) => number, width: (it: Item) => number): ItemBox[] {
  const out: ItemBox[] = [];
  let bar = -1, x = 0;
  for (const it of list) {
    if (it.bar !== bar) {
      bar = it.bar;
      x = xOfBar(bar);
    }
    const w = width(it);
    out.push({ ...it, x, w });
    x += w + 2;
  }
  return out;
}
/// The item under x, the last drawn first.
export function itemAt(boxes: ItemBox[], x: number): ItemBox | null {
  for (let k = boxes.length - 1; k >= 0; k--) if (x >= boxes[k].x && x <= boxes[k].x + boxes[k].w) return boxes[k];
  return null;
}

/// What a typed value is as a tempo (BPM, the model takes 40 to 300), a signature (`7/8`) or a
/// marker name, or null.
export function valueOf(kind: Kind, typed: string): string | null {
  const v = typed.trim();
  if (!v) return null;
  if (kind === "tempo") {
    const b = Number(v.replace(/\s*bpm$/i, ""));
    return b >= 40 && b <= 300 ? num(Math.round(b * 1000) / 1000) : null;
  }
  if (kind === "signature") {
    const m = v.match(/^(\d+)\s*\/\s*(\d+)$/);
    if (!m) return null;
    const n = Number(m[1]), d = Number(m[2]);
    return n >= 1 && n <= 64 && [1, 2, 4, 8, 16, 32].includes(d) ? `${n}/${d}` : null;
  }
  return v.toLowerCase() === "off" ? null : quote(v);
}

/// The line that sets `kind` at `bar` to a typed value, or null when the value doesn't read (or a
/// tempo change at bar 1, which is the song BPM). `ramp`: a tempo change stays a ramp.
export function setLine(kind: Kind, bar: number, typed: string, ramp = false): string | null {
  const v = valueOf(kind, typed);
  if (v == null || bar < 1 || (kind === "tempo" && bar < 2)) return null;
  return `${kind} ${bar} ${v}${kind === "tempo" && ramp ? " ramp" : ""}`;
}

/// The tempo ramps as slopes: from the start of the previous change's bar (bar 1 for the first)
/// to the ramp's bar, from the tempo there to the ramp's.
export type Slope = { from: number; to: number; bpm0: number; bpm1: number };
export function slopes(song: Song): Slope[] {
  const out: Slope[] = [];
  let from = 1, bpm = song.song.bpm || 120;
  for (const t of song.tempo || []) {
    if (t.ramp) out.push({ from, to: t.bar, bpm0: bpm, bpm1: t.bpm });
    from = t.bar;
    bpm = t.bpm;
  }
  return out;
}
export const removeLine = (it: Item) => `${it.kind} ${it.bar} off`;
/// The line that turns a tempo change's ramp on or off at the same BPM, or null for a signature
/// or a marker.
export function rampLine(it: Item): string | null {
  if (it.kind !== "tempo") return null;
  return `tempo ${it.bar} ${it.text}${it.ramp ? "" : " ramp"}`;
}

/// The lowest bar an item of this kind goes on.
export const firstBar = (kind: Kind) => (kind === "tempo" ? 2 : 1);
/// The line that moves an item to bar `to`, or null when it stays, `to` is not a bar it can go
/// on, or that bar has one of the same kind already.
export function moveLine(song: Song, it: Item, to: number): string | null {
  if (to === it.bar || to < firstBar(it.kind) || to > song.song.bars) return null;
  if (items(song).some((o) => o.kind === it.kind && o.bar === to)) return null;
  return `${it.kind} move ${it.bar} to ${to}`;
}

/// What a new tempo or signature box starts with: the value at that bar now.
export function valueAt(song: Song, kind: Kind, bar: number): string {
  const t = timingOf(song);
  if (kind === "tempo") return num(t.bpmAtBeat(t.beatAt(bar)));
  if (kind === "signature") return t.sigAtBar(bar).join("/");
  return "";
}

export const KIND_LABEL: Record<Kind, string> = { tempo: "Tempo", signature: "Time signature", marker: "Marker" };
