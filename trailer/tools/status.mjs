// Where the agent's turn stands: its state, the end of the thread, any buttons waiting in the
// thread, and what the song has so far.
import { connect } from "./cdp.mjs";

const c = await connect();
const s = await c.js(`(() => {
  const thread = document.getElementById("thread");
  const song = window.__playlist?.song?.();
  return {
    state: document.getElementById("agentstate")?.innerText ?? "",
    buttons: [...thread.querySelectorAll("button")].filter((b) => b.offsetParent).map((b) => b.innerText.trim()),
    tail: thread.innerText.slice(-${Number(process.argv[2] ?? 700)}),
    song: song ? { bpm: song.song?.bpm, key: song.song?.key, bars: song.song?.bars, tracks: (song.tracks ?? []).map((t) => t.name), clips: (song.clips ?? []).length } : null,
  };
})()`);
console.log(`state: ${s.state || "(idle)"}`);
if (s.buttons.length) console.log(`buttons: ${s.buttons.join(" | ")}`);
console.log(`song: ${JSON.stringify(s.song)}`);
console.log(`--- thread ---\n${s.tail}`);
c.close();
