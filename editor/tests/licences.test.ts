// Help > Licences: the menu item is on and reads the bundled file, and the file covers what the
// app links. Run `python editor/tools/licences.py` after a dependency change to refresh it.
import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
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
