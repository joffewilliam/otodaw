import { test } from "node:test";
import assert from "node:assert/strict";
import { fxControls, learnControls, mappingText, splitLearn } from "../src/recording/midi_model.ts";
import { instrumentLane, type Param } from "../src/rack/instrument_model.ts";

const effects = [
  { name: "filter", params: [{ name: "cutoff" }, { name: "resonance" }] },
  { name: "delay", params: [{ name: "mix" }] },
];
const lanes = [
  { fx: 3, plugin: "Reverb X", id: 11, name: "Size" },
  { fx: "instrument", plugin: "Synth Y", id: 7, name: "Cutoff" },
];
const chain = ["filter lp 2kHz", "delay 1/8", "plugin rv"];

test("learn offers volume, pan, instrument values, then effect and plugin values", () => {
  const fx = fxControls(chain, effects, lanes, true);
  assert.deepEqual(
    fx.map((f) => [f.fx, f.control]),
    [["1", "cutoff"], ["1", "resonance"], ["2", "mix"], ["3", "11"]],
  );
  const all = learnControls([{ name: "Level" }], fx).map((c) => c.value);
  assert.deepEqual(all, ["volume", "pan", "Level", "fx:1:cutoff", "fx:1:resonance", "fx:2:mix", "fx:3:11"]);
});

test("an instrument plugin's values are offered only when it is not built in", () => {
  const fx = fxControls([], effects, lanes, false);
  assert.deepEqual(fx.map((f) => [f.fx, f.control]), [["instrument", "7"]]);
});

test("an option value splits into the midi_learn arguments", () => {
  assert.deepEqual(splitLearn("volume"), { control: "volume", fx: null });
  assert.deepEqual(splitLearn("Filter 1 cutoff"), { control: "Filter 1 cutoff", fx: null });
  assert.deepEqual(splitLearn("fx:2:mix"), { control: "mix", fx: "2" });
  assert.deepEqual(splitLearn("fx:instrument:7"), { control: "7", fx: "instrument" });
  assert.deepEqual(splitLearn("fx:2:a:b"), { control: "a:b", fx: "2" });
});

test("mappings read for pan, effects and plugins", () => {
  const base = { port: "", channel: 0, controller: 10, track: "keys" };
  assert.equal(mappingText({ ...base, control: "pan" }), "CC 10: keys Pan");
  assert.equal(mappingText({ ...base, control: "mix", fx: "2" }), "CC 10: keys effect 2 mix");
  assert.equal(mappingText({ ...base, control: "7", fx: "instrument" }), "CC 10: keys instrument 7");
  // an effect value named volume is not the fader
  assert.equal(mappingText({ ...base, control: "volume", fx: "1" }), "CC 10: keys effect 1 volume");
});

test("an instrument slider records into the instrument's lane by id", () => {
  const p: Param = { id: 5, name: "Cutoff", unit: "Hz", min: 20, max: 20000, default: 1000, steps: 0, group: "Filter" };
  assert.deepEqual(instrumentLane("keys", p), { track: "keys", param: "5", fx: "instrument" });
});
