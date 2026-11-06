// Takes the drops from the browser panel (panel.ts fires `browser-dragover` and `browser-drop` on
// the element under the pointer): a sample on the timeline becomes a clip, an effect on a mixer
// insert chain becomes `fx <track> add <effect>`. Each goes through `edit` as one batch, so it is
// one undo step. The channel rack takes its own drops (rack.ts). The rules are in drops_model.ts.
import { invoke } from "@tauri-apps/api/core";
import { showError } from "../shell";
import { errorLine, gapAt, pluginDrop, sampleDrop, type SongSamples, type Spot } from "./drops_model";
import { DRAG_EVENTS, type DragDetail, type PluginPayload, type SamplePayload } from "./model";

/** A drop spot with the client position of the clip's start line, for the marker. */
export type Placed = Spot & { x: number; y: number; h: number };

/** What the timeline gives the browser: the hit test. It returns the spot under a client point,
 * or null when that is not a plain track's lane. */
export type TimelineHooks = {
  timelineSpotAt?: (clientX: number, clientY: number) => Placed | null;
};
const hooks = () => window as unknown as TimelineHooks;

type SongNow = { song: { bars: number; bpm: number }; samples?: SongSamples };

async function edit(lines: string[]): Promise<void> {
  try {
    const r = await invoke<{ ok: boolean; output: string[] }>("edit", { lines });
    if (!r.ok) showError(errorLine(r.output));
  } catch (err) {
    showError(String(err));
  }
}

async function songNow(): Promise<SongNow | null> {
  const r = await invoke<{ song: SongNow | null }>("song");
  return r.song;
}

const detail = (e: Event) => (e as CustomEvent<DragDetail>).detail;
const sampleOf = (e: Event) => (detail(e).payload.type === "sample" ? (detail(e).payload as SamplePayload) : null);
const pluginOf = (e: Event) => (detail(e).payload.type === "plugin" ? (detail(e).payload as PluginPayload) : null);
const within = (e: Event, sel: string) => (e.target as Element | null)?.closest?.(sel) ?? null;

// ------------------------------------------------------------------ the marker
let marker: HTMLElement | null = null;
function mark(x: number, y: number, h: number) {
  marker ??= document.body.appendChild(Object.assign(document.createElement("div"), { className: "bw-mark" }));
  Object.assign(marker.style, { display: "block", left: `${x - 1}px`, top: `${y}px`, height: `${h}px` });
}
function unmark() {
  if (marker) marker.style.display = "none";
}

// ------------------------------------------------------------------ the timeline
function overTimeline(e: Event): boolean {
  if (!sampleOf(e) || !within(e, "#tl")) return false;
  const { x, y } = detail(e);
  const spot = hooks().timelineSpotAt?.(x, y);
  if (!spot) {
    unmark();
    return false;
  }
  mark(spot.x, spot.y, spot.h);
  return true;
}

async function dropTimeline(e: Event) {
  const p = sampleOf(e)!;
  const { x, y } = detail(e);
  const spot = hooks().timelineSpotAt?.(x, y);
  const song = await songNow();
  if (!spot || !song) return;
  await edit(sampleDrop(p, spot, { bars: song.song.bars, bpm: song.song.bpm, samples: song.samples ?? {} }));
}

// ------------------------------------------------------------------ the mixer's insert chains
let line: HTMLElement | null = null;

function chain(e: Event): { box: HTMLElement; track: string; rows: HTMLElement[] } | null {
  const box = within(e, ".mx-ins") as HTMLElement | null;
  const name = box?.closest(".mx-strip")?.querySelector(".mx-name")?.textContent;
  if (!box || !name) return null;
  return { box, track: name, rows: [...box.querySelectorAll<HTMLElement>(".mx-slot")] };
}

function gapOf(c: { rows: HTMLElement[] }, y: number): number {
  return gapAt(
    c.rows.map((r) => {
      const b = r.getBoundingClientRect();
      return b.top + b.height / 2;
    }),
    y,
  );
}

function overChain(e: Event): boolean {
  const p = pluginOf(e);
  const c = p && chain(e);
  if (!p || !c || p.kind !== "effect") return false;
  const gap = gapOf(c, detail(e).y);
  const rect = c.box.getBoundingClientRect();
  const ref = (c.rows[Math.min(gap, c.rows.length - 1)] ?? c.box).getBoundingClientRect();
  line ??= Object.assign(document.createElement("div"), { className: "mx-gap" });
  c.box.append(line);
  line.style.top = `${(gap < c.rows.length ? ref.top : ref.bottom) - rect.top - 1}px`;
  return true;
}

function leave() {
  unmark();
  line?.remove();
}

async function dropChain(e: Event) {
  const p = pluginOf(e)!;
  const c = chain(e);
  if (!c) return;
  const text = pluginDrop(p, c.track, gapOf(c, detail(e).y), c.rows.length);
  if (text) await edit([text]);
}

/** Start listening. */
export function initDrops() {
  document.addEventListener(DRAG_EVENTS.over, (e) => {
    if (overTimeline(e) || overChain(e)) e.preventDefault();
    else leave();
  });
  document.addEventListener(DRAG_EVENTS.leave, leave);
  document.addEventListener(DRAG_EVENTS.drop, (e) => {
    leave();
    if (sampleOf(e) && within(e, "#tl")) void dropTimeline(e);
    else if (pluginOf(e) && within(e, ".mx-ins")) void dropChain(e);
  });
}
