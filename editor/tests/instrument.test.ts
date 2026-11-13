// Tests for src/rack/instrument_model.ts: what a track plays, the command lines the instrument
// panel sends (docs/guide/synth.md), and how values show and move.
// Run: npm test (node --experimental-strip-types --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  arpLine, arpOf, arpOffLine, layerAddLine, layerChoices, layerOffLine, layerRemoveLine, layerSetLine, layerStartLines, links,
  chooseLine, current, familyLabel, fromPos, groups, infoKind, isCurrent, nameGroups, nameLine, num, padLine, panelKey, presetGroups, presetLine, sampleLine, sampleNames, sfzFolder, sfzLine, sfzPath, show, snap, toPos, valueLine, valueOf,
  word, type Info, type InstSong, type Named, type Param,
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

test("a synth preset is an instrument with a name, and the preset list is in groups", () => {
  const warm: Named = { name: "Warm pad", id: "synth", preset: "Warm pad" };
  const pad: Named = { name: "Pad", id: "synth", preset: "Pad" };
  // the track `keys` plays the synth on the preset Pad
  const k = current(song, "keys");
  assert.ok(isCurrent(pad, k) && !isCurrent(warm, k));
  // the synth without a preset, the drums and a plugin are none of them
  const plain: InstSong = { tracks: [{ name: "a", instrument: "x" }], plugins: { x: { name: "Synth", id: "builtin:synth", format: "builtin" } } };
  assert.ok(!isCurrent(pad, current(plain, "a")) && !isCurrent(pad, current(song, "beat")) && !isCurrent(pad, current(song, "lead")));
  // a preset in the list is not a missing instrument
  const fams = [{ family: "synth pad", items: [pad, warm] }];
  assert.deepEqual(nameGroups(fams, k), [{ label: "Synth pad", items: [pad, warm] }]);
  assert.equal(nameLine("keys", "Warm pad"), 'track set keys instrument="Warm pad"');
  // the preset list: the synth's groups in its order, then any preset no group has
  const info: Info = { params: [], values: [], presets: ["Sub", "Acid bass", "Pad", "Odd"], preset_groups: [{ group: "Bass", presets: ["Sub", "Acid bass"] }, { group: "Lead", presets: [] }, { group: "Pad", presets: ["Pad"] }] };
  assert.deepEqual(presetGroups(info), [{ label: "Bass", items: ["Sub", "Acid bass"] }, { label: "Pad", items: ["Pad"] }, { label: "Other", items: ["Odd"] }]);
  // no groups: one list without a heading; no presets: nothing
  assert.deepEqual(presetGroups({ params: [], values: [], presets: ["A", "B"] }), [{ label: "", items: ["A", "B"] }]);
  assert.deepEqual(presetGroups({ params: [], values: [], presets: [] }), []);
});

test("an SFZ file", () => {
  const s: InstSong = {
    tracks: [{ name: "strings", instrument: "sfz_strings" }, { name: "keys", instrument: "p1" }],
    plugins: {
      sfz_strings: { name: "Violin Section", id: "builtin:sfz:D:/Samples/VSCO/Violin Section.sfz", format: "builtin", params: [{ id: 2, name: "Release", value: 300 }] },
      p1: { name: "Grand piano", id: "builtin:inst:grand_piano", format: "builtin" },
    },
  };
  const c = current(s, "strings");
  assert.ok(c.kind === "instrument" && c.name === "Violin Section" && c.set.get(2) === 300);
  assert.equal(sfzPath(c), "D:/Samples/VSCO/Violin Section.sfz");
  assert.equal(sfzPath(current(s, "keys")), null);
  // its values are an instrument's: `builtin_instrument` is asked for `sfz:<path>`
  assert.equal(infoKind(c), "sfz:D:/Samples/VSCO/Violin Section.sfz");
  // it is not in the named list, and not shown there as not installed
  const fams = [{ family: "piano", items: [{ name: "Grand piano", id: "inst:grand_piano" }] }];
  assert.deepEqual(nameGroups(fams, c).map((g) => g.label), ["Piano"]);
  assert.ok(!isCurrent(fams[0].items[0], c));
  // the line the file picker sends; a Windows path keeps forward slashes
  assert.equal(sfzLine("strings", "D:\\Samples\\VSCO\\Violin Section.sfz"), 'track set strings instrument=sfz:"D:/Samples/VSCO/Violin Section.sfz"');
  assert.equal(sfzLine("my track", "C:/a.sfz"), 'track set "my track" instrument=sfz:"C:/a.sfz"');
  assert.equal(sfzFolder("D:/Samples/VSCO/Violin Section.sfz"), "D:/Samples/VSCO");
  assert.equal(sfzFolder("a.sfz"), "");
  // another file is another panel
  const other = structuredClone(s);
  other.plugins!.sfz_strings.id = "builtin:sfz:D:/Samples/VSCO/Cello Section.sfz";
  assert.notEqual(panelKey(s, "strings"), panelKey(other, "strings"));
});

test("an instrument with a name", () => {
  const s: InstSong = {
    tracks: [{ name: "keys", instrument: "p1" }, { name: "pad", instrument: "a1" }],
    plugins: {
      p1: { name: "Grand piano", id: "builtin:inst:grand_piano", format: "builtin", params: [{ id: 3, name: "Cutoff", value: 4000 }] },
      a1: { name: "Synth", id: "builtin:synth", format: "builtin" },
    },
  };
  const k = current(s, "keys");
  assert.ok(k.kind === "instrument" && k.id === "inst:grand_piano" && k.name === "Grand piano" && k.set.get(3) === 4000);
  assert.equal(infoKind(k), "inst:grand_piano");
  assert.equal(infoKind(current(s, "pad")), "synth");
  assert.equal(nameLine("keys", "Grand piano"), 'track set keys instrument="Grand piano"');
  assert.equal(nameLine("my track", "Flute"), 'track set "my track" instrument="Flute"');
  // the list: families as they come, with the track's own instrument first when it isn't installed
  const fams = [{ family: "piano", items: [{ name: "Grand piano", id: "inst:grand_piano" }] }, { family: "strings", items: [{ name: "Violin", id: "inst:violin" }] }, { family: "", items: [] }];
  assert.deepEqual(nameGroups(fams, k).map((g) => g.label), ["Piano", "Strings"]);
  assert.deepEqual(nameGroups([fams[1]], k), [{ label: "Not installed", items: [{ name: "Grand piano", id: "inst:grand_piano" }] }, { label: "Strings", items: fams[1].items }]);
  assert.deepEqual(nameGroups([], current(s, "pad")), []);
  assert.equal(familyLabel("drums"), "Drums");
  assert.equal(familyLabel("synth bass"), "Synth bass");
  // which name the list shows as chosen
  assert.ok(isCurrent({ name: "Grand piano", id: "inst:grand_piano" }, k));
  assert.ok(!isCurrent({ name: "Violin", id: "inst:violin" }, k));
  assert.ok(!isCurrent({ name: "Grand piano", id: "inst:grand_piano" }, current(s, "pad")));
  // another instrument on the track builds the panel again
  const other = { ...s, plugins: { ...s.plugins, p1: { ...s.plugins!.p1, id: "builtin:inst:violin", name: "Violin" } } };
  assert.notEqual(panelKey(s, "keys"), panelKey(other, "keys"));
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

const lay: InstSong = {
  tracks: [
    { name: "bass", instrument: "a1", arp: { mode: "random", rate: "1/8t", seed: 3 } },
    { name: "lead", instrument: "a1" },
    { name: "frozen", instrument: "a1", frozen: { file: "x.wav" } },
    { name: "keys", layer: [{ track: "bass", db: -3, high: 59 }, { track: "lead", low: 60, vel_low: 20 }] },
    { name: "plain" },
  ],
  plugins: { a1: { name: "Synth", id: "builtin:synth", format: "builtin" } },
};

test("a layer track and an arpeggiator are read with the song file's defaults", () => {
  assert.deepEqual(current(lay, "keys"), { kind: "layer" });
  assert.equal(current(lay, "bass").kind, "synth");
  assert.deepEqual(links(lay, "keys"), [
    { track: "bass", db: -3, low: 0, high: 59, velLow: 1, velHigh: 127 },
    { track: "lead", db: 0, low: 60, high: 127, velLow: 20, velHigh: 127 },
  ]);
  assert.deepEqual(arpOf(lay, "bass"), { mode: "random", rate: "1/8t", gate: 0.8, octaves: 1, seed: 3 });
  assert.equal(arpOf(lay, "lead"), null);
  assert.equal(arpOf(null, "lead"), null);
  // a child can be an unfrozen instrument track that is not a layer and not in the layer yet
  assert.deepEqual(layerChoices(lay, "keys"), []);
  assert.deepEqual(layerChoices(lay, "plain"), ["bass", "lead"]);
});

test("the layer and arpeggiator lines are the commands in docs/guide/layers.md", () => {
  assert.equal(arpLine("bass", { mode: "updown" }), "track arp bass updown");
  assert.equal(arpLine("bass", { rate: "1/16t" }), "track arp bass rate=1/16t");
  assert.equal(arpLine("bass", { gate: 0.5 }), "track arp bass gate=0.5");
  assert.equal(arpLine("bass", { octaves: 2 }), "track arp bass octaves=2");
  assert.equal(arpLine("my bass", { seed: 7 }), 'track arp "my bass" seed=7');
  assert.equal(arpOffLine("bass"), "track arp bass off");
  assert.equal(layerAddLine("keys", "bass"), "track layer keys add bass");
  assert.equal(layerRemoveLine("keys", "bass"), "track layer keys remove bass");
  assert.equal(layerOffLine("keys"), "track layer keys off");
  assert.equal(layerSetLine("keys", "bass", { db: -6 }), "track layer keys set bass db=-6");
  assert.equal(layerSetLine("keys", "bass", { keys: [0, 59], vel: [20, 100] }), "track layer keys set bass keys=0-59 vel=20-100");
  // a track with an instrument gives it up before it takes its first child
  assert.deepEqual(layerStartLines(lay, "bass", "lead"), ["track set bass instrument=none", "track layer bass add lead"]);
  assert.deepEqual(layerStartLines(lay, "plain", "lead"), ["track layer plain add lead"]);
});

test("the panel's key follows the layer and the arpeggiator", () => {
  const base = panelKey(lay, "keys");
  const moved = structuredClone(lay);
  moved.tracks[3].layer![0].db = -6;
  assert.notEqual(panelKey(moved, "keys"), base);
  const arp = structuredClone(lay);
  arp.tracks[0].arp!.gate = 0.5;
  assert.notEqual(panelKey(arp, "bass"), panelKey(lay, "bass"));
  const off = structuredClone(lay);
  delete off.tracks[0].arp;
  assert.notEqual(panelKey(off, "bass"), panelKey(lay, "bass"));
  assert.equal(panelKey(lay, "bass"), panelKey(structuredClone(lay), "bass"));
});
