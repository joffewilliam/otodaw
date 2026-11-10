// What the three concept tests share: the bars they cover (21 to 32 of the song), graded stock
// backgrounds, titles, a prompt box, a star field, the effects that follow the music, the shot of
// the finished song playing, and the end card with the name.
import { BAR, BEAT, E, W, H, Timeline, card, clamp, el, flashes, footage, fx, hash, lerp, level, play, prog, text } from "../engine.js";

/// The bars a scene covers. The tests cover 21 to 32; the full cut calls setSpan(1, 32).
export let FIRST_BAR = 21, SONG0 = (FIRST_BAR - 1) * BAR, LENGTH = 12 * BAR;
/// Scene seconds at a bar and beat of the song.
export const at = (bar, beat = 1) => (bar - FIRST_BAR) * BAR + (beat - 1) * BEAT;
/// The silent beat, the drop, the second impact and the final hit, in scene seconds.
export let BREAK = at(24, 4), DROP = at(25), HIT = at(29), END = at(31);
export function setSpan(first, bars) {
  FIRST_BAR = first; SONG0 = (first - 1) * BAR; LENGTH = bars * BAR;
  BREAK = at(24, 4); DROP = at(25); HIT = at(29); END = at(31);
}

/// The parts of the app's window in each take, as fractions [x0, y0, x1, y1].
export const PANEL = [0, 0.103, 0.778, 0.785];      // piano roll, browser (close-up takes)
export const MIXER = [0, 0.103, 0.775, 0.755];
export const TABLE = [0.6, 0.2, 0.985, 0.9];        // the agent's report in the thread take
export const BOX = [0.5975, 0.89, 0.97, 0.955];     // the chat box in the typing take
export const BUILD = [0, 0.068, 0.7535, 0.716];     // the arrangement while the agent builds
export const SONG = [0, 0.068, 0.778, 0.985];       // the arrangement of the finished song

/// Places a node of size w x h in 3D with its centre at (x, y).
export function place(node, w, h, { x = W / 2, y = H / 2, z = 0, rx = 0, ry = 0, rz = 0, s = 1, o = 1, blur = 0 }) {
  node.style.transform = `translate3d(${x - w / 2}px, ${y - h / 2}px, ${z}px) rotateX(${rx}deg) rotateY(${ry}deg) rotateZ(${rz}deg) scale(${s})`;
  node.style.opacity = o;
  node.style.filter = blur > 0.05 ? `blur(${blur}px)` : "";
}

/// A stock clip as the background from a to b: graded, slowly zooming, punching in on the cut.
export function bg(tl, stage, a, b, name, o = {}) {
  const f = footage(stage, name);
  const tint = el("div", "layer", f.el, { background: o.tint ?? "linear-gradient(180deg, rgba(20,40,80,0.35), rgba(0,0,0,0.55))", mixBlendMode: o.blend ?? "multiply" });
  const [z0, z1] = o.zoom ?? [1.03, 1.12];
  tl.add(a, b, f.el, (u, d) => {
    const cut = o.punch === false ? 1 : E.out3(prog(u, 0, 0.3));
    f.at((o.from ?? 0) + u * (o.speed ?? 1));
    f.img.style.transform = `scale(${lerp(z0, z1, u / d) * lerp(1.16, 1, cut)})`;
    const blur = (o.blur ?? 0) + (1 - cut) * 9;
    f.img.style.filter = `brightness(${o.dim ?? 0.85}) contrast(1.12) saturate(${o.sat ?? 0.9})${blur > 0.05 ? ` blur(${blur}px)` : ""}`;
    tint.style.opacity = o.tintAmount ?? 1;
  });
  return f;
}

/// A title from a to b. The options are those of text() and play().
export function title(tl, stage, a, b, lines, o = {}) {
  const tx = text(stage, lines, { mask: (o.in ?? "rise") === "rise", ...o });
  tl.add(a, b, tx.pos, (u, d) => play(tx, u, d, o));
  return tx;
}

/// A 3D space for app screens, shown from a to b. draw(u, d, t) poses what is in it.
export function space(tl, stage, a, b, draw) {
  const s = el("div", "space3d", stage);
  tl.add(a, b, s, draw);
  return s;
}

/// A prompt box (w x h), drawn here rather than filmed, so each concept can say its own request.
/// set(string, caret) writes it.
export function promptBox(parent, o = {}) {
  const w = o.w ?? 1300, h = o.h ?? 150, size = o.size ?? 46;
  const box = el("div", "", parent, {
    position: "absolute", left: 0, top: 0, width: `${w}px`, height: `${h}px`, boxSizing: "border-box", borderRadius: `${h * 0.3}px`,
    background: "linear-gradient(180deg, rgba(34,38,48,0.96), rgba(20,22,28,0.96))", border: "1.5px solid rgba(255,255,255,0.22)",
    boxShadow: `0 40px 120px rgba(0,0,0,0.65), 0 0 90px ${o.glow ?? "rgba(90,150,255,0.35)"}`, display: "flex", alignItems: "center", padding: `0 ${h * 0.24}px 0 ${h * 0.36}px`,
    fontFamily: "UI", fontSize: `${size}px`, color: "#f1f3f7", whiteSpace: "nowrap", transformOrigin: "50% 50%",
  });
  const words = el("span", "", box, { flex: "1 1 auto", overflow: "hidden" });
  const typed = el("span", "", words), caret = el("span", "", words, { display: "inline-block", width: "3px", height: `${size * 1.15}px`, background: "#8fb8ff", verticalAlign: "-0.2em", marginLeft: "4px" });
  const hint = el("span", "", words, { color: "rgba(255,255,255,0.38)" });
  const send = el("div", "", box, { flex: "0 0 auto", width: `${h * 0.56}px`, height: `${h * 0.56}px`, borderRadius: "50%", background: "#4c8dff", display: "flex", alignItems: "center", justifyContent: "center" });
  send.innerHTML = `<svg width="${h * 0.3}" height="${h * 0.3}" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"><path d="M12 20V5M5 12l7-7 7 7"/></svg>`;
  return {
    el: box, w, h,
    set(str, caretOn = true, placeholder = "") { typed.textContent = str; hint.textContent = str ? "" : placeholder; caret.style.opacity = caretOn ? 1 : 0; },
    /// The send button lights up as p goes 0 to 1.
    press(p) { send.style.transform = `scale(${1 + 0.35 * Math.sin(Math.PI * clamp(p))})`; send.style.boxShadow = p > 0 ? `0 0 ${60 * (1 - p) + 20}px ${20 * (1 - p)}px rgba(110,170,255,${0.9 * (1 - p)})` : ""; },
  };
}

/// A field of stars to fly through. draw(travel, streak, alpha): travel is the distance flown.
export function stars(parent, n = 320) {
  const c = el("canvas", "layer", parent);
  c.width = W; c.height = H;
  const g = c.getContext("2d");
  return {
    el: c,
    draw(travel, streak = 0.02, alpha = 1) {
      g.clearRect(0, 0, W, H);
      g.lineCap = "round";
      for (let i = 0; i < n; i++) {
        const x = hash(i * 3 + 1) * 2 - 1, y = hash(i * 3 + 2) * 2 - 1;
        let z = (hash(i * 3 + 3) - travel) % 1;
        if (z < 0) z += 1;
        const z2 = z + streak, k = 520 / (z + 0.05), k2 = 520 / (z2 + 0.05);
        const a = alpha * clamp(1.2 - z) * clamp(z * 12) * (0.35 + 0.65 * hash(i * 7));
        g.strokeStyle = `rgba(${170 + 60 * hash(i * 5)}, ${200 + 40 * hash(i * 11)}, 255, ${a})`;
        g.lineWidth = clamp(2.6 * (1 - z), 0.6, 2.6);
        g.beginPath();
        g.moveTo(W / 2 + x * k, H / 2 + y * k * 0.6);
        g.lineTo(W / 2 + x * k2, H / 2 + y * k2 * 0.6);
        g.stroke();
      }
    },
  };
}

/// The frame-wide effects for scene time t. Nothing here is random from frame to frame, so text
/// stays steady: the frame bumps on each beat of the drop, the camera is knocked on the three big
/// hits, `hits` ([time, strength, decay]) flash, and nothing moves in the silent beat.
/// o.build is how far (pixels) the frame sways by the end of the build; o.sway(t) gives the
/// sway in pixels instead, for a scene that wants it elsewhere.
export function musicFx(t, frame, hits, o = {}) {
  const quiet = t >= BREAK && t < DROP, drop = t >= DROP && t < END;
  const fl = flashes(t, hits);
  const rise = t < BREAK ? prog(t, 0, BREAK) : 0;
  const beat = drop ? Math.exp(-(((t - DROP) % BEAT) / 0.09)) : 0;
  const sway = o.sway ? o.sway(t) : rise * rise * (o.build ?? 0);
  const knock = flashes(t, [[DROP, 10, 0.14], [HIT, 10, 0.14], [END, 14, 0.18]]) + sway;
  const TAU = Math.PI * 2;
  fx(frame, {
    move: quiet ? [0, 0] : [knock * (0.6 * Math.sin(t * 13.7 * TAU) + 0.4 * Math.sin(t * 8.3 * TAU + 1)), knock * (0.6 * Math.sin(t * 11.9 * TAU + 2) + 0.4 * Math.sin(t * 6.1 * TAU + 0.5))],
    zoom: 1 + 0.008 * beat + knock * 0.0006,
    flash: 0,   // no white frames: hits show as colour fringe, glow, rings and wipes
    split: quiet ? 0 : fl * 10 + beat * 1.5 + sway * 0.3,
    bloom: quiet ? 0.4 : 0.5 + fl * 0.3 + beat * 0.1,
    grainAmount: 0.09,
  });
}

/// A ring of light that spreads from (x, y) at time t0, like a shock wave.
export function ring(tl, parent, t0, o = {}) {
  const r = el("div", "", parent, { position: "absolute", left: `${(o.x ?? W / 2) - 200}px`, top: `${(o.y ?? H / 2) - 200}px`, width: "400px", height: "400px", boxSizing: "border-box", borderRadius: "50%",
    border: `5px solid ${o.color ?? "rgba(215,232,255,0.95)"}`, boxShadow: `0 0 50px 8px ${o.glow ?? "rgba(120,170,255,0.7)"}, inset 0 0 50px 8px ${o.glow ?? "rgba(120,170,255,0.7)"}` });
  const d = o.dur ?? 0.75;
  tl.add(t0, t0 + d, r, (u) => { const p = u / d; r.style.transform = `scale(${lerp(0.15, o.size ?? 6.5, E.out3(p))})`; r.style.opacity = (1 - p) ** 1.6; r.style.borderWidth = `${lerp(7, 1, p)}px`; });
}

/// A streak of light across the frame at height y at time t0, like a lens flare on a hit.
export function streak(tl, parent, t0, o = {}) {
  const s = el("div", "", parent, { position: "absolute", left: 0, top: `${(o.y ?? H / 2) - 5}px`, width: "100%", height: "10px", filter: "blur(2px)",
    background: `linear-gradient(90deg, rgba(0,0,0,0) 0%, ${o.color ?? "rgba(140,185,255,0.7)"} 30%, #fff 50%, ${o.color ?? "rgba(140,185,255,0.7)"} 70%, rgba(0,0,0,0) 100%)` });
  const d = o.dur ?? 0.55;
  tl.add(t0, t0 + d, s, (u) => { const p = u / d; s.style.transform = `scale(${lerp(0.15, 1.5, E.out5(p))}, ${lerp(1.6, 0.15, E.out3(p))})`; s.style.opacity = (1 - p) ** 1.3; });
}

/// The finished song playing in the app, in time with the music, from a to b. The mixer stands
/// behind it. Returns the space so a scene can put titles over it.
export function songShot(tl, stage, a, b, o = {}) {
  const sp = el("div", "space3d", stage);
  const mix = card(sp, "shot_mixer", { w: 1050, crop: MIXER });
  const song = card(sp, "play_song", { w: o.w ?? 1240, crop: SONG, glow: o.glow ?? "rgba(80,140,255,0.45)" });
  tl.add(a, b, sp, (u, d, t) => {
    const p = u / d, landed = E.out5(prog(u, 0, 0.7));
    song.seq.song(t + SONG0);
    mix.seq.song(t + SONG0);
    song.pose({ x: lerp(1010, 930, p), y: o.y ?? 560, z: lerp(-900, 0, landed) + p * 120, ry: lerp(-16, -7, p), rx: lerp(10, 4, p), o: prog(u, 0, 0.08) });
    mix.pose({ x: lerp(1720, 1640, p), y: (o.y ?? 560) + 60, z: lerp(-1700, -620, landed), ry: -34, rx: 4, o: prog(u, 0.05, 0.3) * 0.85, blur: 2.5 });
    song.shine(prog(u, 0.25, 1.3));
  });
  return sp;
}

/// The end card on the final hit: the name, a line under it, and the call to action.
export function finale(tl, stage, tagline, o = {}) {
  bg(tl, stage, END, LENGTH + 1, "sea", { dim: 0.3, speed: 0.6, zoom: [1.0, 1.12], punch: false });
  const sky = stars(stage);
  tl.add(END, LENGTH + 1, sky.el, (u) => sky.draw(0.5 * (1 - Math.exp(-u * 1.6)) + u * 0.012, 0.004 + 0.07 * Math.exp(-u * 3), 0.9));
  const glow = el("div", "layer", stage, { background: `radial-gradient(ellipse at 50% 42%, ${o.glow ?? "rgba(70,130,255,0.34)"} 0%, rgba(0,0,0,0) 58%)`, mixBlendMode: "screen" });
  tl.add(END, LENGTH + 1, glow, (u) => { glow.style.opacity = 0.5 + 0.5 * E.out3(prog(u, 0, 1.2)); });
  const name = text(stage, ["otodaw"], { size: 310, weight: 700, width: 88, track: -0.005, y: 410, shadow: "0 0 90px rgba(120,170,255,0.55), 0 10px 60px rgba(0,0,0,0.6)" });
  tl.add(END, LENGTH + 1, name.pos, (u, d) => play(name, u, d, { in: "rise", inDur: 0.9, stag: 0.06, drift: 0.03, out: "cut" }));
  // a line of light that crosses the name, like a playhead
  const head = el("div", "", stage, { position: "absolute", left: 0, top: "236px", width: "3px", height: "350px", background: "#fff", boxShadow: "0 0 30px 6px rgba(140,190,255,0.9)" });
  tl.add(END + 0.2, END + 1.5, head, (u, d) => { const p = E.inOut(u / d); head.style.transform = `translateX(${lerp(430, 1490, p)}px)`; head.style.opacity = Math.sin(Math.PI * p); });
  const line = text(stage, [tagline], { size: o.size ?? 52, weight: 300, width: 100, track: 0.28, y: 628, mask: false });
  tl.add(END + 0.75, LENGTH + 1, line.pos, (u, d) => play(line, u, d, { in: "track", inDur: 0.9, wide: 0.6, drift: 0.01, out: "cut" }));
  const cta = el("div", "", stage, {
    position: "absolute", left: "50%", top: "800px", padding: "24px 58px 20px", borderRadius: "999px", background: "linear-gradient(180deg, #4d93ff, #2a6cf0)", color: "#fff",
    fontFamily: "DIN", fontWeight: 700, fontStretch: "88%", fontSize: "42px", letterSpacing: "0.14em", whiteSpace: "nowrap", boxShadow: "0 0 0 1.5px rgba(255,255,255,0.35), 0 0 80px rgba(80,140,255,0.7)",
  });
  cta.textContent = o.cta ?? "GET EARLY ACCESS";
  tl.add(END + 1.5, LENGTH + 1, cta, (u) => {
    const p = E.back(prog(u, 0, 0.45));
    cta.style.transform = `translate(-50%, -50%) scale(${lerp(0.8, 1, p) * (1 + 0.012 * Math.sin(u * 5))})`;
    cta.style.opacity = prog(u, 0, 0.2);
  });
  const dark = el("div", "layer", stage, { background: "#000" });
  tl.add(LENGTH - 0.6, LENGTH + 1, dark, (u) => { dark.style.opacity = E.inOut(prog(u, 0, 0.55)); });
}

export { BAR, BEAT, E, W, H, Timeline, card, clamp, el, hash, lerp, level, prog, text, play, footage };
