// Tests for src/playlist/clip_menu_model.ts: the clip menu's items and the lines each item sends.
// Run: npm test.
import { test } from "node:test";
import assert from "node:assert/strict";
import * as M from "../src/playlist/model.ts";
import * as CM from "../src/playlist/clip_menu_model.ts";
import type { Clip, Song } from "../src/playlist/model.ts";

const clip = (sample: string, bar: number, beats: number, extra: Partial<Clip> = {}): Clip => ({
  track: "a", bars: [bar, bar + Math.floor((beats - 1e-9) / 4)], sample, beat: 1, beats, notes: null,
  start: 0, loop: false, reverse: false, gain_db: 0, fade_in_ms: 2, fade_out_ms: 2, ...extra,
});
const songOf = (clips: Clip[], samples: Song["samples"] = { loop: { from: "x.wav" } }): Song => ({
  song: { name: "t", bpm: 120, key: "C minor", bars: 16, sections: [] },
  tracks: [{ name: "a", kind: "track", group: "", volume_db: 0, pan: 0, mute: false }],
  clips,
  samples,
});

test("the menu lists every action; Reverse and Loop show their state", () => {
  const s = songOf([clip("loop", 1, 8, { reverse: true })]);
  const items = CM.clipMenuItems(s, 0, 0);
  assert.deepEqual(items.map((i) => i.id), ["editor", "rename", "colour", "reverse", "loop", "normalize", "split", "duplicate", "unique", "consolidate", "delete"]);
  assert.equal(items.find((i) => i.id === "reverse")!.on, true);
  assert.equal(items.find((i) => i.id === "loop")!.on, false);
});

test("rename and colour set the clip's name and colour; an empty name takes it off", () => {
  const s = songOf([clip("loop", 1, 8)]);
  assert.deepEqual(CM.renameLines(s, 0, "  Verse loop  "), ['clip set a 1 name="Verse loop" clip=0']);
  assert.deepEqual(CM.renameLines(s, 0, "   "), ["clip set a 1 name= clip=0"]);
  assert.deepEqual(CM.colourLines(s, 0, "#e0a030"), ["clip set a 1 color=#e0a030 clip=0"]);
  assert.equal(CM.cleanName("x".repeat(80)).length, CM.NAME_MAX);
  assert.equal(CM.cleanName("a\tb"), "a b");
});

test("reverse and loop flip their flag", () => {
  const s = songOf([clip("loop", 1, 8), clip("loop", 3, 8, { reverse: true, loop: true })]);
  assert.deepEqual(CM.reverseLines(s, 0), ["clip set a 1 reverse clip=0"]);
  assert.deepEqual(CM.reverseLines(s, 1), ["clip set a 3 noreverse clip=1"]);
  assert.deepEqual(CM.loopLines(s, 0), ["clip set a 1 loop clip=0"]);
  assert.deepEqual(CM.loopLines(s, 1), ["clip set a 3 noloop clip=1"]);
});

test("a sample's uses are counted through the whole song, slices included", () => {
  const s = songOf([clip("loop", 1, 8), clip("loop.3", 3, 4), clip("other", 5, 4)], { loop: { from: "x.wav" }, other: { from: "y.wav" } });
  assert.equal(CM.usesOf(s, "loop"), 2);
  assert.equal(CM.usesOf(s, "other"), 1);
  assert.equal(CM.usesOf(s, "loo"), 0);
  assert.equal(CM.baseOf("loop.3"), "loop");
  assert.equal(CM.sliceOf("loop.3"), ".3");
  assert.equal(CM.sliceOf("loop"), "");
});

test("normalize edits a sample only this clip plays, and copies one others play", () => {
  const one = songOf([clip("loop", 1, 8)]);
  assert.deepEqual(CM.normalizeLines(one, 0), ["sample loop + normalize"]);
  const two = songOf([clip("loop", 1, 8), clip("loop", 3, 8)]);
  assert.deepEqual(CM.normalizeLines(two, 0), ["sample loop_copy loop normalize", "clip set a 1 sample=loop_copy clip=0"]);
});

test("make unique copies the sample under a free name and keeps the slice", () => {
  const s = songOf([clip("loop.2", 1, 8)], { loop: { from: "x.wav" }, loop_copy: { from: "x.wav" } });
  assert.deepEqual(CM.uniqueLines(s, 0), ["sample loop_copy_2 loop", "clip set a 1 sample=loop_copy_2.2 clip=0"]);
});

test("split cuts at the playhead inside the clip, else in the middle", () => {
  const s = songOf([clip("loop", 1, 8)]);
  assert.equal(CM.splitPoint(s, 0, 3), 3);
  assert.equal(CM.splitPoint(s, 0, 20), 4);
  assert.equal(CM.splitPoint(s, 0, 0), 4);
  assert.equal(CM.splitLines(s, 0, 3).length, 1);
  assert.match(CM.splitLines(s, 0, 3)[0], /^clip split a .* clip=0$/);
  const tiny = songOf([clip("loop", 1, 0.25)]);
  assert.equal(CM.splitPoint(tiny, 0, 0), null);
  assert.deepEqual(CM.splitLines(tiny, 0, 0), []);
  assert.equal(CM.clipMenuItems(tiny, 0, 0).find((i) => i.id === "split")!.off, true);
});

test("duplicate, consolidate and delete send the playlist's own lines", () => {
  const s = songOf([clip("loop", 1, 8)]);
  assert.deepEqual(CM.duplicateClipLines(s, 0, "bar"), M.duplicateLines(s, [0], "bar"));
  assert.deepEqual(CM.consolidateClipLines(0), ["consolidate clip=0"]);
  assert.deepEqual(CM.deleteLines(s, 0), M.removeLines(s, [0]));
});

test("the menu icon is on audio clips that are big enough", () => {
  assert.equal(M.hasMenu(100, 40, true), true);
  assert.equal(M.hasMenu(100, 40, false), false);
  assert.equal(M.hasMenu(M.MENU_MIN_W - 1, 40, true), false);
  assert.equal(M.hasMenu(100, M.MENU_MIN_H - 1, true), false);
});
