// The editor window: top bar and the timeline (view only, docs/editor.md step 3). The player
// runs in Rust; this file draws the song file and sends play, jump and loop requests.
import { invoke } from "@tauri-apps/api/core";
import { initBrowser } from "./browser";
import type { TimelineHooks } from "./browser/drops";
import { dropSpot } from "./browser/drops_model";
import { chatSong } from "./chat";
import { layoutReady } from "./layout";
import { editor, KEYS, note, showError } from "./shell";
import { drawClipWave, initWaveforms } from "./waveform";
import "./mixer/mixer";
import "./rack/rack";

type Section = { name: string; bars: [number, number] };
type Track = { name: string; kind: string; group: string; volume_db: number; pan: number; mute: boolean };
type Clip = {
  track: string; bars: [number, number]; sample: string; beat: number; beats: number | null; notes: string | null;
  start: number; loop: boolean; reverse: boolean; gain_db: number; fade_in_ms: number; fade_out_ms: number;
};
type Song = { song: { name: string; bpm: number; key: string; bars: number; sections: Section[] }; tracks: Track[]; clips: Clip[] };
type State = {
  sr: number; pos?: number; playing?: boolean; loop?: [number, number]; pending?: number | null;
  song_version?: number; ready_version?: number; live_version?: number; rendering?: boolean; error?: string; problem?: string;
};
type Row = { name: string; depth: number; group: boolean; kind: string; color: string; mute: boolean; tracks: string[] };
type Span = { a: number; b: number; label: string; i: number };
type Entry = { n: number; time: string; who: string; result: string; command: string; changed: boolean };
type Marks = { tracks: Record<string, string>; sections: Record<string, string>; clips: [number, string][]; striped: number[] };
type Live = { version: number; song_version: number; first: number; entries: Entry[]; marks: Marks };
type Gone = { track: string; a: number; b: number };
type Picked = { tracks: string[]; sections: string[]; clips: number[]; removed: Gone[] };

const HEAD = 190, RULER = 20, SECT = 22, ROW = 24;
const TOP = RULER + SECT;
const PALETTE = ["#5b8def", "#e0864a", "#56b37f", "#c46fd1", "#d4b13f", "#4fb6c4", "#e06374", "#8f9bd8", "#9bc25a", "#c99567"];

const cv = document.getElementById("tl") as HTMLCanvasElement;
const ctx = cv.getContext("2d")!;
const el = (id: string) => document.getElementById(id)!;
const playBtn = el("play"), posEl = el("pos"), statusEl = el("status");
const bpmIn = el("bpm") as HTMLInputElement, keySel = el("key") as HTMLSelectElement;
/// A song with no BPM yet plays and draws at this tempo (song.rs DEFAULT_BPM).
const DEFAULT_BPM = 120;
/// Bar lines are whole frames (mixer.rs BarGrid rounds), so bar positions match to about this.
const BAR_EPS = 1e-4;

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
// the lanes' width at the last draw: a view that showed the whole song keeps showing it when the
// panel is resized or moved (src/layout.ts)
let lastLanesW = 0;
// the change log: entries shown, outlines and stripes, and the entry clicked
const logEl = el("log");
let liveVersion = -1, lastN = 0;
let outTracks = new Map<string, string>(), outSections = new Map<string, string>(), outClips = new Map<number, string>();
let striped = new Set<number>();
let pickedN = 0, pickedVersion = -1;
let picked: Picked | null = null;
let stripe: CanvasPattern | null = null;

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
  s.clips.forEach((c, i) => {
    const a = c.bars[0] + (c.beat - 1) / 4;
    const b = c.beats != null ? a + c.beats / 4 : c.bars[1] + 1;
    const list = spans.get(c.track) || [];
    list.push({ a, b, label: c.sample, i });
    spans.set(c.track, list);
  });
  barFrames = (240 / (s.song.bpm || DEFAULT_BPM)) * st.sr;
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
  const lw = lanesW();
  if (lw > 0 && lastLanesW > 0 && lw !== lastLanesW && x0 <= 1 && lastLanesW / ppb >= song.song.bars) {
    ppb = lw / (song.song.bars + 1);
  }
  if (lw > 0) lastLanesW = lw;
  clampView();
  const last = barAt(w);
  const loop = st.loop ? [barOfFrame(st.loop[0]), barOfFrame(st.loop[1])] : [1, songEnd()];
  const wholeLoop = !st.loop || (st.loop[0] === 0 && Math.abs(loop[1] - songEnd()) < BAR_EPS);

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
  const pickClips = new Set(picked?.clips || []);
  const pickTracks = new Set(picked?.tracks || []);
  if (!stripe) stripe = makeStripe();
  for (let i = r0; i < r1; i++) {
    const r = rows[i];
    const y = TOP + i * ROW - yScroll;
    if (r.tracks.some((t) => pickTracks.has(t))) {
      ctx.fillStyle = "rgba(120, 160, 230, 0.10)";
      ctx.fillRect(HEAD, y, w - HEAD, ROW);
    }
    for (const tn of r.tracks) {
      for (const c of spans.get(tn) || []) {
        if (c.b < x0 || c.a > last) continue;
        const cx = xOf(c.a), cw = Math.max(1.5, (c.b - c.a) * ppb - (ppb > 20 ? 1 : 0));
        ctx.globalAlpha = r.mute ? 0.4 : 1;
        ctx.fillStyle = r.color;
        ctx.fillRect(cx, y + 3, cw, ROW - 6);
        // the waveform of an audio clip, once its peaks are in
        const waved = cw >= 3 && drawClipWave(ctx, song.clips[c.i], {
          x: cx, w: cw, y: y + 3, h: ROW - 6, ppb, secPerBar: 240 / song.song.bpm, from: HEAD, to: w, color: r.color, clipSec: (c.b - c.a) * (240 / song.song.bpm),
        });
        if (striped.has(c.i) && stripe) {
          ctx.fillStyle = stripe;
          ctx.fillRect(cx, y + 3, cw, ROW - 6);
        }
        if (cw > 46 && r.tracks.length === 1) {
          ctx.save();
          ctx.beginPath();
          ctx.rect(cx, y, cw - 3, ROW);
          ctx.clip();
          if (waved) {
            // a dark edge keeps the name readable over the waveform
            ctx.lineWidth = 3;
            ctx.strokeStyle = "rgba(20,22,26,0.7)";
            ctx.strokeText(c.label, cx + 4, y + ROW / 2);
          }
          ctx.fillStyle = "rgba(255,255,255,0.88)";
          ctx.fillText(c.label, cx + 4, y + ROW / 2);
          ctx.restore();
        }
        ctx.globalAlpha = 1;
        const who = outClips.get(c.i);
        if (who != null) {
          ctx.strokeStyle = whoColor(who);
          ctx.lineWidth = 1;
          ctx.strokeRect(cx - 0.5, y + 2.5, cw + 1, ROW - 5);
        }
        if (pickClips.has(c.i)) {
          ctx.strokeStyle = "#ffffff";
          ctx.lineWidth = 2;
          ctx.strokeRect(cx - 1, y + 2, cw + 2, ROW - 4);
        }
      }
    }
    // clips the picked command removed: where they were
    for (const g of picked?.removed || []) {
      if (!r.tracks.includes(g.track) || g.b < x0 || g.a > last) continue;
      ctx.strokeStyle = "rgba(255,255,255,0.8)";
      ctx.lineWidth = 1;
      ctx.setLineDash([3, 3]);
      ctx.strokeRect(xOf(g.a) + 0.5, y + 3.5, Math.max(1.5, (g.b - g.a) * ppb - 1), ROW - 7);
      ctx.setLineDash([]);
    }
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
    const who = r.tracks.map((t) => outTracks.get(t)).find((x) => x != null);
    if (who != null) {
      ctx.strokeStyle = whoColor(who);
      ctx.lineWidth = 1;
      ctx.strokeRect(4.5, y + 1.5, HEAD - 7, ROW - 3);
    }
    if (r.tracks.some((t) => pickTracks.has(t))) {
      ctx.strokeStyle = "#ffffff";
      ctx.lineWidth = 2;
      ctx.strokeRect(4, y + 1, HEAD - 6, ROW - 2);
    }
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
    const on = !wholeLoop && Math.abs(loop[0] - a) < BAR_EPS && Math.abs(loop[1] - b) < BAR_EPS;
    const x = xOf(a) + 1, sw = (b - a) * ppb - 2;
    ctx.fillStyle = on ? "#3d6fd8" : "#343944";
    roundRect(x, RULER + 3, sw, SECT - 6, 3);
    const who = outSections.get(s.name);
    const pick = picked?.sections.includes(s.name);
    if (who != null || pick) {
      ctx.strokeStyle = pick ? "#ffffff" : whoColor(who!);
      ctx.lineWidth = pick ? 2 : 1;
      ctx.strokeRect(x + 0.5, RULER + 3.5, sw - 1, SECT - 7);
    }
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

/// Diagonal stripes over a clip that waits for new audio.
function makeStripe(): CanvasPattern | null {
  const c = document.createElement("canvas");
  c.width = c.height = 8;
  const g = c.getContext("2d")!;
  g.strokeStyle = "rgba(255,255,255,0.32)";
  g.lineWidth = 2.5;
  for (const o of [-8, 0, 8]) {
    g.beginPath();
    g.moveTo(o, 8);
    g.lineTo(o + 8, 0);
    g.stroke();
  }
  return ctx.createPattern(c, "repeat");
}

const WHO_COLORS = ["#e58a3a", "#4fb6c4", "#c46fd1", "#9bc25a"];
/// The log's who column: `user`, `agent:<name>` from the MCP server, or a plain agent name.
const agentOf = (who: string) => who.replace(/^agent:/, "");
function whoColor(who: string): string {
  if (who === "user") return "#aeb4bd";
  const a = agentOf(who);
  if (!a) return "#8b929c";
  if (a === "claude") return WHO_COLORS[0];
  if (a === "codex") return WHO_COLORS[1];
  let h = 0;
  for (const ch of a) h = (h * 31 + ch.charCodeAt(0)) >>> 0;
  return WHO_COLORS[h % WHO_COLORS.length];
}
const AGENT_NAMES: Record<string, string> = { claude: "Claude", codex: "Codex" };
const whoName = (who: string) => (who === "user" ? "You" : AGENT_NAMES[agentOf(who)] ?? agentOf(who));

// ------------------------------------------------------------------ change log
const esc = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");

function entryHtml(e: Entry): string {
  const ok = e.result === "ok";
  const err = ok ? "" : e.result.replace(/^error:?\s*/, "");
  const cls = ["e", ok && !e.changed ? "dim" : "", ok ? "" : "bad", e.n === pickedN ? "sel" : ""].join(" ");
  return `<div class="${cls}" data-n="${e.n}" title="${esc(e.time)}"><span class="t">${esc(e.time.slice(11, 16))}</span>`
    + `<span class="who" style="color:${whoColor(e.who)}">${esc(whoName(e.who))}</span>`
    + `<span class="r">${ok ? "ok" : "error"}</span><code>${esc(e.command)}</code>`
    + (err ? `<span class="err">${esc(err)}</span>` : "") + `</div>`;
}

async function refreshLive() {
  const l = await invoke<Live | null>("live", { since: lastN });
  if (!l) return;
  if (l.song_version !== songVersion) {
    // the song moved on since it was read: read it first, then the marks for it
    await refreshSong();
    if (l.song_version !== songVersion) return;
  }
  liveVersion = l.version;
  const atBottom = logEl.scrollTop + logEl.clientHeight >= logEl.scrollHeight - 4;
  if (lastN && l.first > lastN) {
    // another song, or older entries dropped: start the list again
    logEl.innerHTML = "";
    lastN = 0;
    return refreshLive();
  }
  if (l.entries.length) {
    logEl.insertAdjacentHTML("beforeend", l.entries.map(entryHtml).join(""));
    lastN = l.entries[l.entries.length - 1].n;
    while (logEl.children.length > 1000) logEl.firstElementChild!.remove();
    if (atBottom) logEl.scrollTop = logEl.scrollHeight;
  }
  outTracks = new Map(Object.entries(l.marks.tracks));
  outSections = new Map(Object.entries(l.marks.sections));
  outClips = new Map(l.marks.clips);
  striped = new Set(l.marks.striped);
}

async function refreshPicked(scroll: boolean) {
  if (!pickedN) {
    picked = null;
    return;
  }
  const r = await invoke<{ song_version: number; marks: Picked | null }>("entry", { n: pickedN });
  pickedVersion = r.song_version;
  picked = r.marks;
  if (scroll && picked && song) showPicked(picked);
}

/// Scroll the timeline to what the picked command changed, when it is out of view.
function showPicked(p: Picked) {
  const names = new Set([...p.tracks, ...p.removed.map((g) => g.track)]);
  const rowI = rows.findIndex((r) => r.tracks.some((t) => names.has(t)));
  if (rowI >= 0) {
    const y = rowI * ROW, vis = cv.clientHeight - TOP;
    if (y < yScroll || y + ROW > yScroll + vis) yScroll = Math.max(0, y - vis / 3);
  }
  const bars: number[] = [];
  for (const r of rows) for (const t of r.tracks) for (const c of spans.get(t) || []) if (p.clips.includes(c.i)) bars.push(c.a);
  bars.push(...p.removed.map((g) => g.a));
  if (song) for (const s of song.song.sections) if (p.sections.includes(s.name)) bars.push(s.bars[0]);
  if (bars.length) {
    const a = Math.min(...bars), vis = lanesW() / ppb;
    if (a < x0 || a > x0 + vis * 0.95) x0 = a - vis * 0.1;
  }
}

// the log stays at its end when its panel is resized or moved
let logAtEnd = true;
logEl.addEventListener("scroll", () => (logAtEnd = logEl.scrollTop + logEl.clientHeight >= logEl.scrollHeight - 4));
new ResizeObserver(() => logAtEnd && (logEl.scrollTop = logEl.scrollHeight)).observe(logEl);

logEl.addEventListener("click", (ev) => {
  const row = (ev.target as HTMLElement).closest(".e") as HTMLElement | null;
  if (!row) return;
  const n = Number(row.dataset.n);
  logEl.querySelector(".e.sel")?.classList.remove("sel");
  if (pickedN === n) {
    pickedN = 0;
    picked = null;
    return;
  }
  pickedN = n;
  row.classList.add("sel");
  refreshPicked(true);
});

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
  let bad = st.problem || st.error || "";
  let text = bad;
  if (!bad) text = !st.ready_version ? (song ? "Rendering" : "") : st.rendering ? "Rendering" : "";
  // a menu command's result (Save version, Render and check, an error) shows for a while
  const n = note();
  if (n) {
    text = n.text;
    bad = n.bad ? n.text : "";
  }
  statusEl.textContent = text;
  statusEl.classList.toggle("bad", !!bad);
}

async function refreshSong() {
  const r = await invoke<{ version: number; song: Song | null }>("song");
  songVersion = r.version;
  song = r.song;
  if (!song) {
    clearSong();
    return;
  }
  if (song.song.name !== shownName) {
    // another song: its change log starts again (the old song's can arrive after Open)
    shownName = song.song.name;
    resetLog();
  }
  build(song);
  chatSong(song.song.name);
  showFields();
  fitView();
}

/// The top bar's BPM and key show the song's; empty while the song has none.
function showFields() {
  if (!song) return;
  if (document.activeElement !== bpmIn) bpmIn.value = song.song.bpm ? String(song.song.bpm) : "";
  const k = song.song.key;
  const opts = ["", ...KEYS];
  if (k && !opts.includes(k)) opts.push(k);
  if (keySel.options.length !== opts.length || [...keySel.options].some((o, i) => o.value !== opts[i])) {
    keySel.innerHTML = opts.map((o) => `<option value="${esc(o)}">${o ? esc(o) : "Key"}</option>`).join("");
  }
  if (document.activeElement !== keySel) keySel.value = k;
  keySel.classList.toggle("empty", !k);
}

/// Fit the whole song to the timeline's width, once per song (and on View > Whole song).
function fitView(force = false) {
  if (!song || (fitted && !force) || lanesW() <= 0) return;
  ppb = lanesW() / (song.song.bars + 1);
  x0 = 1;
  fitted = true;
}

/// No song open (Close project), or another song coming: forget the old one's view and log.
function clearSong() {
  song = null;
  rows = [];
  spans = new Map();
  closed = new Set();
  fitted = false;
  yScroll = 0;
  lastLanesW = 0;
  shownName = null;
  resetLog();
  bpmIn.value = "";
  keySel.value = "";
}

let shownName: string | null = null;
function resetLog() {
  logEl.innerHTML = "";
  lastN = 0;
  liveVersion = -1;
  outTracks = new Map();
  outSections = new Map();
  outClips = new Map();
  striped = new Set();
  pickedN = 0;
  picked = null;
}

// the BPM and key changes still running, for editor.settled()
const fieldsBusy = new Set<Promise<void>>();

function setField(args: { bpm?: string; key?: string }) {
  const p = invoke("song_set", args).then(
    () => {},
    (err) => {
      showError(String(err));
      showFields();
    },
  );
  fieldsBusy.add(p);
  p.finally(() => fieldsBusy.delete(p));
}

bpmIn.addEventListener("keydown", (e) => {
  if (e.key === "Enter") bpmIn.blur();
  if (e.key === "Escape") {
    bpmIn.value = song?.song.bpm ? String(song.song.bpm) : "";
    bpmIn.blur();
  }
});
bpmIn.addEventListener("change", () => {
  const v = bpmIn.value.trim();
  if (song && v !== (song.song.bpm ? String(song.song.bpm) : "")) setField({ bpm: v });
});
keySel.addEventListener("change", () => {
  setField({ key: keySel.value });
  keySel.blur();
});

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

// For the browser panel's drops (browser/drops.ts): the track, bar and beat a dropped sample lands on.
(window as unknown as TimelineHooks).timelineSpotAt = (clientX, clientY) => {
  if (!song) return null;
  const r = cv.getBoundingClientRect();
  const spot = dropSpot({ head: HEAD, top: TOP, row: ROW, x0, ppb, yScroll, bars: song.song.bars, rows }, clientX - r.left, clientY - r.top);
  if (!spot) return null;
  return { ...spot, x: r.left + xOf(spot.bar + (spot.beat - 1) / 4), y: r.top + TOP + spot.row * ROW - yScroll, h: ROW };
};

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

playBtn.addEventListener("click", () => invoke("toggle"));
playBtn.addEventListener("keydown", (e) => e.code === "Space" && e.preventDefault());
el("whole").addEventListener("click", () => song && invoke("set_loop", { a: 0, b: frameOf(song.song.bars + 1) }));

// ------------------------------------------------------------------ the menus' view and play items
let follow = true;
/// The part loop Play > Loop turns back on.
let partLoop: [number, number] | null = null;
const isWholeLoop = () => !st.loop || !song || (st.loop[0] === 0 && Math.abs(barOfFrame(st.loop[1]) - songEnd()) < BAR_EPS);
const playBar = () => (st.pos != null ? barOfFrame(st.pos) : 1);

Object.assign(editor, {
  closed() {
    clearSong();
    songVersion = -1; // read the next song even when the player already has it
  },
  songName: () => song?.song.name ?? null,
  isEmpty: () => !!song && !song.tracks.length && !song.clips.length,
  songInfo: () => (song ? { bpm: song.song.bpm || 0, key: song.song.key || "", bars: song.song.bars } : null),
  zoom(f: number) {
    if (!song) return;
    // around the playhead when it is in view, else around the middle
    const vis = lanesW() / ppb, b = playBar();
    const at = b >= x0 && b <= x0 + vis ? b : x0 + vis / 2;
    const px = (at - x0) * ppb;
    ppb *= f;
    clampView();
    x0 = at - px / ppb;
  },
  whole: () => fitView(true),
  goStart: () => song && invoke("seek", { frame: 0 }),
  section(dir: number) {
    if (!song) return;
    const b = playBar();
    const starts = [1, ...song.song.sections.map((s) => s.bars[0])].sort((x, y) => x - y);
    const uniq = [...new Set(starts)];
    // a little slack so Previous from just past a section start goes to the one before
    const to = dir < 0 ? [...uniq].reverse().find((s) => s < b - 0.05) ?? 1 : uniq.find((s) => s > b + 1e-6);
    if (to != null) invoke("seek", { frame: frameOf(to) });
  },
  loop() {
    if (!song) return;
    if (!isWholeLoop() && st.loop) {
      partLoop = [st.loop[0], st.loop[1]];
      invoke("set_loop", { a: 0, b: frameOf(songEnd()) });
      return;
    }
    let r = partLoop;
    if (!r) {
      const b = playBar();
      const s = song.song.sections.find((s) => b >= s.bars[0] && b < s.bars[1] + 1);
      const a = s ? s.bars[0] : Math.floor(b);
      const end = s ? s.bars[1] + 1 : Math.min(songEnd(), a + 4);
      r = [frameOf(a), frameOf(end)];
    }
    invoke("set_loop", { a: r[0], b: r[1] });
  },
  looping: () => !!song && !isWholeLoop(),
  following: () => follow,
  setFollow: (on: boolean) => (follow = on),
  settled: () => Promise.all([...fieldsBusy]).then(() => {}),
});

// ------------------------------------------------------------------ loop
let busy = false;
const drawMs: number[] = ((window as unknown as { __drawMs: number[] }).__drawMs = []);
async function tick() {
  if (!busy) {
    busy = true;
    try {
      st = await invoke<State>("state");
      if (st.song_version != null && st.song_version !== songVersion) await refreshSong();
      if (st.live_version != null && st.live_version !== liveVersion) await refreshLive();
      if (pickedN && pickedVersion !== songVersion) await refreshPicked(false);
      // keep the playhead in view while playing
      if (follow && st.playing && st.pos != null && song) {
        const b = barOfFrame(st.pos), vis = lanesW() / ppb;
        if (b > x0 + vis * 0.95 || b < x0) x0 = b - vis * 0.05;
      }
      showState();
    } catch (err) {
      statusEl.textContent = String(err);
    }
    busy = false;
  }
  const t0 = performance.now();
  draw();
  // the last 600 draw times, for frame time checks (read from the page's console)
  drawMs.push(performance.now() - t0);
  if (drawMs.length > 600) drawMs.shift();
  requestAnimationFrame(tick);
}

// the timeline fits the whole song to its width: wait for the saved layout first
layoutReady.then(() => requestAnimationFrame(tick));
initWaveforms().catch((err) => console.error(err));
layoutReady.then(initBrowser);
