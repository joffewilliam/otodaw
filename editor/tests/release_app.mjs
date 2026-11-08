// Checks an installed copy of the app over WebView2's DevTools port, with real mouse input (as
// tests/playlist_app.mjs does). Start the installed music-editor.exe with
//   WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=<port>
// and scratch MUSIC_SETTINGS, then:
//   node tests/release_app.mjs <port> <out folder> start            start screen, Help > Licences, Help > About
//   node tests/release_app.mjs <port> <out folder> update <address> sets Settings > General > Update
//                                                                   address, Help > Check for updates, Install
//   node tests/release_app.mjs <port> <out folder> about <name>     Help > About only (after an update)
// Prints one JSON line with what it saw; screenshots go to <out folder>.
import * as fs from "node:fs";
import * as path from "node:path";

const [port, out, mode, arg] = [Number(process.argv[2]), process.argv[3], process.argv[4] ?? "start", process.argv[5]];
fs.mkdirSync(out, { recursive: true });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function connect() {
  for (let i = 0; i < 120; i++) {
    try {
      const pages = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
      const page = pages.find((p) => p.type === "page" && /^https?:\/\/(127\.0\.0\.1|localhost|tauri\.localhost)/.test(p.url));
      if (page) return page;
    } catch {}
    await sleep(500);
  }
  throw new Error(`no editor page on port ${port}`);
}
const page = await connect();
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
async function shot(name) {
  const r = await cdp("Page.captureScreenshot", { format: "png" });
  fs.writeFileSync(path.join(out, name), Buffer.from(r.data, "base64"));
}
async function waitFor(expr, ms = 15000) {
  const t0 = Date.now();
  while (Date.now() - t0 < ms) {
    if (await js(expr).catch(() => false)) return true;
    await sleep(100);
  }
  throw new Error(`timed out: ${expr}`);
}
/// The centre of the first element matching `sel` whose text includes `text`.
async function centre(sel, text = "") {
  const r = await js(`(() => { const e = [...document.querySelectorAll(${JSON.stringify(sel)})].find((x) => x.textContent.includes(${JSON.stringify(text)}) && x.getBoundingClientRect().width > 0); if (!e) return null; const b = e.getBoundingClientRect(); return { x: b.x + b.width / 2, y: b.y + b.height / 2 }; })()`);
  if (!r) throw new Error(`no ${sel} with "${text}"`);
  return r;
}
async function click(sel, text = "") {
  const { x, y } = await centre(sel, text);
  await cdp("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
  await cdp("Input.dispatchMouseEvent", { type: "mousePressed", x, y, button: "left", buttons: 1, clickCount: 1 });
  await cdp("Input.dispatchMouseEvent", { type: "mouseReleased", x, y, button: "left", buttons: 0, clickCount: 1 });
  await sleep(150);
}
async function menu(title, item) {
  await click(".mtitle", title);
  await waitFor(`!!document.querySelector(".menu")`);
  await click(".menu .mitem", item);
}
const dialogText = () => js(`document.querySelector("#dialog .dlg")?.textContent ?? ""`);
async function closeDialog() {
  await click("#dialog button", (await js(`[...document.querySelectorAll("#dialog button")].some((b) => b.textContent === "OK")`)) ? "OK" : "Cancel");
  await waitFor(`document.getElementById("dialog").hidden`);
}

await waitFor(`!!document.querySelector(".mtitle")`, 30000);
await sleep(1500);
const seen = { mode, url: page.url };

if (mode === "start") {
  seen.start = await js(`!document.getElementById("start")?.hidden`);
  seen.demoButtonDisabled = await js(`document.getElementById("startdemo").disabled`);
  await shot("1_start_screen.png");
  await click(".mtitle", "Help");
  await waitFor(`!!document.querySelector(".menu")`);
  seen.helpItems = await js(`[...document.querySelectorAll(".menu .mitem")].map((e) => (e.classList.contains("off") ? "(off) " : "") + e.textContent.trim())`);
  await shot("2_help_menu.png");
  await click(".menu .mitem", "icences");
  await waitFor(`!!document.querySelector("#dialog pre.licences")`);
  seen.licences = await js(`(() => { const t = document.querySelector("#dialog pre.licences").textContent; return { chars: t.length, tauri: t.includes("tauri"), apache: t.includes("Apache License"), first: t.slice(0, 80) }; })()`);
  await shot("3_licences.png");
  await closeDialog();
  await menu("Help", "About");
  await waitFor(`!!document.querySelector("#dialog .dlg")`);
  seen.about = (await dialogText()).replace(/OK$/, "").trim();
  await shot("4_about.png");
  await closeDialog();
} else if (mode === "update") {
  await menu("Edit", "Settings");
  await waitFor(`!!document.querySelector("#settings .navi")`);
  await click("#settings .navi", "General");
  await waitFor(`!!document.getElementById("gupd")`);
  seen.addressBefore = await js(`document.getElementById("gupd").value`);
  await click("#gupd");
  await js(`document.getElementById("gupd").select()`);
  await cdp("Input.insertText", { text: arg });
  await js(`document.getElementById("gupd").dispatchEvent(new Event("change"))`);
  await sleep(500);
  seen.addressError = await js(`document.getElementById("gerr").textContent`);
  seen.addressAfter = await js(`document.getElementById("gupd").value`);
  await shot("5_update_address.png");
  await click("#sclose");
  await menu("Help", "Check for updates");
  await waitFor(`!!document.querySelector("#dialog .dlg")`, 30000);
  seen.check = await dialogText();
  await shot("6_update_found.png");
  if (await js(`!!document.querySelector('#dialog [data-b="main"]')`)) {
    await click("#dialog button", "Install");
    seen.installClicked = true;
    // a good update closes the app here; a refused one shows its error in the dialog
    await sleep(8000).catch(() => {});
    seen.afterInstall = await dialogText().catch(() => "(app closed)");
    if (seen.afterInstall !== "(app closed)") await shot("8_update_refused.png").catch(() => {});
  }
} else if (mode === "about") {
  await menu("Help", "About");
  await waitFor(`!!document.querySelector("#dialog .dlg")`);
  seen.about = (await dialogText()).replace(/OK$/, "").trim();
  await shot(arg ?? "8_about_after_update.png");
  await closeDialog();
}
console.log(JSON.stringify(seen));
ws.close();
