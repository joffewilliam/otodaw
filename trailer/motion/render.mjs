// Renders a motion scene to video: serves this folder, opens the page in headless Chrome,
// steps it one frame at a time and pipes each frame to ffmpeg, then adds the song.
//   node render.mjs <scene> <out.mp4> [scale=1] [from s] [to s]
//   node render.mjs <scene> <out.jpg> still <seconds>[,<seconds>...] [scale=1]
// scale 1 is 1920x1080, scale 2 is 3840x2160. FFMPEG names the ffmpeg binary.
import { spawn, spawnSync } from "node:child_process";
import * as fs from "node:fs";
import * as http from "node:http";
import * as path from "node:path";
import { fileURLToPath } from "node:url";

const here = fileURLToPath(new URL(".", import.meta.url));
const work = path.resolve(here, "../work"), fonts = path.resolve("C:/Windows/Fonts");
const [scene, out, ...rest] = process.argv.slice(2);
const isStill = rest[0] === "still";
const scale = Number((isStill ? rest[2] : rest[0]) ?? 1);
const FF = process.env.FFMPEG ?? spawnSync("python", ["-c", "import imageio_ffmpeg;print(imageio_ffmpeg.get_ffmpeg_exe())"]).stdout.toString().trim();
const CHROME = "C:/Program Files/Google/Chrome/Application/chrome.exe";
/// A free port on this machine.
const freePort = () => new Promise((ok) => { const s = http.createServer(); s.listen(0, "127.0.0.1", () => { const p = s.address().port; s.close(() => ok(p)); }); });
const PORT = await freePort(), CDP = await freePort();

// --- files of this folder, the work folder under /work/, and the Windows fonts under /fonts/
const TYPES = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".json": "application/json", ".jpg": "image/jpeg", ".png": "image/png", ".ttf": "font/ttf", ".svg": "image/svg+xml" };
const server = http.createServer((req, res) => {
  const url = decodeURIComponent(req.url.split("?")[0]);
  const file = url.startsWith("/work/") ? path.join(work, url.slice(6)) : url.startsWith("/fonts/") ? path.join(fonts, url.slice(7)) : path.join(here, url === "/" ? "index.html" : url);
  if (!file.startsWith(work) && !file.startsWith(here) && !file.startsWith(fonts)) { res.writeHead(403).end(); return; }
  fs.readFile(file, (err, data) => {
    if (err) { res.writeHead(404).end(); return; }
    res.writeHead(200, { "Content-Type": TYPES[path.extname(file)] ?? "application/octet-stream", "Cache-Control": "no-store" }).end(data);
  });
});
await new Promise((ok) => server.listen(PORT, "127.0.0.1", ok));

// --- headless Chrome with its own profile
const profile = path.join(work, "motion", `chrome-${process.pid}`);   // one per run, so renders can run side by side
const chrome = spawn(CHROME, ["--headless=new", `--remote-debugging-port=${CDP}`, `--user-data-dir=${profile}`, "--hide-scrollbars", "--window-size=1920,1080",
  "--force-color-profile=srgb", "--disable-background-timer-throttling", "--disable-renderer-backgrounding", "--no-first-run", "--no-default-browser-check", "about:blank"], { stdio: "ignore" });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let page;
for (let k = 0; k < 100 && !page; k++) {
  await sleep(200);
  try { page = (await (await fetch(`http://127.0.0.1:${CDP}/json`)).json()).find((p) => p.type === "page"); } catch {}
}
if (!page) throw new Error("Chrome did not start");
const ws = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((ok, bad) => { ws.onopen = ok; ws.onerror = bad; });
let id = 1;
const waiting = new Map();
ws.onmessage = (m) => {
  const r = JSON.parse(m.data);
  const w = waiting.get(r.id);
  if (!w) return;
  waiting.delete(r.id);
  r.error ? w.bad(new Error(r.error.message)) : w.ok(r.result);
};
const cdp = (method, params = {}) => new Promise((ok, bad) => { waiting.set(id, { ok, bad }); ws.send(JSON.stringify({ id: id++, method, params })); });
async function js(expr) {
  const r = await cdp("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true });
  if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
  return r.result.value;
}
const quit = async (code) => {
  try { await cdp("Browser.close"); } catch {}
  chrome.kill();
  server.close();
  for (let k = 0; k < 20; k++) { try { fs.rmSync(profile, { recursive: true, force: true }); break; } catch { await sleep(250); } }
  process.exit(code);
};

try {
  await cdp("Emulation.setDeviceMetricsOverride", { width: 1920, height: 1080, deviceScaleFactor: scale, mobile: false });
  await cdp("Page.enable");
  await cdp("Page.navigate", { url: `http://127.0.0.1:${PORT}/index.html?scene=${scene}` });
  for (let k = 0; k < 300; k++) {
    await sleep(100);
    const s = await js("window.state || ''");
    if (s === "ready") break;
    if (s.startsWith("error")) throw new Error(s);
    if (k === 299) throw new Error("the page did not get ready");
  }
  const info = await js("window.info");
  const shot = async (f, format, quality) => {
    await js(`window.seek(${f})`);
    return Buffer.from((await cdp("Page.captureScreenshot", { format, quality, optimizeForSpeed: false })).data, "base64");
  };
  if (isStill) {
    // several times, separated by commas, write out_<seconds>.jpg each
    const times = rest[1].split(",").map(Number);
    for (const s of times) fs.writeFileSync(times.length > 1 ? out.replace(/\.jpg$/, `_${s.toFixed(2)}.jpg`) : out, await shot(Math.round(s * info.fps), "jpeg", 92));
    await quit(0);
  }
  const from = Number(rest[1] ?? 0), to = Number(rest[2] ?? info.duration);
  const f0 = Math.round(from * info.fps), f1 = Math.round(to * info.fps);
  const silent = out.replace(/\.mp4$/, ".video.mp4");
  const enc = spawn(FF, ["-hide_banner", "-loglevel", "error", "-y", "-f", "image2pipe", "-c:v", scale > 1 ? "png" : "mjpeg", "-r", String(info.fps), "-i", "-",
    "-vf", "scale=out_color_matrix=bt709:out_range=tv", "-c:v", "libx264", "-preset", scale > 1 ? "slow" : "medium", "-crf", scale > 1 ? "15" : "17", "-pix_fmt", "yuv420p",
    "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709", "-color_range", "tv", "-movflags", "+faststart", silent], { stdio: ["pipe", "inherit", "inherit"] });
  const t0 = Date.now();
  for (let f = f0; f < f1; f++) {
    const img = await shot(f, scale > 1 ? "png" : "jpeg", 96);
    if (!enc.stdin.write(img)) await new Promise((r) => enc.stdin.once("drain", r));
    if ((f - f0) % 60 === 0) console.log(`${(f / info.fps).toFixed(1)} s  (${((Date.now() - t0) / 1000).toFixed(0)} s)`);
  }
  enc.stdin.end();
  await new Promise((ok) => enc.on("exit", ok));
  const len = (f1 - f0) / info.fps;
  const r = spawnSync(FF, ["-hide_banner", "-loglevel", "error", "-y", "-i", silent, "-ss", (info.audioStart + from).toFixed(6), "-i", path.join(work, "audio", "anthem.wav"),
    "-map", "0:v", "-map", "1:a", "-c:v", "copy", "-af", "apad", "-c:a", "aac", "-b:a", "320k", "-ar", "48000", "-t", len.toFixed(6), "-movflags", "+faststart", out], { stdio: "inherit" });
  if (r.status) throw new Error("adding the audio failed");
  fs.rmSync(silent);
  console.log(`${out}: ${f1 - f0} frames in ${((Date.now() - t0) / 1000).toFixed(0)} s`);
  await quit(0);
} catch (e) {
  console.error(e.message);
  await quit(1);
}
