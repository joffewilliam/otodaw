// Tests for src/playlist/timing.ts, the window's copy of the model's timing math. The values come
// from music_model::timing itself: editor/model/tests/timing_table.rs writes tests/timing_table.json
// and fails when the file is out of date, so a change on either side shows here. Run: npm test.
import { test } from "node:test";
import assert from "node:assert/strict";
import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { Timing, timingOf, PLAIN } from "../src/playlist/timing.ts";

const here = path.dirname(fileURLToPath(import.meta.url));
type Row = {
  name: string; bpm: number; steady: boolean;
  tempo: { bar: number; bpm: number }[]; signature: { bar: number; num: number; den: number }[];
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
    const each = (key: keyof Row, f: (x: number) => number) => {
      for (const [x, want] of r[key] as [number, number][]) assert.equal(f(x), want, `${r.name}: ${String(key)}(${x})`);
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
