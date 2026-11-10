// The 60 second cut, "Stop hunting", on all 32 bars of the song.
//   1-2   the video is done; its music lane is empty        (piano alone)
//   3-8   the hunt, ending on "STOP HUNTING."                (strings)
//   9-12  the answer and the request                         (bass)
//   13-16 the agent builds                                   (arp)
//   17-20 it is a real DAW                                   (drums, horns)
//   21-24 what you bring, faster and faster, then the question in the silent beat
//   25-30 the drop: this song was made here
//   31-32 the name and the call to action
// No white flashes. Shots change with wipes (a playhead crossing the frame, doors, an iris) and
// hits show as rings and streaks of light.
import { BEAT, BUILD, MIXER, PANEL, SONG, TABLE, W, Timeline, at, bg, card, el, finale, footage, lerp, musicFx, place, prog, promptBox, ring, setSpan, songShot, space, stars, streak, title, E } from "./common.js";
import * as span from "./common.js";
import { hunt } from "./hunt.js";

export default function (stage) {
  setSpan(1, 32);
  const { BREAK, DROP, HIT, END, LENGTH, SONG0 } = span;
  const tl = new Timeline();
  const HALF = 2 * BEAT, X = 0.3;   // X: how long a wipe takes; the shot under it stays that long

  /// A layer for one part of the cut, shown from a to b. `wipe` is how it arrives over the part
  /// before it: "head" (a playhead crosses the frame), "doors" (opens from the middle), "iris".
  function part(a, b, wipe, base) {
    const sec = el("div", "layer", stage, base ? { background: base } : null);
    tl.add(a, b, sec, (u) => {
      const p = E.inOut(prog(u, 0, X));
      sec.style.clipPath = !wipe || u >= X ? "" : wipe === "head" ? `inset(0 ${100 * (1 - p)}% 0 0)` : wipe === "iris" ? `circle(${p * 76}% at 50% 50%)` : `inset(0 ${50 * (1 - p)}% 0 ${50 * (1 - p)}%)`;
    });
    if (wipe === "head") {
      const line = el("div", "", stage, { position: "absolute", left: "-2px", top: 0, width: "4px", height: "100%", background: "#fff", boxShadow: "0 0 40px 10px rgba(150,195,255,0.9)" });
      tl.add(a, a + X, line, (u) => { line.style.transform = `translateX(${E.inOut(u / X) * W}px)`; });
    }
    return sec;
  }

  // --- 1-2: the video editor with an empty music lane
  const p0 = part(0, at(3) + X, null, "#0a0b0e");
  const sp0 = el("div", "space3d", p0);
  const EW = 1400, EH = 800;
  const edit = el("div", "", sp0, { position: "absolute", left: 0, top: 0, width: `${EW}px`, height: `${EH}px`, borderRadius: "18px", background: "#15171c", overflow: "hidden",
    boxShadow: "0 0 0 1px rgba(255,255,255,0.12), 0 60px 160px rgba(0,0,0,0.8)", fontFamily: "DIN", color: "#cfd4dd" });
  const view = el("div", "", edit, { position: "absolute", left: "330px", top: "30px", width: "740px", height: "416px", borderRadius: "10px", overflow: "hidden", background: "#000", boxShadow: "0 0 0 1px rgba(255,255,255,0.1)" });
  const film = footage(view, "sunrise");
  const lanes = el("div", "", edit, { position: "absolute", left: "28px", right: "28px", top: "478px", bottom: "26px" });
  el("div", "", lanes, { position: "absolute", left: 0, right: 0, top: 0, height: "26px", background: "repeating-linear-gradient(90deg, rgba(255,255,255,0.3) 0 2px, transparent 2px 84px)" });
  const videoLane = el("div", "", lanes, { position: "absolute", left: 0, right: 0, top: "42px", height: "112px", display: "flex", gap: "6px" });
  [["sunrise", 250], ["flight", 190], ["wave", 310], ["fpv", 220], ["ridge", 350]].forEach(([clip, w]) =>
    el("div", "", videoLane, { flex: `0 0 ${w}px`, borderRadius: "8px", boxShadow: "inset 0 0 0 2px rgba(120,170,255,0.7)", backgroundImage: `url(/work/motion/frames/${clip}/0030.jpg)`, backgroundSize: "200px 100%" }));
  const empty = el("div", "", lanes, { position: "absolute", left: 0, right: 0, top: "170px", height: "104px", boxSizing: "border-box", borderRadius: "8px", border: "3px dashed rgba(255,255,255,0.3)", display: "flex", alignItems: "center", justifyContent: "center",
    fontWeight: 600, fontSize: "34px", letterSpacing: "0.4em", color: "rgba(255,255,255,0.5)" });
  empty.textContent = "NO MUSIC";
  const head0 = el("div", "", lanes, { position: "absolute", left: 0, top: 0, bottom: 0, width: "2px", background: "#fff", boxShadow: "0 0 12px rgba(255,255,255,0.8)" });
  tl.add(0, at(3) + X, sp0, (u) => {
    const p = prog(u, 0, at(3)), need = prog(u, at(2), at(2) + 0.5);
    film.at(u * 0.5);
    place(edit, EW, EH, { x: 960, y: lerp(430, 390, E.inOut(need)), z: lerp(-380, -120, E.out3(p)) + 170 * E.inOut(need), ry: lerp(12, -5, p), rx: lerp(7, 3, p) + 5 * need, o: prog(u, 0.1, 1.2) });
    head0.style.transform = `translateX(${lerp(60, 1300, p)}px)`;
    const pulse = 0.5 + 0.5 * Math.sin(((u - at(2)) * Math.PI * 2) / BEAT - Math.PI / 2);
    empty.style.borderColor = need ? `rgba(255,70,85,${0.55 + 0.45 * pulse * need})` : "rgba(255,255,255,0.3)";
    empty.style.color = need ? `rgba(255,90,100,${0.7 + 0.3 * pulse})` : "rgba(255,255,255,0.5)";
    empty.style.boxShadow = need ? `0 0 ${40 * pulse * need}px rgba(255,50,70,0.5), inset 0 0 ${30 * pulse * need}px rgba(255,50,70,0.25)` : "";
  });
  title(tl, p0, 0.5, at(2), ["YOUR VIDEO IS DONE."], { size: 100, width: 84, y: 950, in: "rise", inDur: 0.6, stag: 0.02, drift: 0.01 });
  title(tl, p0, at(2), at(3) + X, ["IT JUST NEEDS MUSIC."], { size: 100, width: 84, y: 950, in: "rise", inDur: 0.5, stag: 0.02, drift: 0.01, out: "cut" });

  // --- 3-8: the hunt
  const STOP = at(8, 3);
  const p1 = part(at(3), at(9) + X, "head");
  hunt(tl, p1, at(3), STOP, at(9) + X, {
    distance: 3000, typing: 30, onBeat: true,
    queries: [[0.5, "background music for my video"], [3.3, "royalty free cinematic music"], [6.0, "epic music no copyright 60 seconds"], [8.3, "just one good track"]],
    shouts: [[at(7, 1), "CLAIMED.", 240], [at(7, 2), "$49.", 300], [at(7, 3), "TOO SHORT.", 240], [at(7, 4), "OVERUSED.", 250], [at(8, 1), "NO.", 330], [at(8, 1.5), "NO.", 420], [at(8, 2), "NO.", 520], [at(8, 2.5), "NO.", 640]],
  });
  tl.add(at(8, 4), at(9) + X, el("div", "layer", p1, { background: "#000" }));
  title(tl, p1, STOP, at(9) + X, ["STOP HUNTING."], { size: 250, width: 84, in: "slam", from: 2.6, inDur: 0.22, out: "cut", drift: 0.02, shadow: "none" });

  // --- 9-10: the answer; the black opens like doors
  const p2 = part(at(9), at(11) + X, "doors");
  bg(tl, p2, at(9), at(11) + X, "smash", { dim: 0.8, punch: false, zoom: [1.12, 1.02] });
  title(tl, p2, at(9) + 0.12, at(11) + X, ["HAVE AN AGENT"], { size: 180, width: 84, weight: 600, y: 395, in: "slam", inDur: 0.4, out: "cut", drift: 0.03 });
  title(tl, p2, at(9, 3), at(11) + X, ["BUILD IT."], { size: 330, width: 84, y: 650, in: "slam", from: 2.8, inDur: 0.35, out: "cut", drift: 0.03 });
  streak(tl, p2, at(9, 3), { y: 650 });

  // --- 11-12: say what you need
  const p3 = part(at(11), at(13) + X, "head");
  bg(tl, p3, at(11), at(13) + X, "wave", { dim: 0.6, blur: 6, speed: 0.6, punch: false });
  title(tl, p3, at(11) + 0.2, at(13) + X, ["SAY WHAT YOU NEED."], { size: 76, weight: 300, width: 100, track: 0.3, y: 280, in: "track", inDur: 0.8, out: "cut", mask: false });
  const ask = "Music for my video. 60 seconds. Start small, end huge.";
  let box;
  const sp1 = space(tl, p3, at(11), at(13) + X, (u) => {
    const p = u / 3.75, sent = at(12, 3) - at(11);
    box.set(ask.slice(0, Math.floor(Math.max(0, u - 0.4) * 27)), u < sent && (u < 0.4 || u > 2.5 ? Math.floor(u * 4) % 2 === 0 : true));
    box.press(prog(u, sent, sent + 0.45));
    place(box.el, box.w, box.h, { x: 960, y: 560, z: lerp(-500, 40, E.out5(prog(u, 0, 0.7))) + p * 90, ry: lerp(-14, 7, p), rx: lerp(12, 3, p), o: prog(u, 0, 0.1) });
  });
  box = promptBox(sp1, { w: 1440, h: 170, size: 46 });
  ring(tl, p3, at(12, 3), { x: 1578, y: 560, size: 2.2, dur: 0.6 });

  // --- 13-16: the agent builds; the arrangement fills in, sped up
  const p4 = part(at(13), at(17), "head");
  bg(tl, p4, at(13), at(17), "ridge", { dim: 0.62, punch: false });
  let build;
  const sp2 = space(tl, p4, at(13), at(17), (u, d) => {
    const p = u / d;
    build.seq.at(lerp(232, 540, p));
    build.pose({ x: lerp(630, 710, p), y: 540, z: lerp(-700, 0, E.out5(prog(u, 0, 0.8))) + p * 110, ry: lerp(24, 8, p), rx: lerp(8, 3, p), o: prog(u, 0, 0.08) });
    build.shine(prog(u % 3.75, 0.4, 1.7));
  });
  build = card(sp2, "take_build", { w: 1180, crop: BUILD, glow: "rgba(255,180,80,0.3)" });
  [["IT WRITES.", 13, 330], ["IT ARRANGES.", 14, 460], ["IT MIXES.", 15, 590]].forEach(([w, bar, y]) =>
    title(tl, p4, at(bar) + (bar === 13 ? 0.25 : 0), at(17), [w], { size: 96, width: 84, anchor: "l", x: 1310, y, in: "rise", inDur: 0.45, out: "cut", drift: 0 }));
  title(tl, p4, at(16), at(17), ["YOU DIRECT."], { size: 112, width: 84, anchor: "l", x: 1310, y: 770, color: "#8fbcff", in: "slam", from: 1.8, inDur: 0.25, out: "cut", drift: 0.02 });
  streak(tl, p4, at(16), { y: 770 });

  // --- 17-20: a real DAW; its screens gather in space
  const G0 = at(17), G1 = at(21);
  const p5 = part(G0, G1 + X, null, "#000");
  const sky = stars(p5, 420);
  tl.add(G0, G1 + X, sky.el, (u) => sky.draw(u * 0.02 + 0.004 * u ** 2, 0.006 + 0.012 * (u / 7.5) + 0.05 * prog(u, 7, 7.5), 0.9));
  ring(tl, p5, G0, { size: 7 });
  title(tl, p5, G0, at(17, 3), ["AND IT’S A REAL DAW."], { size: 178, width: 82, in: "slam", from: 2.4, inDur: 0.25, outDur: 0.12, drift: 0.03, shadow: "none" });
  const sp3 = el("div", "space3d", p5);
  const rig = el("div", "", sp3, { position: "absolute", inset: 0, transformStyle: "preserve-3d" });
  const screens = [
    { take: "shot_piano", crop: PANEL, w: 820, a: at(17, 3), x: 330, y: 330, z: 0, label: "PIANO ROLL", time: (u) => 25.4 + u },
    { take: "shot_mixer", crop: MIXER, w: 820, a: at(18, 1), x: 1600, y: 300, z: -160, label: "MIXER", later: 4 },
    { take: "shot_browser", crop: PANEL, w: 760, a: at(18, 3), x: 250, y: 800, z: -300, label: "SAMPLE BROWSER", time: (u) => 22.6 + u * 1.4 },
    { take: "shot_thread", crop: TABLE, w: 500, a: at(19, 1), x: 1690, y: 790, z: -240, label: "THE AGENT’S REPORT", time: (u) => 42.5 + u * 0.6 },
    { take: "play_song", crop: SONG, w: 900, a: at(19, 3), x: 960, y: 560, z: 140, label: "ARRANGEMENT", later: 0, glow: "rgba(80,140,255,0.5)" },
  ];
  for (const s of screens) {
    s.card = card(rig, s.take, { w: s.w, crop: s.crop, glow: s.glow });
    s.tag = el("div", "", rig, { position: "absolute", left: 0, top: 0, fontFamily: "DIN", fontWeight: 400, fontSize: "30px", letterSpacing: "0.32em", color: "#cfe0ff", whiteSpace: "nowrap", textShadow: "0 0 24px rgba(120,170,255,0.8)" });
    s.tag.textContent = s.label;
  }
  tl.add(at(17, 3), G1, sp3, (u, d, t) => {
    const p = (t - G0) / (G1 - G0);
    rig.style.transform = `translateZ(${lerp(-900, -380, E.inOut(p))}px) rotateY(${lerp(-24, 16, p ** 1.4)}deg) rotateX(${lerp(8, 2, p)}deg)`;
    const away = E.in3(prog(t, G1 - 0.4, G1));
    for (const s of screens) {
      const since = t - s.a, q = E.out5(prog(since, 0, 0.9));
      // the mixer take covers bars 21 on, so it shows the song four bars ahead
      if (s.time) s.card.seq.at(s.time(Math.max(0, since))); else s.card.seq.song(t + SONG0 + s.later * 1.875);
      const y = s.y + Math.sin(t * 0.8 + s.x) * 10, z = s.z + lerp(-5200, 0, q) + away * 3600, ry = (960 - s.x) * 0.02;
      s.card.pose({ x: s.x, y, z, ry, o: since < 0 ? 0 : prog(since, 0, 0.12), blur: away * 14 });
      s.card.shine(prog(since, 0.3, 1.4));
      s.tag.style.transform = `translate3d(${s.x - s.card.w / 2}px, ${y + s.card.h / 2 + 18}px, ${z}px) rotateY(${ry}deg)`;
      s.tag.style.opacity = prog(since, 0.6, 1) * (1 - prog(t, at(20) - 0.3, at(20)));
    }
  });
  [["REAL-TIME RUST ENGINE", 18], ["VST3 + CLAP PLUGINS", 19], ["YOUR SAMPLES. YOUR PRESETS.", 20]].forEach(([w, bar]) =>
    title(tl, p5, at(bar), at(bar + 1), [w], { size: 58, weight: 600, width: 96, track: 0.26, y: 1010, in: "track", inDur: 0.6, wide: 0.5, outDur: 0.15, drift: 0, mask: false, shadow: "0 0 30px rgba(0,0,0,0.9), 0 0 60px rgba(0,0,0,0.9)" }));

  // --- 21-22: what you bring and keep, a screen and a line every half bar
  const p6 = part(at(21), at(23), "head");
  bg(tl, p6, at(21), at(23), "fpv", { dim: 0.5, speed: 0.8, punch: false });
  const jobs = [
    ["BRING", "YOUR PLUGINS.", "shot_mixer", MIXER, null],
    ["BRING", "YOUR SAMPLES.", "shot_browser", PANEL, (u) => 30.0 + u * 1.3],
    ["EDIT", "EVERY NOTE.", "shot_piano", PANEL, (u) => 26 + u * 2],
    ["CUT IT", "TO THE BAR.", "play_song", SONG, null],
  ];
  jobs.forEach(([big, small, take, crop, time], k) => {
    const a = at(21) + k * HALF, b = a + HALF;
    let c;
    const s4 = space(tl, p6, a, b, (u, d, t) => {
      const q = E.out5(prog(u, 0, 0.45)), out = E.in3(prog(u, d - 0.14, d));
      if (time) c.seq.at(time(u)); else c.seq.song(t + SONG0);
      c.pose({ x: lerp(2500, 1390, q) - (u / d) * 70 - out * 2300, y: 540, z: lerp(-500, 0, q), ry: lerp(-38, -16, q), rx: 4, blur: (1 - q) * 10 + out * 16 });
      c.shine(prog(u, 0.15, 0.8));
    });
    c = card(s4, take, { w: crop === SONG ? 900 : 1040, crop, glow: "rgba(90,150,255,0.35)" });
    title(tl, p6, a + (k ? 0 : 0.15), b, [big, [small, { size: 0.4, weight: 300, width: 100, track: 0.18, gap: 0.1 }]], { size: 190, width: 82, anchor: "l", x: 90, y: 540, in: "rise", inDur: 0.35, stag: 0.012, outDur: 0.1, drift: 0.02 });
  });

  // --- 23-24: yours, a word a beat; then the tunnel and the question in the silent beat
  const ASK = at(24, 3), T0 = at(23);
  const p7 = part(T0, DROP + X, null, "#000");
  const sky2 = stars(p7, 520);
  const light = el("div", "layer", p7, { background: "radial-gradient(circle at 50% 50%, rgba(200,225,255,0.9) 0%, rgba(120,170,255,0.3) 20%, rgba(0,0,0,0) 52%)", mixBlendMode: "screen" });
  tl.add(T0, BREAK, sky2.el, (u) => {
    const uu = Math.min(u, ASK - T0);
    sky2.draw(0.05 * uu + 0.09 * uu ** 2.4, 0.01 + 0.06 * prog(uu, 0, ASK - T0) ** 2, u > uu ? 0.45 : 0.95);
  });
  tl.add(at(23, 4), ASK, light, (u, d) => { const p = u / d; light.style.opacity = 0.8 * p * p; light.style.transform = `scale(${lerp(0.3, 1.5, p * p)})`; });
  [["YOUR MOOD.", 1], ["YOUR LENGTH.", 2], ["YOUR SONG.", 3]].forEach(([w, beat]) => {
    title(tl, p7, at(23, beat), at(23, beat + 1), [w], { size: 240, width: 82, in: "slam", from: 1.9, inDur: 0.16, out: "cut", drift: 0.06, shadow: "none" });
    streak(tl, p7, at(23, beat), { dur: 0.4 });
  });
  title(tl, p7, ASK, DROP + X, ["AND THIS SONG?"], { size: 250, width: 84, in: "slam", from: 2.6, inDur: 0.22, out: "cut", drift: 0.02, shadow: "none" });

  // --- 25-26: the drop; the picture opens from the middle
  const p8 = part(DROP, at(27) + X, "iris");
  bg(tl, p8, DROP, at(27) + X, "stacks", { dim: 0.72, punch: false, zoom: [1.14, 1.02] });
  ring(tl, p8, DROP, { size: 8, dur: 0.9 });
  title(tl, p8, DROP + 0.1, at(27) + X, ["MADE IN"], { size: 170, width: 84, weight: 600, track: 0.12, y: 370, in: "slam", inDur: 0.4, out: "cut", drift: 0.03 });
  title(tl, p8, at(25, 3), at(27) + X, ["OTODAW."], { size: 380, width: 84, y: 650, in: "slam", from: 2.8, inDur: 0.35, out: "cut", drift: 0.03 });
  streak(tl, p8, at(25, 3), { y: 650 });

  // --- 27-30: the proof; this song playing in the app, in time
  const p9 = part(at(27), END, "head");
  bg(tl, p9, at(27), HIT, "flight", { dim: 0.6, punch: false });
  bg(tl, p9, HIT, END, "dive", { dim: 0.6 });
  songShot(tl, p9, at(27), END, { w: 1150, y: 465 });
  ring(tl, p9, HIT, { x: 930, y: 465, size: 7 });
  title(tl, p9, at(27) + 0.25, HIT, ["WRITTEN AND MIXED BY ITS AGENT."], { size: 92, width: 84, y: 968, in: "rise", inDur: 0.45, stag: 0.012, outDur: 0.12, drift: 0.01 });
  title(tl, p9, HIT, END, ["IN 23 MINUTES."], { size: 150, width: 84, y: 955, in: "slam", from: 2.2, inDur: 0.3, out: "cut", drift: 0.03 });

  // --- 31-32: the name
  finale(tl, stage, "STOP HUNTING. START MAKING.");
  ring(tl, stage, END, { y: 410, size: 8, dur: 1.1 });

  // the picture comes up from black
  const dark = el("div", "layer", stage, { background: "#000" });
  tl.add(0, 1.2, dark, (u) => { dark.style.opacity = 1 - E.inOut(prog(u, 0.1, 1.1)); });

  // moments the colour fringe and the glow answer to
  const hits = [[STOP, 0.5, 0.07], [at(9, 3), 0.6, 0.1], [at(16), 0.3, 0.08], [G0, 0.8, 0.15], ...jobs.map((j, k) => [at(21) + k * HALF, 0.4, 0.09]), [at(23, 1), 0.4, 0.07], [at(23, 2), 0.4, 0.07], [at(23, 3), 0.4, 0.07],
    [ASK, 0.5, 0.07], [DROP, 1, 0.2], [at(25, 3), 0.6, 0.1], [HIT, 1, 0.22], [END, 1, 0.3]];
  const sway = (t) => (t >= at(3) && t < STOP ? 5 * prog(t, at(3), STOP) ** 3 : 0);
  return { duration: LENGTH, audioStart: SONG0, update(t, frame) { tl.update(t); musicFx(t, frame, hits, { sway }); } };
}
