// Drives the running editor's playlist over WebView2's DevTools port, as a user would: mouse
// and keys go in as real input events, results are read back from the song the timeline shows.
// Start the app on a scratch copy of a song with
//   WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9237
// (and its own WEBVIEW2_USER_DATA_FOLDER if another copy of the editor runs), then:
//   node tests/playlist_app.mjs [port] [song file]
// (or PLAYLIST_SONG=<song file>): with the song file, each edit is checked to change it on disk.
// Screenshots go to reports/editor/playlist/. Edits need the app's `edit` command; without it
// only the view checks run (selection, drag preview and its frame time, zoom, row height).
import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath } from "node:url";

const port = Number(process.argv[2] ?? 9237);
const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const out = path.join(repo, "reports/editor/playlist");
fs.mkdirSync(out, { recursive: true });

// ------------------------------------------------------------------ DevTools
const pages = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
const page = pages.find((p) => p.type === "page" && /^https?:\/\/(127\.0\.0\.1|localhost|tauri\.localhost)/.test(p.url));
if (!page) throw new Error(`no editor page on port ${port}`);
const ws = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((ok, bad) => { ws.onopen = ok; ws.onerror = bad; });
let nextId = 1;
const waiting = new Map();
ws.onmessage = (m) => {
  const r = JSON.parse(m.data);
  const w = waiting.get(r.id);
  if (!w) return;
  waiting.delete(r.id);
  r.error ? w.bad(new Error(r.error.message)) : w.ok(r.result);
};
const cdp = (method, params = {}) => new Promise((ok, bad) => {
  const id = nextId++;
  waiting.set(id, { ok, bad });
  ws.send(JSON.stringify({ id, method, params }));
});
async function js(expr) {
  const r = await cdp("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true });
  if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
  return r.result.value;
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const MOD = { alt: 1, ctrl: 2, shift: 8 };
const mods = (m = []) => m.reduce((a, k) => a | MOD[k], 0);
const BTN = { left: 1, right: 2, middle: 4 };
let origin = { x: 0, y: 0 };
async function mouse(type, x, y, { button = "left", m = [], clicks = 1 } = {}) {
  await cdp("Input.dispatchMouseEvent", {
    type, x: origin.x + x, y: origin.y + y, modifiers: mods(m), clickCount: clicks,
    button: type === "mouseMoved" ? (held ? held : "none") : button,
    buttons: type === "mouseReleased" ? 0 : held ? BTN[held] : 0,
  });
}
let held = null;
async function down(x, y, o = {}) { held = o.button ?? "left"; await mouse("mousePressed", x, y, o); }
async function up(x, y, o = {}) { await mouse("mouseReleased", x, y, { ...o, button: held ?? "left" }); held = null; }
async function move(x, y, o = {}) { await mouse("mouseMoved", x, y, o); }
/// A drag in steps, a frame apart, like a hand.
async function drag(x0, y0, x1, y1, o = {}, steps = 12) {
  await move(x0, y0, o);
  await down(x0, y0, o);
  for (let k = 1; k <= steps; k++) {
    await move(x0 + ((x1 - x0) * k) / steps, y0 + ((y1 - y0) * k) / steps, o);
    await sleep(16);
  }
  await up(x1, y1, o);
}
async function click(x, y, o = {}) { await move(x, y, o); await down(x, y, o); await up(x, y, o); }
const KEYS = { Delete: 46, Escape: 27, z: 90, y: 89, c: 67, v: 86, d: 68, e: 69, p: 80, t: 84 };
async function key(k, m = []) {
  const code = k.length === 1 ? `Key${k.toUpperCase()}` : k;
  const base = { key: k, code, windowsVirtualKeyCode: KEYS[k] ?? 0, modifiers: mods(m) };
  await cdp("Input.dispatchKeyEvent", { type: "rawKeyDown", ...base });
  await cdp("Input.dispatchKeyEvent", { type: "keyUp", ...base });
}
async function wheel(x, y, dy, m = []) {
  await cdp("Input.dispatchMouseEvent", { type: "mouseWheel", x: origin.x + x, y: origin.y + y, deltaX: 0, deltaY: dy, modifiers: mods(m) });
}
async function shot(name) {
  const r = await cdp("Page.captureScreenshot", { format: "png" });
  const f = path.join(out, `${name}.png`);
  fs.writeFileSync(f, Buffer.from(r.data, "base64"));
  return f;
}

// ------------------------------------------------------------------ the playlist
const P = "window.__playlist";
const clips = () => js(`${P}.clips()`);
const rows = () => js(`${P}.rows()`);
const view = () => js(`${P}.view()`);
const selected = () => js(`${P}.selected()`);
const song = () => js(`${P}.song()`);
const version = () => js(`${P}.version()`);
/// Wait for the song to come back changed from an edit.
const editMs = [];
async function nextVersion(v0, ms = 8000) {
  const t = Date.now();
  while (Date.now() - t < ms) {
    await sleep(20);
    if ((await version()) !== v0) {
      editMs.push(Date.now() - t);
      await js("window.editor?.settled ? window.editor.settled() : null");
      return true;
    }
  }
  return false;
}
const start = (c) => (c.bars[0] - 1) * 4 + (c.beat - 1);
const len = (c) => (c.beats != null ? c.beats : (c.bars[1] - c.bars[0] + 1) * 4 - (c.beat - 1));
const near = (a, b) => Math.abs(a - b) < 1e-6;

const results = [];
function check(name, ok, detail = "") {
  results.push({ name, ok, detail });
  console.log(`${ok ? "pass" : "FAIL"}  ${name}${detail ? `  (${detail})` : ""}`);
}
function stats(a) {
  const s = [...a].sort((x, y) => x - y);
  const q = (p) => s[Math.min(s.length - 1, Math.floor(p * s.length))];
  return { n: s.length, median: +q(0.5).toFixed(2), p95: +q(0.95).toFixed(2), max: +s[s.length - 1].toFixed(2) };
}

// wait for the song
for (let k = 0; k < 100 && !(await js(`!!(${P} && ${P}.song())`)); k++) await sleep(100);
const r = await js(`(() => { const r = document.getElementById("tl").getBoundingClientRect(); return { x: r.left, y: r.top, w: r.width, h: r.height }; })()`);
origin = { x: r.x, y: r.y };
const V = await view();
const W = r.w;
console.log(`timeline ${Math.round(r.w)}x${Math.round(r.h)} at ${Math.round(r.x)},${Math.round(r.y)}; ${await js(`${P}.song().clips.length`)} clips`);
await js(`${P}.song() && window.editor?.fitView?.()`);
// a run that stopped half way can leave another tool on
await js(`document.querySelector('#pltools [data-tool="select"]').click()`);
await shot("01_start");

const hasEdit = await js(`window.__TAURI_INTERNALS__.invoke("edit", { lines: ["help"] }).then(() => true, (e) => !/not found/i.test(String(e)))`);
console.log(`edit command: ${hasEdit ? "yes" : "no (view checks only)"}`);

/// A row fully in view, with room below it for a height drag.
const inView = (row) => row.y >= V.top && row.y + row.h + 50 <= r.h;
/// A clip box to grab: audio, wide and tall enough for every handle, fully in view.
async function pickClip(skip = []) {
  const s = await song();
  const bs = await clips();
  // nothing else drawn over or under it, so every handle is its own
  const alone = (b) => !bs.some((o) => o.i !== b.i && o.row === b.row && o.x < b.x + b.w + 2 && o.x + o.w > b.x - 2);
  return bs.find((b) => !skip.includes(b.i) && s.clips[b.i].notes == null && b.w >= 50 && b.h >= 30 && b.x >= V.head + 1 && b.x + b.w < W - 40 && b.y > V.top && b.y + b.h < r.h - 10 && alone(b));
}

/// pickClip, or else scroll to an audio clip that no other clip on its track touches.
async function grab(skip = []) {
  const b = await pickClip(skip);
  if (b) return b;
  const s = await song();
  const free = (i) => {
    const c = s.clips[i], a0 = start(c), a1 = a0 + len(c);
    return !s.clips.some((o, k) => k !== i && o.track === c.track && start(o) < a1 + 0.5 && start(o) + len(o) > a0 - 0.5);
  };
  const i = s.clips.findIndex((c, k) => !skip.includes(k) && c.notes == null && len(c) >= 4 && len(c) <= 16 && start(c) >= 16 && free(k));
  if (i < 0) return undefined;
  await bringIntoView(i);
  return pickClip(skip);
}

// zoom in on the longest audio clip in view so clips are wide enough to grab
// (zoom all the way out first: the view stays as the last run left it)
for (let k = 0; k < 30; k++) await wheel(W / 2, r.h / 2, 120, ["ctrl"]);
await sleep(100);
const ppb0 = (await view()).ppb;
for (let k = 0; k < 30 && (await view()).ppb < 60; k++) await wheel(W / 2, r.h / 2, -120, ["ctrl"]);
const ppb1 = (await view()).ppb;
check("Ctrl+wheel zooms in", ppb1 > ppb0, `${ppb0.toFixed(1)} to ${ppb1.toFixed(1)} px per bar`);

/// Scroll (Shift+wheel, wheel) until clip i is in the middle of the view.
async function bringIntoView(i) {
  for (let k = 0; k < 200; k++) {
    const b = (await clips()).find((x) => x.i === i);
    const vw = await view();
    if (!b) {
      // off screen: scroll toward it by its place in the song
      const c = (await song()).clips[i];
      const bar = c.bars[0] + (c.beat - 1) / 4;
      await wheel(W / 2, r.h / 2, Math.sign(bar - vw.x0 - 2) * 120, ["shift"]);
      const rs = await rows();
      const row = rs.find((x) => x.name === c.track);
      if (row && (row.y < V.top || row.y + row.h > r.h - 10)) await wheel(W / 2, r.h / 2, Math.sign(row.y - r.h / 2) * 60);
      continue;
    }
    const dx = b.x + b.w / 2 - (V.head + W) / 2, dy = b.y + b.h / 2 - (V.top + r.h) / 2;
    const inside = b.x >= V.head + 1 && b.x + b.w < W - 40 && b.y > V.top && b.y + b.h < r.h - 10;
    if ((Math.abs(dx) < 60 && Math.abs(dy) < 60) || (inside && k > 20)) return b;
    if (Math.abs(dx) >= 60) await wheel(W / 2, r.h / 2, Math.max(-240, Math.min(240, dx)), ["shift"]);
    if (Math.abs(dy) >= 60) await wheel(W / 2, r.h / 2, Math.max(-120, Math.min(120, dy)));
  }
  throw new Error(`clip ${i} would not come into view`);
}
// the audio clips 1 to 4 bars long, to grab
{
  const s = await song();
  const target = s.clips.findIndex((c, k) => c.notes == null && len(c) >= 4 && len(c) <= 16 && start(c) >= 16 && s.clips.filter((o) => o.track === c.track).length >= 2);
  await bringIntoView(target);
}

// ------------------------------------------------------------------ selection
let a = await grab();
if (!a) throw new Error("no clip wide enough to grab");
await click(a.x + a.w / 2, a.y + a.h * 0.7);
check("click selects a clip", JSON.stringify(await selected()) === JSON.stringify([a.i]));
const b2 = await grab([a.i]);
await click(b2.x + b2.w / 2, b2.y + b2.h * 0.7, { m: ["ctrl"] });
const both = await selected();
check("Ctrl-click adds a clip", both.includes(a.i) && both.includes(b2.i) && both.length === 2);
await key("Escape");
check("Esc clears the selection", (await selected()).length === 0);
// rubber band from an empty spot in the first plain row with clips
{
  const rs = await rows();
  const bs = await clips();
  const row = rs.findIndex((x, k) => x.plain && inView(x) && bs.some((b) => b.row === k && b.x > V.head + 40));
  const y0 = rs[row].y + 2;
  const xs = bs.filter((b) => b.row === row).map((b) => b.x).filter((x) => x > V.head + 40);
  const x0 = Math.min(...xs) - 3;
  const x1 = x0 + 400, y1 = y0 + rs[row].h * 3;
  // the clips the box covers on screen (clips start and end on screen here)
  const want = bs.filter((b) => b.x <= x1 && b.x + b.w >= x0 && b.y <= y1 && b.y + b.h >= y0).map((b) => b.i).sort((p, q) => p - q);
  await drag(x0, y0, x1, y1);
  const got = await selected();
  check("rubber band selects the clips it covers", got.length >= 2 && want.every((i) => got.includes(i)), `${got.length} selected, ${want.length} drawn inside`);
  await key("Escape");
}

// ------------------------------------------------------------------ drag preview and its frame time
{
  await js(`window.__frames = []; (() => { let t = performance.now(); const f = (n) => { window.__frames.push(n - t); t = n; if (window.__frames.length < 100000) requestAnimationFrame(f); }; requestAnimationFrame(f); })()`);
  a = await grab();
  const x = a.x + a.w / 2, y = a.y + a.h * 0.7;
  await move(x, y);
  await down(x, y);
  await js("window.__frames.length = 0; window.__drawMs.length = 0");
  const t0 = Date.now();
  let k = 0;
  while (Date.now() - t0 < 3000) {
    k++;
    await move(x + 200 * Math.sin(k / 15), y + 60 * Math.sin(k / 23));
    await sleep(8);
  }
  const draw = await js("window.__drawMs.slice()");
  const frames = await js("window.__frames.slice(1)");
  await move(x + 120, y);
  await sleep(50);
  await shot("02_move_preview");
  const vEsc = await version();
  await key("Escape");
  const dragGone = (await js(`${P}.drag()`)) === null;
  await up(x + 120, y);
  await sleep(300);
  const ds = stats(draw), fs_ = stats(frames);
  check("draw time while dragging", ds.p95 < 8, `draw median ${ds.median} ms, p95 ${ds.p95} ms, max ${ds.max} ms over ${ds.n} frames`);
  check("frame time while dragging", fs_.median < 20, `frame median ${fs_.median} ms, p95 ${fs_.p95} ms, max ${fs_.max} ms`);
  check("Esc cancels a drag", dragGone && (await version()) === vEsc, dragGone ? "" : "drag still live");
}

// ------------------------------------------------------------------ row height (a view setting)
{
  const rs = await rows();
  const k = rs.findIndex((x) => x.plain && inView(x));
  const h0 = rs[k].h, yEdge = rs[k].y + h0 - 1;
  await drag(60, yEdge, 60, yEdge + 40);
  const h1 = (await rows())[k].h;
  check("header edge drag sets the row height", h1 >= h0 + 35, `${h0} to ${h1} px`);
  await shot("03_taller_row");
  await drag(60, rs[k].y + h1 - 1, 60, rs[k].y + h0 - 1);
}

// ------------------------------------------------------------------ default row height and waveforms
{
  const rs = (await rows()).filter((x) => x.plain);
  const tall = rs.filter((x) => x.h === 72).length;
  check("tracks start 72 px tall", tall >= rs.length - 2, `${tall} of ${rs.length} plain rows`);
  a = await grab();
  // a drawn waveform: the clip box is not one flat color
  const varied = await js(`(() => {
    const cv = document.getElementById("tl"), d = devicePixelRatio, g = cv.getContext("2d");
    const im = g.getImageData(Math.round(${a.x + 4} * d), Math.round(${a.y + 8} * d), Math.round(${a.w - 8} * d), Math.round(${a.h - 12} * d)).data;
    const n = new Map();
    for (let k = 0; k < im.length; k += 4) { const c = im[k] + "," + im[k + 1] + "," + im[k + 2]; n.set(c, (n.get(c) || 0) + 1); }
    const top = Math.max(...n.values());
    return 1 - top / (im.length / 4);
  })()`);
  check("waveforms draw in the clips", varied > 0.05, `${(varied * 100).toFixed(0)}% of the clip is not its fill color`);
  await shot("04_waveforms");
}

if (!hasEdit) {
  finish();
} else {
  // ------------------------------------------------------------------ edits
  // Each edit must change the song file on disk and add a `user` entry to the change log.
  const songFile = process.env.PLAYLIST_SONG ?? process.argv[3];
  let fileText = songFile ? fs.readFileSync(songFile, "utf8") : "";
  let logN = 0;
  {
    const l = await js(`window.__TAURI_INTERNALS__.invoke("live", { since: 0 })`);
    if (l?.entries?.length) logN = l.entries[l.entries.length - 1].n;
  }
  /// Check that the last edit reached the file and the log as the user's, with a command like `re`.
  async function landed(name, re) {
    let fileOk = !songFile, logOk = false, got = "";
    for (let k = 0; k < 40 && !(fileOk && logOk); k++) {
      if (songFile) {
        const t = fs.readFileSync(songFile, "utf8");
        if (t !== fileText) {
          fileOk = true;
          fileText = t;
        }
      }
      const l = await js(`window.__TAURI_INTERNALS__.invoke("live", { since: ${logN} })`);
      const es = (l?.entries ?? []).filter((e) => e.n > logN);
      if (es.length) {
        logN = es[es.length - 1].n;
        got = es.map((e) => `${e.who}: ${e.command} (${e.result})`).join("; ");
        logOk = es.every((e) => e.who === "user" && e.result === "ok") && es.some((e) => re.test(e.command));
      }
      if (!(fileOk && logOk)) await sleep(100);
    }
    s ??= await song();
    check(`${name}: in the song file and the change log as user`, fileOk && logOk, `${fileOk ? "file changed" : "file unchanged"}; ${got || "no log entry"}`);
  }

  const s0 = await song();
  const n0 = s0.clips.length;
  const snapPx = (await view()).ppb / 4; // beat snap
  const setSnap = (v) => js(`document.getElementById("plsnap").value = "${v}"; document.getElementById("plsnap").dispatchEvent(new Event("change"))`);
  await setSnap("beat");

  // move two beats right
  a = await grab();
  let c0 = s0.clips[a.i];
  let v = await version();
  await drag(a.x + a.w / 2, a.y + a.h * 0.7, a.x + a.w / 2 + 2 * snapPx + 3, a.y + a.h * 0.7);
  let s = (await nextVersion(v)) ? await song() : null;
  check("move", s && near(start(s.clips[a.i]), start(c0) + 2) && s.clips.length === n0, s ? `${start(c0)} to ${start(s.clips[a.i])} beats` : "no new song");
  await landed("move", /^clip move /);
  await shot("05_moved");

  // undo and redo (one gesture = one step)
  v = await version();
  await key("z", ["ctrl"]);
  s = (await nextVersion(v)) ? await song() : null;
  check("undo the move", s && near(start(s.clips[a.i]), start(c0)));
  await landed("undo", /^undo/);
  v = await version();
  await key("y", ["ctrl"]);
  s = (await nextVersion(v)) ? await song() : null;
  check("redo the move", s && near(start(s.clips[a.i]), start(c0) + 2));
  await landed("redo", /^redo/);

  // bar snap: a move of about 1.4 bars lands a whole bar away
  await setSnap("bar");
  a = (await clips()).find((b) => b.i === a.i);
  c0 = s.clips[a.i];
  v = await version();
  await drag(a.x + a.w / 2, a.y + a.h * 0.7, a.x + a.w / 2 + 5.6 * snapPx, a.y + a.h * 0.7);
  s = (await nextVersion(v)) ? await song() : null;
  const at = s ? start(s.clips[a.i]) : NaN;
  check("bar snap lands on a bar line", s && near(at % 4, 0) && at > start(c0), `${start(c0)} to ${at} beats`);
  await landed("bar snap move", /^clip move /);
  await setSnap("beat");

  // Ctrl-drag copies, one bar later
  a = (await clips()).find((b) => b.i === a.i);
  v = await version();
  let n = s.clips.length;
  await drag(a.x + a.w / 2, a.y + a.h * 0.7, a.x + a.w / 2 + 4 * snapPx + 3, a.y + a.h * 0.7, { m: ["ctrl"] });
  s = (await nextVersion(v)) ? await song() : null;
  const cp = s?.clips[s.clips.length - 1];
  check("Ctrl-drag copies", s && s.clips.length === n + 1 && cp.sample === s.clips[a.i].sample && near(start(cp), start(s.clips[a.i]) + 4));
  await landed("copy", /^clip copy /);

  // trim the right edge one beat in
  a = await grab();
  c0 = s.clips[a.i];
  v = await version();
  await drag(a.x + a.w - 2, a.y + a.h * 0.7, a.x + a.w - 2 - snapPx, a.y + a.h * 0.7);
  s = (await nextVersion(v)) ? await song() : null;
  check("trim the right edge", s && near(len(s.clips[a.i]), len(c0) - 1) && near(start(s.clips[a.i]), start(c0)), s ? `${len(c0)} to ${len(s.clips[a.i])} beats` : "");
  await landed("trim", /^clip set .* beats=/);

  // slip: Shift-drag the body one beat left starts the sample a beat later
  a = (await clips()).find((b) => b.i === a.i);
  c0 = s.clips[a.i];
  v = await version();
  await drag(a.x + a.w / 2, a.y + a.h * 0.7, a.x + a.w / 2 - snapPx, a.y + a.h * 0.7, { m: ["shift"] });
  s = (await nextVersion(v)) ? await song() : null;
  const beatSec = 60 / s0.song.bpm;
  check("Shift-drag slips the sample", s && Math.abs(s.clips[a.i].start - (c0.start + beatSec)) < 0.002 && near(start(s.clips[a.i]), start(c0)),
    s ? `start ${c0.start} to ${s.clips[a.i].start} s` : "");
  await landed("slip", /^clip set .* start=/);

  // fade in: drag the top-left handle right
  a = (await clips()).find((b) => b.i === a.i);
  c0 = s.clips[a.i];
  v = await version();
  await drag(a.x + 3, a.y + 3, a.x + 3 + 30, a.y + 3);
  s = (await nextVersion(v)) ? await song() : null;
  check("fade in", s && s.clips[a.i].fade_in_ms > c0.fade_in_ms, s ? `${c0.fade_in_ms} to ${s.clips[a.i].fade_in_ms} ms` : "");
  await landed("fade in", /^clip set .* fade_in=/);
  // fade out: the top-right handle left
  a = (await clips()).find((b) => b.i === a.i);
  c0 = s.clips[a.i];
  v = await version();
  await drag(a.x + a.w - 3, a.y + 3, a.x + a.w - 3 - 30, a.y + 3);
  s = (await nextVersion(v)) ? await song() : null;
  check("fade out", s && s.clips[a.i].fade_out_ms > c0.fade_out_ms, s ? `${c0.fade_out_ms} to ${s.clips[a.i].fade_out_ms} ms` : "");
  await landed("fade out", /^clip set .* fade_out=/);
  await shot("06_fades");

  // split with the slice tool in the middle
  a = (await clips()).find((b) => b.i === a.i);
  c0 = s.clips[a.i];
  n = s.clips.length;
  await key("c");
  v = await version();
  const mid = Math.round(a.w / 2 / snapPx) * snapPx;
  await drag(a.x + mid, a.y + a.h * 0.7, a.x + mid, a.y + a.h * 0.7 + 2);
  s = (await nextVersion(v)) ? await song() : null;
  check("slice splits", s && s.clips.length === n + 1 && near(start(s.clips[a.i]), start(c0)) && near(start(s.clips[a.i]) + len(s.clips[a.i]), start(s.clips[a.i + 1])));
  await landed("split", /^clip split /);
  await key("e");
  await shot("07_split");

  // mute tool: a click mutes a clip, another unmutes it
  {
    a = await grab();
    if (s.clips[a.i].mute) throw new Error(`clip ${a.i} starts muted`);
    await key("t");
    v = await version();
    await click(a.x + a.w / 2, a.y + a.h * 0.7);
    s = (await nextVersion(v)) ? await song() : null;
    check("mute tool mutes a clip", s && s.clips[a.i].mute === true);
    await landed("clip mute", /^clip set .* mute/);
    if (songFile) check("the song file holds the clip mute", /\nmute = true\n/.test(fileText.split("[[clips]]").slice(1).join("[[clips]]")));
    await shot("08_clip_muted");
    v = await version();
    await click(a.x + a.w / 2, a.y + a.h * 0.7);
    s = (await nextVersion(v)) ? await song() : null;
    check("mute tool unmutes it", s && !s.clips[a.i].mute);
    await landed("clip unmute", /^clip set .* unmute/);
    await key("e");
  }

  // delete with the Delete key
  a = await grab();
  const gone = s.clips[a.i];
  n = s.clips.length;
  await click(a.x + a.w / 2, a.y + a.h * 0.7);
  v = await version();
  await key("Delete");
  s = (await nextVersion(v)) ? await song() : null;
  check("Delete removes the selection", s && s.clips.length === n - 1 && !s.clips.some((c) => JSON.stringify(c) === JSON.stringify(gone)));
  await landed("delete", /^clip remove /);

  // header M mutes the track, S solos an output
  {
    for (let j = 0; j < 40 && (await view()).yScroll > 0; j++) await wheel(W / 2, r.h / 2, -240);
    await sleep(300);
    const rs = await rows();
    const k = rs.findIndex((x) => x.depth === 0 && inView(x));
    const ys0 = (await view()).yScroll;
    const t0 = s.tracks.find((t) => t.name === rs[k].name);
    const by = rs[k].y + Math.min(rs[k].h / 2, 15);
    v = await version();
    await click(V.head - 39, by);
    s = (await nextVersion(v)) ? await song() : null;
    const t1 = s?.tracks.find((t) => t.name === rs[k].name);
    const ys1 = (await view()).yScroll, rs1 = await rows();
    check("header M mutes the track", s && t1.mute === !t0.mute, `row ${rs[k].name} at y ${rs[k].y}; yScroll ${ys0} then ${ys1}; now at that y: ${rs1.find((x) => x.y <= by && x.y + x.h > by)?.name}`);
    await landed("track mute", /^track set .* (un)?mute/);
    v = await version();
    await click(V.head - 39, by);
    await nextVersion(v);
    await landed("track unmute", /^track set .* (un)?mute/);

    await click(V.head - 17, by);
    await sleep(200);
    const soloOn = (await rows())[k].solo;
    const mixerOn = await js(`(() => { const b = document.querySelector('[data-solo="${rs[k].name}"]'); return b ? b.classList.contains("on") : null; })()`);
    check("header S solos the output", soloOn && mixerOn !== false, `mixer button ${mixerOn == null ? "not built (mixer hidden)" : mixerOn ? "on" : "off"}`);
    await shot("09_solo");
    await click(V.head - 17, by);
    await sleep(200);
    check("a second S click unsolos", !(await rows())[k].solo);
    // the song file doesn't hold solo
    check("solo leaves the song alone", !songFile || fs.readFileSync(songFile, "utf8") === fileText);

    // color from the name's menu: the fourth swatch, then Default color
    await click(60, by, { button: "right" });
    await sleep(150);
    const sw = await js(`(() => { const e = document.querySelectorAll(".plmenu i[data-c]")[3]; if (!e) return null; const r = e.getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2, c: e.dataset.c }; })()`);
    v = await version();
    if (sw) await mouseAt(sw.x, sw.y);
    s = (await nextVersion(v)) ? await song() : null;
    const tc = s?.tracks.find((t) => t.name === rs[k].name);
    check("a swatch sets the track color", sw && tc?.color === sw.c.toLowerCase() && (await rows())[k].color === sw.c.toLowerCase(), tc ? `color ${tc.color}` : "");
    await landed("track color", /^track set .* color=#/);
    await shot("10_color");
    await click(60, by, { button: "right" });
    await sleep(150);
    const def = await js(`(() => { const e = [...document.querySelectorAll(".plmenu .mitem")].find((x) => x.textContent === "Default color"); if (!e) return null; const r = e.getBoundingClientRect(); return { x: r.left + 20, y: r.top + r.height / 2 }; })()`);
    v = await version();
    if (def) await mouseAt(def.x, def.y);
    s = (await nextVersion(v)) ? await song() : null;
    check("Default color clears it", def && s && !s.tracks.find((t) => t.name === rs[k].name).color);
    await landed("default color", /^track set .* color=none/);
  }

  // double-click a note clip calls openPianoRoll(track, clip)
  {
    await js(`window.__md = []; document.getElementById("tl").addEventListener("mousedown", (e) => window.__md.push(e.detail), true)`);
    // the piano roll's clip list, and whether its panel is on screen
    const roll = () => js(`(() => { const s = document.querySelector(".prclip"); const r = s?.getBoundingClientRect(); return s ? { clip: s.value, shown: !!r && r.width > 0 && r.height > 0 } : null; })()`);
    const ss = await song();
    let nb = (await clips()).find((b) => ss.clips[b.i].notes != null && b.w >= 20 && b.x > V.head && b.x + b.w < W - 10 && b.y > V.top && b.y + b.h < r.h - 10);
    if (!nb) {
      const ni = ss.clips.findIndex((c) => c.notes != null && len(c) >= 4);
      if (ni >= 0) nb = await bringIntoView(ni);
    }
    if (nb) {
      const x = nb.x + nb.w / 2, y = nb.y + nb.h * 0.7;
      await move(x, y);
      await down(x, y);
      await up(x, y);
      await down(x, y, { clicks: 2 });
      await up(x, y, { clicks: 2 });
      let op = null;
      for (let j = 0; j < 30; j++) {
        await sleep(100);
        op = await roll();
        if (op?.shown && op.clip === String(nb.i)) break;
      }
      check("double-click a note clip opens it in the piano roll", op?.shown && op.clip === String(nb.i),
        op ? `panel ${op.shown ? "shown" : "hidden"}, clip ${op.clip} (wanted ${nb.i}); clicks ${JSON.stringify(await js("window.__md"))}` : "no piano roll");
      await shot("13_piano_roll");
    } else check("double-click a note clip opens it in the piano roll", false, "no note clip");
  }

  // sections: drag a section's right edge a bar in, then the section a bar right into that room
  {
    const vw = await view();
    const ss = await song();
    const lastBar = vw.x0 + (W - V.head) / vw.ppb;
    const sec = ss.song.sections.find((x) => x.bars[0] > vw.x0 + 0.5 && x.bars[1] + 1 < lastBar - 0.5 && x.bars[1] > x.bars[0] + 1);
    if (!sec) check("section edge drag", false, "no section in view");
    else {
      const xOf = (bar) => V.head + (bar - vw.x0) * vw.ppb;
      v = await version();
      await drag(xOf(sec.bars[1] + 1) - 2, 31, xOf(sec.bars[1]) - 2, 31);
      s = (await nextVersion(v)) ? await song() : null;
      let now = s?.song.sections.find((x) => x.name === sec.name);
      check("drag a section's edge", now && now.bars[0] === sec.bars[0] && now.bars[1] === sec.bars[1] - 1, now ? `${sec.bars.join("-")} to ${now.bars.join("-")}` : "");
      await landed("section edge", /^section /);
      const xm = (xOf(sec.bars[0]) + xOf(sec.bars[1])) / 2;
      v = await version();
      await drag(xm, 31, xm + vw.ppb, 31);
      s = (await nextVersion(v)) ? await song() : null;
      now = s?.song.sections.find((x) => x.name === sec.name);
      check("drag a section", now && now.bars[0] === sec.bars[0] + 1 && now.bars[1] === sec.bars[1], now ? `to ${now.bars.join("-")}` : "");
      await landed("section move", /^section /);
      await shot("11_section");
      for (let j = 0; j < 2; j++) {
        v = await version();
        await key("z", ["ctrl"]);
        await nextVersion(v);
        await landed("undo section", /^undo/);
      }
    }
  }

  // loop by a ruler drag over two bars
  {
    const vw = await view();
    const xa = V.head + (Math.ceil(vw.x0) + 1 - vw.x0) * vw.ppb;
    await drag(xa + 2, 10, xa + 2 * vw.ppb - 2, 10);
    await sleep(300);
    const st = await js(`window.__TAURI_INTERNALS__.invoke("state")`);
    const loopBars = st.loop ? (st.loop[1] - st.loop[0]) / ((240 / s.song.bpm) * st.sr) : 0;
    check("ruler drag sets a loop", st.loop && Math.abs(loopBars - 2) < 0.01, st.loop ? `${loopBars.toFixed(3)} bars` : "no loop");
    await shot("12_loop");
  }
  finish();
}

/// A click at page coordinates (menus are outside the canvas).
async function mouseAt(x, y) {
  const o = origin;
  origin = { x: 0, y: 0 };
  await click(x, y);
  origin = o;
}

function finish() {
  if (editMs.length) check("edit to new song on screen", true, `median ${stats(editMs).median} ms, max ${stats(editMs).max} ms over ${editMs.length} edits`);
  const failed = results.filter((x) => !x.ok);
  fs.writeFileSync(path.join(out, "results.json"), JSON.stringify(results, null, 2));
  console.log(`${results.length - failed.length}/${results.length} pass; screenshots in ${out}`);
  ws.close();
  process.exit(failed.length ? 1 : 0);
}
