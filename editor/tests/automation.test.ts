// Automation lanes (src/playlist/automation.ts): the parameters a track offers, values in a lane's
// height, point edits and the `automate` line each edit sends. Run: npm test.
import { test } from "node:test";
import assert from "node:assert/strict";
import * as A from "../src/playlist/automation.ts";
import type { Song } from "../src/playlist/model.ts";

const EFFECTS: A.EffectInfo[] = [
  { name: "filter", params: [{ name: "cutoff", lo: 20, hi: 20000, unit: "Hz" }, { name: "mix", lo: 0, hi: 1, unit: "frac" }] },
  { name: "eq", params: [{ name: "freq", lo: 20, hi: 20000, unit: "Hz" }, { name: "gain", lo: -24, hi: 3, unit: "dB" }] },
];

function song(): Song {
  return {
    song: { name: "t", bpm: 120, key: "C minor", bars: 8, sections: [] },
    tracks: [
      { name: "bass", kind: "track", group: "", volume_db: 0, pan: 0, mute: false, fx: ["filter lowpass 800Hz", "eq bell 200Hz -3dB", "plugin p1"] },
      { name: "lead", kind: "track", group: "", volume_db: 0, pan: 0, mute: false },
    ],
    clips: [],
    automation: [
      { track: "bass", param: "cutoff", fx: 1, points: [[1, 300], [5, 3000]] },
      { track: "bass", param: "volume_db", points: [[1, 0], [8.9, 0], [9, -10]] },
      { track: "bass", param: "123", fx: 3, points: [[1, 0.2]] },
    ],
  };
}

test("a track offers volume, pan and each effect's automatable parameters, in chain order", () => {
  const t = A.targets(song(), "bass", EFFECTS);
  assert.deepEqual(t.map((x) => x.label), ["Volume", "Pan", "1 filter cutoff", "1 filter mix", "2 eq freq", "2 eq gain"]);
  assert.deepEqual(A.targets(song(), "lead", EFFECTS).map((x) => x.param), ["volume_db", "pan"]);
  assert.deepEqual(A.targets(song(), "nope", EFFECTS), []);
});

test("the song's lanes show under their track, then opened ones, minus hidden ones", () => {
  const s = song();
  const open = [A.laneKey({ track: "bass", param: "pan", fx: null }), A.laneKey({ track: "bass", param: "cutoff", fx: 1 })];
  const lanes = A.lanesOf(s, "bass", EFFECTS, open, new Set());
  assert.deepEqual(lanes.map((l) => l.target.label), ["1 filter cutoff", "Volume", "3 123", "Pan"]);
  assert.deepEqual(lanes.map((l) => l.target.editable), [true, true, false, true]);
  assert.deepEqual(lanes[3].points, []);
  const hid = A.lanesOf(s, "bass", EFFECTS, open, new Set([A.laneKey({ track: "bass", param: "volume_db" })]));
  assert.deepEqual(hid.map((l) => l.target.label), ["1 filter cutoff", "3 123", "Pan"]);
});

test("values sit in the lane's height and come back rounded", () => {
  const [vol, pan, cut, mix] = A.targets(song(), "bass", EFFECTS);
  // volume follows the mixer's fader: 0 dB at 3/4, -inf at the bottom
  assert.equal(A.toPos(vol, 0), 0.75);
  assert.equal(A.fromPos(vol, 0.75), 0);
  assert.equal(A.fromPos(vol, 0), -120);
  assert.equal(A.fromPos(vol, 1), 6);
  assert.equal(A.fromPos(pan, 0.5), 0);
  assert.equal(A.fromPos(pan, 1), 1);
  assert.equal(A.fromPos(pan, 0.25), -0.5);
  // Hz on a log scale: the middle of 20 Hz..20 kHz is 632 Hz
  assert.equal(A.fromPos(cut, 0.5), 632);
  assert.ok(Math.abs(A.toPos(cut, 632) - 0.5) < 1e-3);
  assert.equal(A.fromPos(cut, 1), 20000);
  assert.equal(A.fromPos(mix, 0.333), 0.333);
  for (const p of [0, 0.1, 0.37, 0.8, 1]) for (const t of [vol, pan, cut, mix]) assert.ok(Math.abs(A.toPos(t, A.fromPos(t, p)) - p) < 0.02, `${t.label} at ${p}`);
  assert.equal(A.valueText(vol, -3), "-3.0 dB");
  assert.equal(A.valueText(vol, -120), "-inf dB");
  assert.equal(A.valueText(pan, -0.25), "L25");
  assert.equal(A.valueText(cut, 1250), "1.25 kHz");
  assert.equal(A.valueText(mix, 0.5), "50%");
});

test("add, move and remove keep the points in bar order", () => {
  const pts: A.Point[] = [[1, 0], [5, -6], [9, -12]];
  const a = A.addPoint(pts, 3, -3);
  assert.deepEqual(a.points, [[1, 0], [3, -3], [5, -6], [9, -12]]);
  assert.equal(a.i, 1);
  // a second point at the same bar goes after the first: a jump
  assert.deepEqual(A.addPoint(pts, 5, 0).points, [[1, 0], [5, -6], [5, 0], [9, -12]]);
  assert.deepEqual(A.addPoint([], 2, 1), { points: [[2, 1]], i: 0 });
  // a moved point stops at its neighbours
  assert.deepEqual(A.movePoint(pts, 1, 12, -1), [[1, 0], [9, -1], [9, -12]]);
  assert.deepEqual(A.movePoint(pts, 1, 0, -1), [[1, 0], [1, -1], [9, -12]]);
  assert.deepEqual(A.movePoint(pts, 0, 0.5, 2), [[0.5, 2], [5, -6], [9, -12]]);
  assert.deepEqual(A.removePoint(pts, 1), [[1, 0], [9, -12]]);
  assert.deepEqual(pts, [[1, 0], [5, -6], [9, -12]], "the edits copy");
  assert.equal(A.clampBar(song(), 0.2), 1);
  assert.equal(A.clampBar(song(), 12), 9);
});

test("the value a lane plays between points", () => {
  const pts: A.Point[] = [[2, 0], [4, -10], [4, 5]];
  assert.equal(A.valueAt(pts, 1), 0);
  assert.equal(A.valueAt(pts, 3), -5);
  assert.equal(A.valueAt(pts, 4), 5);
  assert.equal(A.valueAt(pts, 7), 5);
  assert.equal(A.valueAt([], 3), null);
});

test("the nearest point within the radius", () => {
  const pts: A.Point[] = [[1, 0], [2, 0], [3, 0]];
  const xy = (p: A.Point): [number, number] => [p[0] * 100, 50];
  assert.equal(A.pointAt(pts, xy, 204, 52), 1);
  assert.equal(A.pointAt(pts, xy, 250, 50), -1);
  assert.equal(A.pointAt(pts, xy, 300, 44), 2);
});

test("each edit is one automate line with the lane's whole point list", () => {
  const [vol, pan, cut] = A.targets(song(), "bass", EFFECTS);
  assert.equal(A.automateLine(vol, [[1, 0], [4.5, -6.5]]), "automate bass volume 1:0 4.5:-6.5");
  assert.equal(A.automateLine(pan, [[2.25, -0.5]]), "automate bass pan 2.25:-0.5");
  assert.equal(A.automateLine(cut, [[1, 632], [9, 20000]]), "automate bass cutoff 1:632 9:20000 fx=1");
  assert.equal(A.automateLine(cut, []), "automate bass cutoff off fx=1");
  assert.equal(A.automateLine(vol, []), "automate bass volume off");
  const odd = { ...vol, track: "my track" };
  assert.equal(A.automateLine(odd, [[1, -120]]), 'automate "my track" volume 1:-120');
});
