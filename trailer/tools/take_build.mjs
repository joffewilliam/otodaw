// The opening take: a new project from the start screen, the brief typed into the chat, and the
// agent starting to work. Run record.mjs first; this script only drives the app.
//   node take_build.mjs <project name>
import * as fs from "node:fs";
import { connect } from "./cdp.mjs";

const name = process.argv[2] ?? "anthem";
const BRIEF = "Make the theme song for our halftime ad. 60 seconds. Start from silence and build it one layer at a time until it's huge.";
const DETAILS = fs.readFileSync(new URL("./brief_details.txt", import.meta.url), "utf8").trim();

const c = await connect();
const center = (sel) => c.js(`(() => { const r = document.querySelector(${JSON.stringify(sel)}).getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`);
const marks = [];
const t0 = Date.now();
const mark = (what) => { marks.push({ what, ms: Date.now() }); console.log(`${((Date.now() - t0) / 1000).toFixed(1)} s  ${what}`); };

mark("start screen");
await c.sleep(1500);
let [x, y] = await center("#startnew");
await c.glide(600, 500, x, y, 500);
await c.click(x, y);
mark("new project dialog");
await c.sleep(900);
await c.type(name, 110);
await c.sleep(600);
[x, y] = await c.js(`(() => { const b = [...document.querySelectorAll("button")].find((b) => b.offsetParent && b.innerText.trim() === "Create"); const r = b.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`);
await c.glide(1000, 525, x, y, 350);
await c.click(x, y);
mark("create");
// the empty project: wait for the chat box, then for the agent to connect
for (let k = 0; k < 100 && !(await c.js(`!!document.getElementById("chatbox")?.offsetParent`)); k++) await c.sleep(100);
for (let k = 0; k < 300 && (await c.js(`document.getElementById("chatstatus")?.innerText`)) !== "Connected"; k++) await c.sleep(100);
mark("empty project, agent connected");
await c.sleep(1800);
[x, y] = await center("#chatbox");
await c.click(x, y);
await c.sleep(400);
mark("typing the brief");
await c.type(BRIEF, 38);
mark("brief typed");
await c.sleep(900);
await c.key("Enter");
mark("brief sent");
await c.sleep(2500);
await c.invoke("chat_send", { text: DETAILS });
mark("details sent");
fs.writeFileSync(new URL(`../work/capture/${name}_marks.json`, import.meta.url), JSON.stringify(marks, null, 1));
c.close();
