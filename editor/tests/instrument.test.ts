// Tests for src/rack/instrument_model.ts: what a track plays, the command lines the instrument
// panel sends (docs/daw_commands.md, "Built-in instruments"), and how values show and move.
// Run: npm test (node --experimental-strip-types --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  chooseLine, current, fromPos, groups, num, padLine, panelKey, presetLine, sampleLine, sampleNames, show, snap, toPos, valueLine, valueOf,
  word, type Info, type InstSong, type Param,
} from "../src/rack/instrument_model.ts";

const song: InstSong = {
  tracks: [{ name: "keys", instrument: "a1" }, { name: "beat", instrument: "b2" }, { name: "lead", instrument: "c3" }, { name: "kick" }],
  plugins: {
    a1: { name: "Synth", id: "builtin:synth", format: "builtin", preset: "Pad", params: [{ id: 3, name: "Osc 1 position", value: 0.5 }] },
    b2: { name: "Drum sampler", id: "builtin:drums", format: "builtin", samples: ["kick", "", "hat"] },
    c3: { name: "Surge XT", id: "vst3:ABC", format: "vst3" },
  },
  samples: { kick: {}, hat: {} },
};

const p = (o: Partial<Param>): Param => ({ id: 0, name: "Cutoff", unit: "Hz", min: 20, max: 20000, default: 20000, steps: 0, group: "Main", ...o });

test("what a track plays", () => {
  const k = current(song, "keys");
  assert.equal(k.kind, "synth");
  if (k.kind === "synth") {
    assert.equal(k.preset, "Pad");
    assert.equal(k.set.get(3), 0.5);
  }
  const b = current(song, "beat");
  assert.ok(b.kind === "drums" && b.samples[2] === "hat");
  assert.deepEqual(current(song, "lead"), { kind: "plugin", name: "Surge XT", state: "" });
  assert.deepEqual(current(song, "kick"), { kind: "samples" });
  assert.deepEqual(current(null, "kick"), { kind: "samples" });
  assert.deepEqual(sampleNames(song), ["kick", "hat"]);
});

test("command lines", () => {
  assert.equal(chooseLine("keys", "synth"), "track set keys instrument=synth");
  assert.equal(chooseLine("keys", "samples"), "track set keys instrument=none");
  assert.equal(presetLine("keys", "Choir lead"), 'fx keys set instrument preset="Choir lead"');
  assert.equal(presetLine("keys", ""), "fx keys set instrument preset=none");
  assert.equal(sampleLine("chop", "loop.3"), "fx chop set instrument sample=loop.3");
  assert.equal(padLine("beat", 3, "hat"), "fx beat set instrument pad4=hat");
  assert.equal(padLine("beat", 0, ""), "fx beat set instrument pad1=none");
  assert.equal(valueLine("keys", p({ name: "Filter 1 cutoff" }), 812.3456789), 'fx keys set instrument "Filter 1 cutoff"=812.346');
  assert.equal(valueLine("keys", p({ name: "Glide" }), null), "fx keys set instrument Glide=default");
  assert.equal(word("my track"), '"my track"');
  assert.equal(num(0.1 + 0.2), "0.3");
});

test("values: set, else the preset's, else the default", () => {
  const info: Info = { params: [p({ id: 3, name: "Osc 1 position", unit: "", min: 0, max: 1, default: 0 }), p({ id: 4 })], presets: [], values: [0, 0, 0, 0.2, 900] };
  const k = current(song, "keys");
  assert.equal(valueOf(k, info, info.params[0]), 0.5);
  assert.equal(valueOf(k, info, info.params[1]), 900);
  assert.equal(valueOf({ kind: "samples" }, info, info.params[1]), 20000);
});

test("sliders: log for wide ranges, whole steps for stepped values", () => {
  const cut = p({});
  assert.equal(toPos(cut, 20), 0);
  assert.ok(Math.abs(toPos(cut, 632.4555) - 0.5) < 1e-6);
  assert.ok(Math.abs(fromPos(cut, 0.5) - 632.4555) < 1e-3);
  const lin = p({ min: -1, max: 1, unit: "" });
  assert.equal(fromPos(lin, 0.75), 0.5);
  const st = p({ min: 0, max: 2, steps: 2, unit: "off, forward, ping-pong" });
  assert.equal(fromPos(st, 0.4), 1);
  assert.equal(snap(st, 1.7), 2);
  assert.equal(snap(cut, 1e9), 20000);
});

test("how values show", () => {
  assert.equal(show(p({ min: 0, max: 2, steps: 2, unit: "off, forward, ping-pong" }), 1), "forward");
  assert.equal(show(p({ min: 0, max: 1, steps: 1, unit: "" }), 1), "On");
  assert.equal(show(p({}), 812.34), "812 Hz");
  assert.equal(show(p({ unit: "st" }), -2.345), "-2.35 st");
  assert.equal(show(p({ unit: "" }), 12.34), "12.3");
});

test("groups keep the instrument's order", () => {
  const info: Info = { params: [p({ group: "Osc 1" }), p({ group: "Osc 2" }), p({ group: "Osc 1" }), p({ group: "Main" })], presets: [], values: [] };
  assert.deepEqual(groups(info), ["Osc 1", "Osc 2", "Main"]);
});

test("the panel's key follows the track's instrument, sample, values and the sample names", () => {
  const sampler = (sample: string): InstSong => ({
    tracks: [{ name: "bass", instrument: "s1" }],
    plugins: { s1: { name: "Sampler", id: "builtin:sampler", format: "builtin", samples: [sample] } },
    samples: { riddim_bass: {}, growl_fm: {} },
  });
  // another sample in the sampler changes the key, so the open panel builds itself again
  assert.notEqual(panelKey(sampler("riddim_bass"), "bass"), panelKey(sampler("growl_fm"), "bass"));
  assert.equal(panelKey(sampler("growl_fm"), "bass"), panelKey(sampler("growl_fm"), "bass"));
  // a new sample in the song fills the lists
  const more = sampler("growl_fm");
  more.samples = { riddim_bass: {}, growl_fm: {}, extra: {} };
  assert.notEqual(panelKey(more, "bass"), panelKey(sampler("growl_fm"), "bass"));
  // a set value changes it
  const val = sampler("growl_fm");
  val.plugins!.s1.params = [{ id: 1, value: 0.2 }];
  assert.notEqual(panelKey(val, "bass"), panelKey(sampler("growl_fm"), "bass"));
  // the sampler sample's slice settings change it
  const sliced = sampler("growl_fm");
  sliced.samples = { riddim_bass: {}, growl_fm: { slices: [{ slice: 4, pitch: 7 }] } };
  assert.notEqual(panelKey(sliced, "bass"), panelKey(sampler("growl_fm"), "bass"));
  // another sample's slices don't
  const other = sampler("growl_fm");
  other.samples = { riddim_bass: { slices: [{ slice: 1, gain_db: -3 }] }, growl_fm: {} };
  assert.equal(panelKey(other, "bass"), panelKey(sampler("growl_fm"), "bass"));
});
