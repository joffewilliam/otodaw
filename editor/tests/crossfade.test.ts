// Tests for crossfades on the playlist (src/playlist/model.ts, "crossfadeLines" and "fadeGain"):
// which moves get a `clip crossfade` line, the curve the fades are drawn with, and a drag through
// the Rust model (daw-rs) as one undo step.
// Run: npm test (needs `cargo build --release -p music-songrender --bin daw-rs-rust`).
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import * as M from "../src/playlist/model.ts";
import type { Clip, Song } from "../src/playlist/model.ts";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, "../..");
const exe = path.join(repo, "editor/target/release", process.platform === "win32" ? "daw-rs-rust.exe" : "daw-rs-rust");

const tr = (name: string) => ({ name, kind: "track", group: "", volume_db: 0, pan: 0, mute: false });
const clip = (o: Partial<Clip>): Clip => ({
  track: "pad", bars: [1, 1], sample: "pad", beat: 1, beats: 4, notes: null, start: 0, loop: false, reverse: false, gain_db: 0, fade_in_ms: 2, fade_out_ms: 2, ...o,
});
const song = (clips: Clip[], extra: Partial<Song> = {}): Song => ({
  song: { name: "t", bpm: 120, key: "C minor", bars: 16, sections: [] }, tracks: [tr("pad"), tr("kick")], clips, ...extra,
});
const same = (t: string) => t;

test("a clip dropped partly over another one on its track crossfades with it", () => {
  // pad 1 runs bar 1 (beats 0-4); pad 2 is bar 3 (beats 8-12)
  const s = song([clip({}), clip({ bars: [3, 3] })]);
  // moved 6 beats left: the second clip is beats 2-6, over the end of the first
  assert.deepEqual(M.crossfadeLines(s, [1], -6, same), ["clip crossfade pad 1:3"]);
  // moved 3 beats left, the first clip is moved right over the second the other way round
  assert.deepEqual(M.crossfadeLines(s, [0], 6, same), ["clip crossfade pad 2:3"]);
  // clear of the other clip, or not moved: nothing
  assert.deepEqual(M.crossfadeLines(s, [1], -2, same), []);
  assert.deepEqual(M.crossfadeLines(s, [1], 0, same), []);
});

test("a clip inside another, on the same start, or a note clip gets no crossfade", () => {
  const s = song([clip({ beats: 8 }), clip({ bars: [4, 4], beats: 1 }), clip({ bars: [6, 6] }), clip({ track: "kick", bars: [1, 1], notes: "1 . . ." })]);
  // clip 1 (1 beat) moved inside clip 0, which would only hold it: the command refuses that
  assert.deepEqual(M.crossfadeLines(s, [1], -8, same), []);
  // landing on the other clip's start
  assert.deepEqual(M.crossfadeLines(s, [2], -20, same), []);
  // a note clip over a note clip
  assert.deepEqual(M.crossfadeLines(s, [3], 0, (t) => (t === "kick" ? "pad" : t)), []);
});

test("a clip moved to another track crossfades with that track's clip; a copy keeps the original", () => {
  const s = song([clip({}), clip({ track: "kick", bars: [1, 1], beat: 3, beats: 4 })]);
  // clip 0 moved down to kick: beats 0-4 over the kick clip's start (beat 2)
  assert.deepEqual(M.crossfadeLines(s, [0], 0, (t) => (t === "pad" ? "kick" : t)), ["clip crossfade kick 1"]);
  // the same, but the clip moved is the later one
  assert.deepEqual(M.crossfadeLines(s, [1], -2, (t) => (t === "kick" ? "pad" : t)), []);
  assert.deepEqual(M.crossfadeLines(s, [1], 1, (t) => (t === "kick" ? "pad" : t), true), ["clip crossfade pad 1:4"]);
});

test("a fade in or out is a straight line or a quarter sine with the same power", () => {
  assert.equal(M.fadeGain(undefined, 0.25), 0.25);
  assert.equal(M.fadeGain("linear", 0.5), 0.5);
  assert.equal(M.fadeGain("equal_power", 0), 0);
  assert.equal(M.fadeGain("equal_power", 1), 1);
  for (const u of [0.1, 0.3, 0.5, 0.9]) {
    const out = M.fadeGain("equal_power", 1 - u), inn = M.fadeGain("equal_power", u);
    assert.ok(Math.abs(out * out + inn * inn - 1) < 1e-12, `power at ${u}`);
  }
});

test("a pasted clip keeps its fade curve", () => {
  assert.match(M.addLine(clip({ fade_curve: "equal_power", fade_in_ms: 500 }), "pad", 0), /fade_in=500ms .*fade_curve=equal_power/);
  assert.doesNotMatch(M.addLine(clip({ fade_curve: "linear" }), "pad", 0), /fade_curve/);
});

test("the move and crossfade lines of a drag work through daw-rs; the window sends them as one batch (one undo step)", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "crossfade-"));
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
    run(['new key="C minor" bpm=120 bars=16 genre=riddim', `sample pad "${wav}"`, "track add pad", "clip pad 1 pad beats=4", "clip pad 3 pad beats=4"]);
    const before = fs.readFileSync(file, "utf8");
    const s = song([clip({}), clip({ bars: [3, 3] })]);
    const lines = [...M.moveLines(s, [1], -6, same), ...M.crossfadeLines(s, [1], -6, same)];
    assert.equal(lines.length, 2);
    const out = run(lines);
    assert.match(out, /crossfade on pad: clip \[0\] into clip \[1\] over 1000 ms/);
    const text = fs.readFileSync(file, "utf8");
    assert.equal(text.match(/fade_curve = "equal_power"/g)?.length, 2);
    assert.match(text, /fade_out_ms = 1000/);
    assert.match(text, /fade_in_ms = 1000/);
    // daw-rs undoes a line at a time; the window makes the batch one step (docs/editor.md part 11)
    run(["undo", "undo"]);
    assert.equal(fs.readFileSync(file, "utf8"), before);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
