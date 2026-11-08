// Tests for src/status_model.ts: the status line while samples build (docs/app_shell.md).
// Run: npm test (node --experimental-strip-types --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import { missingText, samplesText } from "../src/status_model.ts";

test("the count shows while samples build", () => {
  assert.equal(samplesText(true, 55, 56, []), "Loading samples 55 of 56");
  assert.equal(samplesText(true, 0, 3, ["hats"]), "Loading samples 0 of 3");
});

test("a finished pass names the missing samples", () => {
  assert.equal(samplesText(true, 56, 56, ["hats"]), "Missing sample: hats");
  assert.equal(samplesText(true, 56, 56, ["hats", "kick"]), "Missing sample: hats, kick");
  assert.equal(samplesText(true, 56, 56, []), "");
  assert.equal(samplesText(true, 56, 56, undefined), "");
});

test("no song, no line", () => {
  assert.equal(samplesText(false, 1, 56, ["hats"]), "");
  assert.equal(missingText([]), "");
});
