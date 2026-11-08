import { test } from "node:test";
import assert from "node:assert/strict";
import { sizeLabel, openedNote } from "../src/backups/model.ts";
import { consolidateLine } from "../src/playlist/model.ts";

test("sizes read as B, KB and MB", () => {
  assert.equal(sizeLabel(900), "900 B");
  assert.equal(sizeLabel(2048), "2 KB");
  assert.equal(sizeLabel(1.5 * 1024 * 1024), "1.5 MB");
});

test("the note after opening a backup says what happened", () => {
  assert.equal(openedNote(true, "Today 14:02"), "Opened the backup from Today 14:02");
  assert.equal(openedNote(false, "Today 14:02"), "The song already is that backup");
});

test("consolidate names the clips in order", () => {
  assert.equal(consolidateLine([7, 3, 12]), "consolidate clip=3,7,12");
});
