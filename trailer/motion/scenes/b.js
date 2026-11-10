// Concept B, "Mood": a prompt box takes one mood after another through the build, each changing
// the picture; the silent beat leaves the empty box; the drop says the line.
import { BREAK, BUILD, DROP, END, HIT, LENGTH, SONG0, W, H, Timeline, at, bg, card, el, finale, hash, lerp, level, musicFx, place, prog, promptBox, songShot, space, title, E } from "./common.js";

const MOODS = [
  [at(21), at(22), "storm", "rainy 2 a.m. drive", "rgba(40,90,255,0.75)", 1],
  [at(22), at(23), "sunrise", "sunrise, windows down", "rgba(255,140,40,0.7)", 1],
  [at(23), at(24), "storm2", "final boss energy", "rgba(210,30,120,0.8)", 1],
  [at(24), at(24, 3), "clouds", "falling through clouds", "rgba(30,200,190,0.6)", 2],
  [at(24, 3), at(24, 3.25), "stacks", "heartbreak", "rgba(60,80,220,0.7)", 1],
  [at(24, 3.25), at(24, 3.5), "fpv", "victory lap", "rgba(255,190,40,0.7)", 1],
  [at(24, 3.5), at(24, 3.75), "wave", "3 a.m. focus", "rgba(40,170,255,0.7)", 1],
  [at(24, 3.75), BREAK, "flight", "the last level", "rgba(255,60,90,0.7)", 1],
];
const LAYERS = [["PIANO", "#f2c85b"], ["STRINGS", "#e08a3c"], ["BASS", "#4a86e8"], ["ARP", "#2fbf9b"], ["DRUMS", "#e0524a"], ["HORNS", "#f0b040"]];
const moodAt = (u) => { let m = MOODS[0]; for (const x of MOODS) if (u >= x[0]) m = x; return m; };

export default function (stage) {
  const tl = new Timeline();

  // --- the moods
  for (const [a, b, clip, , colour, speed] of MOODS) bg(tl, stage, a, b, clip, { dim: 0.95, sat: 1.15, speed, tint: colour, blend: "overlay", zoom: [1.05, 1.16] });
  // a row of bars that follows the music, in the mood's colour
  const meter = el("canvas", "layer", stage);
  meter.width = W; meter.height = H;
  const g = meter.getContext("2d");
  tl.add(0, BREAK, meter, (u, d, t) => {
    const amount = 0.5 + 0.5 * prog(u, 0, BREAK);
    g.clearRect(0, 0, W, H);
    g.fillStyle = moodAt(u)[4].replace(/[\d.]+\)$/, "0.85)");
    for (let j = 0; j < 120; j++) {
      const lv = level(t + SONG0 - Math.abs(j - 59.5) * 0.011);
      const hgt = 6 + amount * 420 * (0.35 * lv.all + 0.65 * (j % 2 ? lv.high : lv.low)) * (0.45 + 0.55 * hash(j * 3 + Math.floor(t * 15)));
      g.fillRect(j * 16 + 3, H - hgt, 10, hgt);
    }
  });
  let box;
  const sp = space(tl, stage, 0, DROP, (u) => {
    const quiet = u >= BREAK, m = moodAt(u);
    const since = u - m[0], fast = m[1] - m[0] < 0.2;
    box.set(quiet ? "" : fast ? m[3] : m[3].slice(0, Math.floor(since * 42)), quiet ? Math.floor((u - BREAK) * 6) % 2 === 0 : true, "What are you in the mood for?");
    const sway = Math.sin(u * 0.9);
    place(box.el, box.w, box.h, { x: 960, y: 520, z: quiet ? 60 : lerp(-260, 60, prog(u, 0, BREAK)) + 40 * E.out3(prog(since, 0, 0.25)), ry: quiet ? 0 : sway * 7, rx: quiet ? 0 : 5 - sway * 2 });
    box.el.style.boxShadow = `0 40px 120px rgba(0,0,0,0.65), 0 0 ${quiet ? 60 : 130}px ${quiet ? "rgba(90,150,255,0.3)" : m[4]}`;
  });
  box = promptBox(sp, { w: 1320, h: 160, size: 54 });

  // --- the drop: the line
  bg(tl, stage, DROP, at(26), "smash", { dim: 0.8 });
  bg(tl, stage, at(26), at(27), "stacks", { dim: 0.7, from: 1 });
  title(tl, stage, DROP, at(27), ["MAKE THE MUSIC"], { size: 150, width: 84, weight: 500, y: 400, in: "slam", inDur: 0.4, out: "cut", drift: 0.02 });
  title(tl, stage, at(25, 3), at(27), ["YOU’RE IN THE MOOD FOR."], { size: 168, width: 78, y: 610, in: "slam", from: 2.6, inDur: 0.35, out: "cut", drift: 0.03 });

  // --- the agent builds it, layer by layer
  bg(tl, stage, at(27), HIT, "ridge", { dim: 0.7, speed: 1.6, tint: "rgba(70,60,255,0.55)", blend: "overlay" });
  let build;
  const chips = [];
  const sp2 = space(tl, stage, at(27), HIT, (u, d) => {
    const p = u / d;
    build.seq.at(lerp(232, 540, p));
    build.pose({ x: 960, y: 520, z: lerp(-900, 0, E.out5(prog(u, 0, 0.7))) + p * 110, ry: lerp(-10, 8, p), rx: lerp(9, 3, p), o: prog(u, 0, 0.08) });
    build.shine(prog(u, 0.3, 1.5));
    chips.forEach((c, i) => {
      const since = u - i * 0.46875, q = E.out5(prog(since, 0, 0.5));
      const left = i % 2 === 0, row = Math.floor(i / 2);
      place(c, 330, 96, { x: left ? lerp(-200, 232, q) : lerp(2120, 1688, q), y: 280 + row * 190 + Math.sin(u * 2 + i) * 6, z: lerp(-400, 0, q), ry: left ? 14 : -14, o: since >= 0 ? prog(since, 0, 0.1) : 0 });
    });
  });
  build = card(sp2, "take_build", { w: 1020, crop: BUILD, glow: "rgba(120,150,255,0.35)" });
  for (const [name, colour] of LAYERS) {
    const c = el("div", "", sp2, { position: "absolute", left: 0, top: 0, width: "330px", height: "96px", boxSizing: "border-box", borderRadius: "48px", display: "flex", alignItems: "center", gap: "22px", padding: "0 34px",
      background: "rgba(16,18,24,0.9)", border: `2px solid ${colour}`, boxShadow: `0 20px 60px rgba(0,0,0,0.6), 0 0 50px ${colour}55`, fontFamily: "DIN", fontWeight: 700, fontStretch: "86%", fontSize: "50px", letterSpacing: "0.08em", color: "#fff" });
    el("div", "", c, { width: "26px", height: "26px", borderRadius: "50%", background: colour, boxShadow: `0 0 24px ${colour}` });
    el("span", "", c, { paddingTop: "6px" }).textContent = name;
    chips.push(c);
  }
  title(tl, stage, at(27), HIT, ["THE AGENT BUILDS IT."], { size: 62, weight: 300, width: 100, track: 0.3, y: 96, in: "track", inDur: 0.7, out: "cut", mask: false });
  title(tl, stage, at(28, 3), HIT, ["LAYER BY LAYER."], { size: 150, width: 84, y: 950, in: "slam", from: 2, inDur: 0.28, out: "cut", drift: 0.03 });

  // --- the proof
  bg(tl, stage, HIT, END, "dive", { dim: 0.6, speed: 1.2, tint: "rgba(60,90,255,0.4)", blend: "overlay" });
  songShot(tl, stage, HIT, END, { w: 1150, y: 465, glow: "rgba(150,110,255,0.45)" });
  title(tl, stage, HIT + 0.12, at(30), ["THIS TRACK WAS MADE IN OTODAW."], { size: 92, width: 84, y: 968, in: "rise", inDur: 0.45, stag: 0.012, drift: 0.01 });
  title(tl, stage, at(30), END, ["BY ITS AGENT. IN 23 MINUTES."], { size: 92, width: 84, y: 968, in: "rise", inDur: 0.45, stag: 0.012, out: "cut", drift: 0.01 });

  finale(tl, stage, "WHAT ARE YOU IN THE MOOD FOR?", { glow: "rgba(130,90,255,0.36)" });

  const hits = [...MOODS.map(([a]) => [a, a < at(24, 3) ? 0.55 : 0.35, 0.09]), [DROP, 1, 0.2], [at(25, 3), 0.5, 0.1], [at(26), 0.5, 0.12], [at(27), 0.55, 0.12], [at(28, 3), 0.35, 0.08], [HIT, 1, 0.22], [at(30), 0.3, 0.1], [END, 1, 0.35]];
  return { duration: LENGTH, audioStart: SONG0, update(t, frame) { tl.update(t); musicFx(t, frame, hits); } };
}
