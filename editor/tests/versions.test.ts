// Tests for src/versions/model.ts: the Versions list's order, row times, the picked row after the
// list reads again, arrow keys, the status line after a restore, and the Ctrl+S rule in shell.ts.
// Run: npm test (node --experimental-strip-types --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { commandById } from "../src/shortcuts_model.ts";
import { keepPicked, restoredNote, rows, step, timeLabel, type Version } from "../src/versions/model.ts";

const at = (y: number, mo: number, d: number, h: number, mi: number) => new Date(y, mo - 1, d, h, mi).getTime() / 1000;
const v = (hash: string, time: number, message = "Saved"): Version => ({ hash, time, when: "", message, who: "Music editor" });

test("the list is newest first, and versions of the same second keep their order", () => {
  const list = [v("a", 100), v("c", 300), v("b", 200), v("c2", 300)];
  assert.deepEqual(rows(list).map((x) => x.hash), ["c", "c2", "b", "a"]);
  assert.deepEqual(rows([]), []);
});

test("row times say today, yesterday, or the date", () => {
  const now = new Date(2026, 10, 7, 16, 30);
  assert.equal(timeLabel(at(2026, 11, 7, 14, 2), now), "Today 14:02");
  assert.equal(timeLabel(at(2026, 11, 7, 0, 0), now), "Today 00:00");
  assert.equal(timeLabel(at(2026, 11, 6, 23, 59), now), "Yesterday 23:59");
  assert.equal(timeLabel(at(2026, 11, 5, 9, 5), now), "5 Nov 2026 09:05");
  assert.equal(timeLabel(at(2025, 12, 31, 18, 0), now), "31 Dec 2025 18:00");
});

test("the picked version stays picked when the list reads again, else the newest", () => {
  const list = rows([v("old", 1), v("mid", 2), v("new", 3)]);
  assert.equal(keepPicked(list, null), "new");
  assert.equal(keepPicked(list, "mid"), "mid");
  assert.equal(keepPicked(list, "gone"), "new");
  assert.equal(keepPicked([], "mid"), null);
});

test("up and down move the pick and stop at the ends", () => {
  const list = rows([v("old", 1), v("mid", 2), v("new", 3)]);
  assert.equal(step(list, "new", 1), "mid");
  assert.equal(step(list, "mid", 1), "old");
  assert.equal(step(list, "old", 1), "old");
  assert.equal(step(list, "new", -1), "new");
  assert.equal(step(list, null, 1), "new");
  assert.equal(step([], null, 1), null);
});

test("the status line after a restore", () => {
  assert.equal(restoredNote({ before: "1a2b3c4", restored: "5d6e7f8", changed: true }, "Today 14:02"), "Restored the version from Today 14:02");
  assert.equal(restoredNote({ before: null, restored: "5d6e7f8", changed: true }, "5 Nov 2026 09:05"), "Restored the version from 5 Nov 2026 09:05");
  assert.equal(restoredNote({ before: null, restored: null, changed: false }, "Today 14:02"), "The song already is that version");
});

test("Ctrl+S does nothing while Save version is hidden", () => {
  // shell.ts needs Tauri, so read its source: the shortcut runs an item only when its menu shows it
  const src = fs.readFileSync(path.join(path.dirname(fileURLToPath(import.meta.url)), "../src/shell.ts"), "utf8");
  const lines = src.split("\n");
  const save = lines.find((l) => l.includes('label: "&Save version"'));
  assert.ok(save?.includes('cmd: "file.save"') && save.includes("show:"), "Save version has no command or no show rule");
  assert.equal(commandById("file.save")?.key, "Ctrl+S");
  const run = lines.find((l) => l.includes("runAfterFields(item)") && l.includes("enabled(item)"));
  assert.ok(run?.includes("visible(item)"), "the shortcut path ignores the menu's show rule");
});
