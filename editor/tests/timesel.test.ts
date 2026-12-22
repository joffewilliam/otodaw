// Tests for the playlist's time selection (src/playlist/model.ts, "time selection"): the bars a
// ruler drag selects, the `time` line of each action, the clipboard made from `time clips`, and
// the actions run through the Rust model (daw-rs) on a scratch song: delete, insert, split, clear,
// copy and paste, each one undo step. Run: npm test (needs `cargo build --release -p music-songrender --bin daw-rs-rust`).
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import * as M from "../src/playlist/model.ts";
import type { Clip, Song } from "../src/playlist/model.ts";
import { NO_LIBRARY, TOOLS } from "./tools_folder.ts";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, "../..");
const exe = path.join(repo, "editor/target/release", process.platform === "win32" ? "daw-rs-rust.exe" : "daw-rs-rust");

test("a ruler drag selects whole bars inside the song", () => {
  // from the bar the left end is in to the bar line at or after the right end, either way round
  assert.deepEqual(M.timeSel(9.3, 12.6, 32), { a: 9, b: 13 });
  assert.deepEqual(M.timeSel(12.6, 9.3, 32), { a: 9, b: 13 });
  // on bar lines exactly
  assert.deepEqual(M.timeSel(9, 13, 32), { a: 9, b: 13 });
  // inside one bar: that bar
  assert.deepEqual(M.timeSel(5.2, 5.4, 32), { a: 5, b: 6 });
  // past the song's end and before bar 1: kept inside
  assert.deepEqual(M.timeSel(30.5, 40, 32), { a: 30, b: 33 });
  assert.deepEqual(M.timeSel(-2, 2.5, 32), { a: 1, b: 3 });
  assert.deepEqual(M.timeSel(35, 36, 32), { a: 32, b: 33 });
});

test("each action is one time line", () => {
  const s = { a: 9, b: 13 };
  assert.equal(M.timeLine("delete", s), "time delete 9 to 13");
  assert.equal(M.timeLine("insert", s), "time insert 9 bars=4");
  assert.equal(M.timeLine("split", s), "time split 9 to 13");
  assert.equal(M.timeLine("clear", s), "time clear 9 to 13");
  assert.equal(M.timeLine("clips", s), "time clips 9 to 13");
  // delete takes the selected bars away; the others keep the selection
  assert.equal(M.timeSelAfter("delete", s), null);
  for (const w of ["insert", "split", "clear"] as const) assert.deepEqual(M.timeSelAfter(w, s), s);
});

test("the clipboard from time clips keeps tracks, places and the range's length", () => {
  const clip = { track: "kick", bars: [9, 9], sample: "hit", beat: 2, beats: 1, gain_db: -3, start: 0, loop: false, fade_in_ms: 2, fade_out_ms: 2, reverse: false, notes: null };
  const out = ["1: " + JSON.stringify({ len: 16, clips: [{ at: 1, beats: 1, clip }] })];
  const cp = M.copiedOfTime(out)!;
  assert.equal(cp.len, 16);
  assert.deepEqual(cp.clips.map((x) => [x.track, x.at, x.beats]), [["kick", 1, 1]]);
  assert.equal(M.copiedOfTime(["error: no"]), null);
  assert.equal(M.copiedOfTime("1: {\"len\": broken"), null);
  // pasted at bar 17 on a song with that track: the clip keeps its beat in the range
  const song: Song = {
    song: { name: "t", bpm: 120, key: "C minor", bars: 32, sections: [] },
    tracks: [{ name: "kick", kind: "track", group: "", volume_db: 0, pan: 0, mute: false }],
    clips: [],
  };
  assert.deepEqual(M.pasteLines(song, cp, 64), ["clip kick 17:2 hit beats=1 gain=-3"]);
});

// ------------------------------------------------------------------ through daw-rs
function scratch() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "timesel-"));
  const proj = path.join(dir, "t");
  fs.mkdirSync(proj);
  const file = path.join(proj, "t.song.toml");
  const settings = path.join(dir, "settings.toml");
  fs.writeFileSync(settings, `tools = ${JSON.stringify(TOOLS)}\nreports = ${JSON.stringify(path.join(dir, "reports").replace(/\\/g, "/"))}\n`);
  const run = (lines: string[], ok = true) => {
    const r = spawnSync(exe, ["--who", "user", file, "-"], { input: lines.join("\n") + "\n", encoding: "utf8", env: { ...process.env, MUSIC_SETTINGS: settings, MUSIC_CODE: repo } });
    if (ok) assert.equal(r.status, 0, `the lines failed:\n${lines.join("\n")}\n---\n${r.stdout}${r.stderr}`);
    return r.stdout.split(/\r?\n/);
  };
  run([
    'new key="D# minor" bpm=140 bars=16 genre=riddim',
    "sample kick kick_56",
    "sample sub sparky_808_eb tune D#1",
    "track add kick",
    "track add sub",
    "clip kick 1-16 kick loop",
    "clip sub 3-6 sub",
    "clip sub 9:3 sub beats=2",
    "marker 13 Drop",
    "tempo 11 150",
    "section intro 1-4 drop 5-12 out 13-16",
    "automate sub volume 1:0 9:-12 13:0",
  ]);
  const text = () => fs.readFileSync(file, "utf8");
  const clips = (): Clip[] => {
    // the clips as `time clips` lists them for the whole song
    const bars = Number(/^bars = (\d+)$/m.exec(text())![1]);
    return M.copiedOfTime(run([`time clips 1 to ${bars + 1}`]))!.clips.map((x) => ({ ...x.clip, at: x.at, beats: x.beats }) as Clip & { at: number });
  };
  return { run, text, clips, done: () => fs.rmSync(dir, { recursive: true, force: true }) };
}

const sel = { a: 5, b: 7 };

test("delete time and insert time go through daw-rs as one undo step each", { skip: NO_LIBRARY }, () => {
  const s = scratch();
  try {
    const before = s.text();
    s.run([M.timeLine("delete", sel)]);
    let t = s.text();
    assert.match(t, /^bars = 14$/m);
    assert.match(t, /\[\[marker\]\]\nbar = 11\n/);
    assert.match(t, /\[\[tempo\]\]\nbar = 9\nbpm = 150/);
    // sub 3-6 is cut at bar 5; the sub at 9:3 is now at 7:3
    const subs = s.clips().filter((c) => c.track === "sub").map((c) => [c.bars[0], c.beat]);
    assert.deepEqual(subs, [[3, 1], [7, 3]]);
    s.run(["undo"]);
    assert.equal(s.text(), before);
    s.run([M.timeLine("insert", sel)]);
    t = s.text();
    assert.match(t, /^bars = 18$/m);
    assert.match(t, /\[\[marker\]\]\nbar = 15\n/);
    assert.match(t, /\[\[tempo\]\]\nbar = 13\nbpm = 150/);
    s.run(["undo"]);
    assert.equal(s.text(), before);
  } finally {
    s.done();
  }
});

test("split, clear, and copy then paste a time selection", { skip: NO_LIBRARY }, () => {
  const s = scratch();
  try {
    const before = s.text();
    s.run([M.timeLine("split", sel)]);
    const cut = s.clips();
    // the kick loop and the sub across bar 5 are cut at 5; the kick again at 7
    assert.ok(cut.some((c) => c.track === "sub" && c.bars[0] === 5));
    assert.ok(cut.some((c) => c.track === "kick" && c.bars[0] === 7));
    s.run(["undo"]);
    assert.equal(s.text(), before);
    // copy: changes nothing
    const cp = M.copiedOfTime(s.run([M.timeLine("clips", sel)]))!;
    assert.equal(s.text(), before);
    assert.equal(cp.len, 8);
    assert.deepEqual(cp.clips.filter((x) => x.track === "sub").map((x) => [x.at, x.beats]), [[0, 8]]);
    // the kick loop cut at bar 5: the rest of its pass, then the loop again; 8 beats in all
    const kicks = cp.clips.filter((x) => x.track === "kick");
    assert.equal(kicks[0].at, 0);
    assert.ok(Math.abs(kicks.reduce((n, x) => n + x.beats!, 0) - 8) < 1e-6);
    // cut: copy, then clear (one step)
    s.run([M.timeLine("clear", sel)]);
    assert.ok(!s.clips().some((c) => c.bars[0] >= 5 && c.bars[0] < 7));
    // paste at bar 13 (4/4 at 150 there): two clips at 13:1, 8 beats each
    const song = { song: { name: "t", bpm: 140, key: "D# minor", bars: 16, sections: [] }, tracks: [{ name: "kick", kind: "track", group: "", volume_db: 0, pan: 0, mute: false }, { name: "sub", kind: "track", group: "", volume_db: 0, pan: 0, mute: false }], clips: [], tempo: [{ bar: 11, bpm: 150 }] } as Song;
    const p = M.timingOf(song).beatAt(13);
    s.run(M.pasteLines(song, cp, p));
    const at13 = s.clips().filter((c) => c.bars[0] === 13 && c.beat === 1);
    assert.deepEqual(at13.filter((c) => c.track === "sub").map((c) => c.beats), [8]);
    assert.deepEqual(at13.filter((c) => c.track === "kick").map((c) => c.beats), [kicks[0].beats]);
  } finally {
    s.done();
  }
});
