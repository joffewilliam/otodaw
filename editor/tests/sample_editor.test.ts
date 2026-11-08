// Tests for src/sample_editor_model.ts: the selection and zoom maths and the lines the sample
// editor sends. Run: npm test.
import { test } from "node:test";
import assert from "node:assert/strict";
import * as S from "../src/sample_editor_model.ts";

const SR = 48000;

test("a drag makes a selection in frames, either way, kept inside the sample", () => {
  assert.deepEqual(S.select(100.4, 500.6, 1000), { a: 100, b: 501 });
  assert.deepEqual(S.select(500, 100, 1000), { a: 100, b: 500 });
  assert.deepEqual(S.select(-50, 5000, 1000), { a: 0, b: 1000 });
  assert.equal(S.select(300, 300, 1000), null);
  assert.equal(S.select(1200, 1500, 1000), null);
});

test("an edge moves alone and may cross the other", () => {
  const s = { a: 100, b: 500 };
  assert.deepEqual(S.moveEdge(s, "a", 200, 1000), { a: 200, b: 500 });
  assert.deepEqual(S.moveEdge(s, "b", 50, 1000), { a: 50, b: 100 });
  assert.equal(S.moveEdge(s, "a", 500, 1000), null);
  assert.equal(S.edgeAt(s, { start: 0, len: 1000 }, 1000, 103), "a");
  assert.equal(S.edgeAt(s, { start: 0, len: 1000 }, 1000, 497), "b");
  assert.equal(S.edgeAt(s, { start: 0, len: 1000 }, 1000, 300), null);
});

test("pixels and frames map both ways", () => {
  const v = { start: 1000, len: 2000 };
  assert.equal(S.frameAt(v, 500, 250), 2000);
  assert.equal(S.xAt(v, 500, 2000), 250);
  assert.equal(S.xAt(v, 500, S.frameAt(v, 500, 123)), 123);
});

test("zoom keeps the frame under the pointer and stays inside the sample", () => {
  const v = S.whole(48000);
  const z = S.zoomAt(v, 48000, 800, 400, 2);
  assert.equal(z.len, 24000);
  assert.equal(z.start, 12000);
  assert.deepEqual(S.zoomAt(v, 48000, 800, 0, 4), { start: 0, len: 12000 });
  assert.equal(S.zoomAt({ start: 0, len: 100 }, 48000, 800, 400, 100).len, S.MIN_VIEW);
  assert.deepEqual(S.zoomAt(z, 48000, 800, 400, 0.01), S.whole(48000));
});

test("pan stays inside the sample", () => {
  const v = { start: 1000, len: 2000 };
  assert.equal(S.panBy(v, 48000, 500, 100).start, 1400);
  assert.equal(S.panBy(v, 48000, 500, -5000).start, 0);
  assert.equal(S.panBy(v, 48000, 500, 1e9).start, 46000);
});

test("zoom to a selection leaves a little room; no selection shows it all", () => {
  assert.deepEqual(S.viewOf(null, 48000), S.whole(48000));
  assert.deepEqual(S.viewOf({ a: 10000, b: 20000 }, 48000), { start: 9500, len: 11000 });
  assert.deepEqual(S.viewOf({ a: 0, b: 48000 }, 48000), S.whole(48000));
});

test("a selection survives a shorter sample only where it still fits", () => {
  assert.deepEqual(S.keepSel({ a: 100, b: 900 }, 500), { a: 100, b: 500 });
  assert.equal(S.keepSel({ a: 600, b: 900 }, 500), null);
  assert.equal(S.keepSel(null, 500), null);
});

test("times are written to the frame", () => {
  assert.equal(S.secText(0, SR), "0s");
  assert.equal(S.secText(24000, SR), "0.5s");
  assert.equal(S.secText(1, SR), "0.0000208s");
  assert.equal(S.shown(72000, SR), "1.500 s");
});

test("each operation makes one edit on the selection, or on the whole sample", () => {
  const sel = { a: 12000, b: 24000 };
  assert.equal(S.editOf("trim", sel, SR), "trim 0.25s 0.5s");
  assert.equal(S.editOf("silence", sel, SR), "silence 0.25s 0.5s");
  assert.equal(S.editOf("fadein", sel, SR), "part 0.25s 0.5s fade in");
  assert.equal(S.editOf("fadeout", sel, SR), "part 0.25s 0.5s fade out");
  assert.equal(S.editOf("reverse", sel, SR), "part 0.25s 0.5s reverse");
  assert.equal(S.editOf("normalize", sel, SR), "part 0.25s 0.5s normalize");
  assert.equal(S.editOf("gain", sel, SR, -6), "part 0.25s 0.5s gain -6");
  assert.equal(S.editOf("fadein", null, SR), "part 0 end fade in");
  assert.equal(S.editOf("reverse", null, SR), "reverse");
  assert.equal(S.editOf("normalize", null, SR), "normalize");
  assert.equal(S.editOf("gain", null, SR, 3.5), "gain 3.5");
  assert.equal(S.editOf("tune", sel, SR, "D#1"), "tune D#1");
});

test("trim and silence need a selection; bad values send nothing", () => {
  assert.equal(S.can("trim", null), false);
  assert.equal(S.can("silence", null), false);
  assert.equal(S.can("reverse", null), true);
  assert.equal(S.editOf("trim", null, SR), null);
  assert.equal(S.editOf("gain", null, SR, 0), null);
  assert.equal(S.editOf("gain", null, SR, 99), null);
  assert.equal(S.editOf("gain", null, SR, NaN), null);
  assert.equal(S.editOf("tune", null, SR, "H9"), null);
});

test("the sample line adds the edit to the song sample", () => {
  assert.equal(S.sampleLine("loop", "trim 0 1s"), "sample loop + trim 0 1s");
});

test("apply writes a new sample under a free name and points the clip at it", () => {
  const r = S.applyLines("loop", ["loop", "loop_applied"], (n) => `clip set a 1 sample=${n} clip=0`);
  assert.equal(r.sample, "loop_applied_2");
  assert.deepEqual(r.lines, ["apply loop loop_applied_2", "clip set a 1 sample=loop_applied_2 clip=0"]);
  assert.equal(S.applyLines("loop", [], (n) => n).sample, "loop_applied");
});

test("Tune offers C0 to B5", () => {
  assert.equal(S.NOTES[0], "C0");
  assert.equal(S.NOTES.at(-1), "B5");
  assert.equal(S.NOTES.length, 72);
});
