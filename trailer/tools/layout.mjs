// Puts the app's panels where a shot needs them, then reloads the page.
//   node layout.mjs <preset>
import { connect } from "./cdp.mjs";

const ALL = ["timeline", "piano", "changes", "chat", "options", "mixer", "rack", "browser"];
/// main, bottom row (panel: share), right column (panel: share), sizes in logical pixels
const PRESETS = {
  // the song being built: timeline, the agent's thread beside it, the mixer under it
  build: { main: "timeline", bottom: { mixer: 1 }, right: { chat: 1 }, bottom_height: 300, right_width: 470 },
  // the same with the sample browser in view
  browse: { main: "timeline", bottom: { mixer: 1 }, right: { browser: 0.62, chat: 0.38 }, bottom_height: 300, right_width: 470 },
  // the notes of one clip
  piano: { main: "piano", bottom: { timeline: 1 }, right: { chat: 1 }, bottom_height: 330, right_width: 470 },
  // the mixer as the main area
  mixer: { main: "mixer", bottom: { timeline: 1 }, right: { chat: 1 }, bottom_height: 380, right_width: 470 },
  // the agent's thread as the main area
  chat: { main: "chat", bottom: { timeline: 1 }, right: { changes: 1 }, bottom_height: 420, right_width: 470 },
  rack: { main: "timeline", bottom: { rack: 0.5, mixer: 0.5 }, right: { chat: 1 }, bottom_height: 380, right_width: 470 },
  // close-ups, for a small logical page (1280x720): one panel large, the others small
  mixer_close: { main: "mixer", bottom: { timeline: 1 }, right: { chat: 1 }, bottom_height: 170, right_width: 280 },
  piano_close: { main: "piano", bottom: { timeline: 1 }, right: { chat: 1 }, bottom_height: 150, right_width: 280 },
  browser_close: { main: "browser", bottom: { timeline: 1 }, right: { chat: 1 }, bottom_height: 150, right_width: 280 },
  chat_close: { main: "timeline", bottom: {}, right: { chat: 1 }, bottom_height: 150, right_width: 520 },
  // the sample browser as the main area
  browser: { main: "browser", bottom: { timeline: 1 }, right: { chat: 1 }, bottom_height: 300, right_width: 380 },
  // the finished song: every track in view, a short mixer, a narrow thread
  song: { main: "timeline", bottom: { mixer: 1 }, right: { chat: 1 }, bottom_height: 250, right_width: 380 },
  // the finished song with no mixer: the arrangement at full height and the thread
  arrange: { main: "timeline", bottom: {}, right: { chat: 1 }, bottom_height: 250, right_width: 380 },
  // the whole arrangement and nothing else
  wide: { main: "timeline", bottom: { mixer: 1 }, right: { chat: 1 }, bottom_height: 240, right_width: 300 },
};

const name = process.argv[2];
const p = PRESETS[name];
if (!p) throw new Error(`presets: ${Object.keys(PRESETS).join(", ")}`);
const bottom = Object.keys(p.bottom), right = Object.keys(p.right);
const shown = [p.main, ...bottom, ...right];
const layout = {
  version: 1,
  main: p.main,
  bottom,
  right,
  bottom_widths: Object.values(p.bottom),
  right_heights: Object.values(p.right),
  bottom_height: p.bottom_height,
  right_width: p.right_width,
  hidden: ALL.filter((x) => !shown.includes(x)).map((panel) => ({ panel, row: "bottom", i: 0, share: 0.2 })),
};
const c = await connect();
await c.invoke("layout_save", { layout });
await c.js("location.reload()");
await c.sleep(2500);
console.log(JSON.stringify(await c.invoke("layout_load")));
c.close();
