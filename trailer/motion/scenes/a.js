// Concept A, "Stop hunting": the search for background music gets worse through the build, stops
// dead in the silent beat, and the drop answers it: have an agent build it.
import { BREAK, BUILD, DROP, END, HIT, LENGTH, SONG0, Timeline, at, bg, card, clamp, el, finale, hash, lerp, musicFx, place, play, prog, promptBox, songShot, space, text, title, E } from "./common.js";

const NAMES = ["Epic Cinematic Trailer", "Inspiring Uplift", "Motivational Corporate", "Powerful Drums Intro", "Emotional Piano Rise", "Heroic Orchestra", "Upbeat Background",
  "Dramatic Tension Build", "Big Stomp and Clap", "Dark Hybrid Trailer", "Hopeful Strings", "Action Sport Rock", "Ambient Technology", "Future Bass Opener"];
const TAGS = ["Licence $49", "Attribution required", "Subscription only", "Personal use only", "Licence $199", "Free with credit"];
const STAMPS = ["CLAIMED", "WRONG LENGTH", "$49", "OVERUSED", "WRONG MOOD", "TOO SHORT", "$199", "HEARD IT"];
const QUERIES = [[0.15, "epic background music no copyright"], [2.3, "cinematic music free for streams"], [3.95, "trailer music 60 seconds royalty free"], [5.45, "just one good track"]];
const RED = "#ff3d4a";

export default function (stage) {
  const tl = new Timeline();
  const CUT = at(24, 3);

  // --- the hunt: a results page that scrolls faster and faster, every row rejected
  const hunt = el("div", "layer", stage, { background: "#0b0c0f" });
  const sp = el("div", "space3d", hunt);
  const PW = 1500, PH = 900, ROW = 104, LINE = 330;
  const panel = el("div", "", sp, { position: "absolute", left: 0, top: 0, width: `${PW}px`, height: `${PH}px`, borderRadius: "18px", background: "#16181d", overflow: "hidden",
    boxShadow: "0 0 0 1px rgba(255,255,255,0.12), 0 60px 160px rgba(0,0,0,0.8)", fontFamily: "UI", color: "#e8eaee" });
  const list = el("div", "", panel, { position: "absolute", left: 0, right: 0, top: "120px" });
  const head = el("div", "", panel, { position: "absolute", left: 0, right: 0, top: 0, height: "120px", boxSizing: "border-box", display: "flex", alignItems: "center", gap: "26px", padding: "0 40px",
    background: "#1c1f26", borderBottom: "1px solid rgba(255,255,255,0.1)" });
  const field = el("div", "", head, { flex: "1 1 auto", height: "70px", borderRadius: "35px", background: "#0e1014", border: "1.5px solid rgba(255,255,255,0.2)", display: "flex", alignItems: "center", padding: "0 28px", gap: "18px", fontSize: "32px" });
  field.innerHTML = `<svg width="30" height="30" viewBox="0 0 24 24" fill="none" stroke="#9aa3b2" stroke-width="2.4" stroke-linecap="round"><circle cx="10.5" cy="10.5" r="6.5"/><path d="M15.5 15.5L21 21"/></svg>`;
  const query = el("span", "", field), caret = el("span", "", field, { width: "2px", height: "38px", background: "#fff", marginLeft: "-14px" });
  const count = el("div", "", head, { flex: "0 0 auto", fontSize: "24px", color: "#8a92a0" });
  const scroll = (u) => 70 * u + 7.2 * u ** 3;
  const rows = [];
  for (let i = 0; i < 36; i++) {
    const row = el("div", "", list, { position: "absolute", left: 0, right: 0, top: `${i * ROW}px`, height: `${ROW}px`, boxSizing: "border-box", display: "flex", alignItems: "center", gap: "26px", padding: "0 40px", borderBottom: "1px solid rgba(255,255,255,0.06)" });
    let bars = "";
    for (let k = 0; k < 64; k++) { const hgt = 4 + 38 * hash(i * 100 + k) * (0.35 + 0.65 * Math.sin((k / 64) * Math.PI)); bars += `<rect x="${k * 5}" y="${(44 - hgt) / 2}" width="3" height="${hgt}" rx="1.5"/>`; }
    row.innerHTML = `<div style="flex:0 0 auto;width:54px;height:54px;border-radius:50%;border:2px solid rgba(255,255,255,0.35);display:flex;align-items:center;justify-content:center"><svg width="18" height="20" viewBox="0 0 18 20"><path d="M2 1l15 9-15 9z" fill="#dfe3ea"/></svg></div>
      <div style="flex:0 0 420px"><div style="font-weight:700;font-size:29px">${NAMES[i % NAMES.length]} ${1 + Math.floor(hash(i + 40) * 18)}</div><div style="font-size:21px;color:#8a92a0;margin-top:4px">${1 + Math.floor(hash(i + 9) * 3)}:${String(Math.floor(hash(i + 3) * 60)).padStart(2, "0")} · ${90 + Math.floor(hash(i + 5) * 60)} BPM</div></div>
      <svg style="flex:1 1 auto" height="44" viewBox="0 0 320 44" preserveAspectRatio="none" fill="#5b6472">${bars}</svg>
      <div style="flex:0 0 auto;font-size:22px;color:#c9ced8;border:1px solid rgba(255,255,255,0.22);border-radius:8px;padding:8px 14px">${TAGS[i % TAGS.length]}</div>`;
    const stamp = el("div", "", row, { position: "absolute", left: "560px", top: "50%", fontFamily: "DIN", fontWeight: 700, fontStretch: "80%", fontSize: "50px", letterSpacing: "0.1em", color: RED,
      border: `5px solid ${RED}`, borderRadius: "10px", padding: "2px 22px 0", background: "rgba(22,24,29,0.82)", whiteSpace: "nowrap" });
    stamp.textContent = STAMPS[i % STAMPS.length];
    // when the row's middle crosses the line under the search box
    let when = 0.35 * (i + 1);
    if (i * ROW + ROW / 2 > LINE) for (when = 0; when < 9 && i * ROW + ROW / 2 - scroll(when) > LINE; when += 1 / 120);
    rows.push({ row, stamp, when, tilt: (hash(i * 13) - 0.5) * 10 });
  }
  const red = el("div", "layer", hunt, { background: "radial-gradient(ellipse at 50% 50%, rgba(255,30,45,0) 35%, rgba(255,30,45,0.5) 100%)", mixBlendMode: "screen" });
  // the clock
  const clock = el("div", "", hunt, { position: "absolute", left: "50%", top: "986px", transform: "translate(-50%, -50%)", display: "flex", alignItems: "baseline", gap: "30px", fontFamily: "DIN", color: "#fff", whiteSpace: "nowrap",
    padding: "10px 44px 4px", borderRadius: "16px", background: "rgba(8,9,12,0.88)", boxShadow: "0 0 0 1px rgba(255,255,255,0.14), 0 20px 60px rgba(0,0,0,0.7)" });
  el("span", "", clock, { fontWeight: 400, fontSize: "30px", letterSpacing: "0.3em", color: "#aab2c0" }).textContent = "TIME SPENT SEARCHING";
  const digits = el("span", "", clock, { fontWeight: 700, fontStretch: "84%", fontSize: "88px" });
  const cells = [..."00:00:00"].map((ch) => { const c = el("span", "", digits, { display: "inline-block", width: ch === ":" ? "0.34em" : "0.58em", textAlign: "center" }); c.textContent = ch; return c; });
  tl.add(0, BREAK, hunt, (u) => {
    const uu = Math.min(u, CUT), p = uu / CUT, s = scroll(uu), stopped = u >= CUT;
    place(panel, PW, PH, { x: 960, y: lerp(500, 470, p), z: lerp(-420, 240, E.in2(p)), ry: lerp(13, -5, p), rx: lerp(7, 2, p), rz: lerp(-1.5, 0.6, p) });
    list.style.transform = `translateY(${-s}px)`;
    for (const r of rows) {
      const since = uu - r.when, on = since >= 0;
      r.stamp.style.opacity = on ? 1 : 0;
      r.stamp.style.transform = `translateY(-50%) rotate(${r.tilt}deg) scale(${on ? lerp(2.4, 1, E.out5(prog(since, 0, 0.14))) : 1})`;
      for (const k of r.row.children) if (k !== r.stamp) k.style.opacity = on ? 0.32 : 1;
    }
    let q = QUERIES[0];
    for (const x of QUERIES) if (uu >= x[0]) q = x;
    query.textContent = q[1].slice(0, Math.max(0, Math.floor((uu - q[0]) * 38)));
    caret.style.opacity = Math.floor(u * 4) % 2 ? 0 : 1;
    count.textContent = `${(48213 - Math.floor(s / ROW)).toLocaleString("en-US")} results`;
    const secs = Math.floor(11520 * p ** 2.2);
    const str = `${String(Math.floor(secs / 3600)).padStart(2, "0")}:${String(Math.floor(secs / 60) % 60).padStart(2, "0")}:${String(secs % 60).padStart(2, "0")}`;
    cells.forEach((c, i) => { c.textContent = str[i]; });
    red.style.opacity = p * p;
    hunt.style.filter = stopped ? "brightness(0.22) saturate(0.3) blur(12px)" : "";
  });
  // the verdicts get louder: one a beat in bar 23, two a beat in bar 24
  const shouts = [[at(23, 1), "CLAIMED.", 240], [at(23, 2), "$49.", 300], [at(23, 3), "TOO SHORT.", 240], [at(23, 4), "OVERUSED.", 250],
    [at(24, 1), "NO.", 330], [at(24, 1.5), "NO.", 420], [at(24, 2), "NO.", 520], [at(24, 2.5), "NO.", 640]];
  shouts.forEach(([a, word, size], i) => {
    const b = i + 1 < shouts.length ? shouts[i + 1][0] : CUT;
    const tx = title(tl, stage, a, b, [word], { size, width: 78, color: RED, x: 960 + (hash(i * 5 + 1) - 0.5) * (i < 4 ? 700 : 160), y: 520 + (hash(i * 5 + 2) - 0.5) * (i < 4 ? 420 : 80),
      in: "slam", from: 1.7, inDur: 0.12, out: "cut", drift: 0.08, shadow: "0 0 60px rgba(255,40,60,0.6), 0 10px 50px rgba(0,0,0,0.8)" });
    tx.pos.style.rotate = `${(hash(i * 5 + 3) - 0.5) * 12}deg`;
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
