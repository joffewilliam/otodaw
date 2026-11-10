// Concept C, "A real DAW, with an agent inside": the app's own screens gather in space through
// the build, the silent beat names it, and the drop shows what the agent does with it.
import { BOX, BREAK, DROP, END, HIT, LENGTH, MIXER, PANEL, SONG, SONG0, TABLE, Timeline, at, bg, card, el, finale, lerp, musicFx, prog, songShot, space, stars, title, E } from "./common.js";

export default function (stage) {
  const tl = new Timeline();
  const CUT = at(24, 3);

  // --- the screens gather
  const sky = stars(stage, 420);
  tl.add(0, BREAK, sky.el, (u) => {
    const uu = Math.min(u, CUT);
    sky.draw(uu * 0.02 + 0.012 * uu ** 2.2, 0.004 + 0.05 * prog(u, CUT - 0.5, CUT) + 0.012 * prog(u, 0, CUT), 0.9);
  });
  const sp = el("div", "space3d", stage);
  const rig = el("div", "", sp, { position: "absolute", inset: 0, transformStyle: "preserve-3d" });
  const screens = [
    { take: "shot_piano", crop: PANEL, w: 820, a: at(21, 1), x: 330, y: 330, z: 0, label: "PIANO ROLL", time: (u) => 25.4 + u },
    { take: "shot_mixer", crop: MIXER, w: 820, a: at(21, 3), x: 1600, y: 300, z: -160, label: "MIXER", song: true },
    { take: "shot_browser", crop: PANEL, w: 760, a: at(22, 1), x: 250, y: 800, z: -300, label: "SAMPLE BROWSER", time: (u) => 22.6 + u * 1.4 },
    { take: "shot_thread", crop: TABLE, w: 500, a: at(22, 3), x: 1690, y: 790, z: -240, label: "THE AGENT’S REPORT", time: (u) => 42.5 + u * 0.6 },
    { take: "play_song", crop: SONG, w: 900, a: at(23, 1), x: 960, y: 560, z: 140, label: "ARRANGEMENT", song: true, glow: "rgba(80,140,255,0.5)" },
  ];
  for (const s of screens) {
    s.card = card(rig, s.take, { w: s.w, crop: s.crop, glow: s.glow });
    s.tag = el("div", "", rig, { position: "absolute", left: 0, top: 0, fontFamily: "DIN", fontWeight: 400, fontSize: "30px", letterSpacing: "0.32em", color: "#cfe0ff", whiteSpace: "nowrap", textShadow: "0 0 24px rgba(120,170,255,0.8)" });
    s.tag.textContent = s.label;
  }
  tl.add(0, CUT, sp, (u, d, t) => {
    const p = u / d;
    rig.style.transform = `translateZ(${lerp(-900, -380, E.inOut(p))}px) rotateY(${lerp(-24, 16, p ** 1.4)}deg) rotateX(${lerp(8, 2, p)}deg)`;
    const away = E.in3(prog(u, d - 0.4, d));
    for (const s of screens) {
      const since = u - s.a, q = E.out5(prog(since, 0, 0.9));
      if (s.song) s.card.seq.song(t + SONG0); else s.card.seq.at(s.time(Math.max(0, since)));
      const y = s.y + Math.sin(u * 0.8 + s.x) * 10, z = s.z + lerp(-5200, 0, q) + away * 3600, ry = (960 - s.x) * 0.02;
      s.card.pose({ x: s.x, y, z, ry, o: since < 0 ? 0 : prog(since, 0, 0.12), blur: away * 14 });
      s.card.shine(prog(since, 0.3, 1.4));
      s.tag.style.transform = `translate3d(${s.x - s.card.w / 2}px, ${y + s.card.h / 2 + 18}px, ${z}px) rotateY(${ry}deg)`;
      s.tag.style.opacity = prog(since, 0.6, 1) * (s.song && s.a > 3 ? 1 - away : 1 - prog(u, at(23) - 0.3, at(23)));
    }
  });
  [["REAL-TIME RUST ENGINE", at(21), at(22)], ["VST3 + CLAP PLUGINS", at(22), at(23)], ["YOUR SAMPLES. YOUR PRESETS.", at(23), at(24)], ["SAMPLE-ACCURATE.", at(24), CUT]].forEach(([w, a, b]) =>
    title(tl, stage, a, b, [w], { size: 58, weight: 600, width: 96, track: 0.26, y: 1010, in: "track", inDur: 0.6, wide: 0.5, outDur: 0.15, drift: 0, mask: false, shadow: "0 0 30px rgba(0,0,0,0.9), 0 0 60px rgba(0,0,0,0.9)" }));
  title(tl, stage, CUT, DROP, ["A REAL DAW."], { size: 280, width: 84, in: "slam", from: 2.6, inDur: 0.22, out: "cut", drift: 0.02, shadow: "none" });

  // --- the drop
  bg(tl, stage, DROP, at(26), "smash", { dim: 0.8 });
  title(tl, stage, DROP, at(26), ["WITH AN AGENT"], { size: 180, width: 84, weight: 600, y: 395, in: "slam", inDur: 0.4, out: "cut" });
  title(tl, stage, at(25, 3), at(26), ["INSIDE."], { size: 340, width: 84, y: 655, in: "slam", from: 2.8, inDur: 0.35, out: "cut" });

  // --- one sentence in: the real chat box, typed in the app
  bg(tl, stage, at(26), at(27), "sea", { dim: 0.55, speed: 1.2 });
  title(tl, stage, at(26), at(27), ["ONE SENTENCE IN."], { size: 76, weight: 300, width: 100, track: 0.3, y: 270, in: "track", inDur: 0.7, out: "cut", mask: false });
  let box;
  const sp2 = space(tl, stage, at(26), at(27), (u, d) => {
    const p = u / d;
    box.seq.at(11.78 + Math.min(u * 3.6, 5.3));
    box.pose({ x: 960, y: 570, z: lerp(-600, 40, E.out5(prog(u, 0, 0.6))) + p * 70, ry: lerp(12, -5, p), rx: lerp(12, 3, p), o: prog(u, 0, 0.1) });
    box.shine(prog(u, 1.2, 1.8));
  });
  box = card(sp2, "shot_type", { w: 1640, crop: BOX, radius: 20, glow: "rgba(90,150,255,0.5)" });

  // --- what the agent does, a screen and a line every half bar
  bg(tl, stage, at(27), HIT, "ridge", { dim: 0.5, speed: 2 });
  const jobs = [
    ["WRITES", "THE PARTS.", "shot_piano", PANEL, (u) => 26 + u * 2],
    ["PICKS", "THE SOUNDS.", "shot_browser", PANEL, (u) => 30.0 + u * 1.3],
    ["MIXES", "THE LEVELS.", "shot_mixer", MIXER, null],
    ["CHECKS", "ITS WORK.", "shot_thread", TABLE, (u) => 42.8 + u],
  ];
  jobs.forEach(([big, small, take, crop, time], k) => {
    const a = at(27) + k * 0.9375, b = a + 0.9375;
    let c;
    const s3 = space(tl, stage, a, b, (u, d, t) => {
      const q = E.out5(prog(u, 0, 0.45)), out = E.in3(prog(u, d - 0.14, d));
      if (time) c.seq.at(time(u)); else c.seq.song(t + SONG0);
      c.pose({ x: lerp(2500, 1390, q) - (u / d) * 70 - out * 2300, y: 540, z: lerp(-500, 0, q), ry: lerp(-38, -16, q), rx: 4, blur: (1 - q) * 10 + out * 16 });
      c.shine(prog(u, 0.15, 0.8));
    });
    c = card(s3, take, { w: crop === TABLE ? 640 : 1040, crop, glow: "rgba(90,150,255,0.35)" });
    title(tl, stage, a, b, [big, [small, { size: 0.4, weight: 300, width: 100, track: 0.18, gap: 0.1 }]], { size: 190, width: 82, anchor: "l", x: 90, y: 540, in: "rise", inDur: 0.35, stag: 0.012, outDur: 0.1, drift: 0.02 });
  });

  // --- a finished song out
  bg(tl, stage, HIT, END, "flight", { dim: 0.6, speed: 1.3 });
  songShot(tl, stage, HIT, END, { w: 1150, y: 465 });
  title(tl, stage, HIT + 0.12, at(30), ["A FINISHED SONG OUT."], { size: 100, width: 84, y: 968, in: "rise", inDur: 0.45, stag: 0.014, drift: 0.01 });
  title(tl, stage, at(30), END, ["THIS ONE TOOK 23 MINUTES."], { size: 100, width: 84, y: 968, in: "rise", inDur: 0.45, stag: 0.014, out: "cut", drift: 0.01 });

  finale(tl, stage, "A REAL DAW. WITH AN AGENT INSIDE.", { size: 48 });

  const hits = [[at(21, 3), 0.15, 0.1], [at(22), 0.15, 0.1], [at(22, 3), 0.15, 0.1], [at(23), 0.25, 0.1], [CUT, 0.5, 0.07], [DROP, 1, 0.2], [at(25, 3), 0.5, 0.1], [at(26), 0.45, 0.1],
    ...jobs.map((j, k) => [at(27) + k * 0.9375, 0.4, 0.09]), [HIT, 1, 0.22], [at(30), 0.3, 0.1], [END, 1, 0.35]];
  return { duration: LENGTH, audioStart: SONG0, update(t, frame) { tl.update(t); musicFx(t, frame, hits); } };
}
