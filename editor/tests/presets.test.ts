// Covers src/mixer/presets_model.ts: a hosted plugin's preset list.
import { test } from "node:test";
import assert from "node:assert/strict";
import { tokenize } from "./tokenize_ref.ts";
import { LONG, isLong, matches, ordered, presetLine, step, type Presets } from "../src/mixer/presets_model.ts";

const p: Presets = { names: ["Bass/Deep", "Lead/Bright", "Pad/Warm", "Pad/Cold"], favourites: ["Pad/Warm", "Bass/Deep"] };

test("starred presets come first, in the plugin's order", () => {
  assert.deepEqual(ordered(p), ["Bass/Deep", "Pad/Warm", "Lead/Bright", "Pad/Cold"]);
  assert.deepEqual(ordered({ names: ["a", "b"], favourites: [] }), ["a", "b"]);
});

test("a search needs every word, whatever the case", () => {
  assert.deepEqual(matches(p, "pad"), ["Pad/Warm", "Pad/Cold"]);
  assert.deepEqual(matches(p, "COLD pad"), ["Pad/Cold"]);
  assert.deepEqual(matches(p, "  "), ordered(p));
  assert.deepEqual(matches(p, "nothing"), []);
});

test("previous and next wrap round the list", () => {
  const l = ["a", "b", "c"];
  assert.equal(step(l, "a", 1), "b");
  assert.equal(step(l, "c", 1), "a");
  assert.equal(step(l, "a", -1), "c");
  assert.equal(step(l, "b", -1), "a");
  // nothing loaded yet, or one that a search left out
  assert.equal(step(l, null, 1), "a");
  assert.equal(step(l, null, -1), "c");
  assert.equal(step(l, "z", 1), "a");
  assert.equal(step([], null, 1), null);
});

test("a short list has no search or buttons", () => {
  assert.equal(isLong(p), false);
  assert.equal(isLong({ names: Array.from({ length: LONG }, (_, i) => String(i)), favourites: [] }), true);
});

test("loading a preset is one fx line, whatever the name holds", () => {
  assert.equal(presetLine("lead", "instrument", "Pad/Warm"), "fx lead set instrument preset=Pad/Warm");
  assert.equal(presetLine("lead", 2, "Pad Warm"), 'fx lead set 2 "preset=Pad Warm"');
  for (const name of ["Pad/Warm", "Pad Warm", "A=B", "It's 'on'", "Café 2"]) {
    const t = tokenize(presetLine("my lead", 1, name));
    assert.deepEqual(t, ["fx", "my lead", "set", "1", `preset=${name}`]);
  }
});
