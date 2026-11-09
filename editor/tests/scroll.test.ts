import test from "node:test";
import assert from "node:assert/strict";
import { maxX0, page, thumb, x0At } from "../src/playlist/scroll_model.ts";

test("the thumb fills the track when the whole song is in view", () => {
  assert.deepEqual(thumb(1, 40, 17, 500), { left: 0, width: 500 });
});

test("the thumb's width is the share of the song in view, and it never gets smaller than a grab", () => {
  const t = thumb(1, 10, 101, 600);
  assert.ok(Math.abs(t.width - (600 * 10) / (maxX0(10, 101) - 1 + 10)) < 1e-9);
  assert.equal(t.left, 0);
  assert.equal(thumb(1, 1, 5000, 600).width, 24);
});

test("the thumb sits at the left at the start and at the right at the furthest view", () => {
  const end = 101, vis = 10, w = 600;
  const far = thumb(maxX0(vis, end), vis, end, w);
  assert.ok(Math.abs(far.left + far.width - w) < 1e-9);
  const mid = thumb(1 + (maxX0(vis, end) - 1) / 2, vis, end, w);
  assert.ok(Math.abs(mid.left - (w - mid.width) / 2) < 1e-9);
});

test("a view outside the range puts the thumb at the nearest end", () => {
  assert.equal(thumb(-5, 10, 101, 600).left, 0);
  const t = thumb(500, 10, 101, 600);
  assert.ok(Math.abs(t.left + t.width - 600) < 1e-9);
});

test("x0At is the inverse of thumb", () => {
  for (const x0 of [1, 7.5, 40, 91.5]) {
    const t = thumb(x0, 10, 101, 600);
    assert.ok(Math.abs(x0At(t.left, 10, 101, 600) - x0) < 1e-9, String(x0));
  }
});

test("x0At stays inside the song and ignores a track with nothing to scroll", () => {
  assert.equal(x0At(-50, 10, 101, 600), 1);
  assert.ok(Math.abs(x0At(5000, 10, 101, 600) - maxX0(10, 101)) < 1e-9);
  assert.equal(x0At(30, 40, 17, 500), 1);
  assert.equal(x0At(30, 10, 101, 0), 1);
});

test("a press on the track pages by a view, kept inside the song", () => {
  assert.ok(Math.abs(page(1, 10, 101, 1) - 10) < 1e-9);
  assert.equal(page(3, 10, 101, -1), 1);
  assert.equal(page(maxX0(10, 101) - 1, 10, 101, 1), maxX0(10, 101));
});
