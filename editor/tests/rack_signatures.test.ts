// The channel rack's step grid under time signatures (rack_model.ts): steps per bar, beat lines,
// hit timing across a signature change, and the command lines that place a pattern.
import test from "node:test";
import assert from "node:assert/strict";
import {
  fmtBars, fromJson, hitsOf, isOdd, layout, lineKind, newPattern, placeLines, setRowSteps, stepCount, stepsIn, type Pattern,
} from "../src/rack/rack_model.ts";

const pat = (over: Partial<Pattern> = {}): Pattern => ({ name: "p", bars: 1, step: "1/16", swing: 50, placed: [], rows: [], ...over });

test("steps per bar follow the signature", () => {
  assert.deepEqual(layout(pat()), [16]);
  assert.deepEqual(layout(pat({ sig: ["3/4"] })), [12]);
  assert.deepEqual(layout(pat({ sig: ["6/8"] })), [12]);
  assert.deepEqual(layout(pat({ sig: ["7/8"] })), [14]);
  assert.deepEqual(layout(pat({ step: "1/8", sig: ["7/8"] })), [7]);
  assert.deepEqual(layout(pat({ bars: 3, sig: ["3/4", "4/4"] })), [12, 16, 16]);
  assert.equal(stepCount(pat({ bars: 2, sig: ["3/4", "7/8"] })), 26);
  // a grid that does not fit the bar has no steps there
  assert.equal(stepsIn("1/4", 3.5), 0);
  assert.equal(stepsIn("1/8T", 3.5), 0);
  assert.equal(stepsIn("1/8T", 3), 9);
});

test("beat lines sit on the beats of a short or odd bar", () => {
  const p = pat({ bars: 2, sig: ["7/8", "3/4"] });
  const kinds = Array.from({ length: stepCount(p) }, (_, i) => lineKind(p, i));
  // 7/8 at 1/16: bar line, then a beat line every 4 steps (beats 2, 3, 4); the half beat has none
  assert.deepEqual(kinds.slice(0, 14), ["bar", "step", "step", "step", "beat", "step", "step", "step", "beat", "step", "step", "step", "beat", "step"]);
  assert.equal(kinds[14], "bar");
  assert.deepEqual(kinds.slice(14, 26).filter((k) => k === "beat").length, 2);
  assert.equal(lineKind(pat(), 8), "beat");
  assert.equal(lineKind(pat(), 16 - 1), "step");
});

test("hits sit on the right beats in 3/4 and 7/8", () => {
  const w = pat({ sig: ["3/4"], rows: [{ track: "k", sample: "k", steps: "x - - - x - - - x - - -" }] });
  const vel = [127, 0, 0, 0, 127, 0, 0, 0, 127, 0, 0, 0];
  assert.deepEqual(hitsOf(w, vel).map((h) => [h.start, h.len]), [[0, 1], [1, 1], [2, 1]]);
  const s = pat({ sig: ["7/8"] });
  const v = new Array(14).fill(0);
  v[0] = 127;
  v[13] = 127;
  assert.deepEqual(hitsOf(s, v).map((h) => [h.start, h.len]), [[0, 3.25], [3.25, 0.25]]);
});

test("a pattern across a signature change has the bar lengths of each bar", () => {
  const p = pat({ bars: 2, sig: ["3/4", "4/4"] });
  const v = new Array(28).fill(0);
  v[0] = 127;
  v[12] = 127;
  v[27] = 127;
  const h = hitsOf(p, v);
  assert.deepEqual(h.map((x) => [x.start, x.len]), [[0, 3], [3, 3.75], [6.75, 0.25]]);
  assert.equal(fmtBars(v, layout(p)).split(" | ").map((b) => b.split(" ").length).join(","), "12,16");
  // one line per gesture, laid out by bar
  const line = setRowSteps({ ...p, rows: [{ track: "k", sample: "k", steps: "" }] }, "k", v);
  assert.match(line, /^pattern row p k "x - - - - - - - - - - - \| x - - - - - - - - - - - - - - x"$/);
});

test("swing pairs the steps of each bar", () => {
  // 7/8 at 1/8 has seven steps: the first step of the next bar is a first step again
  const p = pat({ bars: 2, step: "1/8", swing: 66.7, sig: ["7/8", "7/8"] });
  const v = new Array(14).fill(0);
  v[7] = 127;
  v[8] = 127;
  const h = hitsOf(p, v);
  assert.equal(isOdd(p, h[0].step), false);
  assert.equal(isOdd(p, h[1].step), true);
  assert.ok(Math.abs(h[0].start - 3.5) < 1e-9);
});

test("the song JSON carries the signatures", () => {
  const song = fromJson({ song: { name: "s", bpm: 120, bars: 4 }, patterns: [{ name: "a", bars: 2, sig: ["3/4", "3/4"], rows: [] }, { name: "b" }] })!;
  assert.deepEqual(song.patterns[0].sig, ["3/4", "3/4"]);
  assert.deepEqual(song.patterns[1].sig, []);
  assert.deepEqual(layout(song.patterns[0]), [12, 12]);
});

test("placing a pattern takes the song's signatures when it is not placed yet", () => {
  const song = { bpm: 120, tempo: [], signature: [{ bar: 3, num: 3, den: 4 }, { bar: 5, num: 4, den: 4 }] };
  assert.deepEqual(placeLines(pat(), song, 3, 1), ["pattern set p sig=3/4", "pattern place p 3"]);
  assert.deepEqual(placeLines(pat({ bars: 3 }), song, 3, 2), ["pattern set p sig=3/4,3/4,4/4", "pattern place p 3 times=2"]);
  // 4/4 stays as it was
  assert.deepEqual(placeLines(pat(), song, 1, 1), ["pattern place p 1"]);
  assert.deepEqual(placeLines(pat({ sig: ["3/4"] }), song, 3, 1), ["pattern place p 3"]);
  // a placed pattern keeps its signatures; the model names the difference
  assert.deepEqual(placeLines(pat({ placed: [1] }), song, 3, 1), ["pattern place p 3"]);
});

test("a new pattern starts in the song's signature at the playhead", () => {
  assert.deepEqual(newPattern("c"), ["pattern new c"]);
  assert.deepEqual(newPattern("c", undefined, "3/4"), ["pattern new c sig=3/4"]);
  const like = pat({ step: "1/8", rows: [{ track: "k", sample: "k", steps: "" }] });
  assert.deepEqual(newPattern("c", like, "3/4"), ["pattern new c step=1/8 sig=3/4", "pattern row c k sample=k"]);
  // a grid that does not fit the bar is dropped for the default one
  assert.deepEqual(newPattern("c", pat({ step: "1/4" }), "7/8"), ["pattern new c sig=7/8"]);
  assert.deepEqual(newPattern("c", like), ["pattern new c step=1/8", "pattern row c k sample=k"]);
});
