// Tests for src/playlist/model.ts: places, snapping, hit-testing, drag math and the command lines
// each playlist gesture sends. Run: npm test. tests/playlist_model.test.ts runs these lines through
// the Rust model (daw-rs) to check they do what they say.
import { test } from "node:test";
import assert from "node:assert/strict";
import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import * as M from "../src/playlist/model.ts";
import type { Clip, Song } from "../src/playlist/model.ts";
import { COMMON, meterOf } from "../src/pianoroll/model.ts";

const here = path.dirname(fileURLToPath(import.meta.url));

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
  assert.deepEqual(M.SNAPS.map((s) => M.snapStep(s.id)), [4, 1, 2 / 3, 0.5, 1 / 3, 0.25, 1 / 6, 0.125, 0.0625, 0.03125, 0]);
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
  assert.equal(at(217, 12), "fadein");
  assert.equal(at(297, 12), "fadeout");
  assert.equal(at(250, 12), "gain");
  assert.equal(at(203, 12), "menu", "an audio clip has a menu icon in its corner");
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

test("paste goes on the selected track, clips from several tracks keep theirs", () => {
  const s = songOf([clip("kick", 1, 1, 1), clip("bass", 1, 3, 1), clip("kick", 2, 1, 1), clip("pad", 3, 1, 4)]);
  // the selected track: every selected clip on one plain track
  assert.equal(M.selectedTrack(s, [0, 2]), "kick");
  assert.equal(M.selectedTrack(s, [0, 1]), null);
  assert.equal(M.selectedTrack(s, []), null);
  assert.equal(M.selectedTrack({ ...s, tracks: s.tracks.map((t) => (t.name === "kick" ? { ...t, kind: "group" } : t)) }, [0]), null);
  // clips copied from one track land on the selected one, keeping their places around the playhead
  const one = M.copyOf(s, [0, 2])!;
  assert.deepEqual(M.pasteLines(s, one, 16, "pad"), ["clip pad 5 hit beats=1", "clip pad 6 hit beats=1"]);
  assert.deepEqual(M.pasteLines(s, one, 16, null), ["clip kick 5 hit beats=1", "clip kick 6 hit beats=1"]);
  // a selected track that is not a plain track is ignored
  assert.deepEqual(M.pasteLines(s, one, 16, "nope"), ["clip kick 5 hit beats=1", "clip kick 6 hit beats=1"]);
  // clips from two tracks keep their own tracks
  const two = M.copyOf(s, [0, 1])!;
  assert.deepEqual(M.pasteLines(s, two, 16, "pad"), ["clip kick 5 hit beats=1", "clip bass 5:3 hit beats=1"]);
});

test("paste keeps a note clip's bend and bend range", () => {
  const bent = clip("bass", 1, 1, 4, { sample: "808", notes: "1 . . .", bend: [[0, 0], [1, 1.5, "hold"], [2, -2, -0.5]], bend_range: 12 });
  const rangeOnly = clip("bass", 2, 1, 4, { sample: "808", notes: "1 . . .", bend_range: 5 });
  const plain = clip("bass", 3, 1, 4, { sample: "808", notes: "1 . . .", bend: [], bend_range: 2 });
  const audio = clip("kick", 1, 1, 1, { bend: [[0, 1]], bend_range: 7 });
  const s = songOf([bent, rangeOnly, plain, audio]);
  const lines = M.pasteLines(s, M.copyOf(s, [0, 1, 2, 3])!, 16);
  // pasted clips are added after the 4 in the song: indexes 4, 5, 6, 7
  assert.deepEqual(lines.filter((l) => l.startsWith("roll")), [
    "roll bass 5 clip=4 bend points 0,0 1,1.5,hold 2,-2,-0.5 range=12",
    "roll bass 6 clip=5 bend range=5",
  ]);
  // each bend line comes right after its clip line, and nothing for the default or an audio clip
  assert.deepEqual(lines.map((l) => l.split(" ")[0] + " " + l.split(" ")[1]), ["clip bass", "roll bass", "clip bass", "roll bass", "clip bass", "clip kick"]);
  // a track that is gone leaves out its bend too, and the next clip takes the next index
  const gone = M.pasteLines({ ...s, tracks: tracks("bass") }, M.copyOf(s, [3, 0])!, 16);
  assert.deepEqual(gone.filter((l) => l.startsWith("roll")), ["roll bass 5 clip=4 bend points 0,0 1,1.5,hold 2,-2,-0.5 range=12"]);
  // pasting on another track
  assert.ok(M.pasteLines(s, M.copyOf(s, [0])!, 16, "pad")[1].startsWith("roll pad 5 clip=4 bend points"));
});

test("paste keeps an audio clip's stretch", () => {
  const s = songOf([clip("pad", 1, 1, 6, { stretch: 1.5, start: 0.75 }), clip("kick", 2, 1, 1)]);
  assert.deepEqual(M.pasteLines(s, M.copyOf(s, [0, 1])!, 16), ["clip pad 5 hit start=0.75 stretch=1.5 beats=6", "clip kick 6 hit beats=1"]);
});

test("cut, split and delete lines for the Edit menu", () => {
  const s = songOf([clip("kick", 1, 1, 4), clip("bass", 1, 3, 4), clip("pad", 3, 1, 8)]);
  // cut = copy, then remove the same clips
  assert.equal(M.copyOf(s, [0, 2])!.clips.length, 2);
  assert.deepEqual(M.removeLines(s, [0, 2]), ["clip remove kick 1 clip=0", "clip remove pad 3 clip=1"]);
  // split at the playhead: only the selected clips that play across it, the highest index first
  assert.deepEqual(M.splitLines(s, [0, 1, 2], 2), ["clip split kick 1:3 clip=0"]);
  assert.deepEqual(M.splitLines(s, [0, 1, 2], 3), ["clip split bass 1:4 clip=1", "clip split kick 1:4 clip=0"]);
  assert.deepEqual(M.splitLines(s, [0, 1, 2], 5), ["clip split bass 2:2 clip=1"]);
  assert.deepEqual(M.splitLines(s, [0, 1, 2], 0), []);
  assert.deepEqual(M.splitLines(s, [0], 4), []);
  assert.deepEqual(M.splitLines(s, [], 4), []);
});

test("loop selection: the bars of the selected clips", () => {
  const s = songOf([clip("kick", 1, 1, 4), clip("bass", 2, 3, 4), clip("pad", 3, 1, 8), clip("kick", 16, 1, 40)]);
  // one bar-long clip: that bar
  assert.deepEqual(M.selectionLoop(s, [0]), [1, 2]);
  // a clip from beat 3 of bar 2 for 4 beats ends in bar 3: both bars
  assert.deepEqual(M.selectionLoop(s, [1]), [2, 4]);
  // several clips: first bar to the bar after the last one
  assert.deepEqual(M.selectionLoop(s, [0, 1, 2]), [1, 5]);
  assert.deepEqual(M.selectionLoop(s, [2, 0]), [1, 5]);
  // never past the song's end (16 bars)
  assert.deepEqual(M.selectionLoop(s, [3]), [16, 17]);
  assert.equal(M.selectionLoop(s, []), null);
  assert.equal(M.selectionLoop(s, [9]), null);
});

test("no Edit or Play menu item is left switched off", () => {
  // shell.ts needs Tauri, so read its source: the items that were greyed out until the playlist
  // edits existed must not go back to `can: NEVER`
  const src = fs.readFileSync(path.join(here, "../src/shell.ts"), "utf8");
  for (const label of ["Cu&t", "&Copy", "&Paste", "&Duplicate", "De&lete", "&Split at playhead", "Select &all", "Loop &selection"]) {
    const line = src.split("\n").find((l) => l.includes(`label: "${label}"`));
    assert.ok(line, `no menu item ${label}`);
    assert.ok(line.includes("run:") && !line.includes("can: NEVER"), `${label} is switched off`);
  }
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

test("note previews read voices, marks and every step count", () => {
  const t = (s: string) => M.noteShapes(s).map((x) => [x.at, x.len, x.pitch]);
  // two voices play together; the chord is two notes at step 0
  assert.deepEqual(t("1 - - - ; 3 - - -"), [[0, 12, 0], [0, 12, 2]]);
  assert.deepEqual(t("1;3 - - -"), [[0, 48, 0], [0, 12, 2]], "each voice has its own step count");
  assert.deepEqual(t("1 . . . | 5 . . - ; 3 . . . | 7 - - -"), [[0, 48, 0], [48, 36, 4], [0, 48, 2], [48, 12, 6]]);
  // a note is held across a bar line by dots
  assert.deepEqual(t("1 . . . | . . - -"), [[0, 72, 0]]);
  // step counts that do not divide 48
  assert.equal(M.noteShapes(Array.from({ length: 64 }, (_, i) => (i === 0 ? "1" : "-")).join(" ")).length, 1);
  assert.deepEqual(t(Array.from({ length: 32 }, (_, i) => (i === 0 ? "2" : ".")).join(" ")), [[0, 48, 1]]);
  assert.deepEqual(t("1 . 3"), [[0, 32, 0], [32, 16, 2]]);
  assert.deepEqual(t(Array.from({ length: 192 }, (_, i) => (i === 191 ? "4" : "-")).join(" ")), [[47.75, 0.25, 3]]);
  // marks, slides and accidentals
  assert.deepEqual(t("1v100 ~b3p-20c5r9m #4 5'"), [[0, 12, 0], [12, 12, 1.5], [24, 12, 3.5], [36, 12, 11]]);
  assert.deepEqual(t("n3 ## 5"), [[0, 16, 2], [32, 16, 4]], "a token that does not read is skipped");
  assert.equal(M.noteSteps("1 - - - ; 3 - - - | 1 - - -"), 48);
  assert.equal(M.noteSteps("1 - - - | 1 - - - ; 3 - - - | 3 - - -"), 96);
  // a voice with a bad step count: nothing reads
  assert.deepEqual(t("1 - - - ; 3 - -  - - "), []);
});

test("note previews follow the bars the text lands on", () => {
  const sig = (bar: number, num: number, den: number) => ({ bar, num, den });
  const t = (s: string, m = COMMON) => M.noteShapes(s, m).map((x) => [x.at, x.len, x.pitch]);
  // 3/4: a bar is 36 steps (1/12 beat each)
  const three = meterOf(1, [sig(1, 3, 4)]);
  assert.deepEqual(t("1 . . | 3 . 5", three), [[0, 36, 0], [36, 24, 2], [60, 12, 4]]);
  assert.equal(M.noteSteps("1 . . | 3 . 5", three), 72);
  assert.equal(t("1 2 3 4 5 6 7 8 9", three).length, 9);
  // 5/4 takes 5 and 10 steps; 4/4 doesn't
  const five = meterOf(1, [sig(1, 5, 4)]);
  assert.deepEqual(t("1 2 3 4 5", five).map((x) => x[0]), [0, 12, 24, 36, 48]);
  assert.deepEqual(t("1 - 2 - 3 - 4 - 5 -", five).map((x) => x[0]), [0, 12, 24, 36, 48]);
  assert.deepEqual(t("1 2 3 4 5"), []);
  // 7/8 takes 7
  assert.deepEqual(t("1 2 3 4 5 6 7", meterOf(1, [sig(1, 7, 8)])).map((x) => x[0]), [0, 6, 12, 18, 24, 30, 36]);
  // a change in the middle: bar 3 is 4/4, bars 4 on are 3/4; the second pass lies on 3/4 bars
  const m = meterOf(3, [sig(4, 3, 4)]);
  assert.deepEqual(t("1 . 2 . | 3 . . 4", m), [[0, 24, 0], [24, 24, 1], [48, 27, 2], [75, 9, 3]]);
  assert.equal(M.placeInPass(m, 2, 1, 0), 84);
  assert.equal(M.placeInPass(m, 2, 1, 24), 102);
  assert.equal(M.placeInPass(m, 2, 1, 48), 120);
  assert.equal(M.placeInPass(m, 2, 1, 84), 156);
  // 4/4 is as before
  assert.equal(M.placeInPass(COMMON, 2, 3, 5), 293);
  assert.deepEqual(t("1 . . - | 3 . 5, .", meterOf(2, [sig(1, 4, 4)])), t("1 . . - | 3 . 5, ."));
});

// ------------------------------------------------------------------ groups
test("Group: the picked tracks in song order, into a group that feeds the group they shared", () => {
  const s: Song = {
    song: { name: "t", bpm: 120, key: "C minor", bars: 8, sections: [] },
    tracks: [
      ...tracks("a", "b"),
      { name: "g", kind: "group", group: "", volume_db: 0, pan: 0, mute: false },
      { name: "c", kind: "track", group: "g", volume_db: 0, pan: 0, mute: false },
      { name: "d", kind: "track", group: "g", volume_db: 0, pan: 0, mute: false },
      { name: "verb", kind: "return", group: "", volume_db: 0, pan: 0, mute: false },
    ],
    clips: [],
  };
  assert.deepEqual(M.groupLines(s, ["b", "a"]), ["group group a b"]);
  assert.deepEqual(M.groupLines(s, ["d", "c"]), ["group group c d", "track set group group=g"]);
  // a track whose group is picked too goes with its group
  assert.deepEqual(M.groupMembers(s, ["c", "g", "a"]), ["a", "g"]);
  assert.deepEqual(M.groupLines(s, ["c", "g"]), ["group group g"]);
  // different groups: the new group feeds the master
  assert.deepEqual(M.groupLines(s, ["a", "c"]), ["group group a c"]);
  // returns can't go in a group
  assert.deepEqual(M.groupLines(s, ["verb"]), []);
  assert.deepEqual(M.groupLines(s, []), []);
  assert.deepEqual(M.groupLines(s, ["verb", "b"]), ["group group b"]);
  // a free name
  s.tracks.push({ name: "group", kind: "group", group: "", volume_db: 0, pan: 0, mute: false });
  assert.deepEqual(M.groupLines(s, ["a"]), ["group group_2 a"]);
  assert.equal(M.ungroupLine("g"), "ungroup g");
});
