// Tests for src/status_model.ts: the status line while samples build (docs/app_shell.md).
// Run: npm test (node --experimental-strip-types --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import { missingText, newVocalFailures, samplesText, vocalsShare, vocalsText } from "../src/status_model.ts";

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

const src = (name: string, status: string, error = "") => ({ name, status, words: 0, error });

test("vocals: the bar runs across the stages and never goes back", () => {
  const at = (status: string, progress: number) => vocalsShare([{ ...src("a", status), progress }]);
  assert.equal(vocalsShare([]), 0);
  assert.equal(at("downloading", 0.5), 0);
  assert.equal(at("separating", 0.5), 0.25);
  assert.equal(at("separating", 1), at("transcribing", 0));
  assert.equal(at("transcribing", 1), at("cutting", 0));
  assert.equal(at("cutting", 1), 1);
});

test("vocals: names the source being worked on, and how many wait", () => {
  assert.equal(vocalsText([src("a", "ready"), src("b", "separating"), src("c", "queued")]), "Separating b (1 more)");
  assert.equal(vocalsText([src("a", "transcribing")]), "Transcribing a");
  assert.equal(vocalsText([src("a", "downloading")]), "Downloading a");
  assert.equal(vocalsText([src("a", "cutting")]), "Cutting a");
  assert.equal(vocalsText([src("a", "queued")]), "Queued a");
});

test("vocals: nothing to say when no work is left", () => {
  assert.equal(vocalsText([]), "");
  assert.equal(vocalsText([src("a", "ready"), src("b", "failed", "x")]), "");
});

test("vocals: each failure is reported once", () => {
  const seen = new Set<string>();
  assert.deepEqual(newVocalFailures([src("a", "failed", "No audio"), src("b", "ready")], seen), ["a: No audio"]);
  assert.deepEqual(newVocalFailures([src("a", "failed", "No audio")], seen), []);
  // queued again and failed again is a new failure
  assert.deepEqual(newVocalFailures([src("a", "queued")], seen), []);
  assert.deepEqual(newVocalFailures([src("a", "failed", "Took too long.")], seen), ["a: Took too long."]);
});
