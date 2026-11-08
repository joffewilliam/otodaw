import test from "node:test";
import assert from "node:assert/strict";
import { VOLUME_SWEEP, fxLane, panLane, tolFor, volumeLane } from "../src/mixer/autorec_model.ts";

test("a control names its lane as automate does", () => {
  assert.deepEqual(volumeLane("pad"), { track: "pad", param: "volume", fx: null });
  assert.deepEqual(panLane("pad"), { track: "pad", param: "pan", fx: null });
  assert.deepEqual(fxLane("lead", "cutoff", 2), { track: "lead", param: "cutoff", fx: "2" });
  assert.deepEqual(fxLane("lead", 12, "instrument"), { track: "lead", param: "12", fx: "instrument" });
});

test("the thinning tolerance is half a percent of the range", () => {
  assert.equal(tolFor(-1, 1), 0.01);
  assert.ok(Math.abs(tolFor(VOLUME_SWEEP[0], VOLUME_SWEEP[1]) - 0.33) < 1e-12);
  assert.equal(tolFor(1, 0), 0.005);
});
