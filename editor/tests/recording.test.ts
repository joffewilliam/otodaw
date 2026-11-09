import { test } from "node:test";
import assert from "node:assert/strict";
import { barAt, channelOptions, escapeAction, meterLevel, parseBars, readPicks, recordTarget, startArgs, type Panel } from "../src/recording/model.ts";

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

test("a song with no tracks records on a new vocals track", () => {
  assert.deepEqual(recordTarget([], [], "", null), { track: "vocals", create: true });
});

test("the next free name is used when vocals is taken by something that can't take a recording", () => {
  const taken = [{ name: "vocals", kind: "track", instrument: "synth" }, { name: "vocals_2", kind: "return" }];
  assert.deepEqual(recordTarget(taken, [], "", null), { track: "vocals_3", create: true });
});

test("the track the user picked is used while it can take a recording", () => {
  const tracks = [{ name: "drums", kind: "track" }, { name: "gtr", kind: "track" }];
  const clips = [{ track: "drums" }, { track: "gtr" }];
  assert.deepEqual(recordTarget(tracks, clips, "gtr", null), { track: "gtr", create: false });
  // the pick is gone: a new track, the others have clips of their own
  assert.deepEqual(recordTarget(tracks, clips, "lost", null), { track: "vocals", create: true });
});

test("an instrument track takes MIDI only, so with no MIDI input the take goes elsewhere", () => {
  const tracks = [{ name: "synth", kind: "track", instrument: "s" }];
  assert.deepEqual(recordTarget(tracks, [], "synth", null), { track: "vocals", create: true });
  assert.deepEqual(recordTarget(tracks, [], "synth", "keys"), { track: "synth", create: false });
});

test("an audio track named vocals, then an empty audio track, are used before a new one", () => {
  const tracks = [{ name: "drums", kind: "track" }, { name: "empty", kind: "track" }, { name: "Vocals", kind: "track" }];
  const clips = [{ track: "drums" }, { track: "Vocals" }];
  assert.deepEqual(recordTarget(tracks, clips, "", null), { track: "Vocals", create: false });
  assert.deepEqual(recordTarget(tracks.slice(0, 2), clips, "", null), { track: "empty", create: false });
});

test("a bus or a group is never a recording target", () => {
  const tracks = [{ name: "vocals", kind: "group" }, { name: "b", kind: "return" }];
  assert.deepEqual(recordTarget(tracks, [], "b", null), { track: "vocals_2", create: true });
});

test("Esc closes the panel first, then cancels a running take, and leaves a dialog alone", () => {
  assert.equal(escapeAction({ panelOpen: true, recording: true, blocked: false }), "close");
  assert.equal(escapeAction({ panelOpen: true, recording: false, blocked: false }), "close");
  assert.equal(escapeAction({ panelOpen: false, recording: true, blocked: false }), "cancel");
  assert.equal(escapeAction({ panelOpen: false, recording: false, blocked: false }), null);
  assert.equal(escapeAction({ panelOpen: true, recording: true, blocked: true }), null);
});
