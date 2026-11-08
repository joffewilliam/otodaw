// Waveforms on the timeline's audio clips (docs/editor.md part 1). The Rust peak cache
// (core/src/peaks.rs) computes min/max peaks per sample on a thread of its own and sends a
// "peaks-ready" event; this file keeps what it sends and draws each clip's waveform from the
// level that has about one peak a pixel. A clip whose peaks are not here yet gets no waveform, so
// the timeline shows its plain block.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { baseName, lighten, levelFor, sampleRange, waveColumns, warpColumns, type Asset, type ClipAudio, type Peaks } from "./waveform_model";
import { beatAt, firstBeat, isWarped, sampleAt, type WarpClip } from "./playlist/warp";

type Info = { version: number; samples: Record<string, { id: string; ready: boolean; frames?: number; sr?: number; slices?: [number, number][]; levels?: number[] }> };

/// The parts of a song clip the waveform needs.
export type WaveClip = {
  sample: string; notes: string | null; start: number; loop: boolean; reverse: boolean; gain_db: number; fade_in_ms: number; fade_out_ms: number;
  /** Plays the sample this many times as long (1 or none: as it is). */
  stretch?: number;
} & Partial<WarpClip>;

/// A sample's asset with the levels fetched so far (by level) and the ones on their way.
type Held = Asset & { data: (Float32Array | undefined)[]; asking: boolean[] };
let assets = new Map<string, Held>();
/** Called when new peaks are here (the slice editor redraws). */
const watchers = new Set<() => void>();
export function onPeaks(f: () => void): () => void {
  watchers.add(f);
  return () => watchers.delete(f);
}
const told = () => watchers.forEach((f) => f());

async function refresh() {
  const info = await invoke<Info>("peak_info");
  const byId = new Map([...assets.values()].map((a) => [a.id, a]));
  const next = new Map<string, Held>();
  for (const [name, s] of Object.entries(info.samples)) {
    if (!s.ready) continue;
    // the same file keeps what was fetched for it
    next.set(name, byId.get(s.id) ?? { id: s.id, sr: s.sr!, frames: s.frames!, slices: s.slices || [], levels: s.levels!, data: [], asking: [] });
  }
  assets = next;
  // the coarsest level is small: have it at once, so a clip never waits to show something
  for (const a of next.values()) ask(a, a.levels.length - 1);
  told();
}

function ask(a: Held, level: number) {
  if (a.data[level] || a.asking[level]) return;
  a.asking[level] = true;
  invoke<ArrayBuffer>("peak_data", { id: a.id, level })
    .then((buf) => {
      a.data[level] = new Float32Array(buf);
      told();
    })
    .catch((e) => console.error(e))
    .finally(() => (a.asking[level] = false));
}

/// Start listening for peaks. Call once, after the window loads.
export async function initWaveforms() {
  await listen("peaks-ready", () => refresh().catch((e) => console.error(e)));
  await refresh();
}

/// The peaks to draw `sample` at `framesPerPixel` frames a pixel: the right level when it is here,
/// else the nearest one that is (asking for the right one), else null.
export function peaksFor(sample: string, framesPerPixel: number): Peaks | null {
  const a = assets.get(baseName(sample));
  if (!a) return null;
  const r = sampleRange(a, sample);
  if (!r) return null;
  const want = levelFor(a.levels, framesPerPixel);
  ask(a, want);
  for (const d of [0, 1, -1, 2, -2, 3, -3]) {
    const l = want + d;
    const mm = l >= 0 && l < a.levels.length ? a.data[l] : undefined;
    if (mm) return { sr: a.sr, a: r.a, b: r.b, spp: a.levels[l], mm };
  }
  return null;
}

/// What the peak cache knows of a song sample (id, rate, length, slices), or null before its peaks.
export function assetOf(sample: string): Asset | null {
  return assets.get(baseName(sample)) ?? null;
}

/// The length in seconds of a song sample (or slice) once its peaks are in, else null.
export function sampleSec(sample: string): number | null {
  const a = assets.get(baseName(sample));
  if (!a || !a.sr) return null;
  const r = sampleRange(a, sample);
  return r ? (r.b - r.a) / a.sr : null;
}

let scratch = new Float32Array(2048);
const shades = new Map<string, string>();

export type WavePlace = {
  /// canvas x of the clip's start (may be left of the view) and its drawn width
  x: number; w: number;
  /// the clip's row: top and height
  y: number; h: number;
  /// pixels a bar and seconds a bar
  ppb: number; secPerBar: number;
  /// the visible x range
  from: number; to: number;
  /// the track's colour
  color: string;
  /// the clip's length in seconds
  clipSec: number;
  /// seconds of the clip before `x` (a piece of a clip that crosses a tempo change); 0 for the whole clip
  skipSec?: number;
};

/// Draw the waveform of an audio clip over its block, mirrored around the middle of the row. Returns
/// false (nothing drawn) for a note clip or while its peaks are not here.
export function drawClipWave(ctx: CanvasRenderingContext2D, c: WaveClip, p: WavePlace): boolean {
  if (c.notes != null) return false;
  if (isWarped(c as WarpClip)) return drawWarped(ctx, c, p);
  // seconds of the sample a pixel: a stretched clip plays its sample `k` times as long, so its
  // times (start, fades, length) are seconds of the stretched sample
  const k = c.stretch && c.stretch > 0 ? c.stretch : 1;
  const spc = p.secPerBar / p.ppb / k;
  const a = assets.get(baseName(c.sample));
  const pk = peaksFor(c.sample, spc * (a ? a.sr : 48000));
  if (!pk) return false;
  const p0 = Math.max(Math.floor(p.from), Math.floor(p.x));
  const p1 = Math.min(Math.ceil(p.to), Math.ceil(p.x + p.w));
  const n = p1 - p0;
  if (n <= 0) return true;
  if (scratch.length < n * 2) scratch = new Float32Array(Math.max(n * 2, scratch.length * 2));
  const audio: ClipAudio = { start: c.start / k, loop: c.loop, reverse: c.reverse, gainDb: c.gain_db, fadeInMs: c.fade_in_ms / k, fadeOutMs: c.fade_out_ms / k };
  waveColumns(pk, audio, p.clipSec / k, (p0 - p.x) * spc + (p.skipSec ?? 0) / k, spc, n, scratch);
  paintColumns(ctx, p, p0, n);
  return true;
}

/// A warped clip's waveform: pixels are beats, and each reads the sample through the warp map.
function drawWarped(ctx: CanvasRenderingContext2D, c: WaveClip, p: WavePlace): boolean {
  const w = c as WaveClip & WarpClip;
  const bpp = 4 / p.ppb;
  const per = 60 / w.warp_bpm!;
  const a = assets.get(baseName(c.sample));
  const pk = peaksFor(c.sample, bpp * per * (a ? a.sr : 48000));
  if (!pk) return false;
  const p0 = Math.max(Math.floor(p.from), Math.floor(p.x));
  const p1 = Math.min(Math.ceil(p.to), Math.ceil(p.x + p.w));
  const n = p1 - p0;
  if (n <= 0) return true;
  if (scratch.length < n * 2) scratch = new Float32Array(Math.max(n * 2, scratch.length * 2));
  const first = firstBeat(w);
  const total = sampleSec(c.sample);
  const pass = c.loop && total != null ? beatAt(w, total) - first : 0;
  const len = p.w * bpp;
  const beatSec = p.secPerBar / 4;
  warpColumns(pk, { sampleAt: (b) => sampleAt(w, b), first, pass, start: c.start, len, fadeIn: c.fade_in_ms / 1000 / beatSec, fadeOut: c.fade_out_ms / 1000 / beatSec, reverse: c.reverse, gainDb: c.gain_db }, (p0 - p.x) * bpp, bpp, n, scratch);
  paintColumns(ctx, p, p0, n);
  return true;
}

/// Draw the columns in `scratch`, mirrored around the middle of the row.
function paintColumns(ctx: CanvasRenderingContext2D, p: WavePlace, p0: number, n: number): void {
  let shade = shades.get(p.color);
  if (!shade) shades.set(p.color, (shade = lighten(p.color)));
  const mid = p.y + p.h / 2, half = p.h / 2 - 0.5;
  ctx.fillStyle = shade;
  ctx.beginPath();
  for (let i = 0; i < n; i++) {
    const lo = scratch[2 * i], hi = scratch[2 * i + 1];
    if (lo === 0 && hi === 0) continue;
    let top = mid - Math.min(1, hi) * half, bot = mid - Math.max(-1, lo) * half;
    if (bot - top < 1) {
      // quiet audio stays a visible line
      top = mid - 0.5;
      bot = mid + 0.5;
    }
    ctx.rect(p0 + i, top, 1, bot - top);
  }
  ctx.fill();
}
