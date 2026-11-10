// Records the app's page through the DevTools screencast, so other windows on the monitor
// never get in the picture.
//   node record.mjs <take folder> [seconds]
// Frames go in the folder as JPEGs, and stamps.csv has one line per frame: file, seconds since
// the first frame, wall clock in ms. Stops after `seconds`, or when a file `stop` appears in
// the folder. take.py reads a take: frames by time, a video of a stretch, a contact sheet.
// NTH=<n> keeps every nth frame the page draws (default 1); QUALITY=<jpeg quality> (default 85).
import * as fs from "node:fs";

const [dir, secs = "0"] = process.argv.slice(2);
const nth = Number(process.env.NTH ?? 1), q = Number(process.env.QUALITY ?? 85);
fs.mkdirSync(dir, { recursive: true });
const stopFile = `${dir}/stop`;
fs.rmSync(stopFile, { force: true });

const pages = (await (await fetch(`http://127.0.0.1:${process.env.TRAILER_CDP_PORT ?? 9311}/json`)).json()).filter((p) => p.type === "page");
const pick = process.env.TRAILER_CDP_PAGE;
const page = pick ? pages.find((p) => p.url.includes(pick) || p.title.includes(pick)) : pages.find((p) => /tauri\.localhost\/?(index\.html)?$/.test(p.url)) ?? pages[0];
const ws = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((ok, bad) => { ws.onopen = ok; ws.onerror = bad; });
let id = 1;
const send = (method, params = {}) => ws.send(JSON.stringify({ id: id++, method, params }));

const stamps = fs.createWriteStream(`${dir}/stamps.csv`);
let n = 0, t0 = null;
ws.onmessage = (m) => {
  const r = JSON.parse(m.data);
  if (r.method !== "Page.screencastFrame") return;
  const { data, metadata, sessionId } = r.params;
  send("Page.screencastFrameAck", { sessionId });
  if (t0 == null) t0 = metadata.timestamp;
  const name = `${String(n).padStart(7, "0")}.jpg`;
  fs.writeFile(`${dir}/${name}`, Buffer.from(data, "base64"), () => {});
  stamps.write(`${name},${(metadata.timestamp - t0).toFixed(4)},${Math.round(metadata.timestamp * 1000)}\n`);
  n++;
};
send("Page.startScreencast", { format: "jpeg", quality: q, everyNthFrame: nth, maxWidth: 3840, maxHeight: 2160 });
console.log(`recording to ${dir}`);

const until = Number(secs) > 0 ? Date.now() + Number(secs) * 1000 : Infinity;
while (Date.now() < until && !fs.existsSync(stopFile)) await new Promise((r) => setTimeout(r, 100));
send("Page.stopScreencast");
await new Promise((r) => setTimeout(r, 500));
ws.close();
fs.rmSync(stopFile, { force: true });
await new Promise((r) => stamps.end(r));
console.log(`${n} frames`);
