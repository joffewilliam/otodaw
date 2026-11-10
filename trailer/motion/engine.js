// What every motion scene is built from: time helpers, image sequences (stock clips and takes of
// the app), text set letter by letter, app screens placed in 3D, and the effects over the frame.
// A scene is a pure function of time: update(t) sets every style, so any frame can be drawn alone.
export const FPS = 30, W = 1920, H = 1080, BAR = 1.875, BEAT = BAR / 4;
export const clamp = (x, a = 0, b = 1) => Math.min(b, Math.max(a, x));
export const lerp = (a, b, p) => a + (b - a) * p;
export const prog = (t, a, b) => clamp((t - a) / (b - a));
export const E = {
  lin: (x) => x,
  in2: (x) => x * x,
  in3: (x) => x * x * x,
  out2: (x) => 1 - (1 - x) ** 2,
  out3: (x) => 1 - (1 - x) ** 3,
  out5: (x) => 1 - (1 - x) ** 5,
  inOut: (x) => x * x * (3 - 2 * x),
  expo: (x) => (x >= 1 ? 1 : 1 - 2 ** (-10 * x)),
  back: (x) => 1 + 2.70158 * (x - 1) ** 3 + 1.70158 * (x - 1) ** 2,
};
/// A fixed pseudo-random number in 0..1 for a whole number: the same frame always looks the same.
export const hash = (n) => { const x = Math.sin(n * 127.1 + 311.7) * 43758.5453; return x - Math.floor(x); };

export let data = null;
export const pending = [];

export async function load() {
  data = await (await fetch("/work/motion/data.json")).json();
  await Promise.all(['300 80px "DIN"', '700 80px "DIN"', '400 20px "UI"', '700 20px "UI"'].map((f) => document.fonts.load(f)));
  grain();
}

export function el(tag, cls, parent, css) {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (css) Object.assign(e.style, css);
  if (parent) parent.append(e);
  return e;
}

/// The song's level at a song time: low (kick, impacts), high (snare, hats), all. Each 0 to 1.
export function level(songTime) {
  const k = clamp(Math.floor(songTime * FPS), 0, data.levels.all.length - 1);
  return { low: data.levels.low[k], high: data.levels.high[k], all: data.levels.all[k] };
}

// --- pictures ------------------------------------------------------------------------------

class Seq {
  constructor(parent) { this.img = el("img", "seq", parent); this.cur = ""; }
  set(src) {
    if (src === this.cur) return;
    this.cur = src;
    this.img.src = src;
    pending.push(this.img.decode().catch(() => {}));
  }
}

/// A stock clip filling a layer. at(seconds into the clip).
export function footage(parent, name, css) {
  const layer = el("div", "layer", parent, css);
  const seq = new Seq(layer), n = data.clips[name];
  return {
    el: layer, img: seq.img,
    at(sec) { seq.set(`/work/motion/frames/${name}/${String(clamp(Math.floor(sec * FPS + 1e-6), 0, n - 1) + 1).padStart(4, "0")}.jpg`); },
  };
}

/// A take of the app as a picture inside `parent`. at(take seconds), song(song seconds), mark(name).
export function take(parent, name) {
  const info = data.takes[name], seq = new Seq(parent);
  const find = (t) => {
    let lo = 0, hi = info.times.length - 1;
    while (lo < hi) { const m = (lo + hi + 1) >> 1; if (info.times[m] <= t) lo = m; else hi = m - 1; }
    return lo;
  };
  return {
    img: seq.img, info,
    at(t) { seq.set(`/work/capture/${name}/${info.files[find(t)]}`); },
    song(s) { this.at(info.a + info.b * s); },
    mark: (what) => info.marks[what],
  };
}

/// An app screen in 3D space: a rounded card showing a take, or the part `crop` of it
/// ([x0, y0, x1, y1] as fractions). `space` is an element with class space3d.
export function card(space, name, o = {}) {
  const crop = o.crop ?? [0, 0, 1, 1];
  const w = o.w ?? 1200, h = o.h ?? (w * (crop[3] - crop[1]) * 9) / ((crop[2] - crop[0]) * 16);
  const c = el("div", "card", space, { width: `${w}px`, height: `${h}px` });
  if (o.radius != null) c.style.borderRadius = `${o.radius}px`;
  if (o.glow) c.style.boxShadow = `0 0 0 1px rgba(255,255,255,0.16), 0 50px 140px rgba(0,0,0,0.7), 0 0 140px ${o.glow}`;
  const seq = take(c, name);
  const iw = w / (crop[2] - crop[0]), ih = h / (crop[3] - crop[1]);
  Object.assign(seq.img.style, { width: `${iw}px`, height: `${ih}px`, left: `${-crop[0] * iw}px`, top: `${-crop[1] * ih}px` });
  const sheen = el("div", "sheen", c);
  sheen.style.opacity = 0;
  return {
    el: c, seq, w, h,
    pose({ x = W / 2, y = H / 2, z = 0, rx = 0, ry = 0, rz = 0, s = 1, o = 1, blur = 0 }) {
      c.style.transform = `translate3d(${x - w / 2}px, ${y - h / 2}px, ${z}px) rotateX(${rx}deg) rotateY(${ry}deg) rotateZ(${rz}deg) scale(${s})`;
      c.style.opacity = o;
      c.style.filter = blur > 0.05 ? `blur(${blur}px)` : "";
    },
    /// A band of light crossing the card as p goes 0 to 1.
    shine(p) { sheen.style.opacity = p <= 0 || p >= 1 ? 0 : 1; sheen.style.transform = `translateX(${lerp(-110, 300, p)}%) skewX(-12deg)`; },
  };
}

// --- text ----------------------------------------------------------------------------------

/// Lines of text set letter by letter, centred on (x, y) (or with its left or right edge there:
/// anchor "l" or "r"). A line is a string or [string, {size, weight, width, track, color}] where
/// size is a multiple of the block's size.
export function text(parent, lines, o = {}) {
  const size = o.size ?? 120, track = o.track ?? 0.04;
  const shift = { c: "-50%", l: "0", r: "-100%" }[o.anchor ?? "c"];
  const pos = el("div", "tx", parent, {
    left: `${o.x ?? W / 2}px`, top: `${o.y ?? H / 2}px`, transform: `translate(${shift}, -50%)`,
    textAlign: { c: "center", l: "left", r: "right" }[o.anchor ?? "c"], fontSize: `${size}px`, fontWeight: o.weight ?? 700,
    fontStretch: `${o.width ?? 80}%`, letterSpacing: `${track}em`, color: o.color ?? "#fff",
    textShadow: o.shadow ?? `0 ${size * 0.03}px ${size * 0.22}px rgba(0,0,0,0.55)`,
  });
  const box = el("div", "", pos, { transformOrigin: { c: "50% 50%", l: "0 50%", r: "100% 50%" }[o.anchor ?? "c"] });
  const chars = [], rows = [];
  for (const line of lines) {
    const [str, lo] = typeof line === "string" ? [line, {}] : line;
    const ln = el("div", "ln", box);
    if (lo.size) ln.style.fontSize = `${lo.size}em`;
    if (lo.weight) ln.style.fontWeight = lo.weight;
    if (lo.width) ln.style.fontStretch = `${lo.width}%`;
    if (lo.track != null) ln.style.letterSpacing = `${lo.track}em`;
    if (lo.color) ln.style.color = lo.color;
    if (lo.gap != null) ln.style.marginTop = `${lo.gap}em`;
    if (o.mask !== false) ln.style.clipPath = "inset(-30% -20% -6% -20%)";
    const mine = [];
    for (const ch of str) { const s = el("span", "ch", ln); s.textContent = ch; chars.push(s); mine.push(s); }
    rows.push({ el: ln, chars: mine });
  }
  return { pos, box, chars, rows, track, size };
}

/// Draws a text at `u` seconds into its `d` seconds on screen.
///   in: "rise" (letters come up from under their line), "slam" (the block lands from large),
///       "track" (letters close in from wide spacing), "fade", "type" (letter after letter)
///   out: "fade", "cut"
export function play(tx, u, d, o = {}) {
  const kind = o.in ?? "rise", inDur = o.inDur ?? 0.55, outDur = o.outDur ?? 0.22, stag = o.stag ?? 0.022;
  let scale = 1 + (o.drift ?? 0.035) * (u / d), op = 1, blur = 0, ty = 0;
  let spacing = "";
  tx.chars.forEach((c, i) => {
    let t = "", a = 1;
    if (kind === "rise") {
      const p = E.expo(prog(u, i * stag, i * stag + inDur));
      t = p < 1 ? `translateY(${(1 - p) * 108}%)` : "";
      a = u >= i * stag ? 1 : 0;
    } else if (kind === "type") {
      a = u >= i / (o.cps ?? 30) ? 1 : 0;
    }
    c.style.transform = t;
    c.style.opacity = a;
  });
  if (kind === "slam") {
    const p = E.expo(prog(u, 0, inDur));
    scale *= lerp(o.from ?? 2.3, 1, p);
    blur = (1 - p) * 16;
    op = clamp(u / 0.04);
  } else if (kind === "track") {
    const p = E.out3(prog(u, 0, inDur));
    spacing = `${lerp(o.wide ?? 0.7, tx.track, p)}em`;
    op = prog(u, 0, inDur * 0.6);
    blur = (1 - p) * 6;
  } else if (kind === "fade") {
    const p = prog(u, 0, inDur);
    op = p;
    blur = (1 - p) * 8;
    ty = (1 - E.out3(p)) * 18;
  }
  if ((o.out ?? "fade") === "fade") {
    const q = prog(u, d - outDur, d);
    op *= 1 - q;
    blur += q * 8;
    scale *= 1 + q * 0.03;
  }
  tx.box.style.letterSpacing = spacing;
  tx.box.style.transform = `translateY(${ty}px) scale(${scale})`;
  tx.box.style.opacity = op;
  tx.box.style.filter = blur > 0.05 ? `blur(${blur}px)` : "";
}

// --- the timeline --------------------------------------------------------------------------

/// Clips by time. add(start, end, node, fn): `node` shows only between start and end, and fn(u, d, t)
/// draws it, u being the seconds since start and d the clip's length.
export class Timeline {
  constructor() { this.items = []; }
  add(a, b, node, fn) { this.items.push({ a, b, node, fn }); return node; }
  update(t) {
    for (const it of this.items) {
      const on = t >= it.a - 1e-6 && t < it.b - 1e-6;
      for (const n of [].concat(it.node ?? [])) n.style.display = on ? "" : "none";
      if (on && it.fn) it.fn(t - it.a, it.b - it.a, t);
    }
  }
}

// --- effects over the whole frame ----------------------------------------------------------

function grain() {
  const c = document.createElement("canvas");
  c.width = c.height = 512;
  const g = c.getContext("2d"), img = g.createImageData(512, 512);
  for (let i = 0; i < 512 * 512; i++) {
    const v = Math.floor(hash(i * 1.37 + 5) * 255);
    img.data[i * 4] = img.data[i * 4 + 1] = img.data[i * 4 + 2] = v;
    img.data[i * 4 + 3] = 255;
  }
  g.putImageData(img, 0, 0);
  document.getElementById("grain").style.backgroundImage = `url(${c.toDataURL()})`;
}

/// The strongest of a list of flashes [time, strength, decay seconds] at time t.
export const flashes = (t, list) => list.reduce((m, [at, s, d]) => (t >= at ? Math.max(m, s * Math.exp(-(t - at) / d)) : m), 0);

/// Sets the frame-wide effects: move ([x, y] pixels), zoom, flash (0..1), split (pixels of colour
/// fringe), bloom (strength of the glow on bright parts).
export function fx(frame, { move = [0, 0], zoom = 1, flash = 0, split = 0, bloom = 0.55, grainAmount = 0.1 } = {}) {
  const stage = document.getElementById("stage");
  stage.style.transform = `translate(${move[0]}px, ${move[1]}px) scale(${zoom})`;
  for (const id of ["bloomR", "bloomG", "bloomB"]) document.getElementById(id).setAttribute("slope", bloom);
  document.getElementById("splitR").setAttribute("dx", split);
  document.getElementById("splitB").setAttribute("dx", -split);
  stage.style.filter = split > 0.3 ? "url(#bloom) url(#split)" : "url(#bloom)";
  document.getElementById("flash").style.opacity = clamp(flash);
  const g = document.getElementById("grain");
  g.style.opacity = grainAmount;
  g.style.transform = `translate(${Math.floor(hash(frame * 7 + 3) * 256)}px, ${Math.floor(hash(frame * 7 + 4) * 256)}px)`;
}
