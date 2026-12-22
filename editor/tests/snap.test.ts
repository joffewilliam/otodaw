// The playlist snap values (src/playlist/model.ts): every value's grid, through tempo changes,
// ramps and signatures, the gestures that use them (move, trim, paint, split, duplicate, the
// ruler and the loop), and triplet places saved to the song file and read back through the Rust
// model (daw-rs; `cargo build --release -p music-songrender --bin daw-rs-rust` in editor/). Run: npm test.
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import * as M from "../src/playlist/model.ts";
import { Timing } from "../src/playlist/timing.ts";
import type { Clip, Snap, Song } from "../src/playlist/model.ts";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, "../..");
const exe = path.join(repo, "editor/target/release", process.platform === "win32" ? "daw-rs-rust.exe" : "daw-rs-rust");

const near = (a: number, b: number, what = "", eps = 1e-12) => assert.ok(Math.abs(a - b) < eps, `${what}: ${a} is not ${b}`);

/// Each snap value as [numerator, denominator] of a beat.
const FRAC: Record<Exclude<Snap, "none">, [number, number]> = {
  bar: [4, 1], beat: [1, 1], "1/4T": [2, 3], "1/2": [1, 2], "1/8T": [1, 3], "1/4": [1, 4], "1/16T": [1, 6], "1/8": [1, 8], "1/16": [1, 16], "1/32": [1, 32],
};
const GRIDS = Object.keys(FRAC) as Exclude<Snap, "none">[];
const at = (s: Exclude<Snap, "none">, k: number) => (k * FRAC[s][0]) / FRAC[s][1];

const clip = (track: string, bar: number, beat: number, beats: number | null, extra: Partial<Clip> = {}): Clip => ({
  track, bars: [bar, beats == null ? bar : bar + Math.floor((beat - 1 + beats - 1e-9) / 4)], sample: "hit", beat, beats, notes: null,
  start: 0, loop: false, reverse: false, gain_db: 0, fade_in_ms: 2, fade_out_ms: 2, ...extra,
});
const songOf = (clips: Clip[], extra: Partial<Song> = {}): Song => ({
  song: { name: "t", bpm: 120, key: "C minor", bars: 16, sections: [] },
  tracks: ["kick", "bass"].map((name) => ({ name, kind: "track", group: "", volume_db: 0, pan: 0, mute: false })),
  clips, ...extra,
});

test("the snap list has the triplets and 1/32, smallest steps last", () => {
  assert.deepEqual(M.SNAPS.map((s) => s.id), ["bar", "beat", "1/4T", "1/2", "1/8T", "1/4", "1/16T", "1/8", "1/16", "1/32", "none"]);
  const steps = M.SNAPS.map((s) => M.snapStep(s.id));
  for (let i = 1; i < steps.length - 1; i++) assert.ok(steps[i] < steps[i - 1], "each step is smaller than the one before");
  near(M.snapStep("1/4T"), 2 / 3);
  near(M.snapStep("1/8T"), 1 / 3);
  near(M.snapStep("1/16T"), 1 / 6);
  assert.equal(M.snapStep("1/32"), 0.03125);
  assert.equal(M.snapStep("none"), 0);
  assert.ok(M.SNAPS.every((s) => s.label.length > 0));
});

test("every snap value lands on its own grid lines (steady tempo)", () => {
  for (const s of GRIDS) {
    const g = M.snapStep(s);
    for (let k = -2; k <= 40; k++) {
      const line = at(s, k);
      if (line < 0) continue;
      assert.equal(M.snapTo(line + 0.3 * g, s), line, `${s} line ${k} from above`);
      assert.equal(M.snapTo(line - 0.3 * g, s), line, `${s} line ${k} from below`);
      assert.equal(M.snapTo(line + 0.7 * g, s), at(s, k + 1), `${s} past the middle`);
      assert.equal(M.snapDown(line + 0.95 * g, s), line, `${s} down`);
      assert.equal(M.snapDown(line, s), line, `${s} down on a line`);
      assert.equal(M.snapDown(line - 4e-7, s), line, `${s}: a place stored a hair short counts as on its line`);
    }
    assert.equal(M.snapTo(3.21, s, true), 3.21, "Alt turns snap off");
    assert.equal(M.snapDown(3.21, s, true), 3.21);
  }
  // the triplets by value
  near(M.snapTo(1.1, "1/4T"), 4 / 3);
  near(M.snapTo(0.4, "1/8T"), 1 / 3);
  near(M.snapTo(0.9, "1/8T"), 1);
  near(M.snapTo(0.2, "1/16T"), 1 / 6);
  near(M.snapTo(0.02, "1/32"), 0.03125);
  assert.equal(M.snapTo(2.5, "none"), 2.5);
});

test("a minimum clip length is one grid step", () => {
  for (const s of GRIDS.filter((x) => x !== "bar")) near(M.minLen(s), M.snapStep(s), s);
  near(M.minLen("1/8T", true), 0.0625, "Alt: the smallest clip");
  near(M.minLen("none"), 0.0625);
});

test("the grid follows beats, not seconds, through tempo changes and ramps", () => {
  const steady = new Timing(120);
  const tempo = new Timing(120, [{ bar: 1, bpm: 120 }, { bar: 3, bpm: 90 }, { bar: 5, bpm: 150, ramp: true }]);
  assert.ok(!tempo.steady);
  for (const s of GRIDS.filter((x) => x !== "bar")) {
    const g = M.snapStep(s);
    // beat 0..40 crosses bar 3 (beat 8), the ramp over bars 3-5 and the tempo after it
    for (let p = 0.01; p < 40; p += 0.137) {
      near(M.snapTo(p, s, false, tempo), M.snapTo(p, s, false, steady), `${s} at ${p}`, 1e-9);
      near(M.snapDown(p, s, false, tempo), M.snapDown(p, s, false, steady), `${s} down at ${p}`, 1e-9);
    }
    // a line exactly at bar 3 and just after it
    near(M.snapTo(8 + 0.4 * g, s, false, tempo), 8, `${s} at the tempo change`);
    near(M.snapTo(8 + 1.4 * g, s, false, tempo), 8 + g, `${s} one step after the tempo change`);
  }
  near(M.snapTo(12.4, "1/8T", false, tempo), 12 + 1 / 3, "inside the ramp");
  // bars: the bar snap still goes bar line to bar line
  near(M.snapTo(8.9, "bar", false, tempo), 8);
  near(M.snapTo(10.1, "bar", false, tempo), 12);
});

test("the grid starts again at each bar line when the signature changes", () => {
  // bars 1-2 are 4/4 (8 beats), bar 3 is 7/8 (3.5 beats), bar 4 is 3/4, bar 5 back to 4/4
  const t = new Timing(120, [], [{ bar: 3, num: 7, den: 8 }, { bar: 4, num: 3, den: 4 }, { bar: 5, num: 4, den: 4 }]);
  assert.ok(!t.steady);
  assert.equal(t.beatAt(4), 11.5);
  assert.equal(t.beatAt(5), 14.5);
  // inside 7/8, a third-of-a-beat grid runs to 3.333 and the bar line at 3.5 is the next line
  near(M.snapTo(8 + 3.34, "1/8T", false, t), 8 + 10 / 3);
  near(M.snapTo(11.45, "1/8T", false, t), 11.5, "the bar line is nearer than the last third");
  near(M.snapDown(11.45, "1/8T", false, t), 8 + 10 / 3);
  // the next bar starts its own grid
  near(M.snapTo(11.5 + 0.3, "1/8T", false, t), 11.5 + 1 / 3);
  near(M.snapTo(11.5 + 0.7, "1/16T", false, t), 11.5 + 4 / 6);
  near(M.snapDown(11.5 + 0.7, "1/4T", false, t), 11.5 + 2 / 3);
  // 1/32 in the short bar, and a place past the last line of a bar goes to the bar line
  near(M.snapTo(14.49, "1/32", false, t), 14.5);
  near(M.snapTo(14.5 + 0.02, "1/32", false, t), 14.5 + 0.03125);
  // a grid line is never past its bar
  for (let p = 0; p < 30; p += 0.0173) for (const s of ["1/4T", "1/8T", "1/16T", "1/32"] as Snap[]) {
    const q = M.snapTo(p, s, false, t), bar = Math.floor(t.barAtBeat(p + 1e-9));
    assert.ok(q <= t.beatAt(bar + 1) + 1e-9 && q >= t.beatAt(bar) - 1e-9 || Math.abs(q - t.beatAt(bar + 1)) < 1e-9 , `${s} at ${p} gave ${q}`);
  }
});

test("move: the dragged clip lands on an exact line and the others keep their offsets", () => {
  // a clip stored a millionth off its third (the song file keeps six decimals)
  const a = M.snapDelta(1.333333, 0.3, "1/8T");
  near(1.333333 + a, 5 / 3, "lands on the exact third", 1e-12);
  // the clips moved with it keep their offsets from it
  near(0.666667 + a - (1.333333 + a), 0.666667 - 1.333333, "offset", 1e-12);
  // Alt: the raw drag
  near(M.snapDelta(1.333333, 0.3, "1/8T", true), 0.3);
  // an off-grid anchor moves onto the grid
  near(1.2 + M.snapDelta(1.2, 0.3, "1/8T"), 1 + 2 / 3);
  // every grid: moving onto line k+1 gives a delta of one step
  for (const s of GRIDS) near(M.snapDelta(at(s, 7), 0.9 * M.snapStep(s), s), M.snapStep(s), s, 1e-12);
});

test("trim: both edges snap to the triplet grid and keep the minimum length", () => {
  const c = clip("kick", 1, 1, 1);
  const right = M.snapTo(M.clipEnd(c) + 0.4, "1/8T");
  near(right, 1 + 1 / 3, "right edge", 1e-12);
  near(right - M.clipStart(c), 4 / 3, "length", 1e-12);
  const left = M.snapTo(M.clipStart(c) + 0.5, "1/4T");
  near(left, 2 / 3);
  assert.ok(M.clipLen(c) - M.minLen("1/4T") > 0);
  near(Math.min(left - M.clipStart(c), M.clipLen(c) - M.minLen("1/4T")), 1 / 3, "the left trim stops one step before the right edge");
  // trimming a clip to 1/3 beat is written to six decimals and the next trim starts from that
  const song = songOf([clip("kick", 1, 1, 2)]);
  assert.equal(M.trimRightLine(song, 0, 1 / 3), "clip set kick 1 beats=0.333333 clip=0");
});

test("paint: copies end to end stay on the triplet grid", () => {
  // a clip a third of a beat long is stored as 0.333333
  const places = M.paintPlaces(0, 4.1, 0.333333, "1/8T");
  assert.equal(places.length, 13);
  places.forEach((p, k) => near(p, k / 3, `place ${k}`, 1e-12));
  // 512 copies do not slide off the grid
  const far = M.paintPlaces(0, 1000, 0.333333, "1/8T");
  assert.equal(far.length, 512);
  near(far[511], 511 / 3, "last", 1e-12);
  // painting backwards and Alt (no snap)
  assert.deepEqual(M.paintPlaces(2, 1, 0.5, "1/2"), [2, 1.5, 1, 0.5]);
  const free = M.paintPlaces(0, 1, 0.333333, "none");
  near(free[3], 0.999999, "no snap keeps the clip length", 1e-12);
  // a 2/3 beat clip on 1/4T
  const q = M.paintPlaces(0, 4, 0.666667, "1/4T");
  q.forEach((p, k) => near(p, (2 * k) / 3, `quarter triplet ${k}`, 1e-12));
  // a clip that is not a multiple of the step is left where it falls
  assert.deepEqual(M.paintPlaces(0, 2, 0.75, "1/8T"), [0, 0.75, 1.5]);
});

test("split: a click on a triplet line cuts there, in audio and note clips", () => {
  const song = songOf([clip("kick", 1, 1, 4), { ...clip("bass", 1, 1, 4), notes: "1 . . ." }]);
  const p = M.snapTo(0.4, "1/8T");
  assert.deepEqual(M.splitLines(song, [0], p), ["clip split kick 1:1.333333 clip=0"]);
  // a note clip splits on its 1/12-beat grid: thirds and sixths stay, other places go to a quarter beat
  assert.deepEqual(M.splitLines(song, [1], p), ["clip split bass 1:1.333333 clip=1"]);
  assert.deepEqual(M.splitLines(song, [1], M.snapTo(0.4, "1/16T")), ["clip split bass 1:1.333333 clip=1"]);
  assert.deepEqual(M.splitLines(song, [1], M.snapTo(0.4, "1/8")), ["clip split bass 1:1.5 clip=1"]);
  assert.deepEqual(M.splitLines(song, [1], M.snapTo(0.1, "1/32")), ["clip split bass 1 clip=1"]);
});

test("duplicate and file drops round up to the triplet step", () => {
  // a clip stored as 0.333333 long is one third; 0.666667 is two
  const s1 = songOf([clip("kick", 1, 1, 0.333333)]);
  assert.deepEqual(M.duplicateLines(s1, [0], "1/8T"), ["clip copy kick 1 to 1:1.333333 clip=0"]);
  const s2 = songOf([clip("kick", 1, 1, 0.666667)]);
  assert.deepEqual(M.duplicateLines(s2, [0], "1/4T"), ["clip copy kick 1 to 1:1.666667 clip=0"]);
  assert.deepEqual(M.duplicateLines(s2, [0], "1/8T"), ["clip copy kick 1 to 1:1.666667 clip=0"]);
  // 1 second at 120 bpm is 2 beats: 6 thirds, not 7
  near(M.dropLen(songOf([]), 1, 0, "1/8T"), 2, "", 1e-9);
  near(M.dropLen(songOf([]), 0.25, 0, "1/4T"), 2 / 3, "", 1e-9);
});

test("the ruler and the loop snap to the grid", () => {
  near(M.loopRange(0.9, 2.2, "1/8T", false, 64)[0], 1);
  near(M.loopRange(0.9, 2.2, "1/8T", false, 64)[1], 7 / 3);
  const r = M.loopRange(4.1, 1.9, "1/16T", false, 64);
  near(r[0], 11 / 6, "", 1e-12);
  near(r[1], 25 / 6, "", 1e-12);
  // Alt keeps the places, a drag too short becomes one step, and the song end holds
  assert.deepEqual(M.loopRange(1.234, 5.678, "1/8T", true, 64), [1.234, 5.678]);
  const short = M.loopRange(2.0, 2.01, "1/4T", false, 64);
  near(short[1] - short[0], 2 / 3, "one step", 1e-12);
  assert.deepEqual(M.loopRange(62, 70, "beat", false, 64), [62, 64]);
  const t = new Timing(120, [{ bar: 3, bpm: 90 }], [{ bar: 3, num: 7, den: 8 }]);
  const lr = M.loopRange(8.1, 11.45, "1/8T", false, 64, t);
  near(lr[0], 8, "", 1e-12);
  near(lr[1], 11.5, "ends on the bar line of the short bar");
});

// ------------------------------------------------------------------ the song file
/// A scratch copy of riddim_01 and a way to run command lines on it.
function scratch() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "snap-"));
  const proj = path.join(dir, "riddim_01");
  fs.mkdirSync(proj);
  const file = path.join(proj, "riddim_01.song.toml");
  fs.copyFileSync(path.join(repo, "tools/music/songs/riddim_01.song.toml"), file);
  const settings = path.join(dir, "settings.toml");
  fs.writeFileSync(settings, `tools = ${JSON.stringify(path.join(dir, "tools").replace(/\\/g, "/"))}\nreports = ${JSON.stringify(path.join(dir, "reports").replace(/\\/g, "/"))}\n`);
  const run = (lines: string[]) => {
    const r = spawnSync(exe, ["--who", "user", file, "-"], { input: lines.join("\n") + "\n", encoding: "utf8", env: { ...process.env, MUSIC_SETTINGS: settings, MUSIC_CODE: repo } });
    assert.equal(r.status, 0, `the lines failed:\n${lines.join("\n")}\n---\n${r.stdout}${r.stderr}`);
    return r.stdout;
  };
  /// The clips as the file has them: track, bars, beat, beats.
  const clips = () => {
    const out: { track: string; bars: [number, number]; beat: number; beats: number | null; text: string }[] = [];
    for (const block of fs.readFileSync(file, "utf8").split(/^\[\[clips\]\]\r?$/m).slice(1)) {
      const body = block.split(/^\[/m)[0];
      const get = (k: string) => new RegExp(`^${k} = (.*)$`, "m").exec(body)?.[1];
      out.push({ track: JSON.parse(get("track")!), bars: JSON.parse(get("bars")!), beat: get("beat") ? Number(get("beat")) : 1, beats: get("beats") ? Number(get("beats")) : null, text: body });
    }
    return out;
  };
  const song = (): Song => {
    const text = fs.readFileSync(file, "utf8");
    const bpm = Number(/^bpm = (.*)$/m.exec(text)![1]);
    const cl: Clip[] = clips().map((c) => clip(c.track, c.bars[0], c.beat, c.beats, { bars: c.bars }));
    return { ...songOf(cl), song: { name: "riddim_01", bpm, key: "D# minor", bars: 86, sections: [] } };
  };
  return { file, run, clips, song };
}

test("triplet places save to the song file and read back without drift", () => {
  assert.ok(fs.existsSync(exe), `no ${exe}: run cargo build --release -p music-songrender --bin daw-rs-rust in editor/`);
  const s = scratch();
  // a note-free audio clip to push around: the first clip on a track that has one
  const i = s.clips().findIndex((c) => c.beats === 1 && /sample = /.test(c.text) && !/notes = /.test(c.text) && c.bars[0] === c.bars[1] && c.bars[0] >= 20);
  assert.ok(i >= 0);
  let song = s.song();
  const start0 = M.clipStart(song.clips[i]);
  // snap to the nearest third and write it
  const first = M.snapTo(start0 + 0.5, "1/8T");
  s.run(M.moveLines(song, [i], M.snapDelta(start0, 0.5, "1/8T"), (t) => t));
  let c = s.clips()[i];
  const placed = (4 * (c.bars[0] - 1)) + c.beat - 1;
  near(placed, first, "after the first move", 5e-7);
  // 30 more moves of one step: the place is the exact line each time, never a sum of rounded steps
  for (let k = 1; k <= 30; k++) {
    song = s.song();
    const now = M.clipStart(song.clips[i]);
    s.run(M.moveLines(song, [i], M.snapDelta(now, 1 / 3, "1/8T"), (t) => t));
    c = s.clips()[i];
    near(4 * (c.bars[0] - 1) + c.beat - 1, first + k / 3, `move ${k}`, 5e-7);
  }
  // the text in the file is the six-decimal form, and re-reading it snaps back to the same line
  assert.match(String(s.clips()[i].beat), /^\d(\.\d{1,6})?$/);
  song = s.song();
  const back = M.clipStart(song.clips[i]);
  near(M.snapTo(back, "1/8T"), first + 10, "snaps back to the line", 1e-9);
  assert.equal(M.snapDown(back, "1/8T") === M.snapTo(back, "1/8T"), true, "a stored third counts as on its line");
});

test("triplet lengths and splits go through the model", () => {
  const s = scratch();
  const i = s.clips().findIndex((c) => c.beats === 1 && /sample = /.test(c.text) && !/notes = /.test(c.text) && c.bars[0] === c.bars[1] && c.bars[0] >= 20);
  const song = s.song();
  const p0 = M.clipStart(song.clips[i]);
  // trim the right edge to a third, then to two sixths later
  s.run([M.trimRightLine(song, i, p0 + 1 / 3)!]);
  near(s.clips()[i].beats!, 1 / 3, "length", 5e-7);
  // split an audio clip and a note clip at thirds
  const s2 = scratch();
  const j = s2.clips().findIndex((c) => /notes = /.test(c.text) && c.track === "pad");
  const sg = s2.song();
  const before = s2.clips().length;
  const pj = M.clipStart(sg.clips[j]);
  sg.clips[j].notes = "1";
  s2.run(M.splitLines(sg, [j], M.snapTo(pj + 0.4, "1/8T")));
  assert.ok(s2.clips().length > before, "the note clip split on a third of a beat (a held note makes two pieces)");
  assert.ok(s2.clips().some((c) => c.track === "pad" && c.bars[0] === 3 && Math.abs(c.beat - 1.333333) < 1e-9), "a piece starts on the third");
  const s3 = scratch();
  const k = s3.clips().findIndex((c) => c.beats === 1 && /sample = /.test(c.text) && !/notes = /.test(c.text) && c.bars[0] === c.bars[1] && c.bars[0] >= 20);
  const sk = s3.song();
  const pk = M.clipStart(sk.clips[k]);
  s3.run(M.splitLines(sk, [k], M.snapTo(pk + 0.5, "1/4T")));
  assert.equal(s3.clips().length, before + 1);
  s3.run(["undo"]);
  assert.equal(s3.clips().length, before, "a split is one undo step");
});
