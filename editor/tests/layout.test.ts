// Tests for src/layout_model.ts: swap, divider limits, save and restore, bad files.
// Run: npm test (node --experimental-strip-types --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  DIV, MAIN_MIN_H, MAIN_MIN_W, MIN_H, MIN_W, PANELS, VERSION,
  defaultLayout, dragDivider, fromFile, geometry, split, swap, toFile,
} from "../src/layout_model.ts";

const W = 1600, H = 800;

const divider = (g: ReturnType<typeof geometry>, kind: string, i = 0) => g.dividers.find((d) => d.kind === kind && d.i === i)!;

test("default layout: timeline main, piano roll, Changes and chat in the bottom row, Sound options right", () => {
  const L = defaultLayout();
  assert.equal(L.main, "timeline");
  assert.deepEqual(L.bottom, ["piano", "changes", "chat"]);
  assert.deepEqual(L.right, ["options"]);
});

test("geometry fills the workspace with no gaps but the dividers", () => {
  const g = geometry(defaultLayout(), W, H);
  const r = g.rects;
  assert.equal(r.timeline.x, 0);
  assert.equal(r.timeline.w + DIV + r.options.w, W);
  assert.equal(r.timeline.h + DIV + r.piano.h, H);
  assert.equal(r.options.h, H);
  // bottom row: piano | changes | chat, each divider DIV wide, ends at the left side's edge
  assert.equal(r.piano.x + r.piano.w + DIV, r.changes.x);
  assert.equal(r.changes.x + r.changes.w + DIV, r.chat.x);
  assert.equal(r.chat.x + r.chat.w, g.leftW);
  // one divider per row/column edge, one between each pair inside the bottom row
  assert.equal(g.dividers.filter((d) => d.kind === "bottom").length, 2);
  assert.equal(g.dividers.filter((d) => d.kind === "right").length, 0);
  assert.equal(g.dividers.length, 4);
});

test("swap trades places, including with the main area, and swaps back", () => {
  const L = defaultLayout();
  const s = swap(L, "chat", "timeline");
  assert.equal(s.main, "chat");
  assert.deepEqual(s.bottom, ["piano", "changes", "timeline"]);
  assert.deepEqual(L.bottom, ["piano", "changes", "chat"], "the old layout is not changed");
  const g = geometry(s, W, H);
  assert.deepEqual(g.rects.chat, geometry(L, W, H).rects.timeline);
  assert.deepEqual(swap(s, "timeline", "chat"), L);
  const t = swap(L, "options", "piano");
  assert.deepEqual(t.right, ["piano"]);
  assert.deepEqual(t.bottom, ["options", "changes", "chat"]);
  assert.deepEqual(swap(L, "chat", "chat"), L);
});

test("swap keeps the sizes with the places", () => {
  const L = defaultLayout();
  const s = swap(L, "piano", "chat");
  assert.deepEqual(s.bottomWidths, L.bottomWidths);
  assert.equal(geometry(s, W, H).rects.chat.w, geometry(L, W, H).rects.piano.w);
});

test("right column divider stops at the panel minimum and at the main area / bottom row minimum", () => {
  const L = defaultLayout();
  const g = geometry(L, W, H);
  const wide = geometry(dragDivider(L, g, W, H, "rightWidth", 0, -5000, 0), W, H);
  // the left side keeps room for three bottom panels side by side
  const leftMin = Math.max(MAIN_MIN_W, 3 * MIN_W + 2 * DIV);
  assert.equal(wide.leftW, leftMin);
  for (const id of ["piano", "changes", "chat"] as const) assert.ok(wide.rects[id].w >= MIN_W, id);
  const narrow = geometry(dragDivider(L, g, W, H, "rightWidth", 0, 5000, 0), W, H);
  assert.equal(narrow.rightW, MIN_W);
  assert.equal(divider(narrow, "rightWidth").rect.x, W - MIN_W - DIV);
});

test("bottom row divider stops at the panel minimum and the main area minimum", () => {
  const L = defaultLayout();
  const g = geometry(L, W, H);
  const tall = geometry(dragDivider(L, g, W, H, "bottomHeight", 0, 0, -5000), W, H);
  assert.equal(tall.mainH, MAIN_MIN_H);
  const short = geometry(dragDivider(L, g, W, H, "bottomHeight", 0, 0, 5000), W, H);
  assert.equal(short.bottomH, MIN_H);
});

test("a divider inside the bottom row moves only its two panels and stops at the minimum", () => {
  const L = defaultLayout();
  const g = geometry(L, W, H);
  const moved = geometry(dragDivider(L, g, W, H, "bottom", 0, 40, 0), W, H);
  assert.equal(moved.rects.piano.w, g.rects.piano.w + 40);
  assert.equal(moved.rects.changes.w, g.rects.changes.w - 40);
  assert.equal(moved.rects.chat.w, g.rects.chat.w);
  assert.equal(moved.rects.chat.x, g.rects.chat.x);
  const max = geometry(dragDivider(L, g, W, H, "bottom", 0, 5000, 0), W, H);
  assert.equal(max.rects.changes.w, MIN_W);
  assert.equal(max.rects.chat.w, g.rects.chat.w);
  const min = geometry(dragDivider(L, g, W, H, "bottom", 1, 5000, 0), W, H);
  assert.equal(min.rects.chat.w, MIN_W);
  assert.equal(min.rects.piano.w, g.rects.piano.w);
});

test("a small window shows sizes smaller but keeps what was set", () => {
  const L = { ...defaultLayout(), bottomHeight: 500, rightWidth: 600 };
  const g = geometry(L, 900, 400);
  assert.equal(g.mainH, MAIN_MIN_H);
  assert.equal(g.bottomH, 400 - DIV - MAIN_MIN_H);
  assert.equal(g.leftW, Math.max(MAIN_MIN_W, 3 * MIN_W + 2 * DIV));
  for (const id of PANELS) assert.ok(g.rects[id].w >= MIN_W && g.rects[id].h >= MIN_H, id);
  assert.equal(L.bottomHeight, 500);
  const big = geometry(L, W, H);
  assert.equal(big.bottomH, 500);
  assert.equal(big.rightW, 600);
});

test("split keeps every piece at the minimum when there is room", () => {
  assert.deepEqual(split(900, [0.9, 0.05, 0.05], 200), [500, 200, 200]);
  assert.equal(split(1000, [1, 2, 3], 10).reduce((a, b) => a + b, 0), 1000);
  assert.deepEqual(split(300, [1, 1, 1], 200), [100, 100, 100]);
});

test("save and restore give back the same layout", () => {
  let L = defaultLayout();
  L = swap(L, "chat", "timeline");
  L = dragDivider(L, geometry(L, W, H), W, H, "bottom", 1, -30, 0);
  L = dragDivider(L, geometry(L, W, H), W, H, "rightWidth", 0, 50, 0);
  const f = JSON.parse(JSON.stringify(toFile(L)));
  assert.equal(f.version, VERSION);
  const back = fromFile(f)!;
  assert.ok(back);
  assert.deepEqual(geometry(back, W, H), geometry(L, W, H));
  assert.equal(back.main, "chat");
});

test("bad or old files fall back (fromFile gives null)", () => {
  const good = toFile(defaultLayout());
  assert.ok(fromFile(good));
  const bad: unknown[] = [
    null, undefined, 3, "x", [],
    { ...good, version: 0 },
    { ...good, version: VERSION + 1 },
    { ...good, main: "notes" },
    { ...good, main: "chat" },
    { ...good, bottom: ["piano", "changes"] },
    { ...good, bottom: ["piano", "changes", "chat", "options"], right: [] },
    { ...good, bottom: ["piano", "piano", "chat"] },
    { ...good, bottom_widths: [0.5, 0.5] },
    { ...good, bottom_widths: [0.5, -0.1, 0.6] },
    { ...good, right_heights: [0] },
    { ...good, bottom_height: Number.NaN },
    { ...good, right_width: "330" },
    { ...good, bottom_height: 1e9 },
  ];
  for (const b of bad) assert.equal(fromFile(b), null, JSON.stringify(b));
  const { right_width: _, ...missing } = good;
  assert.equal(fromFile(missing), null);
});

test("shares from a file are normalised", () => {
  const f = { ...toFile(defaultLayout()), bottom_widths: [1, 1, 2] };
  assert.deepEqual(fromFile(f)!.bottomWidths, [0.25, 0.25, 0.5]);
});

test("the main area stays at least its minimum at the window's smallest size", () => {
  // the window's minimum inner size is 900 x 480; the bars above the workspace take up to 80 px
  const g = geometry(defaultLayout(), 900, 400);
  assert.ok(g.rects.timeline.w >= MAIN_MIN_W && g.rects.timeline.h >= MAIN_MIN_H);
});
