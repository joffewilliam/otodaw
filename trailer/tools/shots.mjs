// The close-up takes. Each sets its layout, reopens the song (a clean status bar), then acts.
//   node shoot.mjs <take> shots.mjs <shot> <take>
// Shots: mixer (plays bars 21-31), piano (opens the theme in the piano roll, plays bars 1-5),
// browser (types a search), thread (scrolls the agent's thread from its start), type (a new
// project, then the brief typed into the chat and left unsent; its third argument names the project).
// Writes work/capture/<take>_sync.json: the playhead log for a playing shot, and marks (what
// happened at which wall clock ms).
import { spawnSync } from "node:child_process";
import * as fs from "node:fs";
import { connect } from "./cdp.mjs";

const [shot, name = shot] = process.argv.slice(2);
const run = (cmd, args) => { if (spawnSync(cmd, args, { stdio: "inherit" }).status) throw new Error(`${args[0]} failed`); };
const node = (file, ...args) => run(process.execPath, [file, ...args]);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function prep(layout) {
  node("layout.mjs", layout);
  node("reopen.mjs");
  await sleep(5000);
  run("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "priority.ps1"]);
  await sleep(1500);
}

const marks = [];
const mark = (what) => { marks.push({ what, ms: Date.now() }); console.log(what); };
let out = {};

/// Plays bars `from` to `to` (the end of bar `to` - 1) and logs the playhead.
async function play(c, from, to) {
  let s = await c.invoke("state");
  if (s.playing) { await c.invoke("toggle"); await sleep(400); }
  const bpm = await c.js(`window.__playlist.song().song.bpm`);
  const frame = (bar) => Math.round((bar - 1) * 4 * 60 / bpm * s.sr);
  await c.invoke("seek", { frame: frame(from) });
  await sleep(1200);
  const before = s.error, log = [], errors = [];
  mark("play");
  await c.invoke("toggle");
  for (;;) {
    s = await c.invoke("state");
    const wrapped = log.length > 0 && s.pos < log[log.length - 1][1];
    if (!wrapped) log.push([Date.now(), s.pos, s.playing]);
    if (s.error && s.error !== before && s.error !== errors[errors.length - 1]?.[1]) errors.push([+(s.pos / s.sr).toFixed(2), s.error]);
    if (wrapped || s.pos >= frame(to) || (log.length > 20 && !s.playing)) break;
    await sleep(25);
  }
  if (s.playing) await c.invoke("toggle");
  mark("stop");
  console.log(errors.length ? `errors: ${JSON.stringify(errors)}` : "no playback errors");
  out = { sr: s.sr, bpm, errors, log };
}

if (shot === "mixer") {
  await prep("mixer_close");
  const c = await connect();
  await play(c, 21, 31.5);
  c.close();
} else if (shot === "piano") {
  await prep("piano_close");
  const c = await connect();
  // the first clip on the piano track, double-clicked: the piano roll shows it
  const [x, y] = await c.js(`(() => {
    const cv = document.getElementById("tl").getBoundingClientRect();
    const b = window.__playlist.clips().find((b) => b.track === "piano");
    return [cv.x + b.x + b.w / 2, cv.y + b.y + b.h / 2];
  })()`);
  await c.click(x, y);
  await sleep(60);
  await c.click(x, y, { clicks: 2 });
  mark("piano roll open");
  await sleep(2500);
  await play(c, 1, 5);
  c.close();
} else if (shot === "browser") {
  await prep("browser_close");
  const c = await connect();
  const [x, y] = await c.js(`(() => { const r = document.querySelector(".bw-search").getBoundingClientRect(); return [r.x + 80, r.y + r.height / 2]; })()`);
  await sleep(1500);
  await c.click(x, y);
  await sleep(700);
  for (const word of ["impact", "808 kick", "strings"]) {
    mark(`typing ${word}`);
    await c.type(word, 120);
    mark(`typed ${word}`);
    await sleep(2600);
    await c.js(`document.querySelector(".bw-search").select()`);
    await sleep(120);
  }
  c.close();
} else if (shot === "thread") {
  await prep("chat_close");
  const c = await connect();
  await c.js(`document.getElementById("thread").scrollTop = 0`);
  await sleep(1500);
  mark("scroll");
  const max = await c.js(`(() => { const t = document.getElementById("thread"); return t.scrollHeight - t.clientHeight; })()`);
  // an even scroll, 90 logical pixels a second
  const t0 = Date.now();
  for (;;) {
    const y = Math.min(max, ((Date.now() - t0) / 1000) * 90);
    await c.js(`document.getElementById("thread").scrollTop = ${y}`);
    if (y >= max) break;
    await sleep(16);
  }
  mark("end");
  out = { max };
  c.close();
} else if (shot === "type") {
  // a new, empty project from the start screen, then the brief typed into the chat (not sent)
  node("layout.mjs", "chat_close");
  const c = await connect();
  const center = (sel) => c.js(`(() => { const r = document.querySelector(${JSON.stringify(sel)}).getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`);
  await c.invoke("project_close");
  for (let k = 0; k < 100 && !(await c.js(`!!document.getElementById("startnew")?.offsetParent`)); k++) await sleep(100);
  await sleep(1200);
  let [x, y] = await center("#startnew");
  await c.click(x, y);
  mark("new project dialog");
  await sleep(900);
  await c.type(process.argv[4] ?? "halftime", 90);
  await sleep(500);
  [x, y] = await c.js(`(() => { const b = [...document.querySelectorAll("button")].find((b) => b.offsetParent && b.innerText.trim() === "Create"); const r = b.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`);
  await c.click(x, y);
  mark("create");
  for (let k = 0; k < 100 && !(await c.js(`!!document.getElementById("chatbox")?.offsetParent`)); k++) await sleep(100);
  for (let k = 0; k < 300 && (await c.js(`document.getElementById("chatstatus")?.innerText`)) !== "Connected"; k++) await sleep(100);
  mark("connected");
  await sleep(2000);
  [x, y] = await center("#chatbox");
  await c.click(x, y);
  await sleep(1200);
  mark("typing");
  await c.type("Make the theme song for our halftime ad. 60 seconds. Start from silence and build it one layer at a time until it's huge.", 28);
  mark("typed");
  await sleep(2500);
  const r = await c.js(`(() => { const r = document.getElementById("chatbox").getBoundingClientRect(); return [r.x, r.y, r.width, r.height, innerWidth, innerHeight]; })()`);
  out = { box: r };
  c.close();
} else {
  throw new Error("shots: mixer, piano, browser, thread, type");
}
fs.writeFileSync(new URL(`../work/capture/${name}_sync.json`, import.meta.url), JSON.stringify({ ...out, marks }));
