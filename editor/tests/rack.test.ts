// Tests for src/rack/rack_model.ts: step lines in every step size, swing, velocity, hit testing,
// painting and the command lines. The numbers match editor/model/src/pattern.rs and its tests.
// Run: npm test (node --experimental-strip-types --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  GRIDS, addRowFromSample, barAtFrame, cellAt, cleanName, cloneRow, clipCount, deleteRow, delayOf, dragKnob, emptyVel,
  fmtRow, fmtSteps, fromJson, gainOf, laneAtFy, laneFy, parseRow, setLaneRange, hitsOf, knobAngle, lineKind, modeFor, newPattern, paint, paintRange, parseSteps, perBar, PAN,
  q, rowLine, rowVel, setRoute, setRowSteps, setRowSwing, forRow, swingOf, setSwing, stepCount, stepNear, trackColors, uniqueName, velAtFy, velOf, VOLUME,
  type Pattern, type RackSong,
} from "../src/rack/rack_model.ts";

const pat = (step: string, bars: number, swing: number, rows: [string, string, string][] = []): Pattern => ({
  name: "p", step, bars, swing, placed: [],
  rows: rows.map(([track, sample, steps]) => ({ track, sample, steps })),
});

const song = (patterns: Pattern[] = [], extra: Partial<RackSong> = {}): RackSong => ({
  name: "t", bpm: 120, bars: 8, tempo: [], signature: [], samples: ["kick", "hat"], clips: [],
  tracks: [
    { name: "kick", kind: "track", group: "drums", volume_db: -3, pan: 0.25, mute: false },
    { name: "hat", kind: "track", group: "", volume_db: 0, pan: 0, mute: true },
    { name: "drums", kind: "group", group: "", volume_db: 0, pan: 0, mute: false },
  ],
  patterns, ...extra,
});

test("every step size has the steps per bar the model uses", () => {
  assert.deepEqual(GRIDS.map((g) => [g.id, g.perBar]), [
    ["1/4", 4], ["1/8", 8], ["1/16", 16], ["1/32", 32], ["1/4T", 6], ["1/8T", 12], ["1/16T", 24], ["1/32T", 48],
  ]);
  assert.equal(perBar("nope"), 16);
  assert.equal(stepCount(pat("1/8T", 3, 50)), 36);
});

test("step lines read and write in every step size, with velocity", () => {
  for (const g of GRIDS) {
    const p = pat(g.id, 2, 50);
    const n = stepCount(p);
    const vel = emptyVel(p).map((_, i) => (i % 5 === 0 ? 127 : i % 7 === 0 ? (i % 126) + 1 : 0));
    const text = fmtSteps(vel, g.perBar);
    assert.equal(text.split(" | ").length, 2, `${g.id}: one bar per |`);
    assert.deepEqual(parseSteps(text, n), vel, g.id);
  }
  assert.deepEqual(parseSteps("x - x@64 - | - - - x", 8), [127, 0, 64, 0, 0, 0, 0, 127]);
  assert.equal(fmtSteps([127, 0, 64, 0, 0, 0, 0, 1], 4), "x - x@64 - | - - - x@1");
  assert.deepEqual(parseSteps("x-x".split("").join(" "), 3), [127, 0, 127]);
});

test("bad step lines are refused", () => {
  assert.throws(() => parseSteps("x y", 2), /bad step 'y'/);
  assert.throws(() => parseSteps("x@0", 1), /bad step/);
  assert.throws(() => parseSteps("x@128", 1), /bad step/);
  assert.throws(() => parseSteps("x@", 1), /bad step/);
  assert.throws(() => parseSteps("x -", 3), /2 steps; the pattern has 3/);
  // a row the file has wrong shows as rests instead of breaking the rack
  assert.deepEqual(rowVel(pat("1/4", 1, 50), { track: "k", sample: "k", steps: "x" }), [0, 0, 0, 0]);
});

test("a hit plays until the next hit, or the end of the pattern", () => {
  const p = pat("1/4", 1, 50);
  assert.deepEqual(hitsOf(p, [127, 0, 64, 0]), [
    { step: 0, start: 0, len: 2, vel: 127 }, { step: 2, start: 2, len: 2, vel: 64 },
  ]);
  const q2 = pat("1/8", 2, 50);
  const h = hitsOf(q2, parseSteps("x - - - - - - x@64 | - - - - x - - -", 16));
  assert.deepEqual(h.map((x) => [x.start, x.len]), [[0, 3.5], [3.5, 2.5], [6, 2]]);
  assert.deepEqual(hitsOf(p, [0, 0, 0, 0]), []);
});

test("swing delays every second step by its percent of the pair, in every step size", () => {
  // 2/3 swing on sixteenths: the second 16th of an eighth pair is 1/12 beat late
  const p = pat("1/16", 1, 200 / 3);
  assert.equal(delayOf(p, 0), 0);
  assert.ok(Math.abs(delayOf(p, 1) - (200 / 3 - 50) / 100 * 0.5) < 1e-12);
  assert.equal(delayOf(p, 2), 0);
  const h = hitsOf(p, parseSteps("x x x x - - - - - - - - - - - -", 16));
  assert.ok(Math.abs(h[1].start - (0.25 + 1 / 12)) < 1e-9);
  assert.ok(Math.abs(h[0].len - (0.25 + 1 / 12)) < 1e-9);
  assert.ok(Math.abs(h[1].len - (0.25 - 1 / 12)) < 1e-9);
  assert.ok(Math.abs(h[3].start + h[3].len - 4) < 1e-9);
  // straight: no delay at any size
  for (const g of GRIDS) for (let i = 0; i < 6; i++) assert.equal(delayOf(pat(g.id, 1, 50), i), 0);
  // swing scales with the step size
  assert.ok(delayOf(pat("1/8", 1, 60), 1) > delayOf(pat("1/16", 1, 60), 1));
  assert.ok(delayOf(pat("1/8T", 1, 60), 1) < delayOf(pat("1/8", 1, 60), 1));
  // the swung hit never overlaps the next: lengths stay positive up to the largest swing
  const big = pat("1/16", 1, 80);
  for (const hit of hitsOf(big, new Array(16).fill(127))) assert.ok(hit.len > 0);
});

test("velocity is the clip's gain: 127 is 0 dB, and it round-trips", () => {
  assert.equal(gainOf(127), 0);
  assert.equal(gainOf(64), -5.95);
  assert.equal(gainOf(1), -42.08);
  for (let v = 1; v <= 127; v++) assert.equal(velOf(gainOf(v)), v, `velocity ${v}`);
  assert.equal(velOf(12), 127);
  assert.equal(velOf(-90), 1);
});

test("clip counts follow the hits", () => {
  const p = pat("1/16", 1, 50, [["k", "k", "x - - - x - - - x - - - x - - -"], ["h", "h", "- - x - - - x - - - x - - - x -"]]);
  assert.equal(clipCount(p), 8);
});

test("hit testing: the cell, the row and how far down the pointer is", () => {
  const m = { cellW: 20, rowH: 30, steps: 16, rows: 3 };
  assert.deepEqual(cellAt(m, 0, 0), { row: 0, step: 0, fy: 0 });
  assert.deepEqual(cellAt(m, 39.9, 59.9), { row: 1, step: 1, fy: (59.9 - 30) / 30 });
  assert.deepEqual(cellAt(m, 319, 89)?.step, 15);
  assert.equal(cellAt(m, 320, 10), null);
  assert.equal(cellAt(m, 10, 90), null);
  assert.equal(cellAt(m, -1, 10), null);
  assert.equal(cellAt(m, 10, -1), null);
  assert.equal(stepNear(m, -50), 0);
  assert.equal(stepNear(m, 5000), 15);
  assert.equal(stepNear(m, 45), 2);
});

test("beat and bar lines fall on the right steps in every step size", () => {
  for (const g of GRIDS) {
    const p = pat(g.id, 2, 50);
    const kinds = Array.from({ length: stepCount(p) }, (_, i) => lineKind(p, i));
    assert.equal(kinds.filter((k) => k === "bar").length, 2, g.id);
    const lines = kinds.filter((k) => k !== "step").length;
    // a beat line needs a step on the beat: 1/4T has 1.5 steps a beat, so only every second beat
    assert.equal(lines, Number.isInteger(g.perBar / 4) ? 8 : 4, `${g.id}: beat lines`);
  }
  assert.equal(lineKind(pat("1/16", 1, 50), 4), "beat");
  assert.equal(lineKind(pat("1/16", 1, 50), 5), "step");
  assert.equal(lineKind(pat("1/8T", 1, 50), 3), "beat");
});

test("a press toggles, a drag paints the same, the right button erases, the velocity mode sets from height", () => {
  assert.deepEqual(modeFor(0, 0, false), { kind: "set", vel: 127 });
  assert.deepEqual(modeFor(80, 0, false), { kind: "erase" });
  assert.deepEqual(modeFor(0, 2, false), { kind: "erase" });
  assert.deepEqual(modeFor(80, 0, true), { kind: "vel" });
  const v0 = [0, 0, 0, 0];
  const on = paintRange(v0, 0, 2, { kind: "set", vel: 127 }, 0.5);
  assert.deepEqual(on, [127, 127, 127, 0]);
  assert.deepEqual(v0, [0, 0, 0, 0], "the old array is not changed");
  assert.deepEqual(paintRange(on, 3, 1, { kind: "erase" }, 0), [127, 0, 0, 0]);
  assert.equal(paint(on, 0, { kind: "set", vel: 127 }, 0), on, "no change returns the same array");
  assert.equal(velAtFy(0), 127);
  assert.equal(velAtFy(1), 1);
  assert.equal(velAtFy(0.5), 64);
  assert.deepEqual(paint(v0, 1, { kind: "vel" }, 0.75), [0, 32, 0, 0]);
  assert.equal(paint(v0, 9, { kind: "set", vel: 127 }, 0), v0, "off the end does nothing");
});

test("a gesture makes one command line with the step line", () => {
  const p = pat("1/8", 1, 50, [["kick", "kick", "- - - - - - - -"]]);
  assert.equal(setRowSteps(p, "kick", [127, 0, 0, 0, 90, 0, 0, 0]), 'pattern row p kick "x - - - x@90 - - -"');
  assert.equal(rowLine("p", "k", "x"), "pattern row p k x");
  assert.equal(setSwing("p", 66.7), "pattern set p swing=66.7");
  assert.equal(setRoute("kick", ""), "track set kick group=none");
  assert.equal(setRoute("kick", "drums"), "track set kick group=drums");
});

test("names and quoting for the command line", () => {
  assert.equal(cleanName("C:\\Users\\me\\Kick Drum 01.wav"), "Kick_Drum_01");
  assert.equal(cleanName("drums/clap_1"), "clap_1");
  assert.equal(cleanName("..."), "row");
  assert.equal(uniqueName("kick", ["kick", "kick_2"]), "kick_3");
  assert.equal(uniqueName("snare", ["kick"]), "snare");
  assert.equal(q("a b"), '"a b"');
  assert.equal(q('say "hi"\\'), '"say \\"hi\\"\\\\"');
  assert.equal(q("x@80"), "x@80");
});

test("add a row from a song sample, a library id or a file", () => {
  const s = song([pat("1/16", 1, 50), { ...pat("1/16", 2, 50), name: "q" }]);
  // a song sample: a new track, a row in every pattern
  assert.deepEqual(addRowFromSample(s, "hat").lines, ["track add hat_2", "pattern row p hat_2 sample=hat", "pattern row q hat_2 sample=hat"]);
  // a file: the sample is added to the song first; the name is cleaned and kept free
  const f = addRowFromSample(s, "C:\\kits\\Open Hat.wav");
  assert.deepEqual(f.lines, ['sample Open_Hat "C:/kits/Open Hat.wav"', "track add Open_Hat", "pattern row p Open_Hat sample=Open_Hat", "pattern row q Open_Hat sample=Open_Hat"]);
  assert.deepEqual([f.track, f.sample, f.pattern], ["Open_Hat", "Open_Hat", "p"]);
  // a library id
  assert.equal(addRowFromSample(s, "drums/clap_1").lines[0], "sample clap_1 drums/clap_1");
  // a browser drop: the library id, named after the sample's name
  const d = addRowFromSample(s, "kits/808/Snare 03", "Snare 03");
  assert.deepEqual(d.lines.slice(0, 2), ['sample Snare_03 "kits/808/Snare 03"', "track add Snare_03"]);
  // a song with no pattern gets the first one
  assert.deepEqual(addRowFromSample(song(), "kick").lines, ["track add kick_2", "pattern new pattern_1", "pattern row pattern_1 kick_2 sample=kick"]);
});

test("clone a row with its settings and steps; delete it from every pattern", () => {
  const a = pat("1/16", 1, 50, [["kick", "kick", "x - - - x - - - x - - - x - - -"]]);
  const b = { ...pat("1/16", 1, 50, [["kick", "kick", "- - - - - - - - - - - - - - - -"], ["hat", "hat", "- - - - - - - - - - - - - - - -"]]), name: "b" };
  const s = song([a, b]);
  const c = cloneRow(s, "kick");
  assert.equal(c.track, "kick_copy");
  assert.deepEqual(c.lines, [
    "track add kick_copy vol=-3 pan=0.25 group=drums",
    'pattern row p kick_copy sample=kick "x - - - x - - - x - - - x - - -"',
    'pattern row b kick_copy sample=kick "- - - - - - - - - - - - - - - -"',
  ]);
  assert.equal(cloneRow(song([a], { }), "hat").lines[0], "track add hat_copy vol=0 pan=0 mute");
  // delete: the track goes too when only placed clips are on it
  const placed = { ...a, placed: [1, 5] };
  const clips = Array.from({ length: 8 }, () => ({ track: "kick", bars: [1, 1] as [number, number], sample: "kick", beat: 1, beats: 1, gain_db: 0, notes: null }));
  const d = deleteRow(song([placed, b], { clips }), "kick");
  assert.deepEqual(d.lines, ["pattern row p kick remove", "pattern row b kick remove", "track remove kick"]);
  assert.equal(d.trackKept, false);
  const d2 = deleteRow(song([placed, b], { clips: [...clips, clips[0]] }), "kick");
  assert.equal(d2.trackKept, true);
  assert.deepEqual(d2.lines, ["pattern row p kick remove", "pattern row b kick remove"]);
});

test("new pattern copies the rows with empty steps", () => {
  const a = pat("1/8", 1, 50, [["kick", "kick", "x - - - - - - -"], ["hat", "hat", "x x x x x x x x"]]);
  assert.deepEqual(newPattern("b", a), ["pattern new b step=1/8", "pattern row b kick sample=kick", "pattern row b hat sample=hat"]);
  assert.deepEqual(newPattern("c"), ["pattern new c"]);
});

test("knobs: a drag moves the value over the range, fine with a modifier, home on reset", () => {
  assert.equal(dragKnob(VOLUME, 0, 0, false), 0);
  assert.equal(dragKnob(VOLUME, 0, -80, false), 12);
  assert.equal(dragKnob(VOLUME, 0, 1000, false), VOLUME.min);
  assert.equal(dragKnob(PAN, 0, -80, false), 1);
  assert.equal(dragKnob(PAN, 0, 16, false), -0.2);
  assert.equal(dragKnob(PAN, 0, 16, true), -0.04);
  assert.equal(knobAngle(PAN, 0), 0);
  assert.equal(knobAngle(PAN, -1), -135);
  assert.equal(knobAngle(PAN, 1), 135);
});

test("track colors follow the timeline's order, and a track in a group takes its group's", () => {
  const t = [
    { name: "kick", kind: "track", group: "drums", volume_db: 0, pan: 0, mute: false },
    { name: "drums", kind: "group", group: "", volume_db: 0, pan: 0, mute: false },
    { name: "bass", kind: "track", group: "", volume_db: 0, pan: 0, mute: false },
  ];
  const c = trackColors(t);
  assert.equal(c.get("kick"), c.get("drums"));
  assert.notEqual(c.get("drums"), c.get("bass"));
  assert.equal(c.get("drums"), "#5b8def");
});

test("the song JSON reads into the rack's view, with missing parts empty", () => {
  assert.equal(fromJson(null), null);
  const s = fromJson({
    song: { name: "t", bpm: 140, bars: 4 },
    samples: { kick: { from: "a" }, hat: { from: "b" } },
    tracks: [{ name: "kick", volume_db: -2 }],
    clips: [{ track: "kick", bars: [1, 1], sample: "kick", beat: 2.5, beats: 1, gain_db: -3 }],
    patterns: [{ name: "a", bars: 2, swing: 58, placed: [1, 3], rows: [{ track: "kick", sample: "kick", steps: "x -" }] }, { name: "b" }],
  })!;
  assert.deepEqual(s.samples, ["kick", "hat"]);
  assert.equal(s.tracks[0].kind, "track");
  assert.equal(s.clips[0].beat, 2.5);
  assert.deepEqual([s.patterns[0].step, s.patterns[0].swing, s.patterns[0].placed], ["1/16", 58, [1, 3]]);
  assert.deepEqual([s.patterns[1].bars, s.patterns[1].swing, s.patterns[1].rows.length], [1, 50, 0]);
  assert.deepEqual(fromJson({ song: { name: "x", bars: 1 } })!.patterns, []);
});

test("the playhead's bar", () => {
  assert.equal(barAtFrame(0, 120, 48000), 1);
  assert.equal(barAtFrame(96000, 120, 48000), 2);
  assert.equal(barAtFrame(95999, 120, 48000), 1);
  assert.equal(barAtFrame(5, 0, 48000), 1);
});

test("the playhead's bar follows tempo changes and signatures", () => {
  // 3/4 from bar 1 at 120: a bar is 1.5 s
  const three = [{ bar: 1, num: 3, den: 4 }];
  assert.equal(barAtFrame(Math.round(1.49 * 48000), 120, 48000, [], three), 1);
  assert.equal(barAtFrame(Math.round(1.51 * 48000), 120, 48000, [], three), 2);
  // 120 bpm, 240 from bar 3: bars 1 and 2 are 2 s each, then bars are 1 s
  const fast = [{ bar: 3, bpm: 240 }];
  assert.equal(barAtFrame(4 * 48000 - 1, 120, 48000, fast), 2);
  assert.equal(barAtFrame(4 * 48000 + 1, 120, 48000, fast), 3);
  assert.equal(barAtFrame(8 * 48000 + 1, 120, 48000, fast), 7);
  assert.equal(barAtFrame(8 * 48000 + 1, 120, 48000), 5);
  // 6/8 in bar 2 (3 beats, 1.5 s), 4/4 from bar 3
  const sigs = [{ bar: 2, num: 6, den: 8 }, { bar: 3, num: 4, den: 4 }];
  assert.equal(barAtFrame(Math.round(3.4 * 48000), 120, 48000, [], sigs), 2);
  assert.equal(barAtFrame(Math.round(3.6 * 48000), 120, 48000, [], sigs), 3);
});

test("the rack reads tempo and signature rows", () => {
  const s = fromJson({ song: { bpm: 100 }, tempo: [{ bar: 5, bpm: 90 }, { bar: 2, bpm: 110 }, { bar: "x" }], signature: [{ bar: 3, num: 3, den: 4 }, { bar: 4 }] })!;
  assert.deepEqual(s.tempo, [{ bar: 2, bpm: 110 }, { bar: 5, bpm: 90 }]);
  assert.deepEqual(s.signature, [{ bar: 3, num: 3, den: 4 }]);
  assert.deepEqual([fromJson({ song: {} })!.tempo, fromJson({ song: {} })!.signature], [[], []]);
});

test("step lines carry pan and pitch marks and write them back the short way", () => {
  const r = parseRow("x@80p-40t7 - xp+40 xt-3.5 x@9t0.25 xp0t0.0", 6);
  assert.deepEqual(r.vel, [80, 0, 127, 127, 9, 127]);
  assert.deepEqual(r.pan, [-40, 0, 40, 0, 0, 0]);
  assert.deepEqual(r.pit, [7, 0, 0, -3.5, 0.25, 0]);
  const line = fmtRow(r, [6]);
  assert.equal(line, "x@80p-40t7 - xp40 xt-3.5 x@9t0.25 x");
  assert.deepEqual(parseRow(line, 6).pit, [7, 0, 0, -3.5, 0.25, 0]);
  // a line with no marks is written as before
  assert.equal(fmtRow(parseRow("x - x@64 - | - - - x@1", 8), [4, 4]), "x - x@64 - | - - - x@1");
  for (const bad of ["xp101", "xp-101", "xt24.01", "xt-25", "xt1.234", "xt", "xp", "xt3p4", "x@5q", "-p3", "xt.5"]) {
    assert.throws(() => parseRow(bad, 1), /bad step/, bad);
  }
  assert.equal(setRowSteps(pat("1/4", 1, 50), "k", [127, 0, 0, 0], { pan: [-100, 0, 0, 0], pit: [12, 0, 0, 0] }), 'pattern row p k "xp-100t12 - - -"');
});

test("the graph sets a lane from the pointer height, on hits only", () => {
  assert.equal(laneAtFy("vel", 0), 127);
  assert.equal(laneAtFy("pan", 0), 100);
  assert.equal(laneAtFy("pan", 1), -100);
  assert.equal(laneAtFy("pan", 0.5), 0);
  assert.equal(laneAtFy("pan", 0.51), 0, "sticks to the middle");
  assert.equal(laneAtFy("pit", 0.25), 12);
  assert.equal(laneAtFy("pit", 1), -24);
  assert.equal(laneFy("pit", 12), 0.25);
  assert.equal(laneFy("vel", 127), 0);
  const r = parseRow("x - x x", 4);
  const out = setLaneRange(r, "pan", 0, 3, -50);
  assert.deepEqual(out.pan, [-50, 0, -50, -50], "the rest keeps none");
  assert.equal(setLaneRange(out, "pan", 0, 3, -50), out, "nothing changes, the same row comes back");
  assert.equal(r.pan[0], 0, "the row it came from is not touched");
  assert.deepEqual(setLaneRange(r, "vel", 2, 3, 40).vel, [127, 0, 40, 40]);
  assert.equal(fmtRow(setLaneRange(r, "pit", 3, 2, 7), [4]), "x - xt7 xt7");
});

test("step lines carry filter marks, written the short way and refused when wrong", () => {
  const r = parseRow("x@80p-40t7f800q4 - xf120q0.5 xf20000 xf800q0.7 xf19999q12", 6);
  assert.deepEqual(r.cut, [800, 0, 120, 0, 800, 19999]);
  assert.deepEqual(r.res, [4, 0, 0.5, 0, 0, 12]);
  const line = fmtRow(r, [6]);
  assert.equal(line, "x@80p-40t7f800q4 - xf120q0.5 x xf800 xf19999q12");
  assert.deepEqual(parseRow(line, 6).cut, r.cut);
  // the same text the model reads
  assert.equal(fmtRow(parseRow("x@9p5t-3.5f20q0.5", 1), [1]), "x@9p5t-3.5f20q0.5");
  for (const bad of ["xf19", "xf20001", "xf800.5", "xf-3", "xf", "xq4", "xf800q0.4", "xf800q12.1", "xf800q0.55", "xf800q", "xf800p5", "xf800f900", "xq0.7"]) {
    assert.throws(() => parseRow(bad, 1), /bad step/, bad);
  }
  assert.equal(setRowSteps(pat("1/4", 1, 50), "k", [127, 0, 0, 0], { pan: [0, 0, 0, 0], pit: [0, 0, 0, 0], cut: [400, 0, 0, 0], res: [1, 0, 0, 0] }), 'pattern row p k "xf400q1 - - -"');
});

test("the graph sets cutoff and resonance, and a resonance needs a cutoff", () => {
  assert.equal(laneAtFy("cut", 0), 0, "the top is no filter");
  assert.equal(laneAtFy("cut", 1), 20);
  const mid = laneAtFy("cut", 0.5);
  assert.ok(mid > 400 && mid < 1500, `the middle of a log scale is around 630 Hz: ${mid}`);
  assert.ok(laneAtFy("cut", 0.2) > laneAtFy("cut", 0.6), "higher in the lane is a higher cutoff");
  assert.equal(laneFy("cut", 0), 0);
  assert.ok(Math.abs(laneFy("cut", laneAtFy("cut", 0.5)) - 0.5) < 0.01);
  assert.equal(laneAtFy("res", 1), 0, "the bottom sticks to the default");
  assert.equal(laneAtFy("res", 0), 12);
  assert.ok(Math.abs(laneFy("res", 12)) < 1e-9);
  const r = parseRow("x - x x", 4);
  // a resonance on a step with no cutoff is left alone
  assert.equal(setLaneRange(r, "res", 0, 3, 4), r);
  const cut = setLaneRange(r, "cut", 0, 3, 800);
  assert.deepEqual(cut.cut, [800, 0, 800, 800]);
  const both = setLaneRange(cut, "res", 2, 3, 4);
  assert.deepEqual(both.res, [0, 0, 4, 4]);
  assert.equal(fmtRow(both, [4]), "xf800 - xf800q4 xf800q4");
  // taking the cutoff away takes the resonance with it
  const off = setLaneRange(both, "cut", 3, 3, 0);
  assert.deepEqual([off.cut[3], off.res[3], off.res[2]], [0, 0, 4]);
  assert.equal(fmtRow(off, [4]), "xf800 - xf800q4 x");
});

test("a row's own swing replaces the pattern's for that row, and is read from the song", () => {
  const p = pat("1/8", 1, 58, [["a", "k", "x x x x x x x x"], ["b", "k", "x x x x x x x x"]]);
  const rows: Pattern = { ...p, rows: [{ ...p.rows[0], swing: 70 }, p.rows[1]] };
  const starts = (r: number) => hitsOf(forRow(rows, rows.rows[r]), rowVel(rows, rows.rows[r])).map((h) => h.start);
  const want = (s: number) => Array.from({ length: 8 }, (_, j) => j * 0.5 + (j % 2 ? ((s - 50) / 100) * 2 * 0.5 : 0));
  assert.deepEqual(starts(0).map((x) => Math.round(x * 1e9)), want(70).map((x) => Math.round(x * 1e9)));
  assert.deepEqual(starts(1).map((x) => Math.round(x * 1e9)), want(58).map((x) => Math.round(x * 1e9)));
  assert.equal(forRow(rows, rows.rows[1]), rows, "a row with none is the pattern itself");
  assert.equal(swingOf(rows, rows.rows[0]), 70);
  assert.equal(swingOf(rows, rows.rows[1]), 58);
  const s = fromJson({ song: {}, patterns: [{ name: "p", rows: [{ track: "a", sample: "k", steps: "x", swing: 66.7 }, { track: "b", sample: "k", steps: "x" }] }] })!;
  assert.deepEqual(s.patterns[0].rows.map((r) => r.swing), [66.7, undefined]);
  assert.ok(!("swing" in s.patterns[0].rows[1]));
});

test("every page edit of the rack is one command line, so one undo step", () => {
  const lines = [
    setRowSwing("p", "a", 66.7),
    setRowSwing("p", "a", null),
    setRowSteps(pat("1/4", 1, 50), "k", [127, 0, 0, 0], { pan: [0, 0, 0, 0], pit: [0, 0, 0, 0], cut: [800, 0, 0, 0], res: [4, 0, 0, 0] }),
  ];
  assert.deepEqual(lines, ["pattern row p a swing=66.7", "pattern row p a swing=none", 'pattern row p k "xf800q4 - - -"']);
  for (const l of lines) assert.equal(typeof l, "string");
  // a whole drag in a lane is one setRowSteps with the finished row
  const r = parseRow("x x x x", 4);
  const dragged = setLaneRange(setLaneRange(r, "cut", 0, 1, 500), "cut", 1, 3, 900);
  assert.equal(setRowSteps(pat("1/4", 1, 50), "k", dragged.vel, dragged), 'pattern row p k "xf500 xf900 xf900 xf900"');
});
