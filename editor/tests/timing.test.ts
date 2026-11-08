// Tests for src/playlist/timing.ts, the window's copy of the model's timing math. The values come
// from music_model::timing itself: editor/model/tests/timing_table.rs writes tests/timing_table.json
// and fails when the file is out of date, so a change on either side shows here. Run: npm test.
import { test } from "node:test";
import assert from "node:assert/strict";
import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { Timing, timingOf, PLAIN } from "../src/playlist/timing.ts";
import { beatAfter, clipSeconds, wavePieces } from "../src/playlist/model.ts";

const here = path.dirname(fileURLToPath(import.meta.url));
type Row = {
  name: string; bpm: number; steady: boolean;
  tempo: { bar: number; bpm: number; ramp?: boolean }[]; signature: { bar: number; num: number; den: number }[];
  beat_at: [number, number][]; bar_time: [number, number][]; bar_at_beat: [number, number][]; beat_time: [number, number][];
  bpm_at_beat: [number, number][]; time_beat: [number, number][]; time_bar: [number, number][]; bar_beats: [number, number][];
  sig_at_bar: [number, number, number][];
};
const table: Row[] = JSON.parse(fs.readFileSync(path.join(here, "timing_table.json"), "utf8"));

test("the timing math gives the model's numbers to the bit", () => {
  assert.ok(table.length >= 5);
  for (const r of table) {
    const t = new Timing(r.bpm, r.tempo, r.signature);
    assert.equal(t.steady, r.steady, r.name);
    // a ramp's seconds go through log1p and expm1, which JavaScript and Rust's C library may
    // round a bit apart: ramps match to 1e-12 relative, everything else to the bit
    const ramped = r.tempo.some((m) => m.ramp);
    const each = (key: keyof Row, f: (x: number) => number) => {
      for (const [x, want] of r[key] as [number, number][]) {
        const have = f(x);
        if (ramped) assert.ok(Math.abs(have - want) <= 1e-12 * Math.max(1, Math.abs(want)), `${r.name}: ${String(key)}(${x}) = ${have}, want ${want}`);
        else assert.equal(have, want, `${r.name}: ${String(key)}(${x})`);
      }
    };
    each("beat_at", (b) => t.beatAt(b));
    each("bar_time", (b) => t.barTime(b));
    each("bar_at_beat", (b) => t.barAtBeat(b));
    each("beat_time", (b) => t.beatTime(b));
    each("bpm_at_beat", (b) => t.bpmAtBeat(b));
    each("time_beat", (s) => t.timeBeat(s));
    each("time_bar", (s) => t.timeBar(s));
    each("bar_beats", (b) => t.barBeats(b));
    for (const [b, n, d] of r.sig_at_bar) assert.deepEqual(t.sigAtBar(b), [n, d], `${r.name}: sig_at_bar(${b})`);
  }
});

test("bar and beat places follow the signatures", () => {
  const t = new Timing(120, [], [{ bar: 3, num: 7, den: 8 }]);
  // bars 1-2 in 4/4 (8 beats), then 3.5-beat bars
  assert.deepEqual(t.at(8), [3, 1]);
  assert.deepEqual(t.at(11.5), [4, 1]);
  assert.deepEqual(t.at(11), [3, 4]);
  assert.deepEqual(t.at(11.49), [3, 4.49]);
  assert.deepEqual(PLAIN.at(9.5), [3, 2.5]);
  assert.deepEqual(PLAIN.at(15.9999999), [5, 1]);
});

test("frames: a steady song keeps the playlist's old formula", () => {
  const bpm = 140, sr = 48000, barFrames = (240 / bpm) * sr;
  const t = new Timing(bpm);
  for (const bar of [1, 2, 9.5, 37.25, 86]) {
    const p = (bar - 1) * 4;
    assert.equal(t.frameOfBeat(p, sr), Math.round((bar - 1) * barFrames));
  }
  // a tempo change: 8 bars at 120 = 16 s, then 60 bpm
  const c = new Timing(120, [{ bar: 9, bpm: 60 }]);
  assert.equal(c.frameOfBeat(32, sr), 16 * sr);
  assert.equal(c.frameOfBeat(34, sr), 18 * sr);
  assert.equal(c.beatOfFrame(18 * sr, sr), 34);
});

test("a song's timing is made once and follows its tables", () => {
  const s = { song: { bpm: 0 }, tempo: [{ bar: 5, bpm: 90 }] };
  const t = timingOf(s);
  assert.equal(t, timingOf(s));
  assert.equal(t.bpm, 120);
  assert.equal(t.bpmAtBeat(16), 90);
  assert.ok(timingOf({ song: { bpm: 140 } }).steady);
});

test("a clip that crosses a tempo change is drawn in pieces at each tempo", () => {
  // 120 bpm to bar 3 (beat 8), then 60 bpm to bar 5 (beat 16), then 240
  const t = new Timing(120, [{ bar: 3, bpm: 60 }, { bar: 5, bpm: 240 }]);
  // a clip from beat 4 to beat 20 crosses both
  const pieces = wavePieces(t, 4, 16);
  assert.deepEqual(pieces.map((x) => [x.a, x.b]), [[4, 8], [8, 16], [16, 20]]);
  assert.deepEqual(pieces.map((x) => x.secPerBar), [2, 4, 1]);
  assert.deepEqual(pieces.map((x) => x.sec0), [0, 2, 10]);
  // 2 s + 8 s + 1 s
  assert.equal(clipSeconds(t, 4, 16), 11);
  // 3 s after beat 4 is 1 s into the 60 bpm part: beat 9
  assert.equal(beatAfter(t, 4, 3), 9);
  assert.equal(beatAfter(t, 4, 10.5), 18);
  // a clip inside one tempo, and a song with no changes, are one piece at the start tempo
  assert.equal(wavePieces(t, 9, 3).length, 1);
  assert.deepEqual(wavePieces(new Timing(100), 0, 8), [{ a: 0, b: 8, sec0: 0, secPerBar: 2.4 }]);
  // a clip that starts on a change does not get an empty piece
  assert.deepEqual(wavePieces(t, 8, 4).map((x) => [x.a, x.b]), [[8, 12]]);
});

test("a tempo ramp: the exact integral, both ways, and waveform pieces that last their real seconds", () => {
  // 120 -> 180 over bars 1-8 (32 beats), then 180
  const t = new Timing(120, [{ bar: 9, bpm: 180, ramp: true }]);
  const k = 60 / 32;
  assert.ok(Math.abs(t.barTime(9) - (60 / k) * Math.log(1.5)) < 1e-12);
  assert.ok(Math.abs(t.bpmAtBeat(16) - 150) < 1e-12);
  assert.deepEqual(t.ramps(), [[0, 32]]);
  for (let i = 0; i < 200; i++) {
    const b = i * 0.23;
    assert.ok(Math.abs(t.timeBeat(t.beatTime(b)) - b) < 1e-9);
  }
  // a clip across the ramp's end: pieces a sixteenth long in the ramp, each its real seconds
  const pieces = wavePieces(t, 30, 4);
  assert.deepEqual(pieces.map((x) => x.a), [30, 30.25, 30.5, 30.75, 31, 31.25, 31.5, 31.75, 32]);
  for (const x of pieces) {
    assert.ok(Math.abs(x.sec0 - (t.beatTime(x.a) - t.beatTime(30))) < 1e-12);
    assert.ok(Math.abs((x.secPerBar * (x.b - x.a)) / 4 - (t.beatTime(x.b) - t.beatTime(x.a))) < 1e-12);
  }
  // after the ramp, one piece at 180
  assert.equal(pieces[pieces.length - 1].secPerBar, 240 / 180);
});
