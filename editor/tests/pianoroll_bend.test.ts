// Tests for the piano roll's bend lane in src/pianoroll/model.ts: reading the clip's bend, the
// curve between points (as the Rust model's bend_at), heights and places on screen, hit testing,
// point edits and the one `roll ... bend` line each gesture sends.
// Run: npm test (node --experimental-strip-types --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  LANES, TPB, bendAdd, bendAt, bendBeatAt, bendCurve, bendFrac, bendHit, bendLine, bendMove, bendRemove, bendSame, bendToggleHold,
  bendValue, bendValueAt, bendX, bendY, gestureLine, readBend, type BendLane, type BendPoint, type View,
} from "../src/pianoroll/model.ts";

const AT = { track: "lead", where: "9" };
const pt = (beat: number, semis: number, shape: BendPoint["shape"] = "line"): BendPoint => ({ beat, semis, shape });

test("the lane switch has a pitch bend lane", () => {
  assert.deepEqual(LANES.map((l) => l.id), ["vel", "pan", "fine", "bend"]);
  assert.equal(LANES[3].label, "Pitch bend");
});

test("the song file's points read as bend points", () => {
  assert.deepEqual(readBend(undefined), []);
  assert.deepEqual(readBend([[0, 0], [1.5, 2, -0.5], [4, -1.25, "hold"], [6, 0, 0]]), [
    pt(0, 0), pt(1.5, 2, -0.5), pt(4, -1.25, "hold"), pt(6, 0),
  ]);
});

test("the curve between points is the Rust model's", () => {
  const b = [pt(0, 0), pt(1.5, 2, -0.5), pt(4, -1.25, "hold"), pt(6, 0)];
  assert.equal(bendAt(b, 0.75), 1);
  const x = 1.25 / 2.5;
  assert.ok(Math.abs(bendAt(b, 2.75) - (2 - 3.25 * Math.pow(x, Math.pow(8, -0.5)))) < 1e-12);
  assert.equal(bendAt(b, 5), -1.25, "a hold keeps its value");
  assert.equal(bendAt(b, 6), 0);
  assert.equal(bendAt(b, 9), 0, "held after the last point");
  assert.equal(bendAt(b.slice(1), 0), 2, "held before the first point");
  assert.equal(bendAt([], 1), 0);
  assert.equal(bendCurve(0.5, 0), 0.5);
  assert.equal(bendCurve(0.5, 1), Math.pow(0.5, 8));
});

test("values sit 0 in the middle and stay inside the range", () => {
  assert.equal(bendFrac(0, 2), 0.5);
  assert.equal(bendFrac(2, 2), 1);
  assert.equal(bendFrac(-12, 12), 0);
  assert.equal(bendValue(0.5, 2), 0);
  assert.equal(bendValue(0.75, 2), 1);
  assert.equal(bendValue(1.5, 2), 2);
  assert.equal(bendValue(-1, 12), -12);
  assert.equal(bendValue(0.6234, 2), 0.49, "to 0.01");
  assert.equal(bendValue(0.6234, 2, true), 0, "whole semitones");
  assert.equal(bendValue(0.49999, 2), 0);
  assert.ok(!Object.is(bendValue(0.49999, 2), -0), "no -0 in a command");
});

const V: View = { left: 56, x0: 0, ppt: 2, top: 72, rowH: 11, gridTop: 18 };
const L: BendLane = { top: 200, h: 58, range: 2 };

test("screen places: beats across, semitones up", () => {
  assert.equal(bendX(V, 1), 56 + TPB * 2);
  assert.equal(bendBeatAt(V, 56 + TPB * 2 * 1.5), 1.5);
  assert.equal(bendY(L, 2), 203);
  assert.equal(bendY(L, -2), 255);
  assert.equal(bendY(L, 0), 229);
  assert.equal(bendValueAt(L, 203), 2);
  assert.equal(bendValueAt(L, 229), 0);
  assert.equal(bendValueAt(L, 300), -2);
  assert.equal(bendValueAt(L, 216), 1);
});

test("a point is hit within 5 px, the nearest one", () => {
  const b = [pt(0, 0), pt(1, 2), pt(1.05, 2)];
  assert.equal(bendHit(b, V, L, 56, 229), 0);
  assert.equal(bendHit(b, V, L, 60, 232), 0);
  assert.equal(bendHit(b, V, L, 62, 229), -1);
  assert.equal(bendHit(b, V, L, bendX(V, 1.05) - 1, 203), 2);
  assert.equal(bendHit([], V, L, 56, 229), -1);
});

test("points go in beat order; one at the same beat is replaced", () => {
  const b = [pt(0, 0), pt(2, 1)];
  assert.deepEqual(bendAdd(b, pt(1, -1)), { points: [pt(0, 0), pt(1, -1), pt(2, 1)], i: 1 });
  assert.deepEqual(bendAdd(b, pt(2, 2, "hold")), { points: [pt(0, 0), pt(2, 2, "hold")], i: 1 });
  assert.deepEqual(bendAdd([], pt(3, 1)), { points: [pt(3, 1)], i: 0 });
  assert.deepEqual(b, [pt(0, 0), pt(2, 1)], "the points given are left as they were");
});

test("a moved point keeps its shape and takes its new place in order", () => {
  const b = [pt(0, 0), pt(1, 1, "hold"), pt(2, 0)];
  assert.deepEqual(bendMove(b, 1, 3, -1), { points: [pt(0, 0), pt(2, 0), pt(3, -1, "hold")], i: 2 });
  assert.deepEqual(bendMove(b, 1, 1.5, 0.5).points, [pt(0, 0), pt(1.5, 0.5, "hold"), pt(2, 0)]);
  // moved onto another point, it takes that point's place
  assert.deepEqual(bendMove(b, 1, 2, 1).points, [pt(0, 0), pt(2, 1, "hold")]);
});

test("remove and the hold switch", () => {
  const b = [pt(0, 0), pt(1, 1, -0.5), pt(2, 0, "hold")];
  assert.deepEqual(bendRemove(b, 1), [pt(0, 0), pt(2, 0, "hold")]);
  assert.deepEqual(bendToggleHold(b, 0)[0], pt(0, 0, "hold"));
  assert.deepEqual(bendToggleHold(b, 1)[1], pt(1, 1, "hold"), "a curve becomes a hold");
  assert.deepEqual(bendToggleHold(b, 2)[2], pt(2, 0), "a hold becomes a line");
  assert.ok(bendSame(b, b.map((p) => ({ ...p }))));
  assert.ok(!bendSame(b, bendRemove(b, 0)));
  assert.ok(!bendSame(b, bendToggleHold(b, 0)));
});

test("each gesture is one roll bend line: the whole curve, or clear", () => {
  assert.equal(bendLine(AT, [pt(0, 0), pt(1.5, 2, "hold"), pt(3.333333333, -1.23456, -0.5), pt(4, 0)]),
    "roll lead 9 bend points 0,0 1.5,2,hold 3.333333,-1.2346,-0.5 4,0");
  assert.equal(bendLine(AT, []), "roll lead 9 bend clear");
  assert.equal(bendLine({ track: "lead", where: "9:2", index: 4 }, [pt(0.25, -2)]), "roll lead 9:2 clip=4 bend points 0.25,-2");
  assert.equal(gestureLine(AT, { kind: "bend", points: [pt(0, 1)] }), "roll lead 9 bend points 0,1");
});
