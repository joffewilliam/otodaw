// Tests for src/rack/slices_model.ts: the slice editor's lines, hits, drag limits and the `slice`
// command lines it sends (docs/editor.md, "Slice editor").
// Run: npm test (node --experimental-strip-types --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  DOUBLE_CLICK_MS, DOUBLE_CLICK_PX, GRAB_PX, addLine, autoLine, canAdd, clampMove, frameToX, isRepeatPress, lineAt, moveLine, removeLine, secText, sliceAt, startsOf, xToFrame,
} from "../src/rack/slices_model.ts";

const SR = 48000;
// a 1 s sample in four slices, drawn 400 px wide: lines at 100, 200 and 300 px
const frames = SR;
const W = 400;
const s = [0, 12000, 24000, 36000];

test("starts come from the peak cache's slices, 0 first", () => {
  assert.deepEqual(startsOf([[0, 12000], [12000, 48000]]), [0, 12000]);
  assert.deepEqual(startsOf([[480, 12000]]), [0, 480]);
  assert.deepEqual(startsOf([]), [0]);
});

test("frames and pixels", () => {
  assert.equal(frameToX(12000, frames, W), 100);
  assert.equal(xToFrame(100, frames, W), 12000);
  assert.equal(xToFrame(-5, frames, W), 0);
  assert.equal(xToFrame(500, frames, W), frames);
  assert.equal(frameToX(5, 0, W), 0);
});

test("a click grabs the nearest line within a few pixels, never slice 0's", () => {
  assert.equal(lineAt(s, frames, W, 100), 1);
  assert.equal(lineAt(s, frames, W, 100 + GRAB_PX), 1);
  assert.equal(lineAt(s, frames, W, 100 + GRAB_PX + 1), -1);
  assert.equal(lineAt(s, frames, W, 298), 3);
  assert.equal(lineAt(s, frames, W, 0), -1);
  // two lines close together: the nearer one
  assert.equal(lineAt([0, 12000, 12600], frames, W, 105), 2);
});

test("the slice under a click", () => {
  assert.equal(sliceAt(s, frames, W, 10), 0);
  assert.equal(sliceAt(s, frames, W, 100), 1);
  assert.equal(sliceAt(s, frames, W, 250), 2);
  assert.equal(sliceAt(s, frames, W, 399), 3);
  assert.equal(sliceAt([0], frames, W, 200), 0);
});

test("a dragged line stays between its neighbours", () => {
  const gap = 48;
  assert.equal(clampMove(s, 2, 20000, frames, gap), 20000);
  assert.equal(clampMove(s, 2, 5000, frames, gap), 12048);
  assert.equal(clampMove(s, 2, 40000, frames, gap), 35952);
  assert.equal(clampMove(s, 3, 50000, frames, gap), 47952);
});

test("a new line goes inside the sample and away from the others", () => {
  assert.ok(canAdd(s, 6000, frames, 48));
  assert.ok(!canAdd(s, 12010, frames, 48));
  assert.ok(!canAdd(s, 0, frames, 48));
  assert.ok(!canAdd(s, frames, frames, 48));
});

test("times in commands: seconds, up to 6 decimals, as the model stores them", () => {
  assert.equal(secText(12000, SR), "0.25");
  assert.equal(secText(48000, SR), "1");
  assert.equal(secText(4800000, SR), "100");
  assert.equal(secText(7777, SR), "0.162021");
  assert.equal(secText(0, SR), "0");
  // every frame comes back as itself
  for (const f of [1, 47, 7777, 48001, 1234567]) assert.equal(Math.round(Number(secText(f, SR)) * SR), f);
});

test("command lines", () => {
  assert.equal(addLine("loop", 6000, SR), "slice loop add 0.125s");
  assert.equal(moveLine("loop", 2, 20000, SR), "slice loop move 2 0.416667s");
  assert.equal(removeLine("loop", 3), "slice loop remove 3");
  assert.equal(autoLine("loop", "onsets"), "slice loop onsets");
  assert.equal(autoLine("loop", 16), "slice loop equal 16");
  assert.equal(addLine("my loop", 6000, SR), 'slice "my loop" add 0.125s');
});

test("the second press of a double-click is not a new preview", () => {
  assert.equal(isRepeatPress(null, 1000, 50), false);
  assert.equal(isRepeatPress({ t: 1000, x: 50 }, 1200, 51), true);
  assert.equal(isRepeatPress({ t: 1000, x: 50 }, 1000 + DOUBLE_CLICK_MS, 50), true);
  // too late, too far away, or out of order: a new click
  assert.equal(isRepeatPress({ t: 1000, x: 50 }, 1000 + DOUBLE_CLICK_MS + 1, 50), false);
  assert.equal(isRepeatPress({ t: 1000, x: 50 }, 1100, 50 + DOUBLE_CLICK_PX + 1), false);
  assert.equal(isRepeatPress({ t: 1000, x: 50 }, 900, 50), false);
});
