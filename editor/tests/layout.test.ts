// Tests for src/layout_model.ts: swap, divider limits, hide and show, save and restore, old and
// bad files. Run: npm test (node --experimental-strip-types --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  DEFAULT_HOME, DIV, MAIN_MIN_H, MAIN_MIN_W, MIN_H, MIN_W, PANELS, VERSION,
  defaultLayout, dragDivider, fromFile, geometry, hide, show, shown, split, swap, toFile, toggle,
} from "../src/layout_model.ts";
import type { Layout, PanelId } from "../src/layout_model.ts";

const W = 1600, H = 800;

const divider = (g: ReturnType<typeof geometry>, kind: string, i = 0) => g.dividers.find((d) => d.kind === kind && d.i === i)!;
const sum = (a: number[]) => a.reduce((p, q) => p + q, 0);
const near = (a: number[], b: number[]) => {
  assert.equal(a.length, b.length);
  a.forEach((v, i) => assert.ok(Math.abs(v - b[i]) < 1e-9, `${a} vs ${b}`));
};
const shownIds = (L: Layout) => PANELS.filter((id) => shown(L, id));
/** A file as the app wrote it before panels could hide. */
const oldFile = () => ({
  version: 1, main: "timeline", bottom: ["piano", "changes", "chat"], right: ["options"],
  bottom_widths: [0.26, 0.3, 0.44], right_heights: [1.0], bottom_height: 290.0, right_width: 330.0,
});

test("default layout hides Changes and the View toggle can restore it", () => {
  const L = defaultLayout();
  assert.equal(L.main, "timeline");
  assert.deepEqual(L.bottom, ["piano", "chat"]);
  assert.deepEqual(L.right, ["browser", "options"]);
  assert.deepEqual(shownIds(L), ["timeline", "piano", "chat", "options", "browser"]);
  assert.deepEqual(toggle(L, "changes").bottom, ["piano", "changes", "chat"]);
  assert.ok(!shown(L, "mixer") && !shown(L, "rack"), "the mixer and the channel rack start hidden");
});

const withChanges = () => show(defaultLayout(), "changes");

test("geometry fills the workspace with no gaps but the dividers", () => {
  const g = geometry(withChanges(), W, H);
  const r = g.rects;
  assert.equal(r.timeline!.x, 0);
  assert.equal(r.timeline!.w + DIV + r.options!.w, W);
  assert.equal(r.timeline!.h + DIV + r.piano!.h, H);
  assert.equal(r.browser!.h + DIV + r.options!.h, H);
  assert.equal(r.browser!.y, 0);
  assert.equal(r.options!.y, r.browser!.h + DIV);
  // bottom row: piano | changes | chat, each divider DIV wide, ends at the left side's edge
  assert.equal(r.piano!.x + r.piano!.w + DIV, r.changes!.x);
  assert.equal(r.changes!.x + r.changes!.w + DIV, r.chat!.x);
  assert.equal(r.chat!.x + r.chat!.w, g.leftW);
  // one divider per row/column edge, one between each pair inside the bottom row and the column
  assert.equal(g.dividers.filter((d) => d.kind === "bottom").length, 2);
  assert.equal(g.dividers.filter((d) => d.kind === "right").length, 1);
  assert.equal(g.dividers.length, 5);
  assert.equal(r.mixer, undefined, "a hidden panel has no place");
});

test("swap trades places, including with the main area, and swaps back", () => {
  const L = withChanges();
  const s = swap(L, "chat", "timeline");
  assert.equal(s.main, "chat");
  assert.deepEqual(s.bottom, ["piano", "changes", "timeline"]);
  assert.deepEqual(L.bottom, ["piano", "changes", "chat"], "the old layout is not changed");
  const g = geometry(s, W, H);
  assert.deepEqual(g.rects.chat, geometry(L, W, H).rects.timeline);
  assert.deepEqual(swap(s, "timeline", "chat"), L);
  const t = swap(L, "options", "piano");
  assert.deepEqual(t.right, ["browser", "piano"]);
  assert.deepEqual(t.bottom, ["options", "changes", "chat"]);
  assert.deepEqual(swap(L, "chat", "chat"), L);
});

test("swap keeps the sizes with the places", () => {
  const L = withChanges();
  const s = swap(L, "piano", "chat");
  assert.deepEqual(s.bottomWidths, L.bottomWidths);
  assert.equal(geometry(s, W, H).rects.chat!.w, geometry(L, W, H).rects.piano!.w);
});

test("a hidden panel doesn't swap", () => {
  const L = withChanges();
  assert.deepEqual(swap(L, "mixer", "timeline"), L);
  assert.deepEqual(swap(L, "chat", "rack"), L);
});

test("right column divider stops at the panel minimum and at the main area / bottom row minimum", () => {
  const L = withChanges();
  const g = geometry(L, W, H);
  const wide = geometry(dragDivider(L, g, W, H, "rightWidth", 0, -5000, 0), W, H);
  // the left side keeps room for three bottom panels side by side
  const leftMin = Math.max(MAIN_MIN_W, 3 * MIN_W + 2 * DIV);
  assert.equal(wide.leftW, leftMin);
  for (const id of ["piano", "changes", "chat"] as const) assert.ok(wide.rects[id]!.w >= MIN_W, id);
  const narrow = geometry(dragDivider(L, g, W, H, "rightWidth", 0, 5000, 0), W, H);
  assert.equal(narrow.rightW, MIN_W);
  assert.equal(divider(narrow, "rightWidth").rect.x, W - MIN_W - DIV);
});

test("bottom row divider stops at the panel minimum and the main area minimum", () => {
  const L = withChanges();
  const g = geometry(L, W, H);
  const tall = geometry(dragDivider(L, g, W, H, "bottomHeight", 0, 0, -5000), W, H);
  assert.equal(tall.mainH, MAIN_MIN_H);
  const short = geometry(dragDivider(L, g, W, H, "bottomHeight", 0, 0, 5000), W, H);
  assert.equal(short.bottomH, MIN_H);
});

test("a divider inside the bottom row moves only its two panels and stops at the minimum", () => {
  const L = withChanges();
  const g = geometry(L, W, H);
  const moved = geometry(dragDivider(L, g, W, H, "bottom", 0, 40, 0), W, H);
  assert.equal(moved.rects.piano!.w, g.rects.piano!.w + 40);
  assert.equal(moved.rects.changes!.w, g.rects.changes!.w - 40);
  assert.equal(moved.rects.chat!.w, g.rects.chat!.w);
  assert.equal(moved.rects.chat!.x, g.rects.chat!.x);
  const max = geometry(dragDivider(L, g, W, H, "bottom", 0, 5000, 0), W, H);
  assert.equal(max.rects.changes!.w, MIN_W);
  assert.equal(max.rects.chat!.w, g.rects.chat!.w);
  const min = geometry(dragDivider(L, g, W, H, "bottom", 1, 5000, 0), W, H);
  assert.equal(min.rects.chat!.w, MIN_W);
  assert.equal(min.rects.piano!.w, g.rects.piano!.w);
});

test("the divider between the browser and Sound options moves only those two", () => {
  const L = withChanges();
  const g = geometry(L, W, H);
  const moved = geometry(dragDivider(L, g, W, H, "right", 0, 0, 60), W, H);
  assert.equal(moved.rects.browser!.h, g.rects.browser!.h + 60);
  assert.equal(moved.rects.options!.h, g.rects.options!.h - 60);
  const low = geometry(dragDivider(L, g, W, H, "right", 0, 0, -5000), W, H);
  assert.equal(low.rects.browser!.h, MIN_H);
});

test("a small window shows sizes smaller but keeps what was set", () => {
  const L = { ...withChanges(), bottomHeight: 500, rightWidth: 600 };
  const g = geometry(L, 900, 400);
  assert.equal(g.mainH, MAIN_MIN_H);
  assert.equal(g.bottomH, 400 - DIV - MAIN_MIN_H);
  assert.equal(g.leftW, Math.max(MAIN_MIN_W, 3 * MIN_W + 2 * DIV));
  for (const id of shownIds(L)) assert.ok(g.rects[id]!.w >= MIN_W && g.rects[id]!.h >= MIN_H, id);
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

// ------------------------------------------------------------------ hide and show

test("hiding a panel takes it out of its row and the others fill the room", () => {
  const L = withChanges();
  const h = hide(L, "changes");
  assert.deepEqual(h.bottom, ["piano", "chat"]);
  assert.ok(!shown(h, "changes"));
  near(h.bottomWidths, [0.26 / 0.7, 0.44 / 0.7]);
  near([sum(h.bottomWidths)], [1]);
  const g = geometry(h, W, H);
  assert.equal(g.rects.piano!.w + DIV + g.rects.chat!.w, g.leftW);
  assert.equal(g.rects.changes, undefined);
  assert.deepEqual(L.bottom, ["piano", "changes", "chat"], "the old layout is not changed");
});

test("showing a panel puts it back where it was, at the size it had", () => {
  const L = withChanges();
  for (const id of ["piano", "changes", "chat"] as const) {
    const back = show(hide(L, id), id);
    assert.deepEqual(back.bottom, L.bottom, id);
    near(back.bottomWidths, L.bottomWidths);
    assert.deepEqual(back.home, {}, "the place is used up");
  }
  for (const id of ["browser", "options"] as const) {
    const back = show(hide(L, id), id);
    assert.deepEqual(back.right, L.right, id);
    near(back.rightHeights, L.rightHeights);
  }
});

test("a panel shown after others moved goes back to its place in the row, kept inside the row", () => {
  let L = hide(withChanges(), "chat");
  L = hide(L, "changes");
  assert.deepEqual(L.bottom, ["piano"]);
  L = show(L, "chat"); // its place was 2; the row has one panel
  assert.deepEqual(L.bottom, ["piano", "chat"]);
  near([sum(L.bottomWidths)], [1]);
  L = show(L, "changes");
  assert.deepEqual(L.bottom, ["piano", "changes", "chat"]);
  near([sum(L.bottomWidths)], [1]);
  assert.ok(L.bottomWidths.every((v) => v >= 0.1));
});

test("the panel in the main area can't be hidden; hide and show of one that is already so do nothing", () => {
  const L = withChanges();
  assert.deepEqual(hide(L, "timeline"), L);
  assert.deepEqual(show(L, "chat"), L);
  assert.deepEqual(hide(L, "mixer"), L);
  const s = swap(L, "chat", "timeline");
  assert.deepEqual(hide(s, "chat"), s, "chat is the main area now");
  assert.deepEqual(hide(s, "timeline").bottom, ["piano", "changes"], "the timeline sits in the bottom row now");
});

test("the mixer shows in the bottom row's first place and raises the row to a usable height once", () => {
  const L = withChanges();
  const m = show(L, "mixer");
  assert.deepEqual(m.bottom, ["mixer", "piano", "changes", "chat"]);
  assert.equal(m.bottomHeight, 400);
  near([sum(m.bottomWidths)], [1]);
  near([m.bottomWidths[0]], [DEFAULT_HOME.mixer.share]);
  assert.equal(L.bottomHeight, 290, "the old layout is not changed");
  // hide it, make the row lower, show it again: the user's height stays
  let n = hide(m, "mixer");
  n = { ...n, bottomHeight: 250 };
  assert.equal(show(n, "mixer").bottomHeight, 250);
  // a taller row stays as it is
  assert.equal(show({ ...L, bottomHeight: 520 }, "mixer").bottomHeight, 520);
});

test("the channel rack and the browser show in their default places", () => {
  const r = show(withChanges(), "rack");
  assert.deepEqual(r.bottom, ["rack", "piano", "changes", "chat"]);
  const b = show(hide(withChanges(), "browser"), "browser");
  assert.deepEqual(b.right, ["browser", "options"]);
  assert.deepEqual(toggle(withChanges(), "browser").right, ["options"]);
  assert.deepEqual(toggle(toggle(withChanges(), "mixer"), "mixer").bottom, ["piano", "changes", "chat"]);
});

test("a row or column with no panel takes no room and has no divider", () => {
  let L = withChanges();
  for (const id of ["piano", "changes", "chat"] as const) L = hide(L, id);
  let g = geometry(L, W, H);
  assert.equal(g.bottomH, 0);
  assert.equal(g.mainH, H, "the main area takes the bottom row's room");
  assert.equal(g.dividers.some((d) => d.kind === "bottomHeight" || d.kind === "bottom"), false);
  assert.equal(g.rects.timeline!.h, H);
  L = hide(hide(L, "browser"), "options");
  g = geometry(L, W, H);
  assert.equal(g.rightW, 0);
  assert.equal(g.leftW, W);
  assert.deepEqual(g.dividers, []);
  assert.deepEqual(g.rects.timeline, { x: 0, y: 0, w: W, h: H });
  // and the row comes back with its panel
  const back = geometry(show(L, "mixer"), W, H);
  assert.equal(back.rects.mixer!.w, back.leftW);
  assert.equal(back.bottomH, 400);
  assert.equal(back.mainH + DIV + back.bottomH, H);
});

test("the left side keeps room for the shown bottom panels, and fewer panels need less", () => {
  let L = show(show(withChanges(), "mixer"), "rack");
  assert.equal(L.bottom.length, 5);
  const wide = geometry(dragDivider(L, geometry(L, W, H), W, H, "rightWidth", 0, -5000, 0), W, H);
  assert.equal(wide.leftW, 5 * MIN_W + 4 * DIV);
  L = hide(hide(hide(L, "chat"), "changes"), "piano");
  const w2 = geometry(dragDivider(L, geometry(L, W, H), W, H, "rightWidth", 0, -5000, 0), W, H);
  assert.equal(w2.leftW, Math.max(MAIN_MIN_W, 2 * MIN_W + DIV));
});

// ------------------------------------------------------------------ files

test("save and restore give back the same layout", () => {
  let L = withChanges();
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

test("hidden and shown panels survive a restart", () => {
  let L = show(withChanges(), "mixer");
  L = hide(L, "browser");
  L = hide(L, "changes");
  const f = JSON.parse(JSON.stringify(toFile(L)));
  assert.deepEqual(f.hidden.map((h: { panel: string }) => h.panel), ["changes", "browser"]);
  const back = fromFile(f)!;
  assert.deepEqual(back.bottom, ["mixer", "piano", "chat"]);
  assert.deepEqual(back.right, ["options"]);
  assert.deepEqual(geometry(back, W, H), geometry(L, W, H));
  // the hidden panels come back where they were
  assert.deepEqual(show(back, "changes").bottom, ["mixer", "piano", "changes", "chat"]);
  assert.deepEqual(show(back, "browser").right, ["browser", "options"]);
  near(show(back, "browser").rightHeights, [0.6, 0.4]);
  // a second round trip changes nothing
  assert.deepEqual(toFile(back), toFile(L));
});

test("a panel that was never shown stays out of the file and hidden", () => {
  const f = toFile(withChanges());
  assert.deepEqual(f.hidden, []);
  const back = fromFile(f)!;
  assert.ok(!shown(back, "mixer") && !shown(back, "rack"));
  assert.deepEqual(back.home, {}, "so the mixer still gets its height on the first show");
  assert.equal(show(back, "mixer").bottomHeight, 400);
});

test("a layout file from before panels could hide still loads: browser shown above Sound options, mixer and rack hidden", () => {
  const L = fromFile(oldFile())!;
  assert.ok(L);
  assert.deepEqual(L.right, ["browser", "options"]);
  near(L.rightHeights, [0.6, 0.4]);
  assert.deepEqual(L.bottom, ["piano", "changes", "chat"]);
  assert.equal(L.main, "timeline");
  assert.ok(!shown(L, "mixer") && !shown(L, "rack"));
  assert.equal(L.bottomHeight, 290);
  assert.equal(L.rightWidth, 330);
  // a file with a moved panel loads the same way
  const moved = fromFile({ ...oldFile(), main: "chat", bottom: ["piano", "changes", "timeline"] })!;
  assert.equal(moved.main, "chat");
  assert.deepEqual(moved.right, ["browser", "options"]);
  // the old file with Sound options in the bottom row and nothing on the right
  const odd = fromFile({ ...oldFile(), bottom: ["piano", "changes", "chat", "options"], right: [], bottom_widths: [1, 1, 1, 1], right_heights: [] })!;
  assert.deepEqual(odd.right, ["browser"]);
  near(odd.rightHeights, [1]);
});

test("an original panel the file doesn't place or list as hidden is a bad file", () => {
  const f = oldFile();
  assert.equal(fromFile({ ...f, bottom: ["piano", "changes"], bottom_widths: [0.5, 0.5] }), null);
  const listed = fromFile({ ...f, bottom: ["piano", "changes"], bottom_widths: [0.5, 0.5], hidden: [{ panel: "chat", row: "bottom", i: 2, share: 0.44 }] })!;
  assert.ok(listed);
  assert.ok(!shown(listed, "chat"));
  assert.deepEqual(show(listed, "chat").bottom, ["piano", "changes", "chat"]);
});

test("hidden entries that don't read, or name a panel that is shown, are ignored", () => {
  const f = { ...oldFile(), right: ["browser", "options"], right_heights: [0.6, 0.4] };
  const bad = fromFile({
    ...f,
    hidden: [
      { panel: "mixer", row: "middle", i: 0, share: 0.5 },
      { panel: "rack", row: "bottom", i: -1, share: 0.5 },
      { panel: "chat", row: "bottom", i: 0, share: 0.5 }, // chat is shown
      { panel: "nothing", row: "bottom", i: 0, share: 0.5 },
      "x", null, 3,
    ],
  })!;
  assert.ok(bad);
  assert.ok(shown(bad, "chat"));
  assert.deepEqual(show(bad, "mixer").bottom[0], "mixer", "an unreadable place gives the default one");
  assert.deepEqual(show(bad, "rack").bottom[0], "rack");
  assert.equal(fromFile({ ...f, hidden: "yes" })!.bottom.length, 3);
});

test("bad or old files fall back (fromFile gives null)", () => {
  const good = toFile(withChanges());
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
    { ...good, bottom: ["piano", "changes", "nothing"] },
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
  const f = { ...toFile(withChanges()), bottom_widths: [1, 1, 2] };
  assert.deepEqual(fromFile(f)!.bottomWidths, [0.25, 0.25, 0.5]);
});

test("the main area stays at least its minimum at the window's smallest size", () => {
  // the window's minimum inner size is 900 x 480; the bars above the workspace take up to 80 px
  const g = geometry(withChanges(), 900, 400);
  assert.ok(g.rects.timeline!.w >= MAIN_MIN_W && g.rects.timeline!.h >= MAIN_MIN_H);
  let L = withChanges();
  for (const id of ["mixer", "rack"] as PanelId[]) L = show(L, id);
  const g2 = geometry(L, 900, 400);
  assert.ok(g2.rects.timeline!.w >= MAIN_MIN_W && g2.rects.timeline!.h >= MAIN_MIN_H);
});
