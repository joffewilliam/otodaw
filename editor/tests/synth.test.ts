// Tests for src/synth/synth_model.ts and src/synth/wave.ts: the synth window's layout (every synth
// parameter has exactly one control), knob and bar maths, the curves its screens draw, the
// envelope handles, the keyboard and wheels, the track colour and the command lines.
// docs/editor.md, "Synth window". Run: npm test (node --experimental-strip-types --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  ENV, KEY_HI, KEY_LO, O, P, ROWS, RETIRED, amountBar, amountDrag, bendAt, bpmAt, choiceIndex, choiceLabels, choiceValue, ctlOf, dragPos, env,
  envDrag, envGeom, envHandles, fall, filterGain, freqAt, isBlack, keyLayout, knobAngle, knobPos, knobValue, labelOf, lfo, lfoHz, lfoValue, mm,
  osc, placed, presetChange, presetList, presetName, presetStep, renamedTo, shaperOut, subNoisePoints, syncBeats, trackColour, valueLines, velocityAt,
  wheelAt, wheelValue, xOfFreq, yOfDb, type SynthSong,
} from "../src/synth/synth_model.ts";
import { classicAt, oscPoints, tableAt, type Tables } from "../src/synth/wave.ts";
import { PALETTE } from "../src/mixer/model.ts";
import { synthParams } from "./synth_params.ts";

const params = synthParams();
const byId = new Map(params.map((p) => [p.id, p]));
const P_ = (id: number) => byId.get(id)!;
const near = (a: number, b: number, eps = 1e-6) => assert.ok(Math.abs(a - b) <= eps, `${a} is not ${b}`);

test("every synth parameter has exactly one control, the retired ones none", () => {
  const ids = placed().map((x) => x.id);
  const counts = new Map<number, number>();
  for (const id of ids) counts.set(id, (counts.get(id) ?? 0) + 1);
  for (const p of params) assert.equal(counts.get(p.id), 1, `${p.name} (${p.id}) is placed ${counts.get(p.id) ?? 0} times`);
  for (const id of ids) assert.ok(byId.has(id), `id ${id} is placed but is not a synth parameter`);
  for (const r of RETIRED) assert.ok(!ids.includes(r));
  assert.equal(ids.length, params.length);
});

test("the envelope knobs belong to their envelope", () => {
  for (const x of placed().filter((x) => x.env != null)) assert.equal(x.id, env(x.env!, x.id - 76 - x.env! * 4));
  assert.deepEqual(placed().filter((x) => x.env === 1).map((x) => P_(x.id).name), ["Envelope 2 attack", "Envelope 2 decay", "Envelope 2 sustain", "Envelope 2 release"]);
});

test("the ids name the parameters the engine has there", () => {
  assert.equal(P_(osc(1, O.POS)).name, "B position");
  assert.equal(P_(osc(2, O.FM)).name, "C FM amount");
  assert.equal(P_(P.F1_CUT).name, "Filter 1 cutoff");
  assert.equal(P_(P.ROUTING).name, "Filter routing");
  assert.equal(P_(P.VEL_AMP).name, "Velocity to level");
  assert.equal(P_(env(0, 3)).name, "Amp release");
  assert.equal(P_(lfo(1, 2)).name, "LFO 2 sync");
  assert.equal(P_(mm(7, 2)).name, "Mod 8 amount");
  assert.equal(P_(P.MPE_BEND_RANGE).name, "MPE bend range");
});

test("each parameter gets the control its values need", () => {
  assert.equal(ctlOf(P_(osc(0, O.ON))), "switch");
  assert.equal(ctlOf(P_(P.MONO)), "switch");
  assert.equal(ctlOf(P_(lfo(0, 3))), "switch");
  assert.equal(ctlOf(P_(osc(0, O.MODE))), "choice");
  assert.equal(ctlOf(P_(P.F1_TYPE)), "choice");
  assert.equal(ctlOf(P_(P.SUB_OCT)), "choice");
  assert.equal(ctlOf(P_(mm(3, 0))), "choice");
  assert.equal(ctlOf(P_(mm(3, 2))), "amount");
  assert.equal(ctlOf(P_(osc(0, O.SEMI))), "knob");
  assert.equal(ctlOf(P_(P.VOICES)), "knob");
  assert.equal(ctlOf(P_(env(2, 0))), "knob");
  // every switch, choice and amount sits where it is drawn as one
  for (const p of params) if (ctlOf(p) === "amount") assert.match(p.name, /^Mod \d amount$/);
});

test("choices: labels and values", () => {
  assert.deepEqual(choiceLabels(P_(P.SUB_OCT)), ["-2", "-1"]);
  assert.deepEqual(choiceLabels(P_(P.ROUTING)), ["serial", "parallel"]);
  assert.equal(choiceLabels(P_(P.GAIN)), null);
  const sync = P_(lfo(0, 2));
  assert.equal(choiceLabels(sync)![7], "1/8");
  assert.equal(choiceValue(sync, 7), 7);
  assert.equal(choiceIndex(sync, 7), 7);
  assert.equal(choiceValue(P_(P.SUB_OCT), 0), -2);
  assert.equal(choiceIndex(P_(P.SUB_OCT), -1), 1);
});

test("labels drop the section's part of the name", () => {
  assert.equal(labelOf("osc0", "A semitones"), "Semitones");
  assert.equal(labelOf("osc2", "C FM amount"), "FM amount");
  assert.equal(labelOf("f1", "Filter 1 key tracking"), "Key tracking");
  assert.equal(labelOf("f2", "Filter routing"), "Routing");
  assert.equal(labelOf("env", "Envelope 3 sustain"), "Sustain");
  assert.equal(labelOf("env", "Amp attack"), "Attack");
  assert.equal(labelOf("lfo1", "LFO 2 rate"), "Rate");
  assert.equal(labelOf("sub", "Noise color"), "Noise color");
  assert.equal(labelOf("voice", "Glide only when legato"), "Glide only when legato");
  assert.equal(labelOf("shaper", "Shaper mix"), "Mix");
});

test("knobs: positions, times on a curve, drags, wheel steps, angles", () => {
  const cut = P_(P.F1_CUT);
  near(knobPos(cut, 20), 0);
  near(knobPos(cut, 20000), 1);
  near(knobPos(cut, 632.4555), 0.5, 1e-4);
  near(knobValue(cut, 0.5), 632.4555, 1e-3);
  // times from 0 ms: the cube root, so 20 s at the top and 2.5 s at the middle
  const att = P_(env(0, 0));
  near(knobPos(att, 2500), 0.5);
  near(knobValue(att, 0.5), 2500);
  near(knobValue(att, knobPos(att, 37)), 37, 1e-9);
  near(knobPos(P_(P.GLIDE), 625), 0.5);
  // stepped values snap
  assert.equal(knobValue(P_(osc(0, O.SEMI)), 0.51), 0);
  assert.equal(knobValue(P_(osc(0, O.SEMI)), 0.53), 1);
  // 200 px for the whole turn, 2000 with Ctrl; up turns up
  near(dragPos(0.5, -100, false), 1);
  near(dragPos(0.5, 100, false), 0);
  near(dragPos(0.5, -100, true), 0.55);
  assert.equal(dragPos(0.9, -500, false), 1);
  // a wheel notch: one step, else 1% (0.2% with Ctrl)
  assert.equal(wheelValue(P_(osc(0, O.OCT)), 0, 1, false), 1);
  assert.equal(wheelValue(P_(osc(0, O.OCT)), 4, 1, false), 4);
  near(wheelValue(P_(osc(0, O.LEVEL)), 0.5, -1, false), 0.49);
  near(wheelValue(P_(osc(0, O.LEVEL)), 0.5, 1, true), 0.502);
  assert.equal(knobAngle(0), -135);
  assert.equal(knobAngle(0.5), 0);
  assert.equal(knobAngle(1), 135);
});

test("mod amount bars", () => {
  near(amountDrag(0, 50, 100, false), 1);
  near(amountDrag(0, -25, 100, false), -0.5);
  near(amountDrag(0, 50, 100, true), 0.1);
  assert.equal(amountDrag(0.8, 100, 100, false), 1);
  assert.deepEqual(amountBar(0), { left: 50, width: 0 });
  assert.deepEqual(amountBar(0.5), { left: 50, width: 25 });
  assert.deepEqual(amountBar(-1), { left: 0, width: 50 });
});

test("command lines and presets", () => {
  assert.deepEqual(valueLines("lead 2", [{ p: P_(env(0, 0)), v: 12.5 }, { p: P_(env(0, 2)), v: null }]), [
    'fx "lead 2" set instrument "Amp attack"=12.5',
    'fx "lead 2" set instrument "Amp sustain"=default',
  ]);
  assert.equal(presetChange("lead", "Warm pad"), 'fx lead set instrument preset="Warm pad"');
  assert.equal(presetChange("lead", ""), "fx lead set instrument preset=none");
  const presets = ["Bass", "Pad"];
  assert.deepEqual(presetList(presets), ["", "Bass", "Pad"]);
  assert.equal(presetStep(presets, "", 1), "Bass");
  assert.equal(presetStep(presets, "Pad", 1), "");
  assert.equal(presetStep(presets, "", -1), "Pad");
  assert.equal(presetStep(presets, "Gone", 1), "Bass");
  assert.equal(presetName(""), "Default");
  assert.equal(presetName("Pad"), "Pad");
});

test("filter curves", () => {
  const sr = 48000;
  const db = (g: number) => 20 * Math.log10(g);
  // off passes everything
  assert.equal(filterGain(0, 1000, 0.5, 123, sr), 1);
  // low 12: 1 at DC, 1/k at the cutoff, falling 12 dB an octave far above it
  near(filterGain(1, 1000, 0, 1, sr), 1, 1e-5);
  near(filterGain(1, 1000, 0, 1000, sr), 1 / 2, 1e-9);
  near(filterGain(1, 1000, 0.5, 1000, sr), 1 / (2 - 0.99), 1e-9);
  near(db(filterGain(1, 50, 0, 800, sr)) - db(filterGain(1, 50, 0, 1600, sr)), 12, 0.2);
  // band: 1 at the cutoff whatever the resonance; high: 0 at DC, 1 far above
  near(filterGain(2, 1000, 0.7, 1000, sr), 1, 1e-9);
  near(filterGain(3, 1000, 0, 0, sr), 0);
  near(filterGain(3, 100, 0, 20000, sr), 1, 1e-3);
  // notch: nothing at the cutoff, 1 at DC
  near(filterGain(4, 1000, 0, 1000, sr), 0, 1e-12);
  near(filterGain(4, 1000, 0, 0, sr), 1);
  // the ladder: comp / (1 + k) at DC, a peak at the cutoff with resonance up, 24 dB an octave
  const k = 3.9 * 0.8;
  near(filterGain(5, 1000, 0.8, 0, sr), (1 + k / 2) / (1 + k), 1e-9);
  near(filterGain(5, 1000, 0, 0, sr), 1);
  assert.ok(filterGain(5, 1000, 0.9, 1000, sr) > 3);
  near(db(filterGain(5, 50, 0, 800, sr)) - db(filterGain(5, 50, 0, 1600, sr)), 24, 0.4);
  // high 24: nothing at DC, 1 far above, 24 dB an octave below
  near(filterGain(6, 1000, 0, 0, sr), 0);
  near(filterGain(6, 100, 0, 20000, sr), 1, 1e-3);
  near(db(filterGain(6, 2000, 0, 125, sr)) - db(filterGain(6, 2000, 0, 62.5, sr)), 24, 0.4);
  // comb: flat with no resonance; peaks at the cutoff and its multiples, dips halfway between
  near(filterGain(7, 1000, 0, 777, sr), 1);
  const fb = 0.97 * 0.5;
  near(filterGain(7, 1000, 0.5, 2000, sr), Math.sqrt(1 - fb * fb) / (1 - fb), 1e-9);
  near(filterGain(7, 1000, 0.5, 1500, sr), Math.sqrt(1 - fb * fb) / (1 + fb), 1e-9);
  // the screen's scales
  near(xOfFreq(20), 0);
  near(xOfFreq(20000), 1);
  near(freqAt(xOfFreq(440)), 440, 1e-9);
  near(yOfDb(18), 0);
  near(yOfDb(-42), 100);
  near(yOfDb(0), 30);
});

test("shaper curve", () => {
  assert.equal(shaperOut(0, 24, 1, 0.7), 0.7);
  near(shaperOut(1, 0, 1, 0.5), Math.tanh(0.5));
  near(shaperOut(2, 20, 1, 0.5), 1);
  near(shaperOut(2, 20, 1, -0.5), -1);
  near(shaperOut(3, 0, 1, 1), 1);
  near(shaperOut(3, 6.0206, 1, 1), 0, 1e-4);
  near(shaperOut(4, 0, 1, 0), 0, 1e-6);
  // mix: half the shaped sound, half the dry
  near(shaperOut(2, 20, 0.5, 0.5), 0.75);
  near(shaperOut(1, 12, 0, 0.3), 0.3);
});

test("envelope screen and handles", () => {
  near(fall(0), 0);
  near(fall(1), 1, 1e-12);
  assert.ok(fall(0.2) > 0.7);
  const g = envGeom(0.5, 0.25, 0.6, 1);
  near(g.xa, ENV.x0 + ENV.a / 2);
  near(g.xd, g.xa + ENV.d / 4);
  near(g.xs, g.xd + ENV.hold);
  near(g.xr, g.xs + ENV.r);
  near(g.ys, ENV.base - (ENV.base - ENV.top) * 0.6);
  assert.deepEqual(envHandles(g), [[g.xa, ENV.top], [g.xd, g.ys], [g.xs, g.ys], [g.xr, ENV.base]]);
  // each handle gives back where it was put
  const [h0, h1, h2, h3] = envHandles(g);
  near(envDrag(0, g, h0[0], h0[1]).a!, 0.5);
  const d = envDrag(1, g, h1[0], h1[1]);
  near(d.d!, 0.25);
  near(d.s!, 0.6);
  assert.deepEqual(Object.keys(envDrag(2, g, h2[0], h2[1])), ["s"]);
  near(envDrag(3, g, h3[0], h3[1]).r!, 1);
  // past the ends: clamped
  assert.equal(envDrag(0, g, -50, 0).a, 0);
  assert.equal(envDrag(2, g, 0, -20).s, 1);
  assert.equal(envDrag(2, g, 0, 200).s, 0);
});

test("LFO shapes and rates", () => {
  near(lfoValue(0, 0.25), 1);
  near(lfoValue(1, 0), 0);
  near(lfoValue(1, 0.25), 1);
  near(lfoValue(1, 0.75), -1);
  near(lfoValue(2, 0), -1);
  near(lfoValue(3, 0), 1);
  assert.equal(lfoValue(4, 0.2), 1);
  assert.equal(lfoValue(4, 0.7), -1);
  // sample and hold holds through a cycle; smooth random joins the held values
  assert.equal(lfoValue(5, 1.1), lfoValue(5, 1.9));
  near(lfoValue(6, 1), lfoValue(5, 1));
  near(lfoValue(6, 2 - 1e-9), lfoValue(5, 2), 1e-6);
  assert.equal(syncBeats("off"), null);
  assert.equal(syncBeats("1 bar"), 4);
  assert.equal(syncBeats("8 bars"), 32);
  assert.equal(syncBeats("1/4"), 1);
  near(syncBeats("1/8T")!, 1 / 3);
  near(syncBeats("1/4D")!, 1.5);
  // every sync label the engine has is understood
  for (const l of choiceLabels(P_(lfo(0, 2)))!.slice(1)) assert.notEqual(syncBeats(l), null, l);
  assert.equal(lfoHz(3, "off", 120), 3);
  assert.equal(lfoHz(3, "1/4", 120), 2);
  assert.equal(lfoHz(3, "1 bar", 90), 0.375);
});

test("sub and noise screen", () => {
  const sub = subNoisePoints(1, -1, 0, 0, 0, 300);
  assert.equal(sub.length, 300);
  // one octave down: two cycles over the screen
  near(sub[0], 0);
  near(sub[150], 0, 1e-9);
  near(sub[38], Math.SQRT1_2 * Math.sin(2 * Math.PI * ((38 / 300) * 2)), 1e-9);
  const sq = subNoisePoints(0.5, -2, 1, 0, 0, 100);
  assert.equal(sq[10], 0.5 * Math.SQRT1_2);
  assert.equal(sq[60], -0.5 * Math.SQRT1_2);
  assert.ok(subNoisePoints(0, -1, 0, 0, 0).every((v) => v === 0));
  const noise = subNoisePoints(0, -1, 0, 1, 0);
  assert.ok(noise.some((v) => v > 0.2) && noise.some((v) => v < -0.2));
  // the same noise every time: the screen doesn't flicker on redraw
  assert.deepEqual(noise, subNoisePoints(0, -1, 0, 1, 0));
});

test("oscillator waves: classic shapes and tables", () => {
  near(classicAt(0, 0.5, 0.25), 1);
  near(classicAt(1, 0.5, 0), -1);
  near(classicAt(1, 0.5, 0.5), 1);
  near(classicAt(2, 0.5, 0), -1);
  near(classicAt(2, 0.5, 0.75), 0.5);
  assert.equal(classicAt(3, 0.25, 0.2), 1);
  assert.equal(classicAt(3, 0.25, 0.3), -1);
  const sine = oscPoints(0, 0, 0, 0, 0.5, [], 4);
  assert.equal(sine.length, 4);
  near(sine[0], 0);
  near(sine[1], 1);
  near(sine[3], -1);
  // the pulse width is kept to 0.02..0.98
  assert.deepEqual(oscPoints(0, 3, 0, 0, 0, [], 100).slice(0, 3), [1, 1, -1]);
  const tables: Tables = [{ name: "Up", frames: [[0, 0, 0, 0], [1, 1, -1, -1]] }];
  assert.deepEqual(oscPoints(1, 0, 0, 0, 0.5, tables, 4), [0, 0, 0, 0]);
  assert.deepEqual(oscPoints(1, 0, 0, 1, 0.5, tables, 4), [1, 1, -1, -1]);
  assert.deepEqual(oscPoints(1, 0, 0, 0.5, 0.5, tables, 4), [0.5, 0.5, -0.5, -0.5]);
  // between samples: straight lines, wrapping round at the end
  near(tableAt(tables[0].frames, 1, 0.125), 1);
  near(tableAt(tables[0].frames, 1, 0.875), 0);
  // a table that isn't loaded is silence
  assert.deepEqual(oscPoints(1, 0, 3, 0.5, 0.5, tables, 3), [0, 0, 0]);
});

test("keyboard and wheels", () => {
  const { white, black } = keyLayout(KEY_LO, KEY_HI);
  assert.equal(white.length, 36);
  assert.equal(black.length, 25);
  assert.equal(white[0], 36);
  assert.equal(white.at(-1), 96);
  assert.ok(isBlack(37) && isBlack(70) && !isBlack(40) && !isBlack(41));
  near(black[0].x, 1 / 36);
  assert.equal(black[0].key, 37);
  near(black[2].x, 4 / 36);
  assert.equal(velocityAt(0), 16);
  assert.equal(velocityAt(1), 127);
  assert.equal(velocityAt(2), 127);
  assert.equal(velocityAt(0.5), 72);
  assert.equal(bendAt(-40, 40), 1);
  assert.equal(bendAt(20, 40), -0.5);
  assert.equal(bendAt(400, 40), -1);
  near(wheelAt(0.5, -50, 100), 1);
  near(wheelAt(0.5, 25, 100), 0.25);
  assert.equal(wheelAt(0, 10, 100), 0);
});

test("track colour as the playlist shows it, and the tempo", () => {
  const song = {
    tracks: [
      { name: "drums", kind: "group" },
      { name: "kick", group: "drums" },
      { name: "lead", instrument: "s1" },
      { name: "pad", instrument: "s2", color: "#123456" },
      { name: "hat", group: "drums", color: "#abcdef" },
    ],
    plugins: {},
  } as unknown as SynthSong;
  assert.equal(trackColour(song, "drums"), PALETTE[0]);
  assert.equal(trackColour(song, "kick"), PALETTE[0]);
  assert.equal(trackColour(song, "hat"), "#abcdef");
  assert.equal(trackColour(song, "lead"), PALETTE[1]);
  assert.equal(trackColour(song, "pad"), "#123456");
  assert.equal(bpmAt(null, 0, 48000), 120);
  assert.equal(bpmAt({ ...song, song: { bpm: 96 } }, 0, 48000), 96);
  assert.equal(bpmAt({ ...song, song: { bpm: 96 }, tempo: [{ bar: 1, bpm: 140 }] } as unknown as SynthSong, 48000 * 1000, 48000), 140);
});

test("the screen is about 900 px tall at 1180 wide", () => {
  const h = ROWS.reduce((a, r) => a + r.h, 0);
  assert.ok(h > 600 && h < 760, `rows are ${h} px`);
});

test("a renamed track is found by its place in the track list", () => {
  assert.equal(renamedTo(["Bass", "Lead", "Pad"], ["Bass", "Solo", "Pad"], "Lead"), "Solo");
  assert.equal(renamedTo(["Bass", "Lead", "Pad"], ["Bass", "Lead", "Pad"], "Lead"), null); // still there
  assert.equal(renamedTo(["Bass", "Lead", "Pad"], ["Bass", "Pad"], "Lead"), null); // deleted
  assert.equal(renamedTo(["Bass", "Lead", "Pad"], ["Low", "Solo", "Pad"], "Lead"), null); // more changed
  assert.equal(renamedTo(["Bass", "Lead"], ["Bass", "Bass"], "Lead"), null);
  assert.equal(renamedTo([], ["Lead"], "Lead"), null);
});
