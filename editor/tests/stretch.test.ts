// Tests for Shift+drag clip stretch and the drop marker on the playlist (src/playlist/model.ts,
// "stretch" and "the drop marker"): the snapped edge, the stretch it makes under tempo changes and
// time signatures, the line it sends, how the clip shows it, the stretch through the Rust model
// (daw-rs) as one undo step, and where the marker for files dragged from Explorer shows.
// Run: npm test (needs `cargo build --release -p music-songrender --bin daw-rs-rust`).
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import * as M from "../src/playlist/model.ts";
import type { Clip, Row, Song } from "../src/playlist/model.ts";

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

test("a stretch drag snaps the edge to the grid and keeps the stretch in range", () => {
  const s = song([clip({ start: 0.5 })]);
  // the right edge dragged 1.8 beats: 2 on the beat grid, 1.75 on quarter beats, as it is with Alt
  assert.equal(M.stretchEdge(s, 0, "right", 1.8, "beat"), 6);
  assert.equal(M.stretchEdge(s, 0, "right", 1.8, "1/4"), 5.75);
  assert.equal(M.stretchEdge(s, 0, "right", 1.8, "beat", true), 5.8);
  // never shorter than one grid step
  assert.equal(M.stretchEdge(s, 0, "right", -3.9, "beat"), 1);
  // the left edge: from 0 to 2 makes it 2 beats long
  assert.equal(M.stretchEdge(s, 0, "left", 2.2, "beat"), 2);
  // past 4 times or under a quarter: no new edge (the drag keeps its last one)
  assert.equal(M.stretchEdge(s, 0, "right", 13, "beat"), null);
  assert.equal(M.stretchEdge(s, 0, "right", -3.5, "1/4"), null);
  assert.equal(M.stretchEdge(s, 0, "right", 12, "beat"), 16);
});

test("the stretch counts seconds, so it follows tempo changes and signatures", () => {
  const plain = song([clip({})]);
  assert.equal(M.stretchAt(plain, 0, "right", 6), 1.5);
  assert.equal(M.stretchAt(plain, 0, "left", 2), 0.5);
  assert.equal(M.stretchAt(song([clip({ stretch: 2 })]), 0, "right", 6), 3);
  // 60 BPM from bar 3: bar 2 lasts 2 s, bar 3 4 s; a 4-beat clip in bar 2 dragged to 3:3 plays 4 s
  const slow = song([clip({ bars: [2, 2] })], { tempo: [{ bar: 3, bpm: 60 }] });
  assert.equal(M.stretchAt(slow, 0, "right", 10), 2);
  // under 3/4 from bar 2, bar 3 starts at beat 7 and bar 5 at beat 13: two 3-beat bars
  const sig = song([clip({ bars: [3, 3], beats: 3 })], { signature: [{ bar: 2, num: 3, den: 4 }] });
  assert.equal(M.stretchEdge(sig, 0, "right", 2.6, "bar"), 13);
  assert.equal(M.stretchAt(sig, 0, "right", 13), 2);
  assert.equal(M.stretchLine(sig, 0, "right", 13), "clip stretch pad 3 to 5 clip=0");
});

test("a stretch is one clip stretch line, and the clip shows its stretch", () => {
  const s = song([clip({ start: 0.5 }), clip({ bars: [3, 3], beat: 2, track: "kick" })]);
  assert.equal(M.stretchLine(s, 0, "right", 6), "clip stretch pad 1 to 2:3 clip=0");
  assert.equal(M.stretchLine(s, 1, "left", 8.5), "clip stretch kick 3:2 from 3:1.5 clip=1");
  assert.equal(M.stretchLine(s, 0, "right", 4), null);
  assert.equal(M.stretchLine(song([clip({ notes: "1 . . ." })]), 0, "right", 6), null);
  // the drag shows the clip as the command will make it: the start scales with the stretch
  const pv = M.stretchPreview(s, 0, "right", 6);
  assert.deepEqual([pv.p, pv.len, pv.clip.stretch, pv.clip.start], [0, 6, 1.5, 0.75]);
  const lv = M.stretchPreview(s, 0, "left", 2);
  assert.deepEqual([lv.p, lv.len, lv.clip.stretch, lv.clip.start], [2, 2, 0.5, 0.25]);
  assert.equal(M.stretchText(clip({})), "");
  assert.equal(M.stretchText(clip({ stretch: 1.5 })), "1.5x");
  assert.equal(M.stretchText(clip({ stretch: 2 / 3 })), "0.667x");
  assert.equal(M.stretchText(clip({ stretch: 2, notes: "1" })), "");
});

test("a stretch through daw-rs is one command and one undo step", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "stretch-"));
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
    run(['new key="C minor" bpm=120 bars=16 genre=riddim', `sample pad "${wav}"`, "track add pad", "clip pad 1 pad beats=4 start=0.5"]);
    const before = fs.readFileSync(file, "utf8");
    const s = song([clip({ start: 0.5 })]);
    const out = run([M.stretchLine(s, 0, "right", 6)!]);
    assert.match(out, /stretched 1\.5x/);
    const text = fs.readFileSync(file, "utf8");
    assert.match(text, /beats = 6/);
    assert.match(text, /start = 0\.75/);
    assert.match(text, /stretch = 1\.5/);
    run(["undo"]);
    assert.equal(fs.readFileSync(file, "utf8"), before);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

// ------------------------------------------------------------------ the drop marker
const row = (name: string, o: Partial<Row> = {}): Row => ({ name, depth: 0, group: false, kind: "track", color: "#888", mute: false, tracks: [name], ...o });
const rows = [row("pad"), row("drums", { group: true, tracks: ["kick", "hat"] }), row("kick")];
const boxes = [{ top: 0, h: 72 }, { top: 72, h: 30 }, { top: 102, h: 72 }];
// bar 1 at the lanes' left edge (x 200), 100 px a bar, lanes from y 60
const view = { x0: 1, ppb: 100, head: 200, top: 60, yScroll: 0, width: 2000, height: 600 };

test("the drop marker is a line at the snapped place on the track under the files", () => {
  const s = song([]);
  // x 470 is bar 3.7: bar 3 on the bar grid, 3:3 on beats (snapped down, where the drop puts it)
  assert.deepEqual(M.fileDropAt(s, rows, boxes, view, 470, 90, "bar", 72), { p: 8, bar: 3, row: 0, x: 400, y: 60, h: 72 });
  assert.deepEqual(M.fileDropAt(s, rows, boxes, view, 470, 90, "beat", 72), { p: 10, bar: 3, row: 0, x: 450, y: 60, h: 72 });
  // on the kick row, scrolled 20 px
  assert.deepEqual(M.fileDropAt(s, rows, boxes, { ...view, yScroll: 20 }, 470, 160, "bar", 72), { p: 8, bar: 3, row: 2, x: 400, y: 142, h: 72 });
  // below the last track: where the new track goes, one row high
  assert.deepEqual(M.fileDropAt(s, rows, boxes, view, 470, 300, "bar", 72), { p: 8, bar: 3, row: 3, x: 400, y: 234, h: 72 });
  // a group, the headers, the ruler, past the song's end: none
  assert.equal(M.fileDropAt(s, rows, boxes, view, 470, 140, "bar", 72), null);
  assert.equal(M.fileDropAt(s, rows, boxes, view, 150, 90, "bar", 72), null);
  assert.equal(M.fileDropAt(s, rows, boxes, view, 470, 30, "bar", 72), null);
  assert.equal(M.fileDropAt(s, rows, boxes, view, 1850, 90, "bar", 72), null);
});

test("the drop marker follows time signatures and the drop's devicePixelRatio division", () => {
  // 3/4 from bar 2: bar 3 starts at beat 7, place unit 2.75 (x 375 at 100 px a place unit)
  const s = song([], { signature: [{ bar: 2, num: 3, den: 4 }] });
  assert.deepEqual(M.fileDropAt(s, rows, boxes, view, 390, 90, "bar", 72), { p: 7, bar: 3, row: 0, x: 375, y: 60, h: 72 });
  // Tauri gives physical px: at 150% the event at (705, 135) is CSS px (470, 90)
  const dpr = 1.5;
  assert.deepEqual(M.fileDropAt(song([]), rows, boxes, view, 705 / dpr, 135 / dpr, "bar", 72), M.fileDropAt(song([]), rows, boxes, view, 470, 90, "bar", 72));
});
