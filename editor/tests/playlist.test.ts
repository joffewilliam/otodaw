// Tests for src/playlist/model.ts: places, snapping, hit-testing, drag math and the command lines
// each playlist gesture sends. Run: npm test. tests/playlist_model.test.ts runs these lines through
// the Rust model (daw-rs) to check they do what they say.
import { test } from "node:test";
import assert from "node:assert/strict";
import * as M from "../src/playlist/model.ts";
import type { Clip, Song } from "../src/playlist/model.ts";

const clip = (track: string, bar: number, beat: number, beats: number | null, extra: Partial<Clip> = {}): Clip => ({
  track, bars: [bar, beats == null ? bar : bar + Math.floor((beat - 1 + beats - 1e-9) / 4)], sample: "hit", beat, beats, notes: null,
  start: 0, loop: false, reverse: false, gain_db: 0, fade_in_ms: 2, fade_out_ms: 2, ...extra,
});
const tracks = (...names: string[]) => names.map((name) => ({ name, kind: "track", group: "", volume_db: 0, pan: 0, mute: false }));
const songOf = (clips: Clip[], bpm = 120): Song => ({
  song: { name: "t", bpm, key: "C minor", bars: 16, sections: [{ name: "intro", bars: [1, 4] }, { name: "drop", bars: [9, 12] }] },
  tracks: tracks("kick", "bass", "pad"),
  clips,
});

test("places and point text", () => {
  const c = clip("kick", 3, 2.5, 0.5);
  assert.equal(M.clipStart(c), 9.5);
  assert.equal(M.clipLen(c), 0.5);
  assert.equal(M.clipEnd(c), 10);
  // a clip without beats= runs to the end of its last bar
  assert.equal(M.clipLen({ ...clip("pad", 5, 1, null), bars: [5, 6] }), 8);
  assert.equal(M.clipLen({ ...clip("pad", 5, 3, null), bars: [5, 6] }), 6);
  assert.equal(M.pointText(0), "1");
  assert.equal(M.pointText(9.5), "3:2.5");
  assert.equal(M.pointText(4 + 1 / 3), "2:1.333333");
  // rounding never gives beat 5
  assert.equal(M.pointText(7.9999999), "3");
  assert.equal(M.pointText(-1), "1");
  assert.equal(M.num(-0.0000001), "0");
  assert.equal(M.num(2.50000001), "2.5");
  assert.equal(M.barOf(7.9999999), 3);
});

test("snap", () => {
  assert.deepEqual(M.SNAPS.map((s) => M.snapStep(s.id)), [4, 1, 0.5, 0.25, 0.125, 0.0625, 0]);
  assert.equal(M.snapTo(5.4, "beat"), 5);
  assert.equal(M.snapTo(5.6, "beat"), 6);
  assert.equal(M.snapTo(5.6, "bar"), 4);
  assert.equal(M.snapTo(5.6, "1/4"), 5.5);
  assert.equal(M.snapTo(5.61, "none"), 5.61);
  assert.equal(M.snapTo(5.61, "beat", true), 5.61, "Alt turns snap off");
  assert.equal(M.snapDown(5.9, "beat"), 5);
  assert.equal(M.snapDown(5.9999999999, "beat"), 6, "a hair under a line counts as on it");
  assert.equal(M.minLen("beat"), 1);
  assert.equal(M.minLen("none"), 0.0625);
  assert.equal(M.minLen("beat", true), 0.0625);
  // a drag keeps the grabbed clip on the grid, even when it starts off the grid
  assert.equal(M.snapDelta(1.3, 1.9, "beat"), 3 - 1.3);
  assert.ok(Math.abs(M.snapDelta(1.3, 1.9, "beat", true) - 1.9) < 1e-12);
});

test("rows and hit-testing", () => {
  const rows = ["a", "b", "c"].map((name, i) => ({ name, depth: 0, group: i === 1, kind: i === 1 ? "group" : "track", color: "#5b8def", mute: false, tracks: [name] }));
  const boxes = M.rowBoxes(rows, (r) => (r.group ? 30 : 48));
  assert.deepEqual(boxes, [{ top: 0, h: 48 }, { top: 48, h: 30 }, { top: 78, h: 48 }]);
  assert.equal(M.rowAt(boxes, 0), 0);
  assert.equal(M.rowAt(boxes, 47.9), 0);
  assert.equal(M.rowAt(boxes, 48), 1);
  assert.equal(M.rowAt(boxes, 125.9), 2);
  assert.equal(M.rowAt(boxes, 126), -1);
  assert.equal(M.rowAt(boxes, -1), -1);

  const v = { x0: 1, ppb: 40, left: 190 };
  assert.equal(M.xOfBeat(v, 4), 230);
  assert.equal(M.beatAtX(v, 230), 4);

  // a 100 x 40 clip at (200, 10): edges, fade and gain handles, body
  const at = (px: number, py: number, audio = true) => M.clipPart(200, 100, 10, 40, px, py, audio);
  assert.equal(at(199, 20), null);
  assert.equal(at(202, 30), "left");
  assert.equal(at(298, 30), "right");
  assert.equal(at(250, 30), "body");
  assert.equal(at(203, 12), "fadein");
  assert.equal(at(297, 12), "fadeout");
  assert.equal(at(250, 12), "gain");
  assert.equal(at(203, 12, false), "left", "note clips have no fade handles");
  // a short clip keeps a body between its edges
  assert.equal(M.clipPart(200, 12, 10, 40, 206, 30, true), "body");
  assert.equal(M.clipPart(200, 12, 10, 18, 201, 12, true), "left", "a low clip has no handles");

  const bx = [
    { i: 0, x: 0, w: 10, y: 0, h: 10 },
    { i: 1, x: 20, w: 10, y: 0, h: 10 },
    { i: 2, x: 20, w: 10, y: 30, h: 10 },
  ];
  assert.deepEqual(M.inBand(bx, 25, 5, 5, -5), [0, 1]);
  assert.deepEqual(M.inBand(bx, 21, 35, 22, 36), [2]);
});

test("move and copy lines", () => {
  const s = songOf([clip("kick", 1, 1, 1), clip("kick", 1, 2, 1), clip("bass", 2, 3, 0.5), clip("kick", 3, 1, 1)]);
  // one clip, by a beat
  assert.deepEqual(M.moveLines(s, [1], 1, (t) => t), ["clip move kick 1:2 to 1:3 clip=1"]);
  // two on one track and one on another, by two bars: one line a track
  assert.deepEqual(M.moveLines(s, [3, 0, 2], 8, (t) => t), ["clip move kick 1-3 to 3 clip=0,3", "clip move bass 2:3 to 4:3 clip=2"]);
  // to the next track down
  assert.deepEqual(M.moveLines(s, [1], 0, (t) => (t === "kick" ? "bass" : "pad")), ["clip move kick 1:2 to 1:2 clip=1 track=bass"]);
  // nothing moved: no line
  assert.deepEqual(M.moveLines(s, [1], 0, (t) => t), []);
  assert.deepEqual(M.moveLines(s, [1, 3], -0.5, (t) => t, true), ["clip copy kick 1:2-3 to 1:1.5 clip=1,3"]);
  // before bar 1: no line
  assert.deepEqual(M.moveLines(s, [0], -1, (t) => t), []);
});

test("remove lines shift the indexes of the lines after them", () => {
  const s = songOf([clip("kick", 1, 1, 1), clip("bass", 1, 1, 1), clip("kick", 2, 1, 1), clip("bass", 4, 1, 1), clip("pad", 5, 1, 1)]);
  assert.deepEqual(M.removeLines(s, [4, 3, 2, 0]), ["clip remove kick 1-2 clip=0,2", "clip remove bass 4 clip=1", "clip remove pad 5 clip=1"]);
  assert.deepEqual(M.removeLines(s, [1]), ["clip remove bass 1 clip=1"]);
});

test("split, trim, slip, fade and gain lines", () => {
  const s = songOf([
    clip("pad", 1, 1, 8, { sample: "pad", start: 1 }),
    clip("pad", 3, 1, 4, { sample: "pad", loop: true }),
    clip("bass", 1, 1, 8, { sample: "bass", notes: "1 . . - | 3 . 5, ." }),
  ]);
  // split highest index first
  assert.deepEqual(M.splitLines(s, [0, 1, 2], 2), ["clip split bass 1:3 clip=2", "clip split pad 1:3 clip=0"]);
  assert.deepEqual(M.splitLines(s, [0], 0), [], "not at a clip's start");
  // a note clip splits on its quarter-beat grid
  assert.equal(M.splitLine(s, 2, 2.1), "clip split bass 1:3 clip=2");
  assert.equal(M.trimRightLine(s, 0, 6), "clip set pad 1 beats=6 clip=0");
  assert.equal(M.trimRightLine(s, 0, 8), null);
  // left trim, shorter: split and drop the front
  assert.deepEqual(M.trimLeftLines(s, 0, 2), ["clip split pad 1:3 clip=0", "clip remove pad 1 clip=0"]);
  // left trim, longer: an audio clip that starts 1 s into its sample can show 2 beats more at 120 BPM
  assert.equal(M.leftRoom(s, 0), 0, "but not before bar 1");
  const s2 = songOf([clip("pad", 2, 1, 4, { sample: "pad", start: 1 })]);
  assert.equal(M.leftRoom(s2, 0), -2);
  assert.deepEqual(M.trimLeftLines(s2, 0, -3), ["clip move pad 2 to 1:3 clip=0", "clip set pad 1:3 beats=6 start=0 clip=0"]);
  assert.deepEqual(M.trimLeftLines(s2, 0, -1), ["clip move pad 2 to 1:4 clip=0", "clip set pad 1:4 beats=5 start=0.5 clip=0"]);
  assert.equal(M.leftRoom(s, 1), 0, "a looping clip only shrinks from the left");
  assert.equal(M.leftRoom(s, 2), 0, "a note clip only shrinks from the left");
  assert.deepEqual(M.trimLeftLines(s, 0, 8), [], "not past its end");
  // slip: later content means an earlier start in the sample
  assert.equal(M.slipLine(s, 0, 1), "clip set pad 1 start=0.5 clip=0");
  assert.equal(M.slipLine(s, 0, 4), "clip set pad 1 start=0 clip=0");
  assert.equal(M.slipLine(s, 2, 1), null, "note clips don't slip");
  assert.equal(M.fadeLine(s, 0, "in", 120.04), "clip set pad 1 fade_in=120ms clip=0");
  assert.equal(M.fadeLine(s, 0, "out", 99999), "clip set pad 1 fade_out=4000ms clip=0", "at most the clip's length");
  assert.equal(M.fadeLine(s, 0, "in", 2), null);
  assert.equal(M.fadeLine(s, 2, "in", 50), null);
  assert.equal(M.gainLine(s, 1, -3.04), "clip set pad 3 gain=-3 clip=1");
  assert.equal(M.gainLine(s, 1, 99), "clip set pad 3 gain=24 clip=1");
  assert.equal(M.gainLine(s, 1, 0.01), null);
});

test("add, paste and duplicate lines", () => {
  const audio = clip("pad", 2, 2, 3, { sample: "pad.3", start: 0.25, loop: true, gain_db: -2, fade_out_ms: 40 });
  assert.equal(M.addLine(audio, "pad", 8), "clip pad 3 pad.3 loop start=0.25 fade_out=40ms beats=3 gain=-2");
  const notes = clip("bass", 1, 1, 8, { sample: "808", notes: "1 . . - | 3 . 5, .", octave: 0, glide_ms: 60, velocity: 100, release_ms: 30 });
  assert.equal(M.addLine(notes, "bass", 0.5), 'clip bass 1:1.5 808 notes "1 . . - | 3 . 5, ." octave=0 glide=60ms vel=100 beats=8');
  assert.equal(M.addLine({ ...audio, sample: "my kick" }, "pad", 0), 'clip pad 1 "my kick" loop start=0.25 fade_out=40ms beats=3 gain=-2');

  const s = songOf([clip("kick", 1, 1, 1), clip("bass", 1, 3, 1), clip("kick", 2, 1, 1)]);
  const cp = M.copyOf(s, [2, 0, 1])!;
  assert.equal(cp.len, 5);
  assert.deepEqual(cp.clips.map((c) => [c.track, c.at]), [["kick", 0], ["bass", 2], ["kick", 4]]);
  assert.deepEqual(M.pasteLines(s, cp, 16), ["clip kick 5 hit beats=1", "clip bass 5:3 hit beats=1", "clip kick 6 hit beats=1"]);
  // a track that is gone is left out
  assert.deepEqual(M.pasteLines({ ...s, tracks: tracks("kick") }, cp, 16).length, 2);
  assert.equal(M.copyOf(s, []), null);
  // duplicate: right after the clips, on the grid (5 beats -> 2 bars with bar snap)
  assert.deepEqual(M.duplicateLines(s, [0, 2], "bar"), ["clip copy kick 1-2 to 3 clip=0,2"]);
  assert.deepEqual(M.duplicateLines(s, [0, 1, 2], "beat"), ["clip copy kick 1-2 to 2:2 clip=0,2", "clip copy bass 1:3 to 2:4 clip=1"]);
});

test("clip mute and track color lines", () => {
  const s = songOf([clip("kick", 1, 1, 1), clip("kick", 1, 1, 1, { mute: true }), clip("bass", 2, 3, 1)]);
  assert.deepEqual(M.muteLines(s, [0, 1, 2], true), ["clip set kick 1 mute clip=0", "clip set bass 2:3 mute clip=2"]);
  assert.deepEqual(M.muteLines(s, [0, 1, 2], false), ["clip set kick 1 unmute clip=1"]);
  assert.deepEqual(M.muteLines(s, [9], true), []);
  assert.equal(M.addLine(s.clips[1], "pad", 4), "clip pad 2 hit beats=1 mute");
  assert.equal(M.colorLine("kick", "#e0864a"), "track set kick color=#e0864a");
  assert.equal(M.colorLine("my kick", ""), 'track set "my kick" color=none');
});

test("tracks and sections", () => {
  const s = songOf([]);
  assert.equal(M.freeName(s), "track");
  assert.equal(M.freeName({ ...s, tracks: tracks("track", "track_2") }), "track_3");
  assert.equal(M.freeName(s, "kick"), "kick_2");
  assert.equal(M.cleanName(" big drop "), "big_drop");
  assert.equal(M.cleanName("drop-2"), "drop-2");
  assert.equal(M.cleanName("drop!"), null);
  assert.equal(M.quote("a b"), '"a b"');
  assert.equal(M.quote("kick"), "kick");
  assert.equal(M.quote(""), '""');
  assert.deepEqual(M.newSectionBars(s, 5), [5, 8], "up to the next section");
  assert.deepEqual(M.newSectionBars(s, 13), [13, 16], "up to the song end");
  assert.equal(M.newSectionBars(s, 2), null, "not inside one");
  assert.equal(M.freeSection(s), "part1");
  assert.deepEqual(M.renameSectionLines(s.song.sections[1], "drop 1"), ["section remove drop", 'section "drop 1" 9-12']);
});

test("note previews", () => {
  const n = M.noteShapes("1 . . - | 3 . 5, .");
  assert.deepEqual(n, [{ at: 0, len: 36, pitch: 0 }, { at: 48, len: 24, pitch: 2 }, { at: 72, len: 24, pitch: -3 }]);
  assert.equal(M.noteSteps("1 . . - | 3 . 5, ."), 96);
  assert.equal(M.noteSteps("1 . 3 . |"), 48);
  assert.deepEqual(M.noteShapes("1 2 3'").map((x) => [x.at, x.len, x.pitch]), [[0, 16, 0], [16, 16, 1], [32, 16, 9]]);
  assert.deepEqual(M.noteShapes("1 2 3 4 5"), [], "a bar of 5 steps does not read");
});
