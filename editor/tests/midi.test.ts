import { test } from "node:test";
import assert from "node:assert/strict";
import { learnControls, mappingText, recordsMidi } from "../src/recording/midi_model.ts";

const tracks = [
  { name: "vox", kind: "track" },
  { name: "keys", kind: "track", instrument: "i1" },
  { name: "drums", kind: "group", instrument: "i2" },
];

test("a track records MIDI when it plays an instrument and an input is open", () => {
  assert.equal(recordsMidi(tracks, "keys", "Keystation"), true);
  assert.equal(recordsMidi(tracks, "keys", null), false);
  assert.equal(recordsMidi(tracks, "vox", "Keystation"), false);
  assert.equal(recordsMidi(tracks, "drums", "Keystation"), false);
  assert.equal(recordsMidi(tracks, "nope", "Keystation"), false);
});

test("learn offers the volume first, then the instrument's values", () => {
  assert.deepEqual(learnControls([]), [{ value: "volume", label: "Volume" }, { value: "pan", label: "Pan" }]);
  assert.deepEqual(learnControls([{ name: "Filter 1 cutoff" }]).map((c) => c.value), ["volume", "pan", "Filter 1 cutoff"]);
});

test("a mapping reads as its controller and what it moves", () => {
  assert.equal(mappingText({ port: "K", channel: 1, controller: 7, track: "keys", control: "volume" }), "CC 7 ch 1: keys Volume");
  assert.equal(mappingText({ port: "", channel: 0, controller: 74, track: "keys", control: "Filter 1 cutoff" }), "CC 74: keys Filter 1 cutoff");
});
