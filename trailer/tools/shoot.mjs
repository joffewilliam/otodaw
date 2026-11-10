// Films one take: starts the recorder, runs an action script while it films, then stops it.
//   node shoot.mjs <take name> <action script> [arguments for the action...]
// The take lands in work/capture/<take name>. NTH and QUALITY pass through to record.mjs.
import { spawn } from "node:child_process";
import * as fs from "node:fs";
import { fileURLToPath } from "node:url";

const [name, action, ...args] = process.argv.slice(2);
const here = fileURLToPath(new URL(".", import.meta.url));
const dir = fileURLToPath(new URL(`../work/capture/${name}`, import.meta.url));
fs.rmSync(dir, { recursive: true, force: true });
const run = (file, a) => spawn(process.execPath, [file, ...a], { cwd: here, stdio: "inherit" });
const done = (p) => new Promise((ok) => p.on("exit", ok));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

const rec = run("record.mjs", [dir]);
await sleep(1500);
const code = await done(run(action, args));
await sleep(700);
fs.writeFileSync(`${dir}/stop`, "");
await done(rec);
process.exit(code ?? 0);
