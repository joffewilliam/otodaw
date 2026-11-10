// Talks to the trailer's own app instance over WebView2's DevTools port.
//   node cdp.mjs eval "<js expression>"         print the value (JSON)
//   node cdp.mjs invoke <command> [json args]   call a Tauri command
//   node cdp.mjs edit <file|->                  run command lines as one hand-edit batch
//   node cdp.mjs shot <file.png>                screenshot of the page
//   node cdp.mjs key <Key> [ctrl,shift,alt]     one key press
//   node cdp.mjs click <x> <y>                  a left click at page coordinates
// Port: TRAILER_CDP_PORT (default 9311). Page: TRAILER_CDP_PAGE picks a page whose URL or title
// has that text (popped-out panels are pages of their own); default is the main window.
import * as fs from "node:fs";

const port = Number(process.env.TRAILER_CDP_PORT ?? 9311);

export async function connect(pick = process.env.TRAILER_CDP_PAGE) {
  const pages = (await (await fetch(`http://127.0.0.1:${port}/json`)).json()).filter((p) => p.type === "page");
  const page = pick
    ? pages.find((p) => p.url.includes(pick) || p.title.includes(pick))
    : pages.find((p) => /tauri\.localhost\/?(index\.html)?$/.test(p.url)) ?? pages[0];
  if (!page) throw new Error(`no page ${pick ?? ""} on port ${port}: ${pages.map((p) => p.url).join(", ")}`);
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
  const invoke = (cmd, args = {}) => js(`window.__TAURI_INTERNALS__.invoke(${JSON.stringify(cmd)}, ${JSON.stringify(args)})`);
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const MOD = { alt: 1, ctrl: 2, shift: 8 };
  const mods = (m = []) => m.reduce((a, k) => a | MOD[k], 0);
  async function mouse(type, x, y, o = {}) {
    await cdp("Input.dispatchMouseEvent", { type, x, y, button: o.button ?? "left", buttons: o.buttons ?? 0, clickCount: o.clicks ?? 1, modifiers: mods(o.m) });
  }
  async function move(x, y, o = {}) { await mouse("mouseMoved", x, y, { ...o, button: o.held ? "left" : "none", buttons: o.held ? 1 : 0 }); }
  async function click(x, y, o = {}) {
    await move(x, y);
    await mouse("mousePressed", x, y, { ...o, buttons: 1 });
    await mouse("mouseReleased", x, y, o);
  }
  /// A mouse move in steps along an eased path, like a hand: `ms` long.
  async function glide(x0, y0, x1, y1, ms = 500, o = {}) {
    const n = Math.max(2, Math.round(ms / 16));
    for (let k = 1; k <= n; k++) {
      const t = k / n, e = t * t * (3 - 2 * t);
      await move(x0 + (x1 - x0) * e, y0 + (y1 - y0) * e, o);
      await sleep(16);
    }
  }
  async function drag(x0, y0, x1, y1, ms = 400, o = {}) {
    await move(x0, y0);
    await mouse("mousePressed", x0, y0, { ...o, buttons: 1 });
    await glide(x0, y0, x1, y1, ms, { ...o, held: true });
    await mouse("mouseReleased", x1, y1, o);
  }
  const VK = { Enter: 13, Escape: 27, " ": 32, Home: 36, End: 35, Delete: 46, Tab: 9, F8: 119, ArrowLeft: 37, ArrowRight: 39, ArrowUp: 38, ArrowDown: 40 };
  async function key(k, m = []) {
    const code = k === " " ? "Space" : k.length === 1 ? `Key${k.toUpperCase()}` : k;
    const vk = VK[k] ?? (k.length === 1 ? k.toUpperCase().charCodeAt(0) : 0);
    const base = { key: k, code, windowsVirtualKeyCode: vk, modifiers: mods(m) };
    await cdp("Input.dispatchKeyEvent", { type: "rawKeyDown", ...base });
    if (k.length === 1 && !m.length) await cdp("Input.dispatchKeyEvent", { type: "char", text: k, ...base });
    await cdp("Input.dispatchKeyEvent", { type: "keyUp", ...base });
  }
  /// Type text a key at a time, `ms` apart.
  async function type(text, ms = 45) {
    for (const ch of text) {
      await cdp("Input.insertText", { text: ch });
      await sleep(ms * (0.6 + Math.random() * 0.8));
    }
  }
  async function wheel(x, y, dy, m = []) {
    await cdp("Input.dispatchMouseEvent", { type: "mouseWheel", x, y, deltaX: 0, deltaY: dy, modifiers: mods(m) });
  }
  async function shot(file) {
    const r = await cdp("Page.captureScreenshot", { format: "png" });
    fs.writeFileSync(file, Buffer.from(r.data, "base64"));
    return file;
  }
  /// Run command lines as one hand-edit batch; returns { ok, output }.
  const edit = (lines) => invoke("edit", { lines });
  return { cdp, js, invoke, edit, sleep, move, click, glide, drag, key, type, wheel, shot, close: () => ws.close() };
}

if (process.argv[1] && import.meta.url.endsWith(process.argv[1].replace(/\\/g, "/").split("/").pop())) {
  const [, , cmd, ...a] = process.argv;
  const c = await connect();
  const out = (v) => console.log(typeof v === "string" ? v : JSON.stringify(v, null, 1));
  try {
    if (cmd === "eval") out(await c.js(a.join(" ")));
    else if (cmd === "invoke") out(await c.invoke(a[0], a[1] ? JSON.parse(a[1]) : {}));
    else if (cmd === "edit") {
      const text = fs.readFileSync(a[0] === "-" ? 0 : a[0], "utf8");
      const lines = text.split(/\r?\n/).map((l) => l.trim()).filter((l) => l && !l.startsWith("#"));
      const r = await c.edit(lines);
      console.log(r.ok ? "ok" : "FAILED");
      for (const l of r.output ?? []) console.log(l);
      if (!r.ok) console.log(JSON.stringify(r, null, 1).slice(0, 3000));
      process.exitCode = r.ok ? 0 : 1;
    } else if (cmd === "shot") out(await c.shot(a[0]));
    else if (cmd === "key") await c.key(a[0], a[1] ? a[1].split(",") : []);
    else if (cmd === "click") await c.click(Number(a[0]), Number(a[1]));
    else throw new Error("eval | invoke | edit | shot | key | click");
  } finally {
    c.close();
  }
}
