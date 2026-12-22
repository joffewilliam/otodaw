// Tests for audio warp on the page (src/playlist/warp.ts, the warp parts of src/playlist/model.ts
// and warpColumns in src/waveform_model.ts): the map against the Rust model's, the range a marker
// can move in, the lines it sends, and a waveform that follows the markers. The `clip warp` lines
// run through the Rust model (daw-rs) as one undo step each.
// Run: npm test (needs `cargo build --release -p music-songrender --bin daw-rs-rust`).
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import * as W from "../src/playlist/warp.ts";
import * as M from "../src/playlist/model.ts";
import type { Clip, Song } from "../src/playlist/model.ts";
import { warpColumns, type Peaks, type WarpWave } from "../src/waveform_model.ts";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, "../..");
const exe = path.join(repo, "editor/target/release", process.platform === "win32" ? "daw-rs-rust.exe" : "daw-rs-rust");

const near = (a: number, b: number, what = "") => assert.ok(Math.abs(a - b) < 1e-9, `${what}: ${a} is not ${b}`);

const clip = (over: Partial<W.WarpClip> = {}): W.WarpClip => ({ start: 0, warp: true, warp_bpm: 120, warp_markers: [[1, 4], [2, 5]], ...over });

test("the map reads both ways, and past the last marker runs at the clip's tempo", () => {
  const c = clip();
  // 4 beats in the first second, one in the next, then 2 beats a second (120 bpm)
  near(W.sampleAt(c, 2), 0.5);
  near(W.sampleAt(c, 4.5), 1.5);
  near(W.sampleAt(c, 7), 3);
  near(W.beatAt(c, 0.5), 2);
  near(W.beatAt(c, 1.5), 4.5);
  near(W.beatAt(c, 3), 7);
  for (const b of [0.25, 1, 3.9, 4, 4.2, 5, 9]) near(W.beatAt(c, W.sampleAt(c, b)), b, `beat ${b}`);
});

test("a clip with no markers is its tempo only, and a clip without warp is not warped", () => {
  const c = clip({ warp_markers: [] });
  near(W.sampleAt(c, 3), 1.5);
  assert.equal(W.isWarped(c), true);
  assert.equal(W.isWarped({ start: 0 }), false);
  assert.equal(W.isWarped(clip({ warp: false })), false);
  assert.equal(W.isWarped(clip({ warp_bpm: 0 })), false);
});

test("the clip's start finds its beat, and trimming moves along the map", () => {
  const c = clip({ start: 0.5 });
  near(W.firstBeat(c), 2);
  // 3 beats later is map beat 5: the second marker
  near(W.startAfter(c, 3), 2);
  near(W.startAfter(c, -10), 0);
});

test("a marker stays between its neighbours and inside the longest stretch", () => {
  const c = clip();
  const [lo, hi] = W.markerRange(c, 0);
  assert.ok(lo > 2 / 16 && hi < 5, `${lo} to ${hi}`);
  // next marker is 1 s after it, at most 16 times faster than 2 beats a second
  assert.ok(hi <= 5 - 2 / 16, `${hi}`);
  const moved = W.withMarker(c, 0, 99);
  near(moved[0][1], hi);
  near(moved[0][0], 1);
  assert.deepEqual(moved[1], [2, 5]);
  near(W.withMarker(c, 0, -3)[0][1], lo);
  near(W.withMarker(c, 0, 3)[0][1], 3);
});

test("the markers inside a clip show, by beats from its start", () => {
  const c = clip({ start: 0.5 });
  assert.deepEqual(W.shownMarkers(c, 2.5), [[0, 2]]);
  assert.deepEqual(W.shownMarkers(c, 4), [[0, 2], [1, 3]]);
  assert.deepEqual(W.shownMarkers(c, 1), []);
  const [s, b] = W.markerAt(c, 1);
  near(s, 0.75);
  near(b, 3);
});

test("pitch text reads and writes semitones", () => {
  assert.equal(W.pitchText(0), "0");
  assert.equal(W.pitchText(3.25), "+3.25");
  assert.equal(W.pitchText(-12), "-12");
  assert.equal(W.pitchOf("-3.5"), -3.5);
  assert.equal(W.pitchOf("+7"), 7);
  assert.equal(W.pitchOf("2st"), 2);
  assert.equal(W.pitchOf(""), null);
  assert.equal(W.pitchOf("up"), null);
  assert.equal(W.pitchOf("25"), null);
});

test("the lines the page sends", () => {
  assert.equal(W.moveArgs(1, 6.5), "move 2 6.5");
  assert.equal(W.addArgs(1.25, 3), "add 1.25s 3");
  assert.equal(W.markersText([[0.5, 2], [1, 4]]), "0.5:2,1:4");
});

test("a pasted warped clip keeps its pitch, tempo and markers", () => {
  const song = { song: { name: "t", bpm: 120, key: "C minor", bars: 8, sections: [] }, tracks: [{ name: "a", kind: "track" }], clips: [] } as unknown as Song;
  const c = { track: "a", bars: [1, 1], beat: 1, sample: "s", start: 0, gain_db: 0, transpose: -3.5, warp: true, warp_bpm: 128, warp_markers: [[0.5, 2], [1, 4]] } as unknown as Clip;
  const lines = M.pasteLines(song, { clips: [{ clip: c, track: "a", at: 0, beats: 4 }], len: 4 }, 0);
  assert.equal(lines.length, 1);
  assert.match(lines[0], /transpose=-3\.5/);
  assert.match(lines[0], /warp=128/);
  assert.match(lines[0], /warp_markers=0\.5:2,1:4/);
});

/// A second of samples whose peaks are a burst at 0.5 s.
function peaks(): Peaks {
  const sr = 1000, spp = 10, np = 100;
  const mm = new Float32Array(np * 2);
  mm[2 * 50] = -1;
  mm[2 * 50 + 1] = 1;
  return { sr, spp, a: 0, b: sr, mm } as unknown as Peaks;
}

const wave = (c: W.WarpClip, len: number): WarpWave => ({
  sampleAt: (b) => W.sampleAt(c, b), first: W.firstBeat(c), pass: 0, start: c.start, len, fadeIn: 0, fadeOut: 0, reverse: false, gainDb: 0,
});

const loudest = (out: Float32Array) => {
  let at = -1, v = 0;
  for (let j = 0; j < out.length / 2; j++) if (out[2 * j + 1] > v) { v = out[2 * j + 1]; at = j; }
  return at;
};

test("the waveform follows the markers", () => {
  // no markers: 0.5 s is beat 1 at 120 bpm
  const n = 40, bpp = 0.05, out = new Float32Array(2 * n);
  warpColumns(peaks(), wave(clip({ warp_markers: [] }), 2), 0, bpp, n, out);
  assert.ok(Math.abs(loudest(out) * bpp - 1) <= bpp, `burst at beat ${loudest(out) * bpp}`);
  // the marker pins 0.5 s to beat 1.5, so the burst draws there
  warpColumns(peaks(), wave(clip({ warp_markers: [[0.5, 1.5]] }), 2), 0, bpp, n, out);
  assert.ok(Math.abs(loudest(out) * bpp - 1.5) <= bpp, `burst at beat ${loudest(out) * bpp}`);
});

test("nothing draws past the clip's end", () => {
  const n = 40, out = new Float32Array(2 * n).fill(9);
  warpColumns(peaks(), wave(clip({ warp_markers: [] }), 0.5), 0, 0.05, n, out);
  assert.equal(loudest(out), -1);
  assert.equal(out[2 * 39 + 1], 0);
});

test("each warp line is one undo step in the Rust model", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "page-warp-"));
  try {
    const file = path.join(dir, "t.song.toml");
    const settings = path.join(dir, "settings.toml");
    fs.writeFileSync(settings, `tools = ${JSON.stringify(path.join(dir, "tools").replace(/\\/g, "/"))}\nreports = ${JSON.stringify(path.join(dir, "reports").replace(/\\/g, "/"))}\n`);
    const run = (lines: string[]) => {
      const r = spawnSync(exe, ["--who", "user", file, "-"], { input: lines.join("\n") + "\n", encoding: "utf8", env: { ...process.env, MUSIC_SETTINGS: settings, MUSIC_CODE: repo } });
      assert.equal(r.status, 0, `the lines failed:\n${lines.join("\n")}\n---\n${r.stdout}${r.stderr}`);
      return r.stdout;
    };
    const wav = path.join(dir, "tone.wav").replace(/\\/g, "/");
    // a mono 16-bit sine at -20 dBFS, 2 s
    const sr = 48000, n = 2 * sr, b = Buffer.alloc(44 + n * 2);
    b.write("RIFF", 0); b.writeUInt32LE(36 + n * 2, 4); b.write("WAVE", 8); b.write("fmt ", 12);
    b.writeUInt32LE(16, 16); b.writeUInt16LE(1, 20); b.writeUInt16LE(1, 22); b.writeUInt32LE(sr, 24);
    b.writeUInt32LE(sr * 2, 28); b.writeUInt16LE(2, 32); b.writeUInt16LE(16, 34); b.write("data", 36); b.writeUInt32LE(n * 2, 40);
    for (let i = 0; i < n; i++) b.writeInt16LE(Math.round(0.1 * 32767 * Math.sin((2 * Math.PI * 220 * i) / sr)), 44 + i * 2);
    fs.writeFileSync(wav, b);
    run(['new key="C minor" bpm=120 bars=16 genre=riddim', `sample pad "${wav}"`, "track add pad", "clip pad 1 pad beats=4", "clip warp pad 1 on"]);
    const before = fs.readFileSync(file, "utf8");
    assert.match(run([`clip warp pad 1 ${W.addArgs(1, 2)}`]), /1 marker/);
    const added = fs.readFileSync(file, "utf8");
    assert.match(added, /warp_markers = \[/);
    run([`clip warp pad 1 ${W.moveArgs(0, 3)}`]);
    assert.notEqual(fs.readFileSync(file, "utf8"), added);
    run(["undo"]);
    assert.equal(fs.readFileSync(file, "utf8"), added);
    run(["undo"]);
    assert.equal(fs.readFileSync(file, "utf8"), before);
    run(["clip set pad 1 transpose=-3.5"]);
    assert.match(fs.readFileSync(file, "utf8"), /transpose = -3\.5/);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
