// Tests for the piano roll's controller lane in src/pianoroll/model.ts: the list of lanes, heights
// on screen, a drawn stroke and the one `roll ... lane` line each gesture sends.
// Run: npm test (node --experimental-strip-types --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import { LANES, bendValueAt, bendY, ctlChoices, ctlLabel, ctlLine, ctlStroke, gestureLine, laneFrac, laneValue, readCtl, type BendLane, type BendPoint } from "../src/pianoroll/model.ts";

const AT = { track: "lead", where: "9" };
const LANE: BendLane = { top: 100, h: 72, range: 127, low: true };
const pt = (beat: number, semis: number, shape: BendPoint["shape"] = "line"): BendPoint => ({ beat, semis, shape });

test("the lane switch has a controller lane", () => {
  assert.equal(LANES.at(-1)!.id, "ctl");
  assert.equal(LANES.at(-1)!.label, "Controller");
  assert.equal(laneFrac("ctl", 127), 1);
  assert.equal(laneValue("ctl", 0.5), 64);
});

test("lanes have plain names", () => {
  assert.equal(ctlLabel("cc1"), "Mod wheel");
  assert.equal(ctlLabel("cc74"), "Brightness");
  assert.equal(ctlLabel("cc33"), "CC 33");
  assert.equal(ctlLabel("pressure"), "Pressure");
  assert.equal(ctlLabel("pressure:60"), "Pressure C4");
  assert.equal(ctlLabel("vibrato:61"), "Vibrato C#4");
});

test("the list starts with the mod wheel and pressure and holds every CC once", () => {
  const list = ctlChoices([], null, "cc1").map((c) => c.name);
  assert.deepEqual(list.slice(0, 2), ["cc1", "pressure"]);
  for (let cc = 0; cc < 128; cc++) assert.equal(list.filter((n) => n === `cc${cc}`).length, 1);
  assert.equal(list.length, 129);
});

test("the list shows the lanes the clip has and the selected note's lanes", () => {
  const list = ctlChoices(["cc33", "expression:72"], 60, "cc1").map((c) => c.name);
  assert.ok(list.indexOf("cc33") < list.indexOf("cc0"));
  assert.ok(list.includes("expression:72"));
  for (const n of ["pressure:60", "expression:60", "brightness:60", "vibrato:60"]) assert.ok(list.includes(n), n);
});

test("the lane showing stays in the list when its note is no longer selected", () => {
  assert.ok(ctlChoices([], null, "vibrato:40").some((c) => c.name === "vibrato:40"));
});

test("a lane's points read from the clip, none when it has no such lane", () => {
  const raw = [{ lane: "cc1", points: [[0, 10], [2, 90, "hold"]] as [number, number, ("hold" | number)?][] }];
  assert.deepEqual(readCtl(raw, "cc1"), [pt(0, 10), pt(2, 90, "hold")]);
  assert.deepEqual(readCtl(raw, "cc2"), []);
  assert.deepEqual(readCtl(undefined, "cc1"), []);
});

test("a controller lane runs 0 at the bottom to 127 at the top, in whole steps", () => {
  assert.equal(bendY(LANE, 0), 100 + 72 - 3);
  assert.equal(bendY(LANE, 127), 100 + 3);
  assert.equal(bendValueAt(LANE, 100 + 72 - 3), 0);
  assert.equal(bendValueAt(LANE, 100 + 3), 127);
  assert.equal(bendValueAt(LANE, 100 + 36), 64);
  assert.equal(bendValueAt(LANE, 500), 0);
  assert.equal(bendValueAt(LANE, -500), 127);
});

test("a stroke replaces the points it passes over and leaves the others", () => {
  const base = [pt(0, 1), pt(1, 2, "hold"), pt(2, 3), pt(4, 4)];
  const out = ctlStroke(base, [{ beat: 0.5, semis: 50 }, { beat: 2.5, semis: 60 }]);
  assert.deepEqual(out, [pt(0, 1), pt(0.5, 50), pt(2.5, 60), pt(4, 4)]);
});

test("a stroke that goes back over a beat keeps the last value", () => {
  const out = ctlStroke([], [{ beat: 1, semis: 10 }, { beat: 2, semis: 20 }, { beat: 1, semis: 30 }]);
  assert.deepEqual(out, [pt(1, 30), pt(2, 20)]);
});

test("an empty stroke changes nothing", () => {
  const base = [pt(1, 2)];
  assert.equal(ctlStroke(base, []), base);
});

test("the whole lane goes as one command line", () => {
  assert.equal(ctlLine(AT, "cc1", [pt(0, 0), pt(1.5, 64, 0.25), pt(4, 127, "hold")]), "roll lead 9 lane cc1 points 0,0 1.5,64,0.25 4,127,hold");
  assert.equal(ctlLine(AT, "pressure:60", []), "roll lead 9 lane pressure:60 clear");
  assert.equal(gestureLine(AT, { kind: "ctl", lane: "cc11", points: [pt(1, 2)] }), "roll lead 9 lane cc11 points 1,2");
});
