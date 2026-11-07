// Tests for src/onboarding/model.ts: the first-run wizard's steps and the Projects step's plan.
// Run: npm test (node --experimental-strip-types --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import { STEPS, back, canNext, canSkip, choiceOf, initial, next, planReady, readDone, repoPlan, shouldOpen, skip, type Facts } from "../src/onboarding/model.ts";

const none: Facts = { agentConnected: false, projectsReady: false };
const all: Facts = { agentConnected: true, projectsReady: true };

test("a failed onboarding status read keeps setup required", async () => {
  assert.equal(await readDone(async () => { throw new Error("unavailable"); }), false);
  assert.equal(await readDone(async () => true), true);
});

test("the steps run in the spec's order, agent first", () => {
  assert.deepEqual(STEPS, ["agent", "sounds", "device", "projects", "song"]);
  assert.equal(initial().step, "agent");
});

test("the agent step has no Skip and Next waits for a connected agent", () => {
  assert.equal(canSkip("agent"), false);
  assert.deepEqual(skip(initial()), initial());
  assert.deepEqual(next(initial(), none), initial());
  assert.equal(next(initial(), { ...none, agentConnected: true }).step, "sounds");
});

test("Sounds and Sound device can be skipped, and Next works without anything done", () => {
  for (const step of ["sounds", "device"] as const) {
    assert.equal(canSkip(step), true);
    assert.equal(canNext(step, none), true);
  }
  assert.equal(skip({ step: "sounds", done: false }).step, "device");
  assert.equal(skip({ step: "device", done: false }).step, "projects");
});

test("Projects has no Skip: Next needs a ready repository or Plain folder", () => {
  const s = { step: "projects" as const, done: false };
  assert.equal(canSkip("projects"), false);
  assert.deepEqual(skip(s), s);
  assert.deepEqual(next(s, none), s);
  assert.equal(next(s, { ...none, projectsReady: true }).step, "song");
});

test("the last step ends the wizard, and an ended wizard doesn't move", () => {
  const last = { step: "song" as const, done: false };
  const end = next(last, none);
  assert.deepEqual(end, { step: "song", done: true });
  assert.deepEqual(next(end, all), end);
  assert.deepEqual(back(end), end);
  assert.deepEqual(skip(end), end);
});

test("Back goes one step and stops at the first", () => {
  assert.deepEqual(back(initial()), initial());
  assert.equal(back({ step: "projects", done: false }).step, "device");
  // a full walk forward and back
  let s = initial();
  for (let i = 0; i < 4; i++) s = next(s, all);
  assert.equal(s.step, "song");
  for (let i = 0; i < 4; i++) s = back(s);
  assert.equal(s.step, "agent");
});

test("the wizard opens once, or when it is asked for again", () => {
  assert.equal(shouldOpen(false, false), true);
  assert.equal(shouldOpen(true, false), false);
  assert.equal(shouldOpen(true, true), true);
});

test("Projects: nothing chosen, nothing to do", () => {
  assert.deepEqual(repoPlan(null, { inside: false, own: false, top: null, remote: null }, true), { kind: "choose" });
  assert.equal(planReady(repoPlan(null, null, null)), false);
});

test("Projects: plain folder is ready at once", () => {
  const p = repoPlan("plain", null, null);
  assert.deepEqual(p, { kind: "plain" });
  assert.equal(planReady(p), true);
});

test("Projects: Git in a folder already inside a repository needs nothing", () => {
  const p = repoPlan("git", { inside: true, own: false, top: "D:/Music", remote: "https://github.com/me/x.git" }, false);
  assert.deepEqual(p, { kind: "ready", remote: "https://github.com/me/x.git" });
  assert.equal(planReady(p), true);
});

test("Projects: Git with GitHub connected makes the repository, without it the user or the agent does", () => {
  const empty = { inside: false, own: false, top: null, remote: null };
  assert.deepEqual(repoPlan("git", empty, true), { kind: "make-github" });
  assert.deepEqual(repoPlan("git", empty, false), { kind: "by-hand" });
  assert.equal(planReady(repoPlan("git", empty, true)), false);
  assert.equal(planReady(repoPlan("git", empty, false)), false);
  // the answers aren't in yet: wait
  assert.deepEqual(repoPlan("git", empty, null), { kind: "choose" });
  assert.deepEqual(repoPlan("git", null, true), { kind: "choose" });
});

test("the saved choice maps to the wizard's", () => {
  assert.equal(choiceOf(true), "git");
  assert.equal(choiceOf(false), "plain");
  assert.equal(choiceOf(null), null);
});
