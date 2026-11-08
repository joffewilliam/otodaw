// Covers src/mixer/presets_model.ts: a hosted plugin's preset list.
import { test } from "node:test";
import assert from "node:assert/strict";
import { tokenize } from "./tokenize_ref.ts";
import { LONG, isLong, loadedName, loading, matches, noneLoaded, ordered, presetLine, step, type Presets } from "../src/mixer/presets_model.ts";

const p: Presets = { names: ["Bass/Deep", "Lead/Bright", "Pad/Warm", "Pad/Cold"], favourites: ["Pad/Warm", "Bass/Deep"], state: "" };

test("starred presets come first, in the plugin's order", () => {
  assert.deepEqual(ordered(p), ["Bass/Deep", "Pad/Warm", "Lead/Bright", "Pad/Cold"]);
  assert.deepEqual(ordered({ names: ["a", "b"], favourites: [], state: "" }), ["a", "b"]);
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

test("undo and redo show the preset of the state they return to", () => {
  const l = noneLoaded();
  assert.equal(loadedName(l, ""), null);
  loading(l, "", "Lead");
  assert.equal(loadedName(l, "a.state"), "Lead");
  loading(l, "a.state", "Pad");
  assert.equal(loadedName(l, "b.state"), "Pad");
  assert.equal(loadedName(l, "a.state"), "Lead");
  assert.equal(loadedName(l, ""), null);
  assert.equal(loadedName(l, "b.state"), "Pad");
});

test("a state no preset made has no name, and next counts from the last preset", () => {
  const l = noneLoaded();
  loading(l, "", "Lead");
  loadedName(l, "a.state");
  assert.equal(loadedName(l, "edited.state"), null);
  assert.equal(l.last, "Lead");
});

test("a load that left the state as it was names nothing", () => {
  const l = noneLoaded();
  loading(l, "a.state", "Broken");
  assert.equal(loadedName(l, "a.state"), null);
  assert.equal(loadedName(l, "later.state"), null);
});
