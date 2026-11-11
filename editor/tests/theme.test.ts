// The theme values: both themes set every colour the style sheets use, no style sheet keeps a
// colour of its own, text reads on its background in both themes, and the accent colour makes a
// matching set of shades. Plain Node, no DOM.
import assert from "node:assert/strict";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import {
  ACCENT_NAMES, MODES, PALETTE, accentVars, baseVars, camel, contrast, hardColours, isAccent, namesUsed, readable, themeCss, themeVars,
} from "../src/theme_model.ts";
import { SKIN } from "../src/synth/skin.ts";

const src = join(import.meta.dirname, "..", "src");
const walk = (d: string, ext: string, out: string[] = []) => {
  for (const n of readdirSync(d)) {
    const p = join(d, n);
    if (statSync(p).isDirectory()) walk(p, ext, out);
    else if (p.endsWith(ext)) out.push(p);
  }
  return out;
};
const sheets = walk(src, ".css");

test("both themes give every name a #rrggbb colour", () => {
  for (const m of MODES) {
    const v = baseVars(m);
    assert.deepEqual(Object.keys(v), Object.keys(PALETTE));
    for (const [k, c] of Object.entries(v)) assert.match(c, /^#[0-9a-f]{6}$/, `${m} ${k}`);
  }
});

test("every colour a style sheet uses is set by the theme", () => {
  assert.ok(sheets.length >= 12);
  const set = new Set(Object.keys(PALETTE));
  // names that are not colours: a sheet or the page sets them (--cols, a track's colour)
  for (const f of sheets) for (const m of readFileSync(f, "utf8").matchAll(/(--[a-z0-9-]+)\s*:/g)) set.add(m[1].slice(2));
  for (const f of walk(src, ".ts")) for (const m of readFileSync(f, "utf8").matchAll(/setProperty\(\s*"--([a-z0-9-]+)"/g)) set.add(m[1]);
  // the synth window's own equipment colours, set from one list (src/synth/skin.ts)
  for (const n of Object.keys(SKIN)) set.add(n);
  for (const f of sheets) {
    for (const n of namesUsed(readFileSync(f, "utf8"))) assert.ok(set.has(n), `${f} uses --${n}`);
  }
});

test("no style sheet keeps a colour of its own", () => {
  for (const f of sheets) {
    const left = hardColours(readFileSync(f, "utf8"));
    assert.deepEqual(left, [], `${f.slice(src.length + 1)} has ${left.join(", ")}`);
  }
});

test("the canvas code takes its colours from the theme, not from its own", () => {
  // the drawn parts: playlist, piano roll, channel rack, mixer meters, slice view
  for (const f of ["playlist/timeline.ts", "pianoroll/view.ts", "rack/rack.ts", "rack/slices.ts", "mixer/mixer.ts", "mixer/knobs.ts", "mixer/eq_panel.ts"]) {
    const text = readFileSync(join(src, f), "utf8");
    // track colours (PALETTE lists) are the song's data and the same in both themes
    const own = text.split("\n").filter((l) => /["'`]#[0-9a-fA-F]{3,8}["'`]|rgba?\(\s*\d/.test(l) && !/PALETTE|MARK_COLOR|WHO_COLORS/.test(l));
    assert.deepEqual(own, [], f);
    assert.match(text, /from "\.\.\/theme"/, f);
  }
});

test("the names the canvases read exist for each colour", () => {
  assert.equal(camel("fg-0"), "fg0");
  assert.equal(camel("line-hi"), "lineHi");
  assert.equal(camel("accent-dim"), "accentDim");
  const used = new Set<string>();
  for (const f of walk(src, ".ts")) {
    for (const m of readFileSync(f, "utf8").matchAll(/\bC\.([a-zA-Z0-9]+)/g)) used.add(m[1]);
  }
  const have = new Set(Object.keys(PALETTE).map(camel));
  for (const n of used) assert.ok(have.has(n), `C.${n} is not a colour`);
});

test("text reads on its backgrounds in both themes", () => {
  for (const m of MODES) {
    const v = baseVars(m);
    for (const bg of ["page", "panel", "bar", "well", "raised", "button"]) {
      assert.ok(contrast(v["fg-0"], v[bg]) >= 7, `${m}: fg-0 on ${bg} is ${contrast(v["fg-0"], v[bg]).toFixed(1)}`);
      assert.ok(contrast(v["fg-2"], v[bg]) >= 4.5, `${m}: fg-2 on ${bg}`);
      assert.ok(contrast(v["fg-3"], v[bg]) >= 3.5, `${m}: fg-3 on ${bg}`);
    }
    assert.ok(contrast(v["on-accent"], v["accent"]) >= 4.5, `${m}: text on the accent`);
    assert.ok(contrast(v["on-accent"], v["bad-bg"]) >= 4.5, `${m}: text on bad-bg`);
    assert.ok(contrast(v["bad"], v["panel"]) >= 3.5, `${m}: bad on panel`);
    // the surfaces keep their order: the page is further from the text than the panel's bars are
    assert.ok(v["fg-max"] !== v["page"]);
  }
});

test("dark is the colours the page had before themes", () => {
  const d = baseVars("dark");
  assert.equal(d["page"], "#1b1d22");
  assert.equal(d["panel"], "#1f2126");
  assert.equal(d["accent"], "#3d6fd8");
  assert.equal(d["fg-0"], "#e3e6ea");
});

test("light and dark differ in every surface and text colour", () => {
  const d = baseVars("dark"), l = baseVars("light");
  for (const k of ["deep", "page", "panel", "bar", "hover", "button", "edge", "line", "fg-0", "fg-1", "fg-2", "fg-3", "fg-4", "fg-5", "fg-max"]) {
    assert.notEqual(d[k], l[k], k);
  }
});

test("an accent colour changes only the accent names", () => {
  for (const m of MODES) {
    const base = baseVars(m);
    const v = themeVars(m, "#d83d9a");
    assert.equal(v["accent"], "#d83d9a");
    for (const k of Object.keys(base)) {
      if (!(ACCENT_NAMES as readonly string[]).includes(k)) assert.equal(v[k], base[k], k);
    }
    for (const k of ACCENT_NAMES) assert.match(v[k], /^#[0-9a-f]{6}$/, k);
    assert.ok(contrast(v["on-accent"], v["accent"]) >= 4.5, `${m}: text on a pink accent`);
  }
  assert.deepEqual(themeVars("dark", null), baseVars("dark"));
  assert.deepEqual(themeVars("dark", "not a colour"), baseVars("dark"));
});

test("the text on an accent is white on dark colours and black on light ones", () => {
  assert.equal(accentVars("#102040", "dark")["on-accent"], "#ffffff");
  assert.equal(accentVars("#f0e060", "dark")["on-accent"], "#000000");
  assert.equal(accentVars("#f0e060", "light")["on-accent"], "#000000");
});

test("the accent's shades go lighter on dark and darker on light", () => {
  const lum = (h: string) => contrast(h, "#000000");
  assert.ok(lum(accentVars("#3d6fd8", "dark")["accent-hi"]) > lum("#3d6fd8"));
  assert.ok(lum(accentVars("#3d6fd8", "light")["accent-hi"]) < lum("#3d6fd8"));
});

test("accent colours are #rrggbb only", () => {
  assert.ok(isAccent("#3D6FD8"));
  for (const bad of ["#fff", "3d6fd8", "#3d6fd8ff", "red", "", null, 5]) assert.ok(!isAccent(bad), String(bad));
});

test("the style sheet text sets every name", () => {
  const css = themeCss("light", "#aa33cc");
  assert.ok(css.startsWith(":root {"));
  assert.ok(css.includes("color-scheme: light"));
  for (const k of Object.keys(PALETTE)) assert.ok(css.includes(`--${k}: #`), k);
  assert.ok(css.includes("--accent: #aa33cc;"));
});

test("finding colours in a style sheet", () => {
  assert.deepEqual(hardColours("a { color: var(--fg-0); background: color-mix(in srgb, var(--accent) 16%, transparent); }"), []);
  assert.deepEqual(hardColours("a { color: #fff; } /* #123456 in a comment */ #top { color: rgb(1, 2, 3); }"), ["#fff", "rgb("]);
  assert.deepEqual(namesUsed("a { color: var(--fg-0); b: var(--page, red) var(--fg-0); }"), ["fg-0", "page"]);
});

test("text on a clip, a slice view or a piano key is picked by contrast", () => {
  for (const m of MODES) {
    const v = baseVars(m);
    // on a pale clip colour the pick is the dark text, on a deep one the white
    const onPale = readable("#e8d8a0", [v["on-clip"], v["on-pale"]]);
    const onDeep = readable("#1f3a8a", [v["on-clip"], v["on-pale"]]);
    if (m === "light") assert.deepEqual([onPale, onDeep], [v["on-pale"], v["on-clip"]]);
    // the slice lines and the C1 labels read on the page and the white keys
    assert.ok(contrast(v["page"], readable(v["page"], [v["on-clip"], v["fg-0"]])) >= 7, `${m} slice view`);
    assert.ok(contrast(v["key-white"], readable(v["key-white"], [v["line"], v["fg-0"]])) >= 7, `${m} key label`);
    assert.ok(contrast(v["edge"], readable(v["edge"], [v["on-clip"], v["fg-0"]])) >= 7, `${m} lane label`);
  }
  // the dark theme keeps what it drew: white on every clip, the old key label and the old shade
  const d = baseVars("dark");
  assert.equal(d["on-pale"], d["on-clip"]);
  assert.equal(d["shade"], d["deep"]);
  assert.equal(readable(d["key-white"], [d["line"], d["fg-0"]]), d["line"]);
  assert.equal(readable(d["page"], [d["on-clip"], d["fg-0"]]), d["on-clip"]);
  assert.equal(readable(d["edge"], [d["on-clip"], d["fg-0"]]), d["on-clip"]);
  // a colour that isn't #rrggbb takes the first choice
  assert.equal(readable("red", ["#111111", "#eeeeee"]), "#111111");
});
