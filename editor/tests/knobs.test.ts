// Covers src/mixer/knobs_model.ts: the value knobs of inserts and plugin instruments.
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  choiceLine, patternLine, patternOk, dialAngle, dialLane, dialLearn, dragValue, effectDials, followKey, num, pluginDials, pluginGroups, setLine, spectrumPoints, valueText,
  type EffectKnobs, type PluginKnobs,
} from "../src/mixer/knobs_model.ts";

const eq: EffectKnobs = {
  kind: "effect",
  name: "eq",
  params: [
    { name: "mode", lo: null, hi: null, unit: "choice", value: "bell", default: "bell", choices: ["lowcut", "bell"], auto: false },
    { name: "freq", lo: 20, hi: 20000, unit: "Hz", value: 1200, default: 1000, choices: [], auto: true },
    { name: "q", lo: 0.1, hi: 10, unit: "", value: 0.7071, default: 0.7071, choices: [], auto: false },
  ],
};

const synth: PluginKnobs = {
  kind: "plugin",
  key: "s1",
  name: "Synth Y",
  open: false,
  params: [
    { id: 0, name: "Gain", min: 0, max: 1, unit: "%", steps: 0, group: "", value: 0.5, set: true },
    { id: 7, name: "Cutoff", min: 20, max: 20000, unit: "Hz", steps: 0, group: "Filter", value: 800, set: false },
    { id: 9, name: "Wave", min: 0, max: 3, unit: "", steps: 3, group: "Osc", value: 1, set: false },
  ],
};

test("an effect's number values are knobs, its choices are not", () => {
  const d = effectDials(eq);
  assert.deepEqual(d.map((x) => [x.key, x.lo, x.hi, x.value, x.home]), [["freq", 20, 20000, 1200, 1000], ["q", 0.1, 10, 0.7071, 0.7071]]);
});

test("a plugin's values are knobs by id, one group at a time", () => {
  assert.deepEqual(pluginGroups(synth), ["", "Filter", "Osc"]);
  assert.deepEqual(pluginDials(synth).map((d) => d.key), ["0", "7", "9"]);
  const f = pluginDials(synth, "Filter");
  assert.deepEqual(f.map((d) => [d.key, d.label, d.set]), [["7", "Cutoff", false]]);
});

test("a drag goes the whole range in 160 px, fine is 5 times slower, stepped values take steps", () => {
  const [gain, , wave] = pluginDials(synth);
  assert.equal(dragValue(gain, 0.5, -80, false), 1);
  assert.equal(dragValue(gain, 0.5, 400, false), 0);
  assert.equal(dragValue(gain, 0.5, -80, true), 0.6);
  assert.equal(dragValue(wave, 1, -30, false), 2);
  assert.equal(dialAngle(gain, 0), -135);
  assert.equal(dialAngle(gain, 1), 135);
  assert.equal(dialAngle(gain, 0.5), 0);
});

test("a whole-number effect value (phaser stages, look-ahead) snaps to whole numbers on a drag", () => {
  const phaser: EffectKnobs = {
    kind: "effect",
    name: "phaser",
    params: [
      { name: "center", lo: 100, hi: 8000, unit: "Hz", value: 1000, default: 1000, choices: [], auto: true, whole: false },
      { name: "stages", lo: 2, hi: 12, unit: "", value: 4, default: 4, choices: [], auto: false, whole: true },
    ],
  };
  const [center, stages] = effectDials(phaser);
  assert.equal(center.steps, 0);
  assert.equal(stages.steps, 10);
  // every drag distance, coarse and fine, lands on a whole number inside 2..12
  for (let dy = -200; dy <= 200; dy += 1) {
    for (const fine of [false, true]) {
      const v = dragValue(stages, 4, dy, fine);
      assert.ok(Number.isInteger(v) && v >= 2 && v <= 12, `dy ${dy} fine ${fine}: ${v}`);
      assert.doesNotMatch(setLine("pad", 3, stages, v), /\./);
    }
  }
  assert.equal(dragValue(stages, 4, -40, false), 7);
  // a look-ahead of 0..10 ms takes whole milliseconds
  const comp: EffectKnobs = {
    kind: "effect",
    name: "comp",
    params: [{ name: "lookahead", lo: 0, hi: 10, unit: "ms", value: 1, default: 1, choices: [], auto: false, whole: true }],
  };
  const [la] = effectDials(comp);
  assert.equal(dragValue(la, 1, -7, false), 1);
  assert.equal(dragValue(la, 1, -9, false), 2);
  assert.equal(setLine("pad", 1, la, dragValue(la, 1, -100, true)), "fx pad set 1 lookahead=2");
});

test("a knob change is one fx set line; a double-click on a plugin value takes it out of the song", () => {
  const [freq] = effectDials(eq);
  assert.equal(setLine("bass a", 2, freq, 1234.5678912), 'fx "bass a" set 2 freq=1234.567891');
  const [gain, cutoff] = pluginDials(synth);
  assert.equal(setLine("keys", "instrument", gain, 0.25), "fx keys set instrument 0=0.25");
  assert.equal(setLine("keys", 3, cutoff, null), "fx keys set 3 7=default");
  assert.equal(choiceLine("keys", 1, "mode", "lowcut"), "fx keys set 1 mode=lowcut");
  assert.equal(num(-0.0000001), "0");
  assert.equal(num(2), "2");
});

test("knobs record into their lane: automatable effect values and every plugin value", () => {
  const [freq, q] = effectDials(eq);
  assert.deepEqual(dialLane("keys", 1, eq, freq), { track: "keys", param: "freq", fx: "1" });
  assert.equal(dialLane("keys", 1, eq, q), null);
  const [gain] = pluginDials(synth);
  assert.deepEqual(dialLane("keys", "instrument", synth, gain), { track: "keys", param: "0", fx: "instrument" });
  assert.deepEqual(dialLearn(3, gain), { control: "0", fx: "3" });
});

test("values read as the knob shows them", () => {
  const [freq, q] = effectDials(eq);
  assert.equal(valueText(freq, 1200), "1.20 kHz");
  assert.equal(valueText(freq, 440), "440 Hz");
  assert.equal(valueText(q, 0.7071), "0.71");
  assert.equal(valueText({ ...q, unit: "frac" }, 0.35), "35%");
  assert.equal(valueText({ ...q, unit: "dB" }, -12), "-12.0 dB");
});

test("the open knobs follow the track's chain and the plugins, not other tracks", () => {
  const song = (state: string, other: string[]) => ({ tracks: [{ name: "a", fx: ["plugin:p1"] }, { name: "b", fx: other }], plugins: { p1: { state } } });
  assert.equal(followKey(song("x", []), "a"), followKey(song("x", ["eq"]), "a"));
  assert.notEqual(followKey(song("x", []), "a"), followKey(song("y", []), "a"));
  assert.equal(followKey(null, "a"), followKey({ tracks: [] }, "a"));
});

test("the analyser's bands are points from the floor up to 0 dB across the width", () => {
  const p = spectrumPoints([-90, -45, 0, 12, Number.NaN], -90, 100, 50);
  assert.deepEqual(p.map((q) => q[1]), [50, 25, 0, 0, 50]);
  assert.deepEqual(p.map((q) => q[0]), [10, 30, 50, 70, 90]);
  assert.deepEqual(spectrumPoints([], -90, 100, 50), []);
});

test("a step pattern is not a knob: it is a line of x and -, set by its own command", () => {
  const gate: EffectKnobs = {
    kind: "effect",
    name: "stepgate",
    params: [
      { name: "pattern", lo: null, hi: null, unit: "pattern", value: "x-x-", default: "x-x-x-x-", choices: [], auto: false },
      { name: "level", lo: -80, hi: 0, unit: "dB", value: -80, default: -80, choices: [], auto: true },
    ],
  };
  assert.deepEqual(effectDials(gate).map((d) => d.key), ["level"]);
  assert.equal(patternLine("lead", 2, "pattern", "x--x"), "fx lead set 2 pattern=x--x");
  for (const ok of ["x", "-", "x-x-", "x".repeat(32)]) assert.ok(patternOk(ok), ok);
  for (const bad of ["", "xo", "x -", "X", "x".repeat(33)]) assert.ok(!patternOk(bad), bad);
});
