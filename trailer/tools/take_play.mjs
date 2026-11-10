// Plays the open song from the start while record.mjs films, and logs where the playhead is
// against the wall clock, so the edit can put the take in time with the music.
//   node take_play.mjs <name> [bars=32] [tail seconds=1.5]
// Writes work/capture/<name>_sync.json: { sr, bpm, log: [[wall clock ms, frame, playing], ...] }.
import * as fs from "node:fs";
import { connect } from "./cdp.mjs";

const name = process.argv[2] ?? "play";
const bars = Number(process.argv[3] ?? 32), tail = Number(process.argv[4] ?? 1.5);
const c = await connect();
let s = await c.invoke("state");
if (s.playing) { await c.invoke("toggle"); await c.sleep(400); }
await c.invoke("seek", { frame: 0 });
await c.sleep(1500);
const bpm = await c.js(`window.__playlist.song().song.bpm`);
const end = Math.round((bars * 4 * 60 / bpm + tail) * s.sr);
const log = [];
await c.invoke("toggle");
for (;;) {
  s = await c.invoke("state");
  log.push([Date.now(), s.pos, s.playing]);
  if (s.pos >= end || (log.length > 20 && !s.playing)) break;
  await c.sleep(25);
}
if (s.playing) await c.invoke("toggle");
fs.writeFileSync(new URL(`../work/capture/${name}_sync.json`, import.meta.url), JSON.stringify({ sr: s.sr, bpm, log }));
console.log(`${log.length} positions, last frame ${s.pos} (${(s.pos / s.sr).toFixed(2)} s)`);
c.close();
