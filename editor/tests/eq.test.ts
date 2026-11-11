// Covers src/mixer/eq_model.ts: the eq's bands, its response curve (against the engine's measured
// response in tests/eq_response.json, written by dsp/tests/eq.rs), the graph's geometry, what a
// drag or the wheel sets and the command lines an edit sends.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import {
  BANDS, DB_HI, DB_LO, MODES, SR, analyserFloor, analyserPlace, bandDb, bandKey, bandText, bandsOf, butterQ, curvePoints, dbOf, dragTo,
  eqLine, fOf, freeBand, freqText, handle, hasGain, hasQ, hit, logFreqs, newBand, rbj, sections, totalDb, view, wheelQ, xOf, yOf,
  type Band, type Mode,
} from "../src/mixer/eq_model.ts";
import type { EffectParam } from "../src/mixer/knobs_model.ts";

const MODE_NAMES: Mode[] = ["bell", "lowshelf", "highshelf", "lowcut", "highcut", "notch"];

const band = (o: Partial<Band> = {}): Band => ({ n: 1, on: 1, mode: "bell", freq: 1000, gain: 0, q: 0.7071, slope: 24, used: true, ...o });

/** The eq's values as `knob_params` returns them: defaults as fx.rs declares them. */
function params(set: Record<string, number | string> = {}): EffectParam[] {
  const defaults: [string, number, string, number][] = [
    ["", 1000, "bell", 1], ["b2_", 80, "lowshelf", 0], ["b3_", 250, "bell", 0], ["b4_", 600, "bell", 0],
    ["b5_", 1500, "bell", 0], ["b6_", 3500, "bell", 0], ["b7_", 8000, "bell", 0], ["b8_", 12000, "highshelf", 0],
  ];
  const out: EffectParam[] = [];
  const one = (name: string, lo: number | null, hi: number | null, unit: string, def: number | string, auto: boolean) =>
    out.push({ name, lo, hi, unit, value: name in set ? set[name] : def, default: def, choices: unit === "choice" ? ["lowcut", "highcut", "bell", "lowshelf", "highshelf", "notch"] : [], auto });
  for (const [p, f, m, on] of defaults) {
    one(p + "mode", null, null, "choice", m, false);
    one(p + "freq", 20, 20000, "Hz", f, true);
    one(p + "gain", -24, 18, "dB", 0, true);
    one(p + "q", 0.1, 10, "", 0.7071, true);
    one(p + "slope", 12, 48, "", 24, false);
    one(p + "on", 0, 1, "", on, true);
  }
  return out;
}

// ---------------------------------------------------------------- bands

test("band 1 has the bare names, bands 2 to 8 repeat them with b2_ to b8_", () => {
  assert.equal(bandKey(1, "freq"), "freq");
  assert.equal(bandKey(1, "on"), "on");
  assert.equal(bandKey(2, "freq"), "b2_freq");
  assert.equal(bandKey(8, "slope"), "b8_slope");
  assert.equal(BANDS, 8);
});

test("a new eq is band 1 on at 1 kHz and seven bands that are not in use", () => {
  const b = bandsOf(params());
  assert.equal(b.length, 8);
  assert.deepEqual(b.map((x) => x.used), [true, false, false, false, false, false, false, false]);
  assert.deepEqual([b[0].mode, b[0].freq, b[0].gain, b[0].on], ["bell", 1000, 0, 1]);
  assert.equal(freeBand(b), 2);
});

test("a band is in use when it is on or its type, frequency, gain, Q or slope is not the default", () => {
  const b = bandsOf(params({ b3_on: 1, b5_freq: 2000, on: 0 }));
  assert.deepEqual(b.map((x) => x.used), [false, false, true, false, true, false, false, false]);
  // band 1 off with its other values at their defaults is the same as removed
  assert.equal(freeBand(b), 1);
  const all = bandsOf(params(Object.fromEntries([2, 3, 4, 5, 6, 7, 8].map((n) => [`b${n}_on`, 1]))));
  assert.equal(freeBand(all), null);
});

// ---------------------------------------------------------------- the response

test("a flat eq is flat and a band that is off adds nothing", () => {
  const flat = bandsOf(params());
  for (const f of logFreqs(30)) assert.ok(Math.abs(totalDb(flat, f)) < 1e-9);
  const off = band({ mode: "bell", gain: -12, on: 0 });
  assert.ok(Math.abs(totalDb([off], 1000)) < 1e-9);
  assert.ok(Math.abs(bandDb(off, 1000)) < 1e-9);
});

test("the bell reaches its gain at its frequency and is flat far away", () => {
  for (const g of [-24, -12, 3, 18]) {
    const b = band({ mode: "bell", freq: 1000, gain: g, q: 2 });
    assert.ok(Math.abs(bandDb(b, 1000) - g) < 1e-6, `${g}`);
    assert.ok(Math.abs(bandDb(b, 20)) < Math.abs(g) * 0.05 + 0.01);
  }
});

test("a shelf reaches its gain far past its frequency and a cut passes the other side", () => {
  const lo = band({ mode: "lowshelf", freq: 500, gain: 6, q: 0.7071 });
  assert.ok(Math.abs(bandDb(lo, 20) - 6) < 0.3);
  assert.ok(Math.abs(bandDb(lo, 18000)) < 0.1);
  const hi = band({ mode: "highshelf", freq: 4000, gain: -9, q: 0.7071 });
  assert.ok(Math.abs(bandDb(hi, 20000) + 9) < 1.3);
  assert.ok(Math.abs(bandDb(hi, 100)) < 0.1);
});

test("a cut is -3 dB at its frequency and falls by its slope", () => {
  for (const slope of [12, 24, 48]) {
    const lc = band({ mode: "lowcut", freq: 200, slope });
    const hc = band({ mode: "highcut", freq: 4000, slope });
    assert.ok(Math.abs(bandDb(lc, 200) + 3.01) < 0.05, `low cut ${slope}`);
    // the matched high cut is fitted above its frequency, so each section is up to 0.04 dB off here
    assert.ok(Math.abs(bandDb(hc, 4000) + 3.01) < 0.15, `high cut ${slope}`);
    // an octave and two octaves below a low cut: about slope and 2 * slope dB down
    const one = bandDb(lc, 100);
    const two = bandDb(lc, 50);
    assert.ok(Math.abs(two - one + slope) < slope * 0.1, `${slope}: ${one} ${two}`);
    assert.equal(sections(lc).length, slope / 12);
  }
});

test("the notch removes its frequency and leaves the far ends", () => {
  const n = band({ mode: "notch", freq: 1000, q: 3 });
  assert.ok(bandDb(n, 1000) < -60);
  assert.ok(Math.abs(bandDb(n, 30)) < 0.1);
  assert.ok(Math.abs(bandDb(n, 15000)) < 0.5);
});

test("bands add up in dB and a band half on is half way in the response", () => {
  const a = band({ n: 1, mode: "bell", freq: 300, gain: -6, q: 1 });
  const b = band({ n: 2, mode: "highshelf", freq: 5000, gain: 3 });
  for (const f of [60, 300, 1200, 9000]) assert.ok(Math.abs(totalDb([a, b], f) - (bandDb(a, f) + bandDb(b, f))) < 1e-9);
  const half = band({ mode: "bell", freq: 1000, gain: -12, q: 1, on: 0.5 });
  const full = band({ mode: "bell", freq: 1000, gain: -12, q: 1, on: 1 });
  // the engine blends the band's output with its input: at the centre 1 + 0.5 * (0.2512 - 1)
  const want = 20 * Math.log10(1 + 0.5 * (10 ** (-12 / 20) - 1));
  // (the matched bell's phase at its centre is not exactly 0, so the blend is not exactly this)
  assert.ok(Math.abs(bandDb(half, 1000) - want) < 1e-4);
  assert.ok(bandDb(half, 1000) > bandDb(full, 1000));
});

test("the filters are the engine's: the Butterworth Qs and a bell centre", () => {
  assert.ok(Math.abs(butterQ(1, 0) - Math.SQRT1_2) < 1e-12);
  assert.ok(Math.abs(butterQ(2, 0) - 1.3065629648763766) < 1e-12);
  assert.ok(Math.abs(butterQ(2, 1) - 0.5411961001461969) < 1e-12);
  // a bell with no gain is the identity: its numerator is its denominator
  const c = rbj("bell", 1000, 0, 1, SR);
  assert.ok(Math.abs(c.b0 - 1) < 1e-12 && Math.abs(c.b1 - c.a1) < 1e-12 && Math.abs(c.b2 - c.a2) < 1e-12);
  // the engine keeps a filter's frequency inside 5 Hz .. 0.49 of the sample rate
  assert.deepEqual(rbj("lp", 40000, 0, 1, SR), rbj("lp", 0.49 * SR, 0, 1, SR));
});

type Case = { name: string; bands: Omit<Band, "used">[]; freq: number[]; db: number[] };
const fixture = JSON.parse(readFileSync(join(import.meta.dirname, "eq_response.json"), "utf8")) as { sample_rate: number; cases: Case[] };

test("the page's curve is the engine's measured response for every band type", () => {
  assert.equal(fixture.sample_rate, SR);
  assert.ok(fixture.cases.length >= 15);
  const kinds = new Set<string>();
  let worst = 0;
  let compared = 0;
  for (const c of fixture.cases) {
    const bands: Band[] = c.bands.map((b) => ({ ...b, used: true }));
    for (const b of bands) if (b.on > 0) kinds.add(b.mode);
    c.freq.forEach((f, i) => {
      // very deep dips (a notch's centre) are below what a measured tone can show
      if (c.db[i] < -45) return;
      const d = Math.abs(totalDb(bands, f) - c.db[i]);
      worst = Math.max(worst, d);
      compared++;
      assert.ok(d < 0.01, `${c.name} at ${f.toFixed(0)} Hz: the page draws ${totalDb(bands, f).toFixed(3)} dB, the engine measures ${c.db[i]}`);
    });
  }
  console.log(`eq curve: ${compared} points against the engine, largest difference ${worst.toFixed(4)} dB`);
  assert.deepEqual([...kinds].sort(), [...MODE_NAMES].sort());
  assert.ok(compared > 500);
});

// ---------------------------------------------------------------- the graph

test("the axis runs 20 Hz to 20 kHz on a log scale and the dB axis top to bottom", () => {
  const v = view(400, 180);
  assert.equal(xOf(20, v), 0);
  assert.ok(Math.abs(xOf(20000, v) - 400) < 1e-9);
  assert.ok(Math.abs(xOf(632.4555320336759, v) - 200) < 1e-6);
  assert.ok(Math.abs(fOf(200, v) - 632.4555320336759) < 1e-6);
  assert.equal(fOf(-50, v), 20);
  assert.equal(yOf(DB_HI, v), 0);
  assert.equal(yOf(DB_LO, v), 180);
  assert.ok(Math.abs(dbOf(yOf(-7.5, v), v) + 7.5) < 1e-9);
  assert.equal(dbOf(-10, v), DB_HI);
});

test("the curve has a point across the graph and stays inside it", () => {
  const v = view(400, 180);
  const pts = curvePoints([band({ mode: "lowcut", freq: 1000, slope: 48 })], v, 100);
  assert.equal(pts.length, 100);
  assert.equal(pts[0][0], 0);
  assert.ok(Math.abs(pts[99][0] - 400) < 1e-9);
  for (const [, y] of pts) assert.ok(y >= 0 && y <= 180);
});

test("a handle sits at its frequency and gain; a cut or a notch sits on 0 dB", () => {
  const v = view(400, 180);
  const [x, y] = handle(band({ mode: "bell", freq: 1000, gain: -6 }), v);
  assert.ok(Math.abs(x - xOf(1000, v)) < 1e-9 && Math.abs(y - yOf(-6, v)) < 1e-9);
  assert.equal(handle(band({ mode: "lowcut", gain: -6 }), v)[1], yOf(0, v));
  assert.equal(handle(band({ mode: "notch", gain: -6 }), v)[1], yOf(0, v));
  assert.deepEqual(MODES.filter(hasGain), ["bell", "lowshelf", "highshelf"]);
  assert.deepEqual(MODES.filter(hasQ), ["bell", "lowshelf", "highshelf", "notch"]);
});

test("a click finds the nearest handle within 10 px, and nothing in empty space", () => {
  const v = view(400, 180);
  const a = band({ n: 1, freq: 200, gain: 0 });
  const b = band({ n: 2, freq: 220, gain: 0 });
  const c = band({ n: 3, freq: 5000, gain: 6, used: false });
  const [ax, ay] = handle(a, v);
  assert.equal(hit([a, b, c], ax - 1, ay, v), 1);
  assert.equal(hit([a, b, c], handle(b, v)[0] + 2, ay, v), 2);
  assert.equal(hit([a, b, c], 300, 20, v), null);
  // a band that is not in use has no handle
  assert.equal(hit([a, b, c], ...handle(c, v), v), null);
  // when two handles overlap, the one that is on wins
  const off = band({ n: 4, freq: 200, gain: 0, on: 0 });
  assert.equal(hit([off, a], ax, ay, v), 1);
});

test("a drag sets the frequency, and the gain for a band that has one, inside the ranges", () => {
  const v = view(400, 180);
  const d = dragTo(band({ mode: "bell" }), xOf(2000, v), yOf(-6, v), v);
  assert.ok(Math.abs(d.freq - 2000) < 2 && d.gain != null && Math.abs(d.gain + 6) < 0.1);
  // past the edges
  assert.deepEqual(dragTo(band({ mode: "bell" }), -40, 0, v), { freq: 20, gain: 18 });
  assert.deepEqual(dragTo(band({ mode: "bell" }), 900, 400, v), { freq: 20000, gain: -24 });
  // a cut or a notch has no gain to set
  assert.equal(dragTo(band({ mode: "highcut" }), xOf(2000, v), yOf(-6, v), v).gain, undefined);
  assert.equal(dragTo(band({ mode: "notch" }), xOf(2000, v), yOf(-6, v), v).gain, undefined);
  // the values are short enough for a command line
  const e = dragTo(band({ mode: "bell" }), 123.456, 77.7, v);
  assert.equal(e.freq, Number(e.freq.toPrecision(4)));
  assert.equal(e.gain, Math.round(e.gain! * 10) / 10);
});

test("the wheel doubles or halves Q over 8 notches and stops at 0.1 and 10", () => {
  assert.equal(wheelQ(1, -800), 2);
  assert.equal(wheelQ(1, 800), 0.5);
  assert.equal(wheelQ(1, 0), 1);
  assert.equal(wheelQ(9, -800), 10);
  assert.equal(wheelQ(0.12, 800), 0.1);
  assert.ok(wheelQ(1, -100) > 1 && wheelQ(1, 100) < 1);
});

test("a click on empty space makes a bell at that frequency and gain", () => {
  const v = view(400, 180);
  const n = newBand(xOf(3000, v), yOf(2, v), v);
  assert.equal(n.mode, "bell");
  assert.ok(Math.abs(n.freq - 3000) < 3 && Math.abs(n.gain - 2) < 0.1);
  assert.equal(newBand(10, 0, v).gain, 18);
});

// ---------------------------------------------------------------- text and commands

test("the readouts", () => {
  assert.equal(freqText(80), "80 Hz");
  assert.equal(freqText(1000), "1 kHz");
  assert.equal(freqText(2500), "2.5 kHz");
  assert.equal(bandText(band({ mode: "bell", freq: 250, gain: -3, q: 2 })), "Bell, 250 Hz, -3.0 dB, Q 2");
  assert.equal(bandText(band({ mode: "highcut", freq: 12000, slope: 48 })), "High cut, 12 kHz, 48 dB/oct");
  assert.equal(bandText(band({ mode: "notch", freq: 60, q: 8 })), "Notch, 60 Hz, Q 8");
});

test("each edit is one command line", () => {
  assert.equal(eqLine.add("lead", 2, { mode: "bell", freq: 1234, gain: -2.5 }), "eq lead add bell 1234Hz -2.5dB fx=2");
  assert.equal(eqLine.add("lead", 2, { mode: "lowcut", freq: 80, gain: 0 }), "eq lead add lowcut 80Hz fx=2");
  assert.equal(eqLine.move("lead", 1, 3, { freq: 440, gain: 1.5 }), "eq lead set 3 freq=440Hz gain=1.5dB fx=1");
  assert.equal(eqLine.move("lead", 1, 3, { freq: 440 }), "eq lead set 3 freq=440Hz fx=1");
  assert.equal(eqLine.q("lead", 1, 3, 2.5), "eq lead set 3 q=2.5 fx=1");
  assert.equal(eqLine.mode("lead", 1, 3, "notch"), "eq lead set 3 mode=notch fx=1");
  assert.equal(eqLine.slope("lead", 1, 3, 48), "eq lead set 3 slope=48 fx=1");
  assert.equal(eqLine.on("lead", 1, 3, false), "eq lead off 3 fx=1");
  assert.equal(eqLine.on("lead", 1, 3, true), "eq lead on 3 fx=1");
  assert.equal(eqLine.remove("lead", 1, 3), "eq lead remove 3 fx=1");
  assert.equal(eqLine.remove("lead 2", 1, 3), 'eq "lead 2" remove 3 fx=1');
});

test("the analyser behind the curve is the first spectrum effect on the track", () => {
  assert.equal(analyserPlace(["eq bell", "spectrum floor=-80dB", "spectrum"]), 2);
  assert.equal(analyserPlace(["eq", "comp"]), null);
  assert.equal(analyserPlace(undefined), null);
  assert.equal(analyserFloor("spectrum floor=-80dB fall=200ms"), -80);
  assert.equal(analyserFloor("spectrum fall=200ms"), -90);
});
