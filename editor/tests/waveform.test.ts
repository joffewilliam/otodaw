// Tests for src/waveform_model.ts: which part of a sample each column of a clip plays, checked
// against a port of render.py `_audio_clip`. Run: npm test (node --experimental-strip-types --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import { baseName, levelFor, lighten, sampleRange, waveColumns, type Asset, type ClipAudio, type Peaks } from "../src/waveform_model.ts";

const SR = 48000;

/// Deterministic pseudo-random sample in [-1, 1].
function noise(n: number, seed = 1): Float32Array {
  const x = new Float32Array(n);
  let s = seed;
  for (let i = 0; i < n; i++) {
    s = (s * 1664525 + 1013904223) >>> 0;
    x[i] = (s / 2 ** 32) * 2 - 1;
  }
  return x;
}

/// Peaks of one channel at `spp` frames a peak, like core/src/peaks.rs.
function peaksOf(x: Float32Array, spp: number, a = 0, b = x.length): Peaks {
  const n = Math.ceil(x.length / spp);
  const mm = new Float32Array(2 * n);
  for (let i = 0; i < n; i++) {
    let lo = Infinity, hi = -Infinity;
    for (let k = i * spp; k < Math.min(x.length, (i + 1) * spp); k++) {
      lo = Math.min(lo, x[k]);
      hi = Math.max(hi, x[k]);
    }
    mm[2 * i] = lo;
    mm[2 * i + 1] = hi;
  }
  return { sr: SR, a, b, spp, mm };
}

const clip = (o: Partial<ClipAudio> = {}): ClipAudio => ({ start: 0, loop: false, reverse: false, gainDb: 0, fadeInMs: 0, fadeOutMs: 0, ...o });

/// render.py `_audio_clip`: the samples a clip plays, L frames, from the slice x.
function render(x: Float32Array, c: ClipAudio, L: number): Float32Array {
  const smp = c.reverse ? Float32Array.from(x).reverse() : x;
  const st = Math.round(c.start * SR), m = smp.length;
  const seg = new Float32Array(L);
  if (c.loop) {
    const span = m - st;
    for (let k = 0; k < L; k++) seg[k] = smp[st + (k % span)];
  } else {
    const take = Math.max(0, Math.min(L, m - st));
    for (let k = 0; k < take; k++) seg[k] = smp[st + k];
  }
  const fi = Math.floor((c.fadeInMs / 1000) * SR), fo = Math.floor((c.fadeOutMs / 1000) * SR);
  const g = Math.pow(10, c.gainDb / 20);
  for (let k = 0; k < L; k++) {
    let e = g;
    if (fi > 0 && k < Math.min(fi, L)) e *= k / Math.min(fi, L);
    const q = Math.min(fo, L);
    if (fo > 0 && k >= L - q) e *= q > 1 ? 1 - (k - (L - q)) / (q - 1) : 1;
    seg[k] *= e;
  }
  return seg;
}

/// min and max of seg over each column of `per` frames
function columnsOf(seg: Float32Array, per: number, n: number): number[] {
  const out: number[] = [];
  for (let j = 0; j < n; j++) {
    const s = seg.subarray(j * per, Math.min(seg.length, (j + 1) * per));
    out.push(s.length ? Math.min(...s) : 0, s.length ? Math.max(...s) : 0);
  }
  return out;
}

function check(x: Float32Array, c: ClipAudio, L: number, per: number, spp: number, slack = 0) {
  const n = Math.ceil(L / per);
  const out = new Float32Array(2 * n);
  waveColumns(peaksOf(x, spp), c, L / SR, 0, per / SR, n, out);
  const want = columnsOf(render(x, c, L), per, n);
  for (let i = 0; i < out.length; i++) {
    if (spp === 1) assert.ok(Math.abs(out[i] - want[i]) <= 1e-5 + slack, `column ${i >> 1} ${i % 2 ? "max" : "min"}: ${out[i]} vs ${want[i]}`);
    else if (i % 2) assert.ok(out[i] >= want[i] - 1e-5 - slack, `column ${i >> 1} max ${out[i]} < ${want[i]}`);
    else assert.ok(out[i] <= want[i] + 1e-5 + slack, `column ${i >> 1} min ${out[i]} > ${want[i]}`);
  }
}

test("a plain clip plays the sample from its start", () => {
  check(noise(5000), clip(), 5000, 50, 1);
});

test("a clip longer than the sample is silent after the sample's end", () => {
  const x = noise(3000);
  const L = 7000;
  const out = new Float32Array(2 * 70);
  waveColumns(peaksOf(x, 1), clip(), L / SR, 0, 100 / SR, 70, out);
  assert.ok(out[2 * 10] !== 0 || out[2 * 10 + 1] !== 0); // inside the sample
  for (let j = 31; j < 70; j++) assert.deepEqual([out[2 * j], out[2 * j + 1]], [0, 0], `column ${j}`);
  check(x, clip(), L, 100, 1);
});

test("start offset, gain and reverse", () => {
  const x = noise(8000, 3);
  check(x, clip({ start: 0.05 }), 4000, 40, 1);
  check(x, clip({ gainDb: -6 }), 4000, 40, 1);
  check(x, clip({ reverse: true }), 8000, 80, 1);
  check(x, clip({ reverse: true, start: 0.04, gainDb: 3 }), 8000, 80, 1);
});

test("a looping clip repeats the sample from its start offset, across the seam", () => {
  const x = noise(1000, 5);
  check(x, clip({ loop: true }), 4500, 70, 1);
  check(x, clip({ loop: true, start: 200 / SR }), 4500, 70, 1);
  check(x, clip({ loop: true, reverse: true }), 4500, 33, 1);
  // a column wider than the sample holds the whole sample
  const out = new Float32Array(2);
  waveColumns(peaksOf(x, 1), clip({ loop: true }), 6000 / SR, 0, 3000 / SR, 1, out);
  assert.equal(out[0], Math.min(...x));
  assert.equal(out[1], Math.max(...x));
});

test("fades ramp the first and last frames of the clip", () => {
  const x = new Float32Array(48000).fill(1);
  const c = clip({ fadeInMs: 100, fadeOutMs: 200 });
  const per = 480, n = 100;
  const out = new Float32Array(2 * n);
  waveColumns(peaksOf(x, 64), c, 1, 0, per / SR, n, out);
  assert.ok(out[1] < 0.06, `starts near 0: ${out[1]}`);
  assert.ok(out[2 * 5 + 1] > 0.5 && out[2 * 5 + 1] < 0.6, "half way up the fade-in");
  assert.ok(Math.abs(out[2 * 30 + 1] - 1) < 1e-6, "full level between the fades");
  assert.ok(out[2 * 99 + 1] < 0.06, `ends near 0: ${out[2 * 99 + 1]}`);
  const render1 = render(x, c, 48000);
  const want = columnsOf(render1, per, n);
  for (let j = 0; j < n; j++) assert.ok(Math.abs(out[2 * j + 1] - want[2 * j + 1]) < per / (0.1 * SR) + 0.01, `column ${j}`);
});

test("coarser peaks never show less than the sample holds", () => {
  const x = noise(20000, 9);
  for (const spp of [64, 512]) {
    check(x, clip({ gainDb: -2 }), 20000, 700, spp);
    check(x, clip({ start: 0.1, reverse: true }), 10000, 300, spp);
    check(x, clip({ loop: true, start: 0.02 }), 30000, 900, spp);
  }
});

test("a slice plays only its frames of the sample", () => {
  const whole = noise(10000, 7);
  const slice = whole.subarray(2000, 6000);
  const pk = peaksOf(whole, 1, 2000, 6000);
  const L = 4000, per = 40, n = 100;
  const out = new Float32Array(2 * n);
  waveColumns(pk, clip(), L / SR, 0, per / SR, n, out);
  const want = columnsOf(render(Float32Array.from(slice), clip(), L), per, n);
  for (let i = 0; i < out.length; i++) assert.ok(Math.abs(out[i] - want[i]) < 1e-5, `value ${i}`);
  // reversed: the slice backwards, not the whole sample
  waveColumns(pk, clip({ reverse: true }), L / SR, 0, per / SR, n, out);
  const wantRev = columnsOf(render(Float32Array.from(slice), clip({ reverse: true }), L), per, n);
  for (let i = 0; i < out.length; i++) assert.ok(Math.abs(out[i] - wantRev[i]) < 1e-5, `reversed value ${i}`);
});

test("columns cut at the clip's ends, and a window that starts before the clip", () => {
  const x = noise(2000, 2);
  const out = new Float32Array(2 * 10);
  // the first columns are before the clip start: silent; the clip's length caps the rest
  waveColumns(peaksOf(x, 1), clip(), 1000 / SR, -300 / SR, 100 / SR, 10, out);
  for (let j = 0; j < 3; j++) assert.deepEqual([out[2 * j], out[2 * j + 1]], [0, 0]);
  const full = new Float32Array(2 * 10);
  waveColumns(peaksOf(x, 1), clip(), 1000 / SR, 0, 100 / SR, 10, full);
  assert.deepEqual([out[2 * 3], out[2 * 3 + 1]], [full[0], full[1]]);
  // a window past the end
  waveColumns(peaksOf(x, 1), clip(), 1000 / SR, 900 / SR, 100 / SR, 3, out);
  assert.deepEqual([out[2], out[3], out[4], out[5]], [0, 0, 0, 0]);
});

test("an empty sample and a start past its end give silence", () => {
  const out = new Float32Array(4);
  out.fill(9);
  waveColumns(peaksOf(new Float32Array(0), 64, 0, 0), clip(), 0.1, 0, 0.01, 2, out);
  assert.deepEqual([...out], [0, 0, 0, 0]);
  waveColumns(peaksOf(noise(100), 1), clip({ start: 1, loop: true }), 0.1, 0, 0.01, 2, out);
  assert.deepEqual([...out], [0, 0, 0, 0]);
});

test("level choice, slice ranges and shades", () => {
  assert.equal(levelFor([64, 512, 4096, 32768], 30), 0);
  assert.equal(levelFor([64, 512, 4096, 32768], 600), 1);
  assert.equal(levelFor([64, 512, 4096, 32768], 4096), 2);
  assert.equal(levelFor([64, 512, 4096, 32768], 1e7), 3);
  const a: Asset = { id: "x", sr: SR, frames: 1000, slices: [[0, 400], [400, 1200]], levels: [64] };
  assert.deepEqual(sampleRange(a, "bass"), { name: "bass", a: 0, b: 1000 });
  assert.deepEqual(sampleRange(a, "bass.1"), { name: "bass", a: 400, b: 1000 });
  assert.equal(sampleRange(a, "bass.2"), null);
  assert.equal(baseName("bass.3"), "bass");
  assert.equal(baseName("kick"), "kick");
  assert.equal(lighten("#000000", 0.5), "rgb(128, 128, 128)");
  assert.equal(lighten("#5b8def", 0), "rgb(91, 141, 239)");
});
