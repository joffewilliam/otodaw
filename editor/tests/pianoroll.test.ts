// Tests for src/pianoroll/model.ts: reading note text, keys and scales, grid math, hit testing,
// snapping, quantize, chord stamps and the `roll` command lines a gesture sends.
// Run: npm test (node --experimental-strip-types --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  AMOUNTS, CHORDS, LANES, NOTE_TOOLS, followTool, SCALES, TPB, TPBAR, atText, auditionWay, beats, chordNotes, gestureLine, gridStep, hitNote, idsText, inScale, laneFrac,
  clipKey, laneValue, midiAt, midiOf, noteName, notesInBox, parseKey, parseNotes, parseToken, quantize, repeats, scaleStep, snapTick,
  snapToScale, sortNotes, tickAt, xOf, yOf, type Note, type View,
  COMMON, meterOf, meterStart, stepsFor,
} from "../src/pianoroll/model.ts";

const CMIN = parseKey("C minor")!;
const note = (start: number, len: number, midi: number, more: Partial<Note> = {}): Note => ({ start, len, midi, vel: 127, pan: 0, fine: 0, rel: 0, mute: false, slide: false, ...more });
const pitch = (tok: string, octave = 1) => midiOf(CMIN, parseToken(tok).pitch, octave);

test("keys: root and scale from the song key", () => {
  assert.deepEqual(parseKey("D# minor"), { root: 3, steps: SCALES.minor });
  assert.deepEqual(parseKey("Bb major"), { root: 10, steps: SCALES.major });
  assert.deepEqual(parseKey("E harmonic minor"), { root: 4, steps: SCALES.harmonic_minor });
  assert.equal(parseKey(""), null);
  assert.equal(parseKey("H minor"), null);
  assert.equal(parseKey("C weird"), null);
});

test("pitches: scale degrees, octave marks, alterations from the major scale", () => {
  assert.equal(pitch("1"), 24); // C1 in a clip of octave 1
  assert.equal(pitch("3"), 27); // the minor third
  assert.equal(pitch("8"), 36); // a degree past the scale is the next octave
  assert.equal(pitch("5,"), 19);
  assert.equal(pitch("1''"), 48);
  assert.equal(pitch("b2"), 25); // b2: the major 2nd lowered
  assert.equal(pitch("n3"), 28); // n3: the major 3rd, out of C minor
  assert.equal(pitch("#4"), 30);
  assert.equal(pitch("1", 3), 48);
  assert.equal(noteName(24), "C1");
  assert.equal(noteName(61), "C#4");
  assert.equal(noteName(0), "C-1");
});

test("tokens: velocity, mute and slide marks", () => {
  assert.deepEqual(parseToken("~5,v90m"), { pitch: { degree: 5, alter: 0, octave: -1, explicit: false }, vel: 90, pan: 0, fine: 0, rel: 0, mute: true, slide: true });
  assert.equal(parseToken("3").vel, 127);
  assert.throws(() => parseToken("3v0"), /velocity runs 1 to 127/);
  assert.throws(() => parseToken("3v128"), /velocity runs 1 to 127/);
  assert.throws(() => parseToken("0"), /scale degrees start at 1/);
  assert.throws(() => parseToken("x"), /bad note token 'x'/);
});

test("tokens: pan and fine-pitch marks, in the order v, p, c, m", () => {
  const t = parseToken("~b3'v90p-40c15m");
  assert.deepEqual([t.vel, t.pan, t.fine, t.mute, t.slide], [90, -40, 15, true, true]);
  assert.deepEqual([parseToken("5p100").pan, parseToken("5p+20").pan, parseToken("5c-100").fine], [100, 20, -100]);
  assert.deepEqual([parseToken("5").pan, parseToken("5").fine], [0, 0]);
  assert.throws(() => parseToken("5p101"), /pan runs -100 to 100/);
  assert.throws(() => parseToken("5c-101"), /fine pitch runs -100 to 100 cents/);
  assert.throws(() => parseToken("5c5p5"), /bad note token/);
  const r = parseNotes("1p-50 . 3c25 .", CMIN, 1);
  assert.deepEqual(r.notes, [note(0, 96, 24, { pan: -50 }), note(96, 96, 27, { fine: 25 })]);
});

test("tokens: release velocity mark, between c and m", () => {
  const t = parseToken("~b3'v90p-40c15r64m");
  assert.deepEqual([t.vel, t.pan, t.fine, t.rel, t.mute, t.slide], [90, -40, 15, 64, true, true]);
  assert.equal(parseToken("5").rel, 0);
  assert.equal(parseToken("5r127").rel, 127);
  assert.throws(() => parseToken("5r0"), /release velocity runs 1 to 127/);
  assert.throws(() => parseToken("5r128"), /release velocity runs 1 to 127/);
  assert.throws(() => parseToken("5mr5"), /bad note token/);
  assert.deepEqual(parseNotes("1r40 . 3 .", CMIN, 1).notes, [note(0, 96, 24, { rel: 40 }), note(96, 96, 27)]);
});

test("lane: release velocity runs from the bottom, 0 is the default", () => {
  assert.equal(laneFrac("rel", 0), 0);
  assert.equal(laneFrac("rel", 127), 1);
  assert.equal(laneValue("rel", 0), 0);
  assert.equal(laneValue("rel", 0.5), 64);
  assert.equal(laneValue("rel", 2), 127);
  assert.equal(laneValue("rel", -1), 0);
  const c = { track: "lead", where: "9" };
  assert.equal(gestureLine(c, { kind: "rel", ids: [0, 1, 2], vals: [64, 64, 64] }), "roll lead 9 set 1-3 release=64");
  assert.equal(gestureLine(c, { kind: "rel", ids: [1, 0], vals: [10, 90] }), "roll lead 9 set 1,2 release=90,10");
  assert.equal(gestureLine(c, { kind: "rel", ids: [], vals: [] }), null);
});

test("lane: heights and values for velocity, pan and fine pitch", () => {
  assert.deepEqual(LANES.map((l) => [l.id, l.label, l.def]), [["vel", "Velocity", 127], ["pan", "Pan", 0], ["fine", "Fine pitch", 0], ["rel", "Release", 0], ["bend", "Pitch bend", 0], ["ctl", "Controller", 0]]);
  // velocity from the bottom; pan and fine pitch with 0 in the middle
  assert.equal(laneFrac("vel", 127), 1);
  assert.equal(laneFrac("pan", 0), 0.5);
  assert.equal(laneFrac("fine", -100), 0);
  assert.equal(laneValue("vel", 0.5), 64);
  assert.equal(laneValue("vel", -1), 1);
  assert.equal(laneValue("pan", 0.75), 50);
  assert.equal(laneValue("pan", 2), 100);
  assert.equal(laneValue("fine", 0.25), -50);
  assert.equal(laneValue("fine", -0.5), -100);
  for (const id of ["vel", "pan", "fine"] as const) for (const v of [1, 30, 100]) assert.equal(laneValue(id, laneFrac(id, v)), v);
});

test("note text: holds, rests, bars with their own step counts, voices", () => {
  const r = parseNotes("1 . . 3 | 3 5,", CMIN, 1);
  assert.equal(r.bars, 2);
  assert.deepEqual(r.notes, [note(0, 144, 24), note(144, 48, 27), note(192, 96, 27), note(288, 96, 19)]);
  const rest = parseNotes("- 1 - .", CMIN, 1);
  assert.deepEqual(rest.notes, [note(48, 48, 24)]); // a hold after a rest holds nothing
  const v = parseNotes("1 . ; 5v80 3", CMIN, 1);
  assert.deepEqual(v.notes, [note(0, 192, 24), note(0, 96, 31, { vel: 80 }), note(96, 96, 27)]);
  const fine = parseNotes(Array(48).fill(".").map((t, i) => (i === 1 ? "1" : t)).join(" "), CMIN, 1);
  assert.deepEqual(fine.notes, [note(4, 188, 24)]); // 48 steps a bar: 1/12 beat
  assert.throws(() => parseNotes("1 2 3 4 5", CMIN, 1), /bar 1 has 5 steps/);
  assert.throws(() => parseNotes("1 ; 1 | 1", CMIN, 1), /voice 2 has 2 bars; voice 1 has 1/);
  assert.throws(() => parseNotes(" ", CMIN, 1), /empty/);
});

test("notes are numbered by start, then low to high, the way roll lists them", () => {
  const r = parseNotes("1 . ; 5v80 3", CMIN, 1);
  assert.deepEqual(sortNotes(r.notes).map((n) => [n.start, n.midi]), [[0, 24], [0, 31], [96, 27]]);
  // equal notes keep their order
  const a = note(0, 1, 30, { vel: 1 }), b = note(0, 1, 30, { vel: 2 });
  assert.deepEqual(sortNotes([a, b]), [a, b]);
});

test("repeats: the note text tiled over the clip, the last note cut at its end", () => {
  const r = { bars: 1, notes: [note(0, 96, 24), note(96, 96, 27)] };
  const out = repeats(r, TPBAR * 1.75);
  assert.deepEqual(out.map((x) => [x.rep, x.note.start, x.note.len]), [[0, 0, 96], [0, 96, 96], [1, 192, 96], [1, 288, 48]]);
  assert.deepEqual(repeats({ bars: 0, notes: [] }, 100), []);
});

// ------------------------------------------------------------------ bars that follow the song
const sig = (bar: number, num: number, den: number) => ({ bar, num, den });
const placed = (text: string, meter = COMMON) => parseNotes(text, CMIN, 1, meter).notes.map((n) => [n.start, n.len]);

test("note text in 3/4: each bar is 144 ticks and takes the counts that divide it", () => {
  const m = meterOf(1, [sig(1, 3, 4)]);
  assert.deepEqual(stepsFor(144), [1, 2, 3, 4, 6, 8, 9, 12, 16, 18, 24, 36, 48, 72, 144]);
  assert.deepEqual(placed("1 . . | 3 . 5", m), [[0, 144], [144, 96], [240, 48]]);
  assert.deepEqual(placed("1 2 3 4 5 6 7 8 9", m).map((x) => x[0]), [0, 16, 32, 48, 64, 80, 96, 112, 128]);
  assert.throws(() => parseNotes("1 2 3 4 5", CMIN, 1, m), /bar 1 has 5 steps; a 3\/4 bar takes 1, 2, 3, 4, 6, 8, 9, 12/);
  // a saved text with an old count loads, each step on the nearest tick
  const old = Array.from({ length: 32 }, (_, i) => (i === 0 ? "1" : i === 15 ? "2" : "-")).join(" ");
  assert.deepEqual(placed(old, m).map((x) => x[0]), [0, 68]);
});

test("note text in 5/4 and 7/8", () => {
  const five = meterOf(1, [sig(1, 5, 4)]), seven = meterOf(1, [sig(1, 7, 8)]);
  assert.deepEqual(placed("1 2 3 4 5", five), [[0, 48], [48, 48], [96, 48], [144, 48], [192, 48]]);
  assert.deepEqual(placed("1 - 2 - 3 - 4 - 5 -", five).map((x) => x[0]), [0, 48, 96, 144, 192]);
  assert.deepEqual(placed("1 2 3 4 5 6 7", seven).map((x) => x[0]), [0, 24, 48, 72, 96, 120, 144]);
  assert.deepEqual(stepsFor(168), [1, 2, 3, 4, 6, 7, 8, 12, 14, 21, 24, 28, 42, 56, 84, 168]);
});

test("a signature change in the middle of a clip: each bar spans the bar it lands on", () => {
  // the clip starts at bar 3 (4/4); bars 4 and 5 are 3/4, bar 6 on is 4/4
  const m = meterOf(3, [sig(4, 3, 4), sig(6, 4, 4)]);
  assert.equal(meterStart(m, 3), 192 + 144 + 144);
  assert.equal(meterStart(m, 4), 192 + 144 + 144 + 192);
  assert.deepEqual(placed("1 . . . | 2 . . | 3 . . | 4 . . .", m), [[0, 192], [192, 144], [336, 144], [480, 192]]);
  assert.equal(atText(192 + 144 + 48, m), "3:2");
  assert.equal(atText(480, m), "4:1");
});

test("repeats across a signature change follow each bar they land on", () => {
  // bar 3 is 4/4, bars 4 on are 3/4: the second pass lies on two 3/4 bars
  const m = meterOf(3, [sig(4, 3, 4)]);
  const r = parseNotes("1 . 2 . | 3 . . 4", CMIN, 1, m);
  const out = repeats(r, 624, m).map((x) => [x.rep, x.note.start, x.note.len]);
  assert.deepEqual(out, [[0, 0, 96], [0, 96, 96], [0, 192, 108], [0, 300, 36], [1, 336, 72], [1, 408, 72], [1, 480, 108], [1, 588, 36]]);
});

test("4/4 note text reads as before with or without signatures", () => {
  const text = "1 . 3 - | 5 . . . 6 - - - 7 . . . ; 3 . . . | 1 2 3";
  const plain = placed(text);
  assert.deepEqual(placed(text, meterOf(1, [])), plain);
  assert.deepEqual(placed(text, meterOf(5, [sig(1, 4, 4), sig(2, 3, 4), sig(4, 4, 4)])), plain);
  const r = parseNotes(text, CMIN, 1);
  assert.deepEqual(repeats(r, TPBAR * 5, meterOf(5, [sig(4, 4, 4)])), repeats(r, TPBAR * 5));
  assert.equal(atText(TPBAR + TPB / 2, meterOf(1, [sig(1, 4, 4)])), "2:1.5");
});

test("scale: highlight rows, snap to the key, step through it", () => {
  assert.ok(inScale(CMIN, 63) && !inScale(CMIN, 64) && inScale(CMIN, -9));
  assert.equal(snapToScale(CMIN, 64), 63); // E -> Eb, looking down first
  assert.equal(snapToScale(CMIN, 61), 60);
  assert.equal(snapToScale(CMIN, 66), 65);
  assert.equal(scaleStep(CMIN, 60, 1), 62);
  assert.equal(scaleStep(CMIN, 62, 1), 63);
  assert.equal(scaleStep(CMIN, 60, -1), 58);
  assert.equal(scaleStep(CMIN, 60, 7), 72);
});

test("grid: snapping, grid lines that stay apart", () => {
  assert.equal(snapTick(17, 12), 12);
  assert.equal(snapTick(18, 12), 24);
  assert.equal(snapTick(23, 12, "floor"), 12);
  assert.equal(snapTick(-5, 12, "floor"), -12);
  assert.equal(snapTick(7, 1), 7);
  assert.equal(snapTick(7, 0), 7);
  assert.equal(gridStep(1, 12), 12); // 12 px apart
  assert.equal(gridStep(0.2, 12), 48); // 1/4 beat would be 2.4 px: beats
  assert.equal(gridStep(0.01, 12), 768);
  assert.equal(gridStep(2, 192), 192); // never finer than the snap
});

const V: View = { left: 56, x0: 96, ppt: 2, top: 72, rowH: 10, gridTop: 18 };

test("view: ticks and rows to pixels and back", () => {
  assert.equal(xOf(V, 96), 56);
  assert.equal(xOf(V, 192), 248);
  assert.equal(tickAt(V, 248), 192);
  assert.equal(yOf(V, 72), 18);
  assert.equal(yOf(V, 60), 138);
  assert.equal(midiAt(V, 18), 72);
  assert.equal(midiAt(V, 27.9), 72);
  assert.equal(midiAt(V, 28), 71);
  for (const m of [72, 65, 40]) assert.equal(midiAt(V, yOf(V, m) + 5), m);
});

test("hit testing: body, end, top note wins, misses", () => {
  const ns = [note(96, 48, 70), note(120, 48, 70), note(192, 2, 60)];
  const y70 = yOf(V, 70) + 5;
  assert.deepEqual(hitNote(ns, V, xOf(V, 100), y70), { i: 0, zone: "body" });
  assert.deepEqual(hitNote(ns, V, xOf(V, 130), y70), { i: 1, zone: "body" }); // the later note is drawn on top
  assert.deepEqual(hitNote(ns, V, xOf(V, 168) - 2, y70), { i: 1, zone: "end" });
  assert.equal(hitNote(ns, V, xOf(V, 168) + 1, y70), null);
  assert.equal(hitNote(ns, V, xOf(V, 100), yOf(V, 69) + 5), null);
  // a 4 px note: the right third is its end, and 3 px stay clickable
  const y60 = yOf(V, 60) + 5;
  assert.deepEqual(hitNote(ns, V, xOf(V, 192), y60), { i: 2, zone: "body" });
  assert.deepEqual(hitNote(ns, V, xOf(V, 194) - 1, y60), { i: 2, zone: "end" });
});

test("box select: notes the box touches", () => {
  const ns = [note(96, 48, 70), note(192, 48, 60), note(400, 48, 70)];
  const x1 = xOf(V, 100), x2 = xOf(V, 200);
  assert.deepEqual(notesInBox(ns, V, x2, yOf(V, 59), x1, yOf(V, 71)), [0, 1]);
  assert.deepEqual(notesInBox(ns, V, x1, yOf(V, 50), x2, yOf(V, 55)), []);
});

test("quantize: starts by strength, lengths kept, ends with len, inside the clip", () => {
  const ns = [note(13, 30, 60), note(18, 10, 62), note(100, 5, 64)];
  assert.deepEqual(quantize(ns, [0, 1, 2], 12, 1, false).map((n) => [n.start, n.len]), [[12, 30], [24, 10], [96, 5]]);
  assert.deepEqual(quantize(ns, [1], 12, 0.5, false).map((n) => [n.start, n.len]), [[13, 30], [21, 10], [100, 5]]);
  // ends: 13..43 -> 12..48; a note shorter than the grid gets one grid step at full strength
  assert.deepEqual(quantize(ns, [0, 2], 12, 1, true).map((n) => [n.start, n.len]), [[12, 36], [18, 10], [96, 12]]);
  // a length stops at the clip end
  assert.deepEqual(quantize([note(185, 6, 60)], [0], 12, 1, false, 192)[0], note(180, 6, 60));
  assert.deepEqual(quantize([note(175, 20, 60)], [0], 12, 1, false, 192)[0], note(180, 12, 60));
  // halves round away from zero, as roll.rs does: 15 -> 12 is -1.5 at 50%, so -2
  assert.equal(quantize([note(15, 5, 60)], [0], 12, 0.5, false)[0].start, 13);
  assert.equal(quantize([note(21, 5, 60)], [0], 12, 0.5, false)[0].start, 23);
});

test("chord stamps: fixed shapes and stacked thirds of the key", () => {
  const by = (label: string) => CHORDS.find((c) => c.label === label)!;
  assert.deepEqual(chordNotes(by("No chord"), 60, CMIN), [60]);
  assert.deepEqual(chordNotes(by("Major"), 60, CMIN), [60, 64, 67]);
  assert.deepEqual(chordNotes(by("Minor"), 60, CMIN), [60, 63, 67]);
  assert.deepEqual(chordNotes(by("7"), 60, null), [60, 64, 67, 70]);
  assert.deepEqual(chordNotes(by("Major 7"), 60, null), [60, 64, 67, 71]);
  assert.deepEqual(chordNotes(by("Minor 7"), 60, null), [60, 63, 67, 70]);
  assert.deepEqual(chordNotes(by("Sus2"), 60, null), [60, 62, 67]);
  assert.deepEqual(chordNotes(by("Sus4"), 60, null), [60, 65, 67]);
  assert.deepEqual(chordNotes(by("In key"), 60, CMIN), [60, 63, 67]); // C minor
  assert.deepEqual(chordNotes(by("In key"), 62, CMIN), [62, 65, 68]); // D diminished
  assert.deepEqual(chordNotes(by("In key"), 63, CMIN), [63, 67, 70]); // Eb major
  assert.deepEqual(chordNotes(by("In key"), 64, CMIN), [63, 67, 70]); // E snaps to Eb first
});

test("places, lengths and note numbers in command text", () => {
  assert.equal(beats(12), "0.25");
  assert.equal(beats(48), "1");
  assert.equal(beats(1), "0.020833");
  assert.equal(atText(0), "1:1");
  assert.equal(atText(TPBAR + TPB / 2), "2:1.5");
  assert.equal(atText(TPBAR - 1), "1:4.979167");
  assert.equal(idsText([0]), "1");
  assert.equal(idsText([4, 0, 1, 2]), "1-3,5");
  assert.equal(idsText([0, 1, 1]), "1,2");
  assert.equal(idsText([0, 2, 3, 4, 6, 7]), "1,3-5,7,8");
});

test("gestures: one roll line each", () => {
  const c = { track: "pad", where: "25" };
  assert.equal(gestureLine(c, { kind: "add", at: 0, midis: [24], len: 12, vel: 127 }), "roll pad 25 add 1:1 C1 len=0.25");
  assert.equal(gestureLine(c, { kind: "add", at: 252, midis: [60, 63, 67], len: 48, vel: 90, slide: true }),
    "roll pad 25 add 2:2.25 C4,D#4,G4 len=1 vel=90 slide");
  assert.equal(gestureLine(c, { kind: "move", ids: [1, 2], by: 24, pitch: 12 }), "roll pad 25 move 2,3 by=0.5 pitch=12");
  assert.equal(gestureLine(c, { kind: "move", ids: [1], by: 0, pitch: -1 }), "roll pad 25 move 2 pitch=-1");
  assert.equal(gestureLine(c, { kind: "move", ids: [1], by: 0, pitch: 0 }), null);
  assert.equal(gestureLine(c, { kind: "copy", ids: [0], by: 0, pitch: 0 }), "roll pad 25 copy 1 by=0");
  assert.equal(gestureLine(c, { kind: "vel", ids: [2, 0], vels: [90, 100] }), "roll pad 25 set 1,3 vel=100,90");
  assert.equal(gestureLine(c, { kind: "vel", ids: [0, 1, 2], vels: [80, 80, 80] }), "roll pad 25 set 1-3 vel=80");
  assert.equal(gestureLine(c, { kind: "pan", ids: [2, 0], vals: [-40, 25] }), "roll pad 25 set 1,3 pan=25,-40");
  assert.equal(gestureLine(c, { kind: "pan", ids: [0, 1], vals: [0, 0] }), "roll pad 25 set 1,2 pan=0");
  assert.equal(gestureLine(c, { kind: "fine", ids: [3], vals: [-15] }), "roll pad 25 set 4 fine=-15");
  assert.equal(gestureLine(c, { kind: "fine", ids: [], vals: [] }), null);
  assert.equal(gestureLine(c, { kind: "len", ids: [3], lens: [36] }), "roll pad 25 set 4 len=0.75");
  assert.equal(gestureLine(c, { kind: "notes", ids: [0, 1], midis: [26, 27] }), "roll pad 25 set 1,2 note=D1,D#1");
  assert.equal(gestureLine(c, { kind: "remove", ids: [3, 1] }), "roll pad 25 remove 2,4");
  assert.equal(gestureLine(c, { kind: "remove", ids: [] }), null);
  assert.equal(gestureLine(c, { kind: "slice", ids: [0], at: 96 }), "roll pad 25 slice 1 1:3");
  assert.equal(gestureLine(c, { kind: "flag", ids: [0, 1], flag: "mute" }), "roll pad 25 set 1,2 mute");
  assert.equal(gestureLine(c, { kind: "quantize", ids: "all", grid: 12, strength: 1, ends: false }), "roll pad 25 quantize all grid=0.25b");
  assert.equal(gestureLine(c, { kind: "quantize", ids: [0, 1], grid: 16, strength: 0.5, ends: true }), "roll pad 25 quantize 1,2 grid=0.333333b strength=50% len");
  assert.equal(gestureLine({ track: "lead", where: "9:3", index: 41 }, { kind: "bars", bars: 4 }), "roll lead 9:3 clip=41 bars 4");
});

test("audition level: a sample's peak plays at AUDITION_PEAK_DB", async () => {
  const { AUDITION_PEAK_DB, peakGain } = await import("../src/pianoroll/audition.ts");
  const loud = [new Float32Array([0.1, -0.9, 0.5]), new Float32Array([0.2, 0.3, -0.4])];
  const g = peakGain(loud, AUDITION_PEAK_DB);
  assert.ok(Math.abs(20 * Math.log10(Math.fround(0.9) * g) - AUDITION_PEAK_DB) < 1e-9);
  // two notes at once stay under -20 dBFS
  assert.ok(20 * Math.log10(2 * 0.9 * g) < -20);
  assert.equal(peakGain([new Float32Array(4)], -27), 1);
});

test("a key plays through the track's instrument, else the clip's sample", () => {
  const song = { tracks: [{ name: "keys", instrument: "a1" }, { name: "pad" }, { name: "bass", instrument: "" }] };
  assert.equal(auditionWay(song, "keys"), "instrument");
  assert.equal(auditionWay(song, "pad"), "sample");
  assert.equal(auditionWay(song, "bass"), "sample");
  assert.equal(auditionWay(song, "gone"), "sample");
  assert.equal(auditionWay(null, "keys"), "sample");
  // a layer track sounds through its children
  assert.equal(auditionWay({ tracks: [{ name: "lay", layer: [{ track: "keys" }] }] }, "lay"), "instrument");
});

test("sample previews connect to the speakers unless the window is muted", async () => {
  const g = globalThis as Record<string, unknown>;
  const asked: string[] = [];
  const connections: string[] = [];
  const node = (name: string) => ({
    name,
    gain: { value: 1, setTargetAtTime() {} },
    playbackRate: { value: 1 },
    buffer: null as unknown,
    connect(to: { name: string }) {
      connections.push(`${name}>${to.name}`);
      return to;
    },
    start() {
      connections.push(`${name} start`);
    },
    stop() {},
  });
  class FakeContext {
    state = "running";
    currentTime = 0;
    destination = node("speakers");
    resume() {}
    createBufferSource = () => node("source");
    createGain = () => node("gain");
    async decodeAudioData() {
      return { numberOfChannels: 1, getChannelData: () => new Float32Array([0.5, -0.5]) };
    }
  }
  g.AudioContext = FakeContext;
  g.window = {
    __TAURI_INTERNALS__: {
      invoke: async (cmd: string) => {
        asked.push(cmd);
        if (cmd === "audio_muted") return true;
        const b = new ArrayBuffer(16);
        new DataView(b).setFloat64(0, 60, true);
        return b;
      },
    },
  };
  const a = await import("../src/pianoroll/audition.ts");
  const settle = () => new Promise((r) => setTimeout(r, 20));

  // muted: the preview is built and starts, but nothing reaches the speakers
  a.playSample("kick");
  a.playNote("kick", 60);
  await settle();
  assert.deepEqual(connections.filter((c) => c.includes("speakers")), []);
  assert.equal(connections.filter((c) => c === "source start").length, 2);
  assert.equal(asked.filter((c) => c === "audio_muted").length, 1, "the page asks once");

  // the helper on its own
  const out = node("speakers");
  const src = node("gain");
  connections.length = 0;
  a.toSpeakers(src as unknown as AudioNode, out as unknown as AudioNode, true);
  assert.deepEqual(connections, []);
  a.toSpeakers(src as unknown as AudioNode, out as unknown as AudioNode, false);
  assert.deepEqual(connections, ["gain>speakers"]);
  delete g.AudioContext;
  delete g.window;
});

test("note tools: each entry is one roll command, on the selection or on all", () => {
  const c = { track: "pad", where: "25" };
  const line = (label: string, ids: number[] | "all", more: Partial<{ grid: number; amount: number; seed: number }> = {}) =>
    gestureLine(c, NOTE_TOOLS.find((n) => n.label === label)!.gesture({ ids, grid: 12, amount: 1, seed: 7, ...more }));
  assert.equal(line("Chop in 4", [0, 1]), "roll pad 25 chop 1,2 parts=4");
  assert.equal(line("Chop by snap", "all"), "roll pad 25 chop all grid=0.25b");
  assert.equal(line("Arp up", "all"), "roll pad 25 arp all dir=up rate=0.25b");
  assert.equal(line("Arp up-down", [2, 3, 4], { grid: 6 }), "roll pad 25 arp 3-5 dir=updown rate=0.125b");
  assert.equal(line("Arp random", "all"), "roll pad 25 arp all dir=random rate=0.25b seed=7");
  assert.equal(line("Strum down", "all"), "roll pad 25 strum all by=0.125 dir=down");
  assert.equal(line("Strum up", "all", { amount: 0 }), "roll pad 25 strum all by=0.0625 dir=up");
  assert.equal(line("Legato", [0, 2]), "roll pad 25 legato 1,3");
  assert.equal(line("Humanize", "all"), "roll pad 25 humanize all time=0.041667 vel=10 seed=7");
  assert.equal(line("Up an octave", "all"), "roll pad 25 transpose all oct=1");
  assert.equal(line("Down a semitone", [1]), "roll pad 25 transpose 2 pitch=-1");
  assert.equal(line("Flip pitch", "all"), "roll pad 25 flip all pitch");
  assert.equal(line("Flip time", [0, 1, 2]), "roll pad 25 flip 1-3 time");
  assert.equal(gestureLine(c, { kind: "transpose", ids: "all", semis: 0, octs: 0 }), null);
  assert.equal(gestureLine({ ...c, index: 2 }, { kind: "legato", ids: "all" }), "roll pad 25 clip=2 legato all");
  assert.equal(AMOUNTS.length, 3);
});

test("note tools: the selection follows notes that keep their place", () => {
  const notes = [note(0, 48, 60), note(48, 24, 64), note(96, 48, 67)];
  assert.deepEqual(followTool(notes, [0, 1], { kind: "transpose", ids: [0, 1], semis: 2, octs: -1 }), [{ start: 0, midi: 50 }, { start: 48, midi: 54 }]);
  assert.deepEqual(followTool(notes, [0, 2], { kind: "flip", ids: [0, 2], axis: "pitch" }), [{ start: 0, midi: 67 }, { start: 96, midi: 60 }]);
  assert.deepEqual(followTool(notes, [0, 1], { kind: "flip", ids: [0, 1], axis: "time" }), [{ start: 24, midi: 60 }, { start: 0, midi: 64 }]);
  assert.deepEqual(followTool(notes, [1], { kind: "legato", ids: [1] }), [{ start: 48, midi: 64 }]);
  assert.equal(followTool(notes, [0], { kind: "chop", ids: [0], parts: 2 }), null);
});

test("a clip reads its own key, else the section it starts in, else the song's", () => {
  const song = { song: { key: "C minor", sections: [{ bars: [1, 4] as [number, number], key: "E major" }, { bars: [5, 8] as [number, number] }] } };
  assert.equal(clipKey(song, { bars: [2, 3], key: "A minor" }), "A minor");
  assert.equal(clipKey(song, { bars: [2, 3] }), "E major");
  assert.equal(clipKey(song, { bars: [5, 6] }), "C minor");
  assert.equal(clipKey(song, { bars: [9, 9] }), "C minor");
});
