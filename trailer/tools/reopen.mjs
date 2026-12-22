import { fileURLToPath } from "node:url";
// Closes and reopens the trailer's song, which clears a playback error left in the status bar.
import { connect } from "./cdp.mjs";

const path = fileURLToPath(new URL("../work/projects/anthem/anthem.song.toml", import.meta.url)).replace(/\\/g, "/");
let c = await connect();
if ((await c.invoke("project_state")).open) await c.invoke("project_close");
await c.sleep(1500);
await c.invoke("project_open", { path });
await c.sleep(1000);
await c.js("location.reload()");
c.close();
// the plugins load in the background: wait until the song is ready to play
for (let k = 0; k < 120; k++) {
  await new Promise((r) => setTimeout(r, 1000));
  try {
    c = await connect();
    const s = await c.invoke("state");
    c.close();
    if (s.song_name && !s.building && !s.rendering && s.samples_done === s.samples_total) { console.log(`ready, error: ${s.error || "none"}`); process.exit(0); }
  } catch {}
}
console.log("not ready");
process.exit(1);
