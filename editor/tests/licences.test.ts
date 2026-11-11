// Help > Licences: the menu item is on and reads the bundled file, and the file covers what the
// app links. Run `python editor/tools/licences.py` after a dependency change to refresh it.
import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { LICENCES_COMMAND, LICENCES_FILE } from "../src/licences/model.ts";

const here = (p: string) => new URL(p, import.meta.url);
const text = (p: string) => readFileSync(here(p), "utf8");

test("Help > Licences is enabled and shows the licences file", () => {
  const shell = text("../src/shell.ts");
  const line = shell.split("\n").find((l) => l.includes('label: "L&icences"')) ?? "";
  assert.ok(line, "the Licences item exists");
  assert.match(line, /run: licencesDialog/);
  assert.doesNotMatch(line, /can: NEVER/);
  const fn = shell.slice(shell.indexOf("async function licencesDialog"));
  assert.ok(fn.slice(0, 400).includes("invoke<string>(LICENCES_COMMAND)"));
});

test("the command reads the file the installer bundles", () => {
  const conf = JSON.parse(text("../src-tauri/tauri.installer.conf.json"));
  assert.equal(conf.bundle.resources["../../docs/licences.txt"], LICENCES_FILE);
  assert.ok(existsSync(here("../../" + LICENCES_FILE)), "docs/licences.txt exists");
  const rust = text("../src-tauri/src/projects.rs");
  assert.ok(rust.includes(`pub fn ${LICENCES_COMMAND}(`));
  assert.ok(rust.includes('join("docs").join("licences.txt")'));
  assert.ok(text("../src-tauri/src/main.rs").includes(`projects::${LICENCES_COMMAND}`));
});

test("the file has the git library's licence", () => {
  const t = text("../../" + LICENCES_FILE);
  assert.match(t, /libgit2 1\.9 \(C library/);
  assert.match(t, /GNU GENERAL PUBLIC LICENSE/);
  assert.match(t, /linking exception/i);
  assert.match(t, /zlib/);
});

test("the file names every Rust crate that the app links", () => {
  // docs/licences.md lists the crates the installer ships (from cargo tree); each must be in the text
  const md = text("../../docs/licences.md");
  const rows = md.slice(md.indexOf("## Rust crates")).split("\n").filter((l) => l.startsWith("| ") && !l.startsWith("| Crate") && !l.startsWith("|---"));
  assert.ok(rows.length > 250, `only ${rows.length} crate rows`);
  const t = text("../../" + LICENCES_FILE);
  const lock = text("../Cargo.lock");
  const locked = new Set([...lock.matchAll(/name = "([^"]+)"\r?\nversion = "([^"]+)"/g)].map((m) => `${m[1]} ${m[2]}`));
  for (const r of rows) {
    const [name, ver] = r.split("|").map((c) => c.trim()).slice(1, 3);
    assert.ok(locked.has(`${name} ${ver}`), `${name} ${ver} is in Cargo.lock`);
    assert.ok(t.includes(`${name} ${ver}`), `${name} ${ver} is in licences.txt`);
  }
});

test("the file credits every recorded instrument and has the CC BY and MIT notices", () => {
  // run `python editor/tools/licences.py --instruments` after a change to instruments_src/
  const t = text("../../" + LICENCES_FILE);
  const md = text("../../docs/licences.md");
  const folder = here("../../instruments_src/");
  const recipes = readdirSync(folder).filter((f) => f.endsWith(".toml"));
  assert.ok(recipes.length >= 40, `only ${recipes.length} recipes`);
  const section = t.slice(t.indexOf("Recorded instruments that come with the app"));
  assert.ok(section.length > 1000, "the recorded instruments' section exists");
  const value = (src: string, key: string): string => JSON.parse(src.match(new RegExp(`^${key} = (".*")$`, "m"))?.[1] ?? '""');
  for (const f of recipes) {
    const src = readFileSync(new URL(f, folder), "utf8");
    const name = value(src, "name"), licence = value(src, "licence"), credit = value(src, "credit");
    assert.match(licence, /^(CC0-1\.0|Unlicense|CC-BY-4\.0|MIT)$/, `${f}: a licence the app may ship`);
    assert.ok(credit.length > 5, `${f} has a credit`);
    assert.ok(section.includes(`  ${name}: ${licence}\n    ${credit}\n`), `${name} is credited in licences.txt`);
    assert.ok(md.includes(`| ${name} | `), `${name} is in licences.md`);
  }
  for (const f of readdirSync(new URL("notices/", folder))) {
    const notice = readFileSync(new URL("notices/" + f, folder), "utf8").replace(/\r\n/g, "\n").trim();
    assert.ok(section.includes(notice), `the notice ${f} is in licences.txt`);
  }
  assert.match(section, /Creative Commons Attribution 4\.0 International/);
  assert.match(section, /https:\/\/doi\.org\/10\.5281\/zenodo\.1442513/);
  assert.match(section, /epic-choir by thepok/);
  assert.match(section, /Malaclypse the Younger/);
  assert.match(section, /Blue Jeans and Moonbeams \(BJAM 5\) by Malaclypse the Younger/);
  assert.match(section, /Permission is hereby granted, free of charge/);
  assert.match(section, /alterations which are distributed are to be attributed/);
});
