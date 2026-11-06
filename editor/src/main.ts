// The editor window: top bar and the timeline (view only, docs/editor.md step 3). The player
// runs in Rust; this file draws the song file and sends play, jump and loop requests.
import { invoke } from "@tauri-apps/api/core";

type Section = { name: string; bars: [number, number] };
type Track = { name: string; kind: string; group: string; volume_db: number; pan: number; mute: boolean };
type Clip = { track: string; bars: [number, number]; sample: string; beat: number; beats: number | null; notes: string | null };
type Song = { song: { name: string; bpm: number; key: string; bars: number; sections: Section[] }; tracks: Track[]; clips: Clip[] };
type State = {
  sr: number; pos?: number; playing?: boolean; loop?: [number, number]; pending?: number | null;
  song_version?: number; ready_version?: number; rendering?: boolean; error?: string; problem?: string;
};
type Row = { name: string; depth: number; group: boolean; kind: string; color: string; mute: boolean; tracks: string[] };
type Span = { a: number; b: number; label: string };

const HEAD = 190, RULER = 20, SECT = 22, ROW = 24;
const TOP = RULER + SECT;
const PALETTE = ["#5b8def", "#e0864a", "#56b37f", "#c46fd1", "#d4b13f", "#4fb6c4", "#e06374", "#8f9bd8", "#9bc25a", "#c99567"];

const cv = document.getElementById("tl") as HTMLCanvasElement;
const ctx = cv.getContext("2d")!;
const el = (id: string) => document.getElementById(id)!;
const playBtn = el("play"), posEl = el("pos"), statusEl = el("status");
const songSel = el("songs") as HTMLSelectElement;

let song: Song | null = null;
let songVersion = -1;
let rows: Row[] = [];
let spans = new Map<string, Span[]>();
let closed = new Set<string>();
let st: State = { sr: 48000 };
let barFrames = 1;
// view: first visible bar position (1 = song start), pixels per bar, vertical scroll in px
let x0 = 1, ppb = 24, yScroll = 0;
let fitted = false;

// ------------------------------------------------------------------ song -> rows and clips
function build(s: Song) {
  const idx = new Map(s.tracks.map((t, i) => [t.name, i]));
  const kids = new Map<string, Track[]>();
  for (const t of s.tracks) if (t.group && idx.has(t.group)) kids.set(t.group, [...(kids.get(t.group) || []), t]);
  const first = new Map<string, number>();
  const firstOf = (n: string): number => {
    if (first.has(n)) return first.get(n)!;
    const v = Math.min(idx.get(n)!, ...(kids.get(n) || []).map((k) => firstOf(k.name)));
    first.set(n, v);
    return v;
  };
  const byFirst = (a: Track, b: Track) => firstOf(a.name) - firstOf(b.name);
  const below = (n: string): string[] => [n, ...(kids.get(n) || []).flatMap((k) => below(k.name))];
  rows = [];
  const add = (t: Track, depth: number, color: string) => {
    const group = t.kind === "group";
    const open = !closed.has(t.name);
    rows.push({ name: t.name, depth, group, kind: t.kind, color, mute: t.mute, tracks: group && !open ? below(t.name) : [t.name] });
    if (group && open) for (const k of (kids.get(t.name) || []).sort(byFirst)) add(k, depth + 1, color);
  };
  s.tracks.filter((t) => !t.group || !idx.has(t.group)).sort(byFirst).forEach((t, i) => add(t, 0, PALETTE[i % PALETTE.length]));
  spans = new Map();
  for (const c of s.clips) {
    const a = c.bars[0] + (c.beat - 1) / 4;
    const b = c.beats != null ? a + c.beats / 4 : c.bars[1] + 1;
    const list = spans.get(c.track) || [];
    list.push({ a, b, label: c.sample });
    spans.set(c.track, list);
  }
  barFrames = (240 / s.song.bpm) * st.sr;
}

// ------------------------------------------------------------------ positions
const lanesW = () => cv.clientWidth - HEAD;
const xOf = (bar: number) => HEAD + (bar - x0) * ppb;
const barAt = (x: number) => x0 + (x - HEAD) / ppb;
const frameOf = (bar: number) => Math.round((bar - 1) * barFrames);
const barOfFrame = (f: number) => 1 + f / barFrames;
const songEnd = () => (song ? song.song.bars + 1 : 2);

function clampView() {
  const minPpb = lanesW() / (songEnd() - 1 + 2);
  ppb = Math.min(400, Math.max(minPpb, ppb));
  const vis = lanesW() / ppb;
  x0 = Math.max(1, Math.min(x0, Math.max(1, songEnd() - vis + 0.5)));
  const maxY = Math.max(0, rows.length * ROW - (cv.clientHeight - TOP));
  yScroll = Math.max(0, Math.min(yScroll, maxY));
}

// ------------------------------------------------------------------ drawing
function draw() {
  const dpr = window.devicePixelRatio || 1;
  const w = cv.clientWidth, h = cv.clientHeight;
  if (cv.width !== Math.round(w * dpr) || cv.height !== Math.round(h * dpr)) {
    cv.width = Math.round(w * dpr);
    cv.height = Math.round(h * dpr);
  }
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.fillStyle = "#1b1d22";
  ctx.fillRect(0, 0, w, h);
  if (!song) return;
  clampView();
  const last = barAt(w);
  const loop = st.loop ? [barOfFrame(st.loop[0]), barOfFrame(st.loop[1])] : [1, songEnd()];
  const wholeLoop = !st.loop || (st.loop[0] === 0 && Math.abs(loop[1] - songEnd()) < 1e-6);

  // lanes
  ctx.save();
  ctx.beginPath();
  ctx.rect(HEAD, TOP, w - HEAD, h - TOP);
  ctx.clip();
  const r0 = Math.floor(yScroll / ROW), r1 = Math.min(rows.length, Math.ceil((yScroll + h - TOP) / ROW));
  for (let i = r0; i < r1; i++) {
    const y = TOP + i * ROW - yScroll;
    ctx.fillStyle = i % 2 ? "#1d1f24" : "#1b1d22";
    ctx.fillRect(HEAD, y, w - HEAD, ROW);
  }
  // bar lines: every bar when there is room, section starts brighter
  const sectStarts = new Set(song.song.sections.map((s) => s.bars[0]));
  for (let b = Math.max(1, Math.floor(x0)); b <= Math.min(last, songEnd()); b++) {
    if (ppb < 6 && !sectStarts.has(b)) continue;
    ctx.fillStyle = sectStarts.has(b) ? "#353a44" : "#25282f";
    ctx.fillRect(Math.round(xOf(b)), TOP, 1, h - TOP);
  }
  if (!wholeLoop) {
    ctx.fillStyle = "rgba(61, 111, 216, 0.08)";
    ctx.fillRect(xOf(loop[0]), TOP, (loop[1] - loop[0]) * ppb, h - TOP);
  }
  ctx.font = "500 10px 'Segoe UI', system-ui, sans-serif";
  ctx.textBaseline = "middle";
  for (let i = r0; i < r1; i++) {
    const r = rows[i];
    const y = TOP + i * ROW - yScroll;
    ctx.globalAlpha = r.mute ? 0.4 : 1;
    for (const tn of r.tracks) {
      for (const c of spans.get(tn) || []) {
        if (c.b < x0 || c.a > last) continue;
        const cx = xOf(c.a), cw = Math.max(1.5, (c.b - c.a) * ppb - (ppb > 20 ? 1 : 0));
        ctx.fillStyle = r.color;
        ctx.fillRect(cx, y + 3, cw, ROW - 6);
        if (cw > 46 && r.tracks.length === 1) {
          ctx.save();
          ctx.beginPath();
          ctx.rect(cx, y, cw - 3, ROW);
          ctx.clip();
          ctx.fillStyle = "rgba(255,255,255,0.88)";
          ctx.fillText(c.label, cx + 4, y + ROW / 2);
          ctx.restore();
        }
      }
    }
    ctx.globalAlpha = 1;
  }
  ctx.restore();

  // track names
  ctx.fillStyle = "#23262d";
  ctx.fillRect(0, TOP, HEAD, h - TOP);
  ctx.save();
  ctx.beginPath();
  ctx.rect(0, TOP, HEAD, h - TOP);
  ctx.clip();
  for (let i = r0; i < r1; i++) {
    const r = rows[i];
    const y = TOP + i * ROW - yScroll;
    if (r.group) {
      ctx.fillStyle = "#282b33";
      ctx.fillRect(0, y, HEAD, ROW);
    }
    ctx.fillStyle = r.color;
    ctx.fillRect(0, y + 1, 3, ROW - 2);
    const x = 10 + r.depth * 12;
    ctx.fillStyle = "#8b929c";
    ctx.font = "9px 'Segoe UI', system-ui, sans-serif";
    if (r.group) ctx.fillText(closed.has(r.name) ? "▸" : "▾", x, y + ROW / 2);
    ctx.fillStyle = r.mute ? "#7f8690" : "#d6d9de";
    ctx.font = `${r.group ? 600 : 400} 12px 'Segoe UI', system-ui, sans-serif`;
    ctx.fillText(r.name, x + 12, y + ROW / 2);
    if (r.mute) {
      ctx.fillStyle = "#c9a227";
      ctx.fillRect(HEAD - 24, y + 5, 16, ROW - 10);
      ctx.fillStyle = "#17191d";
      ctx.font = "600 9px 'Segoe UI', system-ui, sans-serif";
      ctx.fillText("M", HEAD - 20, y + ROW / 2);
    }
    ctx.fillStyle = "#2a2d34";
    ctx.fillRect(0, y + ROW - 1, HEAD, 1);
  }
  ctx.restore();
  ctx.fillStyle = "#30343c";
  ctx.fillRect(HEAD - 1, TOP, 1, h - TOP);

  // ruler and section bars
  ctx.fillStyle = "#23262d";
  ctx.fillRect(0, 0, w, TOP);
  ctx.fillStyle = "#30343c";
  ctx.fillRect(0, TOP - 1, w, 1);
  ctx.save();
  ctx.beginPath();
  ctx.rect(HEAD, 0, w - HEAD, TOP);
  ctx.clip();
  if (!wholeLoop) {
    ctx.fillStyle = "rgba(61, 111, 216, 0.55)";
    ctx.fillRect(xOf(loop[0]), 0, (loop[1] - loop[0]) * ppb, RULER);
  }
  const step = [1, 2, 4, 8, 16, 32].find((s) => s * ppb >= 34) || 64;
  ctx.font = "10px 'Segoe UI', system-ui, sans-serif";
  for (let b = 1; b <= Math.min(last, songEnd() - 1); b++) {
    if ((b - 1) % step) continue;
    const x = xOf(b);
    ctx.fillStyle = "#4a505b";
    ctx.fillRect(Math.round(x), RULER - 6, 1, 6);
    ctx.fillStyle = "#9aa1ab";
    ctx.fillText(String(b), x + 3, RULER / 2);
  }
  for (const s of song.song.sections) {
    const a = s.bars[0], b = s.bars[1] + 1;
    if (b < x0 || a > last) continue;
    const on = !wholeLoop && Math.abs(loop[0] - a) < 1e-6 && Math.abs(loop[1] - b) < 1e-6;
    const x = xOf(a) + 1, sw = (b - a) * ppb - 2;
    ctx.fillStyle = on ? "#3d6fd8" : "#343944";
    roundRect(x, RULER + 3, sw, SECT - 6, 3);
    ctx.save();
    ctx.beginPath();
    ctx.rect(x, RULER, sw - 3, SECT);
    ctx.clip();
    ctx.fillStyle = on ? "#ffffff" : "#c9ced6";
    ctx.fillText(s.name, x + 5, RULER + SECT / 2);
    ctx.restore();
  }
  ctx.restore();

  // playhead
  if (st.pos != null) {
    const x = xOf(barOfFrame(st.pos));
    if (x >= HEAD && x <= w) {
      ctx.fillStyle = "#f0f0f0";
      ctx.fillRect(Math.round(x) - 1, 0, 2, h);
    }
  }
}

function roundRect(x: number, y: number, w: number, h: number, r: number) {
  if (w <= 0) return;
  r = Math.min(r, w / 2, h / 2);
  ctx.beginPath();
  ctx.moveTo(x + r, y);
  ctx.arcTo(x + w, y, x + w, y + h, r);
  ctx.arcTo(x + w, y + h, x, y + h, r);
  ctx.arcTo(x, y + h, x, y, r);
  ctx.arcTo(x, y, x + w, y, r);
  ctx.fill();
}

// ------------------------------------------------------------------ top bar
function showState() {
  playBtn.innerHTML = st.playing ? "&#9632;" : "&#9654;";
  playBtn.classList.toggle("on", !!st.playing);
  if (st.pos != null && song) {
    const beats = st.pos / (barFrames / 4);
    posEl.textContent = `${Math.floor(beats / 4) + 1} : ${Math.floor(beats % 4) + 1}`;
  }
  const bad = st.problem || st.error || "";
  let text = bad;
  if (!bad) text = !st.ready_version ? (song ? "Rendering" : "") : st.rendering ? "Rendering" : "";
  statusEl.textContent = text;
  statusEl.classList.toggle("bad", !!bad);
}

async function loadSongs() {
  const names = await invoke<string[]>("songs");
  songSel.innerHTML = names.map((n) => `<option>${n.replace(/</g, "&lt;")}</option>`).join("");
}

async function refreshSong() {
  const r = await invoke<{ version: number; song: Song | null }>("song");
  songVersion = r.version;
  song = r.song;
  if (!song) return;
  build(song);
  el("bpm").textContent = `${song.song.bpm} BPM`;
  el("key").textContent = song.song.key;
  if (songSel.value !== song.song.name && [...songSel.options].some((o) => o.value === song!.song.name)) songSel.value = song.song.name;
  if (!fitted) {
    ppb = lanesW() / (song.song.bars + 1);
    x0 = 1;
    fitted = true;
  }
}

// ------------------------------------------------------------------ input
type Drag = { kind: "ruler"; x: number; moved: boolean } | null;
let drag: Drag = null;

cv.addEventListener("mousedown", (e) => {
  if (!song) return;
  const r = cv.getBoundingClientRect();
  const x = e.clientX - r.left, y = e.clientY - r.top;
  if (y < RULER && x > HEAD) {
    drag = { kind: "ruler", x, moved: false };
  } else if (y < TOP && x > HEAD) {
    const bar = barAt(x);
    const s = song.song.sections.find((s) => bar >= s.bars[0] && bar < s.bars[1] + 1);
    if (s) invoke("set_loop", { a: frameOf(s.bars[0]), b: frameOf(s.bars[1] + 1) });
  } else if (y >= TOP && x < HEAD) {
    const i = Math.floor((y - TOP + yScroll) / ROW);
    const row = rows[i];
    if (row && row.group) {
      closed.has(row.name) ? closed.delete(row.name) : closed.add(row.name);
      build(song);
    }
  }
});

window.addEventListener("mousemove", (e) => {
  if (!drag) return;
  const r = cv.getBoundingClientRect();
  if (Math.abs(e.clientX - r.left - drag.x) > 4) drag.moved = true;
});

window.addEventListener("mouseup", (e) => {
  if (!drag || !song) return;
  const r = cv.getBoundingClientRect();
  const x = e.clientX - r.left;
  if (!drag.moved) {
    // jump, snapped to the beat
    const bar = Math.max(1, Math.min(barAt(x), song.song.bars + 0.999));
    const beat = Math.round((bar - 1) * 4) / 4 + 1;
    invoke("seek", { frame: frameOf(Math.min(beat, song.song.bars + 0.75)) });
  } else {
    // loop the bars the drag covered
    const a = Math.max(1, Math.floor(barAt(Math.min(x, drag.x))));
    const b = Math.min(song.song.bars + 1, Math.ceil(barAt(Math.max(x, drag.x))));
    if (b > a) invoke("set_loop", { a: frameOf(a), b: frameOf(b) });
  }
  drag = null;
});

cv.addEventListener("wheel", (e) => {
  e.preventDefault();
  const r = cv.getBoundingClientRect();
  if (e.ctrlKey) {
    const x = e.clientX - r.left;
    const at = barAt(Math.max(HEAD, x));
    ppb *= Math.exp(-e.deltaY * 0.0015);
    clampView();
    x0 = at - (Math.max(HEAD, x) - HEAD) / ppb;
  } else if (e.shiftKey || Math.abs(e.deltaX) > Math.abs(e.deltaY)) {
    x0 += (e.shiftKey ? e.deltaY : e.deltaX) / ppb;
  } else {
    yScroll += e.deltaY;
  }
}, { passive: false });

window.addEventListener("keydown", (e) => {
  if (e.code === "Space" && !(e.target instanceof HTMLSelectElement)) {
    e.preventDefault();
    invoke("toggle");
  }
});
playBtn.addEventListener("click", () => invoke("toggle"));
playBtn.addEventListener("keydown", (e) => e.code === "Space" && e.preventDefault());
el("whole").addEventListener("click", () => song && invoke("set_loop", { a: 0, b: frameOf(song.song.bars + 1) }));
songSel.addEventListener("change", () => {
  fitted = false;
  invoke("open_song", { name: songSel.value });
  songSel.blur();
});

// ------------------------------------------------------------------ loop
let busy = false;
async function tick() {
  if (!busy) {
    busy = true;
    try {
      st = await invoke<State>("state");
      if (st.song_version != null && st.song_version !== songVersion) await refreshSong();
      // keep the playhead in view while playing
      if (st.playing && st.pos != null && song) {
        const b = barOfFrame(st.pos), vis = lanesW() / ppb;
        if (b > x0 + vis * 0.95 || b < x0) x0 = b - vis * 0.05;
      }
      showState();
    } catch (err) {
      statusEl.textContent = String(err);
    }
    busy = false;
  }
  draw();
  requestAnimationFrame(tick);
}

loadSongs().then(() => requestAnimationFrame(tick));
