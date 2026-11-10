// Concept A, "Stop hunting": the search for background music gets worse through the build, stops
// dead in the silent beat, and the drop answers it: have an agent build it.
import { BREAK, BUILD, DROP, END, HIT, LENGTH, SONG0, Timeline, at, bg, card, finale, lerp, musicFx, place, prog, promptBox, songShot, space, title, E } from "./common.js";
import { hunt } from "./hunt.js";

export default function (stage) {
  const tl = new Timeline();
  const CUT = at(24, 3);

  // --- the hunt
  hunt(tl, stage, 0, CUT, BREAK, {
    queries: [[0.15, "epic background music no copyright"], [2.3, "cinematic music free for streams"], [3.95, "trailer music 60 seconds royalty free"], [5.45, "just one good track"]],
    shouts: [[at(23, 1), "CLAIMED.", 240], [at(23, 2), "$49.", 300], [at(23, 3), "TOO SHORT.", 240], [at(23, 4), "OVERUSED.", 250], [at(24, 1), "NO.", 330], [at(24, 1.5), "NO.", 420], [at(24, 2), "NO.", 520], [at(24, 2.5), "NO.", 640]],
  });
  title(tl, stage, CUT, DROP, ["STOP HUNTING."], { size: 250, width: 84, in: "slam", from: 2.6, inDur: 0.22, out: "cut", drift: 0.02, shadow: "none" });

  // --- the drop: the answer
  bg(tl, stage, DROP, at(26), "smash", { dim: 0.8 });
  title(tl, stage, DROP, at(26), ["HAVE AN AGENT"], { size: 180, width: 84, weight: 600, y: 395, in: "slam", inDur: 0.4, out: "cut" });
  title(tl, stage, at(25, 3), at(26), ["BUILD IT."], { size: 330, width: 84, y: 650, in: "slam", from: 2.8, inDur: 0.35, out: "cut" });

  // --- say what you need
  bg(tl, stage, at(26), at(27), "wave", { dim: 0.6, blur: 6 });
  title(tl, stage, at(26), at(27), ["SAY WHAT YOU NEED."], { size: 76, weight: 300, width: 100, track: 0.3, y: 280, in: "track", inDur: 0.7, out: "cut", mask: false });
  const ask = "Background music for my stream. 60 seconds. Start small, end huge.";
  let box;
  const sp2 = space(tl, stage, at(26), at(27), (u, d) => {
    const p = u / d;
    box.set(ask.slice(0, Math.floor(u * 62)), u < 1.4 || Math.floor(u * 6) % 2 === 0);
    box.press(prog(u, 3 * 0.46875, 3 * 0.46875 + 0.4));
    place(box.el, box.w, box.h, { x: 960, y: 560, z: lerp(-500, 60, E.out5(prog(u, 0, 0.6))) + p * 60, ry: lerp(-14, 6, p), rx: lerp(12, 3, p), o: prog(u, 0, 0.1) });
  });
  box = promptBox(sp2, { w: 1500, h: 170, size: 42 });

  // --- it builds: the arrangement filling in, sped up
  bg(tl, stage, at(27), HIT, "ridge", { dim: 0.62, speed: 1.6 });
  let build;
  const sp3 = space(tl, stage, at(27), HIT, (u, d) => {
    const p = u / d;
    build.seq.at(lerp(232, 540, p));
    build.pose({ x: lerp(640, 700, p), y: 540, z: lerp(-700, 0, E.out5(prog(u, 0, 0.7))) + p * 90, ry: lerp(22, 9, p), rx: lerp(8, 3, p), o: prog(u, 0, 0.08) });
    build.shine(prog(u, 0.3, 1.5));
  });
  build = card(sp3, "take_build", { w: 1180, crop: BUILD, glow: "rgba(255,180,80,0.3)" });
  [["IT WRITES.", at(27, 1), 330], ["IT ARRANGES.", at(27, 3), 460], ["IT MIXES.", at(28, 1), 590]].forEach(([w, a, y]) =>
    title(tl, stage, a, HIT, [w], { size: 96, width: 84, anchor: "l", x: 1310, y, in: "rise", inDur: 0.4, out: "cut", drift: 0 }));
  title(tl, stage, at(28, 3), HIT, ["YOU DIRECT."], { size: 112, width: 84, anchor: "l", x: 1310, y: 770, color: "#8fbcff", in: "slam", from: 1.8, inDur: 0.25, out: "cut", drift: 0.02 });

  // --- the proof: this song, playing in the app
  bg(tl, stage, HIT, END, "flight", { dim: 0.6, speed: 1.3 });
  songShot(tl, stage, HIT, END, { w: 1150, y: 465 });
  title(tl, stage, HIT + 0.12, at(30), ["THIS SONG WAS MADE IN OTODAW."], { size: 92, width: 84, y: 968, in: "rise", inDur: 0.45, stag: 0.012, drift: 0.01 });
  title(tl, stage, at(30), END, ["BY ITS AGENT. IN 23 MINUTES."], { size: 92, width: 84, y: 968, in: "rise", inDur: 0.45, stag: 0.012, out: "cut", drift: 0.01 });

  finale(tl, stage, "STOP HUNTING. START MAKING.");

  const hits = [[CUT, 0.45, 0.07], [DROP, 1, 0.2], [at(25, 3), 0.5, 0.1], [at(26), 0.45, 0.1], [at(27), 0.55, 0.12], [at(28, 3), 0.3, 0.08], [HIT, 1, 0.22], [at(30), 0.3, 0.1], [END, 1, 0.35]];
  return { duration: LENGTH, audioStart: SONG0, update(t, frame) { tl.update(t); musicFx(t, frame, hits, { build: 6 }); } };
}
