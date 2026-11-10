// Starts a new song: a new project from the start screen, then the brief and the details sent to
// the app's agent. Drives the trailer's own app (start it with launch.ps1 first).
//   node song_build.mjs <project name> <brief file> <details file>
// Then wait with wait_agent.mjs and look with status.mjs.
import * as fs from "node:fs";
import * as path from "node:path";
import { connect } from "./cdp.mjs";

const [name, briefFile, detailsFile] = process.argv.slice(2);
if (!name || !briefFile || !detailsFile) {
  console.error("usage: node song_build.mjs <project name> <brief file> <details file>");
  process.exit(2);
}
const BRIEF = fs.readFileSync(briefFile, "utf8").trim();
const DETAILS = fs.readFileSync(detailsFile, "utf8").trim();

const c = await connect();
const t0 = Date.now();
const log = (what) => console.log(`${((Date.now() - t0) / 1000).toFixed(1)} s  ${what}`);
/// Polls `expr` every 100 ms until it is truthy; fails after `ms`.
async function until(expr, ms, what) {
  for (const end = Date.now() + ms; Date.now() < end; await c.sleep(100)) {
    const v = await c.js(expr);
    if (v) return v;
  }
  throw new Error(`timed out waiting for ${what}`);
}

try {
  const state = await c.invoke("project_state");
  if (state.open) throw new Error("a project is open; this tool starts from the start screen");
  const folder = path.join(state.projects ?? "", name);
  if (state.projects && fs.existsSync(folder)) throw new Error(`project ${folder} already exists`);

  await until(`!!document.getElementById("startnew")?.offsetParent`, 15000, "the start screen");
  await c.js(`document.getElementById("startnew").click()`);
  await until(`!!document.getElementById("dname")?.offsetParent`, 10000, "the new project dialog");
  await c.js(`(() => {
    const f = document.getElementById("dname");
    f.value = ${JSON.stringify(name)};
    f.dispatchEvent(new Event("input", { bubbles: true }));
    const t = document.getElementById("dtemplate");
    if (t) { t.value = ""; t.dispatchEvent(new Event("change", { bubbles: true })); }
    [...document.querySelectorAll("button")].find((b) => b.offsetParent && b.innerText.trim() === "Create").click();
  })()`);
  log(`created ${name}`);

  await until(`!!document.getElementById("chatbox")?.offsetParent`, 15000, "the chat box");
  const status = await until(`(() => { const s = document.getElementById("chatstatus")?.innerText; return s === "Connected" ? s : ""; })()`, 60000, "the agent to connect")
    .catch(async () => { throw new Error(`agent not connected: ${await c.js(`document.getElementById("chatstatus")?.innerText`)}`); });
  log(`agent ${status}`);

  // the brief goes through the chat box, as a person would send it
  await c.js(`(() => { const b = document.getElementById("chatbox"); b.focus(); b.value = ""; })()`);
  await c.cdp("Input.insertText", { text: BRIEF });
  await c.key("Enter");
  const head = JSON.stringify(BRIEF.slice(0, 40));
  await until(`document.getElementById("thread").innerText.includes(${head})`, 15000, "the brief in the thread");
  log("brief sent");

  await c.invoke("chat_send", { text: DETAILS });
  log("details sent");
} finally {
  c.close();
}
