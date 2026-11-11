// Tests for src/shell_model.ts: which keys an open menu leaves to the app's shortcuts.
// Run: npm test (node --experimental-strip-types --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import { escapeLightsTitle, leavesMenu, synthWindowsItem } from "../src/shell_model.ts";

const key = (k: string, ctrlKey = false, metaKey = false) => ({ key: k, ctrlKey, metaKey });

test("Ctrl and Meta keys close the menu and run the shortcut", () => {
  for (const k of ["z", "y", "n", "s", "Z"]) assert.equal(leavesMenu(key(k, true)), true, k);
  assert.equal(leavesMenu(key("z", false, true)), true);
});

test("plain keys, Alt and Shift stay with the menu", () => {
  for (const k of ["ArrowDown", "Enter", "Escape", "f", "Alt", "Shift"]) assert.equal(leavesMenu(key(k)), false, k);
});

test("pressing Ctrl alone does not close the menu", () => {
  assert.equal(leavesMenu(key("Control", true)), false);
  assert.equal(leavesMenu(key("Meta", false, true)), false);
});

test("Escape closes a menu opened by mouse and goes back to the bar for a keyboard one", () => {
  assert.equal(escapeLightsTitle(false), false);
  assert.equal(escapeLightsTitle(true), true);
});

test("View > Synth windows: off with no synth window, checked while they are shown", () => {
  assert.deepEqual(synthWindowsItem(0, true), { can: false, on: false });
  assert.deepEqual(synthWindowsItem(0, false), { can: false, on: false });
  assert.deepEqual(synthWindowsItem(2, true), { can: true, on: true });
  assert.deepEqual(synthWindowsItem(1, false), { can: true, on: false }, "hidden: no check mark, still clickable");
});
