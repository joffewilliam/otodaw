// The agent guide for the installer: docs/daw_commands.md without its private word bank section.
// Writes src-tauri/gen/public/daw_commands.md (not in git). The installer's beforeBuildCommand runs
// this; the section between the markers must never reach customers.

import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const editor = join(dirname(fileURLToPath(import.meta.url)), "..");
const text = readFileSync(join(editor, "..", "docs", "daw_commands.md"), "utf8");
const out = text.replace(/<!-- word-bank -->[\s\S]*?<!-- \/word-bank -->[\r\n]*/g, "");
if (out.includes("word-bank") || /^words place/m.test(out)) throw new Error("the word bank section is still in the guide");
const target = join(editor, "src-tauri", "gen", "public", "daw_commands.md");
mkdirSync(dirname(target), { recursive: true });
writeFileSync(target, out);
