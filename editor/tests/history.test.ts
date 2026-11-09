// The undo history panel's rules (src/history/model.ts).
import { test } from "node:test";
import assert from "node:assert/strict";
import { atText, byText, rows, sameHistory, stepFrom, type History } from "../src/history/model.ts";
import { COMMANDS } from "../src/shortcuts_model.ts";
import { PANELS, defaultLayout, shown, show, toggle } from "../src/layout_model.ts";

const step = (what: string, who: string, time = "2026-11-08 14:05:09") => ({ what, who, time, agent: who.startsWith("agent:") });
const hist = (): History => ({
  current: 2,
  steps: [
    { what: "", who: "", time: "", agent: false },
    step("track add kick vol=-4", "user"),
    step("track set kick vol=-6", "agent:claude", "2026-11-08 14:06:40"),
    step("clip add kick 1-4", "user"),
  ],
});

test("each step has its name, who made it and when; the first is Start", () => {
  const r = rows(hist());
  assert.deepEqual(r.map((x) => x.name), ["Start", "track add kick vol=-4", "track set kick vol=-6", "clip add kick 1-4"]);
  assert.deepEqual(r.map((x) => x.by), ["", "You", "Agent claude", "You"]);
  assert.deepEqual(r.map((x) => x.at), ["", "14:05", "14:06", "14:05"]);
  assert.deepEqual(r.map((x) => x.agent), [false, false, true, false]);
});

test("the current step is marked and the steps after it can be redone", () => {
  const r = rows(hist());
  assert.deepEqual(r.map((x) => x.current), [false, false, true, false]);
  assert.deepEqual(r.map((x) => x.ahead), [false, false, false, true]);
  assert.deepEqual(r.map((x) => x.index), [0, 1, 2, 3]);
});

test("a step with no name says it is a change, and a long command is cut", () => {
  const h = hist();
  h.steps[1] = step("", "");
  h.steps[2] = step("x".repeat(200), "user");
  const r = rows(h);
  assert.equal(r[1].name, "A change");
  assert.equal(r[1].by, "");
  assert.equal(r[2].name.length, 90);
  assert.ok(r[2].name.endsWith("…"));
});

test("who and time read as plain words", () => {
  assert.equal(byText("user"), "You");
  assert.equal(byText("agent:codex"), "Agent codex");
  assert.equal(byText("agent"), "Agent");
  assert.equal(atText("not a time"), "");
});

test("the panel redraws only when the list changed", () => {
  assert.ok(sameHistory(hist(), hist()));
  const moved = hist();
  moved.current = 1;
  assert.ok(!sameHistory(hist(), moved));
  const longer = hist();
  longer.steps.push(step("undo", "user"));
  assert.ok(!sameHistory(hist(), longer));
  const renamed = hist();
  renamed.steps[2].who = "user";
  assert.ok(!sameHistory(hist(), renamed));
  assert.ok(!sameHistory(null, hist()));
});

test("arrow keys move one step and stop at both ends", () => {
  const h = hist();
  assert.equal(stepFrom(h, 2, 1), 3);
  assert.equal(stepFrom(h, 3, 1), 3);
  assert.equal(stepFrom(h, 0, -1), 0);
});

test("the panel opens from the View menu command and a shortcut in the one table", () => {
  const c = COMMANDS.find((x) => x.id === "view.history");
  assert.ok(c, "view.history is in the shortcut table");
  assert.equal(c!.area, "View");
  assert.equal(c!.key, "F8");
  assert.equal(COMMANDS.filter((x) => x.scope === "app" && x.key === "F8").length, 1, "no other app command has F8");
});

test("the history panel is hidden at first and shows in the right column", () => {
  assert.ok(PANELS.includes("history"));
  const L = defaultLayout();
  assert.ok(!shown(L, "history"));
  const on = toggle(L, "history");
  assert.ok(shown(on, "history"));
  assert.ok(on.right.includes("history"));
  assert.deepEqual(show(on, "history"), on);
});
