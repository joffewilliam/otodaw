// Sets how the timeline shows the open song, then reloads the page: the height of track rows
// and group rows in logical pixels, and whether automation lanes show.
//   node view.mjs <track height> <group height> <lanes: show|hide>
import { connect } from "./cdp.mjs";

const [trackH, groupH, lanes = "hide"] = process.argv.slice(2);
const c = await connect();
const out = await c.js(`(() => {
  const p = window.__playlist, name = p.song().song.name;
  const heights = {};
  for (const r of p.rows()) if (!r.name.startsWith("lane:")) heights[r.name] = r.group ? ${Number(groupH)} : ${Number(trackH)};
  localStorage.setItem("playlist.heights." + name, JSON.stringify(heights));
  const had = JSON.parse(localStorage.getItem("playlist.lanes." + name) || "{}");
  const keys = [...new Set([...(had.hidden || []), ...p.lanes().map((l) => l.key)])];
  localStorage.setItem("playlist.lanes." + name, JSON.stringify({ open: [], hidden: ${lanes === "hide"} ? keys : [] }));
  return Object.keys(heights).length + " rows, " + keys.length + " lanes";
})()`);
console.log(out);
await c.js("location.reload()");
await c.sleep(3000);
c.close();
