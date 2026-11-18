// The synth's parameters as `builtin_instrument` returns them (kind "synth"), written out from
// build_params in editor/instruments/src/synth/mod.rs: ids, names, units, ranges and steps (the
// page's steps are the engine's count minus one). The retired ids 128 and 129 are not listed, as
// the command leaves them out. Used by tests/synth.test.ts.
import type { Param } from "../src/rack/instrument_model.ts";

export function synthParams(): Param[] {
  const out: Param[] = [];
  const add = (name: string, unit: string, min: number, max: number, def: number, group: string, n = 0) =>
    out.push({ id: out.length, name, unit, min, max, default: def, steps: n ? n - 1 : 0, group });
  const sw = (name: string, def: boolean, group: string) => add(name, "", 0, 1, def ? 1 : 0, group, 2);
  for (let o = 0; o < 3; o++) {
    const n = "ABC"[o];
    const g = `Osc ${n}`;
    sw(`${n} on`, o === 0, g);
    add(`${n} mode`, "classic, wavetable", 0, 1, 0, g, 2);
    add(`${n} shape`, "sine, triangle, saw, square", 0, 3, 2, g, 4);
    add(`${n} table`, "Analog, Vowel, Talk, FM, Sync", 0, 4, 0, g, 5);
    add(`${n} position`, "", 0, 1, 0, g);
    add(`${n} pulse width`, "", 0.02, 0.98, 0.5, g);
    add(`${n} octave`, "", -4, 4, 0, g, 9);
    add(`${n} semitones`, "st", -24, 24, 0, g, 49);
    add(`${n} fine`, "cents", -100, 100, 0, g);
    add(`${n} level`, "", 0, 1, 0.8, g);
    add(`${n} pan`, "", -1, 1, 0, g);
    add(`${n} unison`, "voices", 1, 8, 1, g, 8);
    add(`${n} detune`, "cents", 0, 100, 20, g);
    add(`${n} spread`, "", 0, 1, 0.5, g);
    add(`${n} phase`, "", 0, 1, 0, g);
    sw(`${n} random phase`, true, g);
    add(`${n} FM from`, "none, A, B, C", 0, 3, 0, g, 4);
    add(`${n} FM amount`, "", 0, 1, 0, g);
  }
  add("Sub level", "", 0, 1, 0, "Sub");
  add("Sub octave", "", -2, -1, -1, "Sub", 2);
  add("Sub shape", "sine, square", 0, 1, 0, "Sub", 2);
  add("Noise level", "", 0, 1, 0, "Noise");
  add("Noise color", "", -1, 1, 0, "Noise");
  const modes = "off, low 12, band 12, high 12, notch, low 24, high 24, comb";
  add("Filter 1 type", modes, 0, 7, 5, "Filter 1", 8);
  add("Filter 1 cutoff", "Hz", 20, 20000, 20000, "Filter 1");
  add("Filter 1 resonance", "", 0, 1, 0, "Filter 1");
  add("Filter 1 drive", "dB", 0, 36, 0, "Filter 1");
  add("Filter 1 key tracking", "", 0, 1, 0, "Filter 1");
  add("Filter 1 envelope", "st", -96, 96, 0, "Filter 1");
  add("Filter 2 type", modes, 0, 7, 0, "Filter 2", 8);
  add("Filter 2 cutoff", "Hz", 20, 20000, 20000, "Filter 2");
  add("Filter 2 resonance", "", 0, 1, 0, "Filter 2");
  add("Filter 2 key tracking", "", 0, 1, 0, "Filter 2");
  add("Filter routing", "serial, parallel", 0, 1, 0, "Main", 2);
  add("Shaper", "off, soft, hard, fold, asymmetric", 0, 4, 0, "Shaper", 5);
  add("Shaper drive", "dB", 0, 36, 0, "Shaper");
  add("Shaper mix", "", 0, 1, 1, "Shaper");
  add("Gain", "dB", -60, 12, -6, "Main");
  add("Pan", "", -1, 1, 0, "Main");
  add("Velocity to level", "", 0, 1, 0.7, "Main");
  const env = [[1, 100, 1, 50], [1, 300, 0, 200], [1, 300, 0, 200]];
  ["Amp", "Envelope 2", "Envelope 3"].forEach((n, e) => {
    const g = e === 0 ? "Amp" : "Main";
    add(`${n} attack`, "ms", 0, 20000, env[e][0], g);
    add(`${n} decay`, "ms", 0, 20000, env[e][1], g);
    add(`${n} sustain`, "", 0, 1, env[e][2], g);
    add(`${n} release`, "ms", 0, 20000, env[e][3], g);
  });
  const sync = "off, 8 bars, 4 bars, 2 bars, 1 bar, 1/2, 1/4, 1/8, 1/16, 1/32, 1/2T, 1/4T, 1/8T, 1/16T, 1/4D, 1/8D";
  for (let l = 1; l <= 2; l++) {
    add(`LFO ${l} shape`, "sine, triangle, saw up, saw down, square, sample and hold, smooth random", 0, 6, 0, `LFO ${l}`, 7);
    add(`LFO ${l} rate`, "Hz", 0.01, 50, 2, `LFO ${l}`);
    add(`LFO ${l} sync`, sync, 0, 15, 0, `LFO ${l}`, 16);
    sw(`LFO ${l} retrigger`, true, `LFO ${l}`);
    add(`LFO ${l} phase`, "", 0, 1, 0, `LFO ${l}`);
  }
  const sources = "none, envelope 2, envelope 3, LFO 1, LFO 2, velocity, key, mod wheel, random, amp envelope, pitch bend, aftertouch, brightness, LFO 1 x mod wheel, LFO 2 x mod wheel";
  const targets = "none, pitch, A pitch, B pitch, C pitch, A level, B level, C level, A position, B position, C position, A FM, B FM, C FM, pulse width, filter 1 cutoff, filter 1 resonance, filter 2 cutoff, filter 2 resonance, shaper drive, filter 1 drive, amp level, pan, noise level, sub level, unison detune, LFO 1 rate, LFO 2 rate";
  for (let s = 1; s <= 8; s++) {
    add(`Mod ${s} source`, sources, 0, 14, 0, `Mod ${s}`, 15);
    add(`Mod ${s} target`, targets, 0, 27, 0, `Mod ${s}`, 28);
    add(`Mod ${s} amount`, "", -1, 1, 0, `Mod ${s}`);
  }
  sw("Mono", false, "Main");
  add("Voices", "", 1, 32, 16, "Main", 32);
  sw("Legato", true, "Main");
  add("Glide", "ms", 0, 5000, 0, "Main");
  sw("Glide only when legato", false, "Main");
  add("Bend range", "st", 0, 48, 2, "Main");
  add("Pitch bend", "", -1, 1, 0, "Main");
  add("Mod wheel", "", 0, 1, 0, "Main");
  add("Velocity to cutoff", "st", 0, 48, 0, "Main");
  add("Tune", "st", -24, 24, 0, "Main");
  sw("MPE", false, "Main");
  add("MPE bend range", "st", 0, 96, 48, "Main");
  if (out.length !== 134) throw new Error(`the synth has 134 parameter ids, the list has ${out.length}`);
  // retired: the command does not list them
  return out.filter((p) => p.id !== 128 && p.id !== 129);
}
