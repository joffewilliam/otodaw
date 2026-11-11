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

test("an LFO lane shows with its name and LFO, editable, with its LFO", () => {
  const s = song();
  const a = { track: "bass", param: "cutoff", fx: 1, points: [], lfo: { shape: "sine", rate: "1/4", depth: 500, center: 1000 } };
  const t = A.targetOf(s, a, EFFECTS);
  assert.equal(t.label, "1 filter cutoff LFO");
  assert.equal(t.editable, true);
  s.automation = [a];
  const [l] = A.lanesOf(s, "bass", EFFECTS, [], new Set());
  assert.deepEqual(l.lfo, { shape: "sine", rate: "1/4", depth: 500, center: 1000 });
  assert.deepEqual(l.points, []);
  assert.equal(A.lfoOf({ points: [] } as { lfo?: Record<string, unknown> }), undefined);
});

test("a track offers volume, pan and each effect's automatable parameters, in chain order", () => {
  const t = A.targets(song(), "bass", EFFECTS);
  assert.deepEqual(t.map((x) => x.label), ["Volume", "Pan", "1 filter cutoff", "1 filter mix", "2 eq freq", "2 eq gain", "Polarity", "Stereo"]);
  assert.deepEqual(A.targets(song(), "lead", EFFECTS).map((x) => x.param), ["volume_db", "pan", "polarity", "stereo_sep"]);
  assert.deepEqual(A.targets(song(), "nope", EFFECTS), []);
});

test("each send of a track is a lane in dB, drawn like the fader", () => {
  const s = song();
  s.tracks[1].sends = { room: -12, "slap delay": { db: -20, pre: true } };
  const t = A.targets(s, "lead", EFFECTS);
  assert.deepEqual(t.map((x) => x.label).slice(4), ["Send to room", "Send to slap delay"]);
  const room = t[4];
  assert.equal(room.param, "send:room");
  assert.equal(A.fromPos(room, 0.75), 0);
  assert.equal(A.automateLine(room, [[1, -30], [9, -10]]), "automate lead send:room 1:-30 9:-10");
  assert.equal(A.automateLine(t[5], []), `automate lead "send:slap delay" off`);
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

// ------------------------------------------------------------------ curves and holds
test("points from the song keep their curve or hold", () => {
  const s = song();
  s.automation = [{ track: "bass", param: "volume_db", points: [[1, 0, 0.5], [3, -6, "hold"], [5, -12], [7, 0, 0]] }];
  const [l] = A.lanesOf(s, "bass", EFFECTS, [], new Set());
  assert.deepEqual(l.points, [[1, 0, 0.5], [3, -6, "hold"], [5, -12], [7, 0]], "a 0 curve is a plain point");
  assert.deepEqual(l.points.map(A.bendOf), [0.5, "hold", 0, 0]);
});

test("a curve's value at the segment's ends and middle is the engine's x ** (8 ** t)", () => {
  const pts: A.Point[] = [[1, 0, 0.5], [3, -12, "hold"], [5, -6], [7, 0, -1], [9, 8]];
  assert.equal(A.valueAt(pts, 1), 0);
  assert.equal(A.valueAt(pts, 2), -12 * Math.pow(0.5, Math.pow(8, 0.5)));
  assert.equal(A.valueAt(pts, 3), -12);
  // hold: the start value until the next point, then the next point's
  assert.equal(A.valueAt(pts, 4.99), -12);
  assert.equal(A.valueAt(pts, 5), -6);
  // straight
  assert.equal(A.valueAt(pts, 6), -3);
  // a curve below 0 starts fast
  assert.ok(Math.abs((A.valueAt(pts, 8) as number) - 8 * Math.pow(0.5, 1 / 8)) < 1e-12);
  assert.equal(A.valueAt(pts, 9), 8);
  assert.equal(A.curveK(0, 0.7), 0);
  assert.equal(A.curveK(1, -0.7), 1);
  assert.equal(A.curveK(0.25, 0), 0.25);
  assert.equal(A.curveK(0.9, "hold"), 0);
});

test("a segment draws through its curve: two ends straight, a corner for a hold", () => {
  const pts: A.Point[] = [[1, 0], [2, 10, "hold"], [3, 0, 0.5], [5, 10]];
  assert.deepEqual(A.segmentPath(pts, 0), [[1, 0], [2, 10]]);
  assert.deepEqual(A.segmentPath(pts, 1), [[2, 10], [3, 10], [3, 0]]);
  const c = A.segmentPath(pts, 2, 4);
  assert.equal(c.length, 5);
  assert.deepEqual(c[0], [3, 0]);
  assert.deepEqual(c[4], [5, 10]);
  assert.equal(c[2][1], A.valueAt(pts, 4));
  assert.deepEqual(A.segmentMid(pts, 2), [4, A.valueAt(pts, 4)]);
});

test("dragging a segment's middle bends it so the middle follows the mouse", () => {
  const pts: A.Point[] = [[1, 0], [5, -12], [9, -12]];
  // the middle pulled down to -9 (straight would be -6): a fast start, below 0
  const t = A.bendFor(pts, 0, -9);
  assert.ok(t < 0 && t >= -1, `${t}`);
  const bent = A.bendSegment(pts, 0, t);
  assert.ok(Math.abs((A.valueAt(bent, 3) as number) - -9) < 0.1, `${A.valueAt(bent, 3)}`);
  // up toward the start value: a slow start
  assert.ok(A.bendFor(pts, 0, -2) > 0);
  // near straight snaps to 0; far past the ends stops at -1 and 1
  assert.equal(A.bendFor(pts, 0, -6.05), 0);
  assert.equal(A.bendFor(pts, 0, -12), -1);
  assert.equal(A.bendFor(pts, 0, 4), 1);
  // a flat segment has nothing to bend
  assert.equal(A.bendFor(pts, 1, -3), 0);
  // the drag gives one automate line with the curve after its point
  const [vol] = A.targets(song(), "bass", EFFECTS);
  assert.equal(A.automateLine(vol, A.bendSegment(pts, 0, -0.5)), "automate bass volume 1:0~-0.5 5:-12 9:-12");
  assert.equal(A.automateLine(vol, A.bendSegment(pts, 0, "hold")), "automate bass volume 1:0~hold 5:-12 9:-12");
  assert.equal(A.automateLine(vol, A.bendSegment(A.bendSegment(pts, 0, "hold"), 0, 0)), "automate bass volume 1:0 5:-12 9:-12");
  assert.deepEqual(pts, [[1, 0], [5, -12], [9, -12]], "the edits copy");
});

test("a segment's middle handle is hit only on segments wide enough and not flat", () => {
  const pts: A.Point[] = [[1, 0], [3, 10], [3.1, 0], [5, 0]];
  const xy = (p: A.Point | [number, number]): [number, number] => [p[0] * 100, 100 - p[1] * 5];
  // segment 0's middle: bar 2, value 5
  assert.equal(A.segmentAt(pts, xy, 202, 74), 0);
  assert.equal(A.segmentAt(pts, xy, 202, 90), -1);
  // segment 1 is 10 px wide: no handle; segment 2 is flat: no handle
  assert.equal(A.segmentAt(pts, xy, 305, 75), -1);
  assert.equal(A.segmentAt(pts, xy, 405, 100), -1);
  // a bent segment's handle sits on the curve
  const b = A.bendSegment(pts, 0, 0.8);
  const [, my] = xy(A.segmentMid(b, 0));
  assert.equal(A.segmentAt(b, xy, 200, my), 0);
  assert.equal(A.segmentAt(b, xy, 200, 75), -1);
});

test("point edits keep the curves", () => {
  const pts: A.Point[] = [[1, 0, 0.5], [5, -12, "hold"], [9, 0]];
  // a point added inside a curved segment takes its curve, so both halves keep its kind
  assert.deepEqual(A.addPoint(pts, 3, -6).points, [[1, 0, 0.5], [3, -6, 0.5], [5, -12, "hold"], [9, 0]]);
  assert.deepEqual(A.addPoint(pts, 10, 1).points, [[1, 0, 0.5], [5, -12, "hold"], [9, 0], [10, 1]]);
  assert.deepEqual(A.movePoint(pts, 1, 6, -10), [[1, 0, 0.5], [6, -10, "hold"], [9, 0]]);
  assert.deepEqual(A.removePoint(pts, 0), [[5, -12, "hold"], [9, 0]]);
});

// ------------------------------------------------------------------ plugin parameter lanes
const PLUGS: A.PluginParam[] = [
  { fx: 3, plugin: "Fake Delay", id: 1, name: "Mix", min: 0, max: 1, unit: "", steps: 0 },
  { fx: 3, plugin: "Fake Delay", id: 3, name: "Mode", min: 0, max: 3, unit: "", steps: 3 },
  { fx: "instrument", plugin: "Fake Synth", id: 10, name: "Filter 1 Cutoff", min: 0, max: 1, unit: "", steps: 0 },
];

test("a track offers its plugins' parameters after its effects', and their lanes can be edited", () => {
  const t = A.targets(song(), "bass", EFFECTS, PLUGS);
  assert.deepEqual(t.slice(6).map((x) => x.label), ["3 Fake Delay Mix", "3 Fake Delay Mode", "Fake Synth Filter 1 Cutoff", "Polarity", "Stereo"]);
  const mix = t[6], mode = t[7], cut = t[8];
  assert.deepEqual([mix.param, mix.fx, mix.kind, mix.editable], ["1", 3, "plugin", true]);
  assert.deepEqual([cut.param, cut.fx], ["10", "instrument"]);
  // the song's plugin lane (param 123 on effect 3) is not one of them: shown, not editable
  const lanes = A.lanesOf(song(), "bass", EFFECTS, [A.laneKey(mix)], new Set(), PLUGS);
  assert.deepEqual(lanes.map((l) => [l.target.label, l.target.editable]), [["1 filter cutoff", true], ["Volume", true], ["3 123", false], ["3 Fake Delay Mix", true]]);
  // values: plain over the plugin's range, whole steps for a stepped parameter
  assert.equal(A.fromPos(mix, 0.25), 0.25);
  assert.equal(A.fromPos(mode, 0.4), 1);
  assert.equal(A.fromPos(mode, 0.9), 3);
  // the lane is made through the same command: the param id and fx=<n> or fx=instrument
  assert.equal(A.automateLine(mix, [[1, 0, 0.3], [5, 1]]), "automate bass 1 1:0~0.3 5:1 fx=3");
  assert.equal(A.automateLine(cut, [[1, 0.2]]), "automate bass 10 1:0.2 fx=instrument");
  assert.equal(A.automateLine(cut, []), "automate bass 10 off fx=instrument");
});

test("the lane picker's search keeps the labels with every word", () => {
  const t = A.targets(song(), "bass", EFFECTS, PLUGS);
  assert.deepEqual(A.filterTargets(t, "cut").map((x) => x.label), ["1 filter cutoff", "Fake Synth Filter 1 Cutoff"]);
  assert.deepEqual(A.filterTargets(t, "FAKE mix").map((x) => x.label), ["3 Fake Delay Mix"]);
  assert.equal(A.filterTargets(t, "  ").length, t.length);
});

// ------------------------------------------------------------------ LFO lanes
const near = (a: number, b: number) => Math.abs(a - b) < 1e-9;
const lfo = (shape: string, k: Partial<A.Lfo> = {}): A.Lfo => ({ shape, depth: 6, center: -6, ...k });

test("LFO values are the model's (editor/model/tests/commands.rs lfo_values_and_points)", () => {
  assert.equal(A.lfoRandom(0, 0), 0.7666216164272852);
  assert.equal(A.lfoRandom(7, 3), 0.9780946116157556);
  const s = lfo("sine", { rate: "1/4" });
  assert.ok(near(A.lfoValue(s, 1.0, 2), -6) && near(A.lfoValue(s, 1.0625, 2), 0) && near(A.lfoValue(s, 1.1875, 2), -12));
  assert.ok(near(A.lfoValue(lfo("sine", { rate: "1/4", phase: 90 }), 1.0, 2), 0));
  // Hz: 0.5 Hz at 2 s a bar is a cycle a bar; at 4 s a bar half a cycle
  const h = lfo("saw", { hz: 0.5 });
  assert.ok(near(A.lfoValue(h, 1.5, 2), -6) && near(A.lfoValue(h, 1.5, 4), -12));
  // with tempo changes an Hz rate goes by seconds
  assert.ok(near(A.lfoValue(h, 1.5, 2, (b) => (b - 1) * 4), -12));
  const t = lfo("triangle", { rate: "1" });
  assert.deepEqual([1, 1.25, 1.75, 2].map((b) => A.lfoValue(t, b, 2)), [-6, 0, -12, -6]);
  const q = lfo("square", { rate: "1" });
  assert.ok(A.lfoValue(q, 1.2, 2) === 0 && A.lfoValue(q, 1.7, 2) === -12);
  const r = lfo("random", { rate: "1/4" });
  assert.ok(near(A.lfoValue(r, 1.1, 2), -6 + 6 * A.lfoRandom(0, 0)) && near(A.lfoValue(r, 1.3, 2), -6 + 6 * A.lfoRandom(0, 1)));
  // smooth: the random values at each cycle's start, half a cosine between
  const m = lfo("smooth", { rate: "1/2" });
  const rv = [0, 1].map((k) => -6 + 6 * A.lfoRandom(0, k));
  assert.ok(near(A.lfoValue(m, 1, 2), rv[0]) && near(A.lfoValue(m, 1.25, 2), (rv[0] + rv[1]) / 2) && near(A.lfoValue(m, 1.5, 2), rv[1]));
  assert.ok(near(A.lfoValue(m, 1.125, 2), rv[0] + (rv[1] - rv[0]) * (0.5 - 0.5 * Math.cos(Math.PI / 4))));
  assert.deepEqual([...A.LFO_SHAPES], ["sine", "triangle", "saw", "square", "random", "smooth"]);
});

test("the automate lfo line of a lane", () => {
  const [vol, pan, cutoff] = A.targets(song(), "bass", EFFECTS);
  assert.equal(A.lfoLine(vol, lfo("sine", { rate: "1" })), "automate bass volume lfo sine 1 depth=6 center=-6");
  assert.equal(A.lfoLine(pan, { shape: "smooth", hz: 0.5, depth: 0.25, center: 0, phase: 90, seed: 3 }), "automate bass pan lfo smooth 0.5Hz depth=0.25 center=0 phase=90 seed=3");
  assert.equal(A.lfoLine(cutoff, { shape: "triangle", rate: "1/4", depth: 500, center: 1000 }), "automate bass cutoff lfo triangle 1/4 depth=500 center=1000 fx=1");
});

test("switching a lane: points to an LFO around its first value, an LFO to points at its center", () => {
  const [vol, pan, cutoff] = A.targets(song(), "bass", EFFECTS);
  assert.deepEqual(A.lfoFrom(vol, [[1, -3], [5, -10]]), { shape: "sine", rate: "1", depth: 6, center: -3 });
  assert.deepEqual(A.lfoFrom(vol, []), { shape: "sine", rate: "1", depth: 6, center: -6 });
  // kept inside the range: pan at 0.8 swings 0.2 each way
  assert.deepEqual(A.lfoFrom(pan, [[1, 0.8]]), { shape: "sine", rate: "1", depth: 0.2, center: 0.8 });
  assert.deepEqual(A.lfoFrom(pan, []), { shape: "sine", rate: "1", depth: 0.5, center: 0 });
  const c = A.lfoFrom(cutoff, []);
  assert.equal(c.center, A.fromPos(cutoff, 0.5));
  assert.ok(c.depth > 0 && c.center - c.depth >= cutoff.lo && c.center + c.depth <= cutoff.hi);
  assert.deepEqual(A.pointsFrom(lfo("sine", { rate: "1" })), [[1, -6]]);
  assert.equal(A.automateLine(vol, A.pointsFrom(lfo("sine", { rate: "1" }))), "automate bass volume 1:-6");
});

test("the LFO panel's changes", () => {
  const l = lfo("sine", { rate: "1/4" });
  assert.deepEqual(A.lfoWith(l, "shape", "smooth"), { ...l, shape: "smooth" });
  // to Hz and back: Hz starts at 1, a synced rate drops it
  const hz = A.lfoWith(l, "rate", "Hz");
  assert.deepEqual(hz, { shape: "sine", depth: 6, center: -6, hz: 1 });
  assert.deepEqual(A.lfoWith(hz, "hz", "2.5"), { shape: "sine", depth: 6, center: -6, hz: 2.5 });
  assert.equal(A.lfoWith(hz, "hz", "50").hz, 20);
  assert.deepEqual(A.lfoWith(hz, "rate", "2"), { shape: "sine", depth: 6, center: -6, rate: "2" });
  assert.equal(A.lfoWith(l, "depth", "3").depth, 3);
  assert.equal(A.lfoWith(l, "depth", "-3").depth, 0);
  assert.equal(A.lfoWith(l, "center", "-12").center, -12);
  assert.equal(A.lfoWith(l, "phase", "450").phase, 90);
  // not a number: no change
  assert.equal(A.lfoWith(l, "depth", ""), l);
  assert.equal(A.lfoWith(l, "center", "abc"), l);
});

// ------------------------------------------------------------------ automation clips
const clipSong = (): Song => ({
  ...song(),
  automation_clips: [
    { track: "bass", param: "volume_db", start: 3, len: 2, points: [[0, -6], [2, -12, 0.5]] },
    { track: "bass", param: "cutoff", fx: 1, start: 5, len: 1, offset: 1, points: [[0, 300], [2, 800]] },
  ],
});
const tOf = (s: Song, param: string, fx: number | null = null) => A.targets(s, "bass", EFFECTS).find((t) => t.param === param && t.fx === fx)!;

test("a clip's target shows as a lane when it has no lane of its own", () => {
  const s: Song = { ...clipSong(), automation: [] };
  const lanes = A.lanesOf(s, "bass", EFFECTS, [], new Set());
  assert.deepEqual(lanes.map((l) => A.laneKey(l.target)), ["bass|volume_db|", "bass|cutoff|1"]);
  assert.deepEqual(A.clipsOnLane(s, "bass|cutoff|1").map((c) => c.i), [1]);
});

test("clip window: the edges, the points between, and song bars", () => {
  const c = clipSong().automation_clips![1];
  const w = A.clipWindow(c);
  assert.deepEqual(w, [[5, 550], [6, 800]]);
  const path = A.clipPath(c, 2);
  assert.deepEqual(path.map((p) => p[0]), [5, 5.5, 6]);
  assert.equal(path[1][1], 675);
});

test("clip hit test: the later start on top, edges", () => {
  const s = clipSong();
  const clips = A.clipsOnLane(s, "bass|volume_db|");
  const xOf = (b: number) => b * 10;
  assert.deepEqual(A.clipAt(clips, xOf, 30), { i: 0, part: "left" });
  assert.deepEqual(A.clipAt(clips, xOf, 49), { i: 0, part: "right" });
  assert.deepEqual(A.clipAt(clips, xOf, 40), { i: 0, part: "body" });
  assert.equal(A.clipAt(clips, xOf, 20), null);
  const over: A.LaneClip[] = [{ i: 7, clip: { ...s.automation_clips![0], start: 2, len: 4 } }, { i: 8, clip: { ...s.automation_clips![0], start: 3, len: 1 } }];
  assert.equal(A.clipAt(over, xOf, 35)!.i, 8);
});

test("clip edits: trim keeps the points, stretch scales them", () => {
  const c = clipSong().automation_clips![0];
  assert.deepEqual(A.clipMoved(c, 7).start, 7);
  const t = A.clipTrimmed(c, false, 4);
  assert.deepEqual([t.start, t.len, t.offset, t.points[1][0]], [4, 1, 1, 2]);
  const back = A.clipTrimmed(t, false, 3);
  assert.deepEqual([back.start, back.len, back.offset], [3, 2, 0]);
  const out = A.clipTrimmed(c, false, 2);
  assert.deepEqual([out.start, out.len, out.offset, out.points[0][0]], [2, 3, 0, 1]);
  assert.deepEqual(A.clipTrimmed(c, true, 6).len, 3);
  const s = A.clipStretched(c, true, 7);
  assert.deepEqual([s.start, s.len, s.points[1][0]], [3, 4, 4]);
  const s2 = A.clipStretched(c, false, 1);
  assert.deepEqual([s2.start, s2.len, s2.points[1][0]], [1, 4, 4]);
});

test("the automate clip lines", () => {
  const s = clipSong();
  const v = tOf(s, "volume_db"), f = tOf(s, "cutoff", 1), [cv, cf] = s.automation_clips!;
  assert.equal(A.clipNewLine(v, 3, 5), "automate clip new bass volume 3 5");
  assert.equal(A.clipNewLine(f, 1, 2, [[1, 300], [2, 800, 0.5]]), "automate clip new bass cutoff 1 2 1:300 2:800~0.5 fx=1");
  assert.deepEqual(A.flatClipPoints(1, 2, -6), [[1, -6], [2, -6]]);
  assert.equal(A.clipMoveLine(v, cv, 0, 6, false), "automate clip move bass volume 3 to 6 clip=0");
  assert.equal(A.clipMoveLine(f, cf, 1, 6, true), "automate clip copy bass cutoff 5 to 6 clip=1 fx=1");
  assert.equal(A.clipEdgeLine(v, cv, 0, true, 6, false), "automate clip trim bass volume 3 to 6 clip=0");
  assert.equal(A.clipEdgeLine(f, cf, 1, false, 4, true), "automate clip stretch bass cutoff 5 from 4 clip=1 fx=1");
  assert.equal(A.clipDeleteLine(v, cv, 0), "automate clip delete bass volume 3 clip=0");
  const lead: A.Target = { track: "lead", param: "volume_db", fx: null, label: "Volume", kind: "volume", lo: -60, hi: 12, unit: "dB", editable: true };
  assert.equal(A.clipMoveLine(v, cv, 0, 6, true, lead), "automate clip copy bass volume 3 to 6 clip=0 track=lead");
  assert.equal(A.clipMoveLine(v, cv, 0, 3, false, tOf(s, "cutoff", 1)), "automate clip move bass volume 3 to 3 clip=0 param=cutoff to_fx=1");
});

test("clip point hit order: a point, a segment's middle, an edge, the line, the body", () => {
  const c: Song["automation_clips"] = [{ track: "bass", param: "volume_db", start: 3, len: 2, points: [[0, 0], [1, 100], [2, 0]] }];
  const clips = c.map((clip, i) => ({ i, clip }));
  const xOf = (b: number) => b * 100, xy = (p: A.Point | [number, number]): [number, number] => [p[0] * 100, 200 - p[1]];
  const hit = (x: number, y: number) => A.clipHit(clips, xOf, xy, x, y);
  // the point in the middle wins over everything around it
  assert.deepEqual(hit(400, 100), { i: 0, part: "body", point: 1, seg: -1, line: false });
  // a point on an edge wins over the edge, and reaches a little past the clip
  assert.deepEqual(hit(301, 199), { i: 0, part: "left", point: 0, seg: -1, line: false });
  assert.deepEqual(hit(296, 200), { i: 0, part: "left", point: 0, seg: -1, line: false });
  assert.deepEqual(hit(499, 200), { i: 0, part: "right", point: 2, seg: -1, line: false });
  // away from the point the edge is still the edge, at any height
  assert.deepEqual(hit(302, 120), { i: 0, part: "left", point: -1, seg: -1, line: false });
  // the segment's middle, then the line, then the body
  assert.deepEqual(hit(350, 150), { i: 0, part: "body", point: -1, seg: 0, line: false });
  assert.deepEqual(hit(330, 170), { i: 0, part: "body", point: -1, seg: -1, line: true });
  assert.deepEqual(hit(330, 120), { i: 0, part: "body", point: -1, seg: -1, line: false });
  assert.equal(hit(200, 200), null);
});

test("clip point hit: only the points that play, and the later clip on top", () => {
  const trimmed: A.LaneClip = { i: 0, clip: { track: "bass", param: "volume_db", start: 5, len: 1, offset: 1, points: [[0, 0], [1.5, 100], [2, 0]] } };
  const xOf = (b: number) => b * 100, xy = (p: A.Point | [number, number]): [number, number] => [p[0] * 100, 200 - p[1]];
  // the point at position 0 sits at bar 4, past the trimmed edge; the one at 1.5 at bar 5.5
  assert.equal(A.clipHit([trimmed], xOf, xy, 400, 200), null);
  assert.equal(A.clipHit([trimmed], xOf, xy, 550, 100)!.point, 1);
  const under: A.LaneClip = { i: 1, clip: { track: "bass", param: "volume_db", start: 3, len: 4, points: [[2.5, 100]] } };
  // both have a point there; the clip that starts later answers
  assert.equal(A.clipHit([under, trimmed], xOf, xy, 550, 100)!.i, 0);
});

test("clip points: the lane's edits in song bars, kept relative with offset and trim", () => {
  const c = clipSong().automation_clips![1]; // start 5, len 1, offset 1, points 0:300 2:800
  assert.deepEqual(A.clipBarPoints(c), [[4, 300], [6, 800]]);
  const add = A.addPoint(A.clipBarPoints(c), 5.5, 500);
  assert.equal(add.i, 1);
  assert.deepEqual(A.clipRelPoints(c, add.points), [[0, 300], [1.5, 500], [2, 800]]);
  // a move: the point past the trimmed edge stays where it was
  assert.deepEqual(A.clipRelPoints(c, A.movePoint(add.points, 1, 5.25, 600)), [[0, 300], [1.25, 600], [2, 800]]);
  assert.deepEqual(A.clipRelPoints(c, A.bendSegment(add.points, 1, 0.5)), [[0, 300], [1.5, 500, 0.5], [2, 800]]);
  assert.deepEqual(A.clipRelPoints(c, A.removePoint(add.points, 1)), [[0, 300], [2, 800]]);
  // a point can't leave the clip's bars
  assert.equal(A.clipClampBar(c, 9), 6);
  assert.equal(A.clipClampBar(c, 1), 5);
  // moving the clip leaves the numbers alone; trimming it moves where they land, not what they are
  const moved = A.clipMoved(c, 7);
  assert.deepEqual(A.clipRelPoints(moved, A.clipBarPoints(moved)), [[0, 300], [2, 800]]);
  assert.deepEqual(A.clipBarPoints(moved), [[6, 300], [8, 800]]);
  const cut = A.clipTrimmed(c, false, 5.5);
  assert.deepEqual(A.clipBarPoints(cut), A.clipBarPoints(c));
  assert.deepEqual(A.clipRelPoints(cut, A.addPoint(A.clipBarPoints(cut), 5.75, 700).points), [[0, 300], [1.75, 700], [2, 800]]);
});

test("the automate clip points line", () => {
  const s = clipSong();
  const v = tOf(s, "volume_db"), f = tOf(s, "cutoff", 1), [cv, cf] = s.automation_clips!;
  assert.equal(A.clipPointsLine(v, cv, 0, [[0, -6], [1, -9, "hold"], [2, -12, 0.5]]), "automate clip points bass volume 3 0:-6 1:-9~hold 2:-12~0.5 clip=0");
  assert.equal(A.clipPointsLine(f, cf, 1, [[0, 300], [1.5, 500]]), "automate clip points bass cutoff 5 0:300 1.5:500 clip=1 fx=1");
});

test("a point on the polarity lane is 0 or 1; the stereo lane stays continuous", () => {
  const t = A.targets(song(), "lead", EFFECTS);
  const pol = t.find((x) => x.param === "polarity")!, st = t.find((x) => x.param === "stereo_sep")!;
  for (const pos of [0, 0.1, 0.4, 0.49, 0.767, 0.9, 1]) assert.ok([0, 1].includes(A.fromPos(pol, pos)), `pos ${pos}`);
  assert.equal(A.fromPos(pol, 0.767), 1);
  assert.equal(A.fromPos(pol, 0.3), 0);
  assert.equal(A.automateLine(pol, [[1, A.fromPos(pol, 0.767)], [3, A.fromPos(pol, 0.2)]]).includes("0.767"), false);
  assert.equal(A.fromPos(st, 0.75), 50);
});
