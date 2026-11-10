// The hunt for background music: a results page that scrolls faster and faster, every row
// rejected, a clock counting the hours, and verdicts shouted across the frame.
import { BEAT, E, clamp, el, hash, lerp, place, prog, title } from "./common.js";

const NAMES = ["Epic Cinematic Trailer", "Inspiring Uplift", "Motivational Corporate", "Powerful Drums Intro", "Emotional Piano Rise", "Heroic Orchestra", "Upbeat Background",
  "Dramatic Tension Build", "Big Stomp and Clap", "Dark Hybrid Trailer", "Hopeful Strings", "Action Sport Rock", "Ambient Technology", "Future Bass Opener"];
const TAGS = ["Licence $49", "Attribution required", "Subscription only", "Personal use only", "Licence $199", "Free with credit"];
const STAMPS = ["CLAIMED", "WRONG LENGTH", "$49", "OVERUSED", "WRONG MOOD", "TOO SHORT", "$199", "HEARD IT"];
export const RED = "#ff3d4a";

/// The hunt from `a` to `b` (scene seconds). It runs until `cut`, then stands still, dark and
/// blurred, behind whatever the scene puts over it.
///   queries: [[seconds after a, text]]   what gets typed into the search box
///   shouts:  [[scene seconds, word, size]] verdicts across the frame, each until the next
///   distance: pixels the list scrolls; typing: letters a second; onBeat: stamps land on half beats;
///   fadeIn: seconds the page takes to appear
export function hunt(tl, stage, a, cut, b, o) {
  const CUT = cut - a, D = o.distance ?? 2494;
  const layer = el("div", "layer", stage, { background: "#0b0c0f" });
  const sp = el("div", "space3d", layer);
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
  const scroll = (u) => { const p = clamp(u / CUT); return D * (0.184 * p + 0.816 * p ** 3); };
  const rows = [];
  for (let i = 0; i < Math.ceil((D + PH) / ROW) + 2; i++) {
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
    let when = (CUT / 19) * (i + 1);
    if (i * ROW + ROW / 2 > LINE) for (when = 0; when < CUT + 3 && i * ROW + ROW / 2 - scroll(when) > LINE; when += 1 / 120);
    if (o.onBeat) when = Math.ceil(when / (BEAT / 2) - 1e-6) * (BEAT / 2);
    rows.push({ row, stamp, when, tilt: (hash(i * 13) - 0.5) * 10 });
  }
  const red = el("div", "layer", layer, { background: "radial-gradient(ellipse at 50% 50%, rgba(255,30,45,0) 35%, rgba(255,30,45,0.5) 100%)", mixBlendMode: "screen" });
  const clock = el("div", "", layer, { position: "absolute", left: "50%", top: "986px", transform: "translate(-50%, -50%)", display: "flex", alignItems: "baseline", gap: "30px", fontFamily: "DIN", color: "#fff", whiteSpace: "nowrap",
    padding: "10px 44px 4px", borderRadius: "16px", background: "rgba(8,9,12,0.88)", boxShadow: "0 0 0 1px rgba(255,255,255,0.14), 0 20px 60px rgba(0,0,0,0.7)" });
  el("span", "", clock, { fontWeight: 400, fontSize: "30px", letterSpacing: "0.3em", color: "#aab2c0" }).textContent = "TIME SPENT SEARCHING";
  const digits = el("span", "", clock, { fontWeight: 700, fontStretch: "84%", fontSize: "88px" });
  const cells = [..."00:00:00"].map((ch) => { const c = el("span", "", digits, { display: "inline-block", width: ch === ":" ? "0.34em" : "0.58em", textAlign: "center" }); c.textContent = ch; return c; });
  tl.add(a, b, layer, (u) => {
    const uu = Math.min(u, CUT), p = uu / CUT, s = scroll(uu), stopped = u >= CUT, fade = o.fadeIn ? prog(u, 0, o.fadeIn) : 1;
    place(panel, PW, PH, { x: 960, y: lerp(500, 470, p), z: lerp(-420, 240, E.in2(p)), ry: lerp(13, -5, p), rx: lerp(7, 2, p), rz: lerp(-1.5, 0.6, p), o: fade });
    list.style.transform = `translateY(${-s}px)`;
    for (const r of rows) {
      const since = uu - r.when, on = since >= 0;
      r.stamp.style.opacity = on ? 1 : 0;
      r.stamp.style.transform = `translateY(-50%) rotate(${r.tilt}deg) scale(${on ? lerp(2.4, 1, E.out5(prog(since, 0, 0.14))) : 1})`;
      for (const k of r.row.children) if (k !== r.stamp) k.style.opacity = on ? 0.32 : 1;
    }
    let q = o.queries[0];
    for (const x of o.queries) if (uu >= x[0]) q = x;
    query.textContent = q[1].slice(0, Math.max(0, Math.floor((uu - q[0]) * (o.typing ?? 38))));
    caret.style.opacity = Math.floor(u * 4) % 2 ? 0 : 1;
    count.textContent = `${(48213 - Math.floor(s / ROW)).toLocaleString("en-US")} results`;
    const secs = Math.floor(11520 * p ** 2.2);
    const str = `${String(Math.floor(secs / 3600)).padStart(2, "0")}:${String(Math.floor(secs / 60) % 60).padStart(2, "0")}:${String(secs % 60).padStart(2, "0")}`;
    cells.forEach((c, i) => { c.textContent = str[i]; });
    clock.style.opacity = fade;
    red.style.opacity = p * p;
    layer.style.filter = stopped ? "brightness(0.22) saturate(0.3) blur(12px)" : "";
  });
  o.shouts.forEach(([at, word, size], i) => {
    const end = i + 1 < o.shouts.length ? o.shouts[i + 1][0] : cut, wide = i < o.shouts.length - 4;
    const tx = title(tl, stage, at, end, [word], { size, width: 78, color: RED, x: 960 + (hash(i * 5 + 1) - 0.5) * (wide ? 700 : 160), y: 520 + (hash(i * 5 + 2) - 0.5) * (wide ? 420 : 80),
      in: "slam", from: 1.7, inDur: 0.12, out: "cut", drift: 0.08, shadow: "0 0 60px rgba(255,40,60,0.6), 0 10px 50px rgba(0,0,0,0.8)" });
    tx.pos.style.rotate = `${(hash(i * 5 + 3) - 0.5) * 12}deg`;
  });
}
