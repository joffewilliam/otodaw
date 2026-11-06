import test from "node:test";
import assert from "node:assert/strict";
import { dropSpot, errorLine, gapAt, pluginDrop, sampleDrop, sampleName, snapStep, type Geometry } from "../src/browser/drops_model.ts";
import type { PluginPayload, SamplePayload } from "../src/browser/model.ts";

const g: Geometry = {
  head: 190, top: 42, row: 24, x0: 1, ppb: 24, yScroll: 0, bars: 86,
  rows: [
    { name: "drums", kind: "group", group: true },
    { name: "kick", kind: "track", group: false },
    { name: "bass line", kind: "track", group: false },
    { name: "verb", kind: "return", group: false },
  ],
};

const sample = (more: Partial<SamplePayload> = {}): SamplePayload => ({
  type: "sample", id: "sparky/kicks/kick_56", name: "kick 56", path: "C:/lib/kick_56.wav", sampleType: "kick",
  kind: "one_shot", bpm: null, key: null, length: 0.4, ...more,
});
const spot = { track: "kick", row: 1, bar: 9, beat: 1 };
const song = { bars: 86, bpm: 140, samples: {} };

test("the snap step is a bar until a beat is wide enough to aim at", () => {
  assert.equal(snapStep(24), 1);
  assert.equal(snapStep(55), 1);
  assert.equal(snapStep(56), 0.25);
});

test("a drop lands on the plain track under the pointer at the nearest bar", () => {
  // row 1 is y 66..90; bar 1 is at x 190, 24 px per bar: x 190 + 8 * 24 = bar 9
  assert.deepEqual(dropSpot(g, 190 + 8 * 24 + 5, 70), { track: "kick", row: 1, bar: 9, beat: 1 });
  assert.deepEqual(dropSpot(g, 190 + 8 * 24 + 15, 80), { track: "kick", row: 1, bar: 10, beat: 1 });
  assert.deepEqual(dropSpot(g, 190 + 8 * 24, 100)?.track, "bass line");
});

test("zoomed in, a drop snaps to the beat", () => {
  const z = { ...g, ppb: 100, x0: 9 };
  // bar 9 at x 190; a beat is 25 px: 60 px in is the nearest to beat 3 (50) -> 9:3
  assert.deepEqual(dropSpot(z, 190 + 60, 70), { track: "kick", row: 1, bar: 9, beat: 3 });
  assert.deepEqual(dropSpot(z, 190 + 75, 70), { track: "kick", row: 1, bar: 9, beat: 4 });
  assert.deepEqual(dropSpot(z, 190 + 95, 70), { track: "kick", row: 1, bar: 10, beat: 1 });
});

test("the scroll moves the rows and the first bar moves the bars", () => {
  assert.equal(dropSpot({ ...g, yScroll: 24 }, 300, 50)?.track, "kick");
  assert.deepEqual(dropSpot({ ...g, x0: 33 }, 190 + 5, 70), { track: "kick", row: 1, bar: 33, beat: 1 });
});

test("a group, a return, the headers, the ruler, below the rows and past the song take no drop", () => {
  assert.equal(dropSpot(g, 300, 50), null);
  assert.equal(dropSpot(g, 300, 120), null);
  assert.equal(dropSpot(g, 300, 400), null);
  assert.equal(dropSpot(g, 100, 70), null);
  assert.equal(dropSpot(g, 300, 20), null);
  assert.equal(dropSpot({ ...g, bars: 8 }, 190 + 8 * 24 + 5, 70), null);
  assert.deepEqual(dropSpot({ ...g, bars: 8 }, 190 + 7 * 24 + 5, 70)?.bar, 8);
});

test("a library sample is added to the song under a safe name, then placed", () => {
  assert.deepEqual(sampleDrop(sample(), spot, song), ["sample kick_56 sparky/kicks/kick_56", "clip kick 9 kick_56 beats=1"]);
  assert.equal(sampleName("a/b/Kick 56.wav", []), "Kick_56_wav");
  assert.equal(sampleName("a/b/", []), "b".replace("b", "sample"));
  assert.equal(sampleName("a/kick", ["kick", "kick_2"]), "kick_3");
});

test("a sample the song already has is used as it is", () => {
  const have = { ...song, samples: { my_kick: { from: "sparky/kicks/kick_56" } } };
  assert.deepEqual(sampleDrop(sample(), spot, have), ["clip kick 9 my_kick beats=1"]);
});

test("another sample with the same name gets a new one", () => {
  const have = { ...song, samples: { kick_56: { from: "other/kick_56" } } };
  assert.deepEqual(sampleDrop(sample(), spot, have), ["sample kick_56_2 sparky/kicks/kick_56", "clip kick 9 kick_56_2 beats=1"]);
});

test("a loop lasts the bars it plays at its own tempo and loops; a one-shot lasts the beats it plays", () => {
  const loop = sample({ kind: "loop", bpm: 140, length: 13.7 });
  assert.equal(sampleDrop(loop, spot, song)[1], "clip kick 9 kick_56 loop beats=32");
  assert.equal(sampleDrop(sample({ length: 3 }), spot, song)[1], "clip kick 9 kick_56 beats=7");
  assert.equal(sampleDrop(sample({ length: 0.01 }), spot, song)[1], "clip kick 9 kick_56 beats=1");
  // no tempo of its own: the song's
  assert.equal(sampleDrop(sample({ kind: "loop", bpm: null, length: 6.86 }), spot, song)[1], "clip kick 9 kick_56 loop beats=16");
  // a song with no tempo plays at 120
  assert.equal(sampleDrop(sample({ length: 3 }), spot, { ...song, bpm: 0 })[1], "clip kick 9 kick_56 beats=6");
});

test("a sample with no known length runs to the end of the bar", () => {
  assert.equal(sampleDrop(sample({ length: null }), spot, song)[1], "clip kick 9 kick_56");
  assert.equal(sampleDrop(sample({ kind: "loop", length: null }), spot, song)[1], "clip kick 9 kick_56 loop");
});

test("a drop on a beat names the beat, and a clip stops at the end of the song", () => {
  assert.equal(sampleDrop(sample({ length: 0.4 }), { ...spot, beat: 3 }, song)[1], "clip kick 9:3 kick_56 beats=1");
  const loop = sample({ kind: "loop", bpm: 140, length: 13.7 });
  assert.equal(sampleDrop(loop, { ...spot, bar: 85 }, song)[1], "clip kick 85 kick_56 loop beats=8");
  assert.equal(sampleDrop(loop, { ...spot, bar: 86, beat: 3 }, song)[1], "clip kick 86:3 kick_56 loop beats=2");
});

test("a track name with a space is quoted", () => {
  assert.equal(sampleDrop(sample(), { ...spot, track: "bass line" }, song)[1], 'clip "bass line" 9 kick_56 beats=1');
});

const fx = (more: Partial<PluginPayload> = {}): PluginPayload => ({
  type: "plugin", id: "vst3/ott", name: "ott", vendor: "Xfer", kind: "effect", format: "vst3", ...more,
});

test("an effect dropped in a chain goes at the gap; below the last it goes at the end", () => {
  assert.equal(pluginDrop(fx(), "bass", 0, 2), "fx bass add ott at=1");
  assert.equal(pluginDrop(fx(), "bass", 1, 2), "fx bass add ott at=2");
  assert.equal(pluginDrop(fx(), "bass", 2, 2), "fx bass add ott");
  assert.equal(pluginDrop(fx(), "bass", 0, 0), "fx bass add ott");
  assert.equal(pluginDrop(fx(), "bass", 9, 2), "fx bass add ott");
  assert.equal(pluginDrop(fx({ name: "Pro Q 3" }), "bass line", 1, 3), 'fx "bass line" add "Pro Q 3" at=2');
});

test("an instrument does not go in an effect chain", () => {
  assert.equal(pluginDrop(fx({ kind: "instrument" }), "bass", 0, 0), null);
});

test("the gap is counted from the middles of the rows", () => {
  const mids = [100, 120, 140];
  assert.equal(gapAt(mids, 90), 0);
  assert.equal(gapAt(mids, 110), 1);
  assert.equal(gapAt(mids, 130), 2);
  assert.equal(gapAt(mids, 200), 3);
  assert.equal(gapAt([], 50), 0);
});

test("the message of a failed edit is the error line", () => {
  assert.equal(errorLine(["x", "error: unknown effect 'Serum'; effects: eq, ott"]), "unknown effect 'Serum'; effects: eq, ott");
  // the command layer indents it under the failed line
  assert.equal(errorLine(["line 1 failed: fx a add Nope", "  error: unknown effect 'Nope'", "  usage: fx", "stopped: 0 saved"]), "unknown effect 'Nope'");
  assert.equal(errorLine(["no luck"]), "no luck");
  assert.equal(errorLine([]), "The change failed");
});
