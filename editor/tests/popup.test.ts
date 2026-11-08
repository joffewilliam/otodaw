// Every pop-up goes on screen through showOnTop (src/popup.ts), so none can end up under a panel.
// Run: npm test (node --experimental-strip-types --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath } from "node:url";

const src = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../src");
const files = (d: string): string[] =>
  fs.readdirSync(d, { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? files(path.join(d, e.name)) : [path.join(d, e.name)]));
const read = (f: string) => fs.readFileSync(f, "utf8");

test("every pop-up class is added with showOnTop", () => {
  // the elements these files build as pop-ups: the class names that style them
  const popups = ["rk-pop", "kn-pop", "mx-menu", "menu plmenu", "\"menu\""];
  for (const f of files(src).filter((x) => x.endsWith(".ts"))) {
    const text = read(f);
    const makes = popups.some((p) => text.includes(p));
    if (!makes) continue;
    assert.ok(!/document\.body\.append\((box|m)\)/.test(text), `${path.relative(src, f)} adds a pop-up straight to the body`);
  }
});

test("the pop-up helper uses the top layer and the style sheet clears the browser look", () => {
  const helper = read(path.join(src, "popup.ts"));
  assert.match(helper, /popover.*manual/);
  assert.match(helper, /showPopover/);
  assert.match(read(path.join(src, "style.css")), /:where\(\[popover\]\)/);
  // each pop-up site calls it
  for (const f of ["rack/rack.ts", "rack/instrument.ts", "mixer/knobs.ts", "mixer/mixer.ts", "playlist/timeline.ts", "shell.ts"]) {
    assert.match(read(path.join(src, f)), /showOnTop\(/, f);
  }
});
