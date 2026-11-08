// The waveform math for audio clips (docs/editor.md part 1): which part of a sample each pixel
// column of a clip plays, and its min and max there. No drawing and no Tauri here, so the tests run
// in node (tests/waveform.test.ts). The peaks come from the Rust peak cache (core/src/peaks.rs).

/// A sample the peak cache knows: its id, rate, length, chop slices and the frames a peak covers
/// at each level, finest first.
export type Asset = { id: string; sr: number; frames: number; slices: [number, number][]; levels: number[] };

/// What the song file says about how an audio clip plays its sample (song.py).
export type ClipAudio = { start: number; loop: boolean; reverse: boolean; gainDb: number; fadeInMs: number; fadeOutMs: number };

/// One level of a sample's peaks, with the frames of the sample (or the slice) the clip plays:
/// `mm` is [min, max] pairs, `spp` the frames a pair covers, `a` and `b` the frame range.
export type Peaks = { sr: number; a: number; b: number; spp: number; mm: Float32Array };

/// The level whose peaks are nearest to one per pixel without being coarser than a pixel: the
/// largest `spp` not above `framesPerPixel`, else the finest.
export function levelFor(spps: number[], framesPerPixel: number): number {
  let best = 0;
  for (let i = 0; i < spps.length; i++) if (spps[i] <= framesPerPixel) best = i;
  return best;
}

/// A clip's sample name is `name` or `name.3` (slice 3 of a chopped sample). -> the sample name and
/// the frame range it plays, or null when the slice does not exist.
export function sampleRange(asset: Asset, sample: string): { name: string; a: number; b: number } | null {
  const dot = sample.indexOf(".");
  if (dot < 0) return { name: sample, a: 0, b: asset.frames };
  const sl = asset.slices[Number(sample.slice(dot + 1))];
  return sl ? { name: sample.slice(0, dot), a: sl[0], b: Math.min(sl[1], asset.frames) } : null;
}

export const baseName = (sample: string) => {
  const dot = sample.indexOf(".");
  return dot < 0 ? sample : sample.slice(0, dot);
};

const dbToGain = (db: number) => Math.pow(10, db / 20);

/// Min and max of `n` pixel columns of an audio clip, into `out` as [min, max] pairs scaled by the
/// clip's gain and fades. Column i covers clip time [t0 + i * spc, t0 + (i + 1) * spc) seconds,
/// cut to the clip's length `clipSec`. Follows render.py `_audio_clip`: the clip plays the sample
/// from `start` seconds (backwards when reversed), repeats it when it loops and is silent after
/// its end when it does not. A column with no audio is [0, 0].
export function waveColumns(p: Peaks, c: ClipAudio, clipSec: number, t0: number, spc: number, n: number, out: Float32Array): void {
  const sr = p.sr, m = p.b - p.a;
  const st = Math.round(c.start * sr);
  const L = Math.round(clipSec * sr);
  const gain = dbToGain(c.gainDb);
  const fi = Math.floor((c.fadeInMs / 1000) * sr), fo = Math.floor((c.fadeOutMs / 1000) * sr);
  const spp = p.spp, mm = p.mm, np = mm.length >> 1;
  let lo = Infinity, hi = -Infinity, any = false;
  // min and max of the sample frames [f0, f1), counted from the sample's (or slice's) start
  const take = (f0: number, f1: number) => {
    if (c.reverse) [f0, f1] = [m - f1, m - f0];
    f0 += p.a;
    f1 += p.a;
    let i0 = Math.floor(f0 / spp), i1 = Math.ceil(f1 / spp);
    if (i1 <= i0) i1 = i0 + 1;
    if (i0 < 0) i0 = 0;
    if (i1 > np) i1 = np;
    for (let i = i0; i < i1; i++) {
      const a = mm[2 * i], b = mm[2 * i + 1];
      if (a < lo) lo = a;
      if (b > hi) hi = b;
    }
    any = true;
  };
  for (let j = 0; j < n; j++) {
    let ta = t0 + j * spc, tb = ta + spc;
    if (ta < 0) ta = 0;
    if (tb > clipSec) tb = clipSec;
    out[2 * j] = 0;
    out[2 * j + 1] = 0;
    if (tb <= ta) continue;
    const k0 = Math.floor(ta * sr + 1e-6); // the epsilon keeps 70 / 48000 * 48000 from landing on 69.999
    const k1 = Math.min(L, Math.max(k0 + 1, Math.ceil(tb * sr - 1e-6)));
    if (k0 >= L || m <= 0) continue;
    lo = Infinity;
    hi = -Infinity;
    any = false;
    if (c.loop) {
      const span = m - st;
      if (span <= 0) continue;
      const len = k1 - k0;
      if (len >= span) take(st, m);
      else {
        const q0 = st + (k0 % span), q1 = q0 + len;
        if (q1 <= m) take(q0, q1);
        else {
          take(q0, m);
          take(st, st + (q1 - m));
        }
      }
    } else {
      const q0 = st + k0, q1 = Math.min(st + k1, m);
      if (q0 < m) take(q0, q1);
    }
    if (!any || lo > hi) continue;
    // fades are linear ramps over the first and last frames of the clip (render.py)
    const k = (k0 + k1) / 2;
    let e = gain;
    if (fi > 0 && k < fi) e *= k / fi;
    if (fo > 0 && k > L - fo) e *= Math.max(0, (L - k) / fo);
    out[2 * j] = lo * e;
    out[2 * j + 1] = hi * e;
  }
}

/// Lighter shade of a #rrggbb colour, for the waveform on a track's clip block.
export function lighten(hex: string, amount = 0.55): string {
  const n = parseInt(hex.slice(1), 16);
  const ch = [(n >> 16) & 255, (n >> 8) & 255, n & 255].map((v) => Math.round(v + (255 - v) * amount));
  return `rgb(${ch[0]}, ${ch[1]}, ${ch[2]})`;
}

/// A warped clip's waveform (docs/model.md "Clip warp"): each column shows the sample frames its
/// beats read through the warp map.
export type WarpWave = {
  /** Seconds of the sample at a beat of the map. */
  sampleAt: (beat: number) => number;
  /** The map's beat at the clip start. */
  first: number;
  /** Beats of the map a looped clip takes for one pass; 0 when it doesn't loop. */
  pass: number;
  /** Seconds of the sample a pass starts from. */
  start: number;
  /** The clip's length and its fades, in beats. */
  len: number; fadeIn: number; fadeOut: number;
  reverse: boolean; gainDb: number;
};

/// The min and max of `n` columns from `b0` beats after the clip start, `bpp` beats a column.
export function warpColumns(p: Peaks, w: WarpWave, b0: number, bpp: number, n: number, out: Float32Array): void {
  const sr = p.sr, m = p.b - p.a, gain = dbToGain(w.gainDb), spp = p.spp, mm = p.mm, np = mm.length >> 1;
  for (let j = 0; j < n; j++) {
    out[2 * j] = 0;
    out[2 * j + 1] = 0;
    let a = b0 + j * bpp, b = a + bpp;
    if (a < 0) a = 0;
    if (b > w.len) b = w.len;
    if (b <= a || m <= 0) continue;
    const wrap = w.pass > 0 ? Math.floor(a / w.pass) * w.pass : 0;
    let f0 = Math.floor(w.sampleAt(w.first + a - wrap) * sr);
    let f1 = Math.max(f0 + 1, Math.ceil(w.sampleAt(w.first + Math.min(b - wrap, w.pass > 0 ? w.pass : Infinity)) * sr));
    if (f0 >= m) continue;
    f1 = Math.min(f1, m);
    if (w.reverse) [f0, f1] = [m - f1, m - f0];
    let i0 = Math.floor((f0 + p.a) / spp), i1 = Math.ceil((f1 + p.a) / spp);
    if (i1 <= i0) i1 = i0 + 1;
    if (i0 < 0) i0 = 0;
    if (i1 > np) i1 = np;
    let lo = Infinity, hi = -Infinity;
    for (let i = i0; i < i1; i++) {
      if (mm[2 * i] < lo) lo = mm[2 * i];
      if (mm[2 * i + 1] > hi) hi = mm[2 * i + 1];
    }
    if (lo === Infinity) continue;
    let g = gain;
    if (w.fadeIn > 0 && a < w.fadeIn) g *= a / w.fadeIn;
    if (w.fadeOut > 0 && w.len - b < w.fadeOut) g *= (w.len - b) / w.fadeOut;
    out[2 * j] = lo * g;
    out[2 * j + 1] = hi * g;
  }
}
