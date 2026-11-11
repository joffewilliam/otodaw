// The agent guide for the installer: docs/guide without its private word bank parts.
// Writes src-tauri/gen/public/guide/ (not in git). The installer's beforeBuildCommand runs
// this; the text between the markers must never reach customers.

import { mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const editor = join(dirname(fileURLToPath(import.meta.url)), "..");
const source = join(editor, "..", "docs", "guide");
const target = join(editor, "src-tauri", "gen", "public", "guide");
rmSync(target, { recursive: true, force: true });
mkdirSync(target, { recursive: true });
// the single-file guide of earlier versions
rmSync(join(target, "..", "daw_commands.md"), { force: true });

let written = 0;
for (const name of readdirSync(source).filter((f) => f.endsWith(".md")).sort()) {
  const text = readFileSync(join(source, name), "utf8");
  const out = text.replace(/<!-- word-bank -->[\s\S]*?<!-- \/word-bank -->[\r\n]*/g, "");
  if (out.includes("word-bank") || out.includes("word_bank") || /^words place/m.test(out) || /`words /.test(out)) {
    throw new Error(`the word bank is still in the guide: ${name}`);
  }
  // a file that was all word bank is left out
  if (out.trim() === "") continue;
  writeFileSync(join(target, name), out);
  written += 1;
}
if (written < 2 || !readdirSync(target).includes("index.md")) throw new Error("the guide has no index or no topics");
