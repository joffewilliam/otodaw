import { test } from "node:test";
import assert from "node:assert/strict";
import { barAt, channelOptions, meterLevel, parseBars, readPicks, startArgs, type Panel } from "../src/recording/model.ts";

const panel = (p: Partial<Panel> = {}): Panel => ({ track: "vox", fromBar: 3, countIn: 1, loop: false, loopBars: "", punch: false, punchBars: "", ...p });

test("channel choices are single channels then pairs", () => {
  assert.deepEqual(channelOptions(1), ["1"]);
  assert.deepEqual(channelOptions(2), ["1", "2", "1-2"]);
  assert.deepEqual(channelOptions(4), ["1", "2", "3", "4", "1-2", "3-4"]);
  assert.deepEqual(channelOptions(0), ["1"]);
});

test("bar ranges read first and last bar", () => {
  assert.deepEqual(parseBars("5-8"), [5, 8]);
  assert.deepEqual(parseBars(" 9 "), [9, 9]);
  assert.equal(parseBars("8-5"), null);
  assert.equal(parseBars("0-2"), null);
  assert.equal(parseBars("x"), null);
});

test("start arguments follow loop and punch", () => {
  assert.deepEqual(startArgs(panel()), { ok: true, args: { track: "vox", fromBar: 3, punch: null, loopBars: null, countIn: 1 } });
  const l = startArgs(panel({ loop: true, loopBars: "5-8" }));
  assert.ok(l.ok && l.args.fromBar === 5 && JSON.stringify(l.args.loopBars) === "[5,8]");
  const p = startArgs(panel({ fromBar: 9, punch: true, punchBars: "6-7" }));
  assert.ok(p.ok && p.args.fromBar === 5 && JSON.stringify(p.args.punch) === "[6,7]");
  assert.deepEqual(startArgs(panel({ track: "" })), { ok: false, error: "Pick a track to record on." });
  assert.equal(startArgs(panel({ loop: true, loopBars: "x" })).ok, false);
  assert.equal((startArgs(panel({ countIn: 9 })) as { args: { countIn: number } }).args.countIn, 4);
});

test("the playhead bar and the meter", () => {
  assert.equal(barAt(0, 48000, 120), 1);
  assert.equal(barAt(96000, 48000, 120), 2);
  assert.equal(barAt(95999, 48000, 120), 1);
  assert.equal(meterLevel(0), 0);
  assert.equal(meterLevel(1), 1);
  assert.ok(Math.abs(meterLevel(0.1) - 2 / 3) < 1e-9);
});

test("stored picks survive bad text", () => {
  assert.deepEqual(readPicks(null), {});
  assert.deepEqual(readPicks("nope"), {});
  assert.deepEqual(readPicks('{"vox":{"device":null,"channels":"1"}}'), { vox: { device: null, channels: "1" } });
});
