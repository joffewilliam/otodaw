// The editor window: the top bar, the change log and the loop that keeps them and the timeline
// (playlist/timeline.ts) up to date. The player runs in Rust (the live engine, or the Python
// render worker's files with playback = "python"); this file reads the song and the player's
// state and sends play, jump and loop requests.
import { invoke } from "@tauri-apps/api/core";
import { C } from "./theme";
import { chatSong } from "./chat";
import { POP, SYNTH } from "./popmode";
import { startSynth } from "./synth/synth";
import { onKeys, tipOf } from "./shortcuts";
import { initBrowser } from "./browser";
import { layoutReady } from "./layout";
import { editor, KEYS, note, showError } from "./shell";
import { initWaveforms } from "./waveform";
import { setPlayback } from "./solo";
import * as tl from "./playlist/timeline";
import { quote, type Song } from "./playlist/model";
import { samplesText } from "./status_model";
import "./mixer/mixer";
import "./history/panel";
import "./rack/rack";
import "./recording/record";
import "./options/panel";

type State = tl.State & {
  pending?: number | null; song_version?: number; ready_version?: number; live_version?: number; rendering?: boolean; error?: string; problem?: string;
  playback?: string; samples_done?: number; samples_total?: number; missing?: string[];
};
type Entry = { n: number; time: string; who: string; result: string; command: string; changed: boolean };
type Marks = { tracks: Record<string, string>; sections: Record<string, string>; clips: [number, string][]; striped: number[] };
type Live = { version: number; song_version: number; first: number; entries: Entry[]; marks: Marks };

const el = (id: string) => document.getElementById(id)!;
const playBtn = el("play"), posEl = el("pos"), statusEl = el("status");
const bpmIn = el("bpm") as HTMLInputElement, keySel = el("key") as HTMLSelectElement;
/// Bar lines are whole frames (mixer.rs BarGrid rounds), so bar positions match to about this.
const BAR_EPS = 1e-4;

let song: Song | null = null;
let songVersion = -1;
let st: State = { sr: 48000 };
// the change log: entries shown and the entry clicked
const logEl = el("log");
let liveVersion = -1, lastN = 0;
let pickedN = 0, pickedVersion = -1;

const WHO_COLORS = ["#e58a3a", "#4fb6c4", "#c46fd1", "#9bc25a"];
/// The log's who column: `user`, `agent:<name>` from the MCP server, or a plain agent name.
const agentOf = (who: string) => who.replace(/^agent:/, "");
function whoColor(who: string): string {
  if (who === "user") return C.fg3;
  const a = agentOf(who);
  if (!a) return C.fg4;
  if (a === "claude") return WHO_COLORS[0];
  if (a === "codex") return WHO_COLORS[1];
  let h = 0;
  for (const ch of a) h = (h * 31 + ch.charCodeAt(0)) >>> 0;
  return WHO_COLORS[h % WHO_COLORS.length];
}
tl.marks.whoColor = whoColor;
/// The same colour for a style attribute: the greys follow the theme.
const whoCss = (who: string) => (who === "user" ? "var(--fg-3)" : !agentOf(who) ? "var(--fg-4)" : whoColor(who));
const AGENT_NAMES: Record<string, string> = { claude: "Claude", codex: "Codex" };
const whoName = (who: string) => (who === "user" ? "You" : AGENT_NAMES[agentOf(who)] ?? agentOf(who));

// ------------------------------------------------------------------ change log
const esc = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");

function entryHtml(e: Entry): string {
  const ok = e.result === "ok";
  const err = ok ? "" : e.result.replace(/^error:?\s*/, "");
  const cls = ["e", ok && !e.changed ? "dim" : "", ok ? "" : "bad", e.n === pickedN ? "sel" : ""].join(" ");
  return `<div class="${cls}" data-n="${e.n}" title="${esc(e.time)}"><span class="t">${esc(e.time.slice(11, 16))}</span>`
    + `<span class="who" style="color:${whoCss(e.who)}">${esc(whoName(e.who))}</span>`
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
  tl.marks.tracks = new Map(Object.entries(l.marks.tracks));
  tl.marks.sections = new Map(Object.entries(l.marks.sections));
  tl.marks.clips = new Map(l.marks.clips);
  tl.marks.striped = new Set(l.marks.striped);
}

async function refreshPicked(scroll: boolean) {
  if (!pickedN) {
    tl.marks.picked = null;
    return;
  }
  const r = await invoke<{ song_version: number; marks: tl.Picked | null }>("entry", { n: pickedN });
  pickedVersion = r.song_version;
  tl.marks.picked = r.marks;
  if (scroll && r.marks && song) tl.showPicked(r.marks);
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
    tl.marks.picked = null;
    return;
  }
  pickedN = n;
  row.classList.add("sel");
  refreshPicked(true);
});

// ------------------------------------------------------------------ top bar
function showState() {
  playBtn.innerHTML = st.playing ? "&#9632;" : "&#9654;";
  playBtn.classList.toggle("on", !!st.playing);
  const at = song ? tl.view.playPlace() : null;
  if (at) posEl.textContent = `${at[0]} : ${at[1]}`;
  let bad = st.problem || st.error || "";
  let text = bad;
  if (!bad && st.playback === "rust") {
    // the live engine plays at once; only sample builds take a while
    const done = st.samples_done ?? 0, total = st.samples_total ?? 0;
    text = samplesText(!!song, done, total, st.missing);
  } else if (!bad) text = !st.ready_version ? (song ? "Rendering" : "") : st.rendering ? "Rendering" : "";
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
  tl.setSong(song, songVersion);
  if (!POP) chatSong(song.song.name);
  showFields();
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

/// No song open (Close project), or another song coming: forget the old one's view and log.
function clearSong() {
  song = null;
  tl.setSong(null, songVersion);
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
  tl.marks.tracks = new Map();
  tl.marks.sections = new Map();
  tl.marks.clips = new Map();
  tl.marks.striped = new Set();
  pickedN = 0;
  tl.marks.picked = null;
}

// the BPM and key changes still running, for editor.settled()
const fieldsBusy = new Set<Promise<void>>();

/// The BPM and key fields change the song through `edit`, like every hand edit.
function setField(args: { bpm?: string; key?: string }) {
  const failed = (err: string) => {
    showError(err);
    showFields();
  };
  let line = "song";
  if (args.bpm != null) {
    const b = args.bpm.trim();
    if (b && !Number.isFinite(Number(b))) return failed("BPM is a number.");
    line += ` bpm=${b}`;
  }
  if (args.key != null) line += args.key.trim() ? ` key=${quote(args.key.trim())}` : " key=";
  const p = invoke<{ ok: boolean; output: string[] }>("edit", { lines: [line] }).then(
    (r) => {
      if (!r.ok) failed(tl.errorLine(r.output));
    },
    (err) => failed(String(err)),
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

onKeys(() => {
  playBtn.title = tipOf("Play", "play.toggle");
  el("rec").title = tipOf("Record", "play.record");
});
playBtn.addEventListener("click", () => invoke("toggle"));
playBtn.addEventListener("keydown", (e) => e.code === "Space" && e.preventDefault());
el("whole").addEventListener("click", () => song && invoke("set_loop", { a: 0, b: tl.view.frameOf(song.song.bars + 1) }));

// ------------------------------------------------------------------ the menus' edit, view and play items
/// The part loop Play > Loop turns back on.
let partLoop: [number, number] | null = null;
const isWholeLoop = () => !st.loop || !song || (st.loop[0] === 0 && Math.abs(tl.view.barOfFrame(st.loop[1]) - tl.view.songEnd()) < BAR_EPS);
const playBar = () => (st.pos != null ? tl.view.barOfFrame(st.pos) : 1);

Object.assign(editor, {
  closed() {
    clearSong();
    songVersion = -1; // read the next song even when the player already has it
  },
  songName: () => song?.song.name ?? null,
  isEmpty: () => !!song && !song.tracks.length && !song.clips.length,
  songInfo: () => (song ? { bpm: song.song.bpm || 0, key: song.song.key || "", bars: song.song.bars } : null),
  exportInfo: () =>
    song
      ? {
          bars: song.song.bars,
          sections: song.song.sections.map((s) => ({ name: s.name, first: s.bars[0], last: s.bars[1] })),
          loop: isWholeLoop() || !st.loop ? null : ([tl.view.barOfFrame(st.loop[0]), tl.view.barOfFrame(st.loop[1])] as [number, number]),
        }
      : null,
  zoom: (f: number) => tl.zoom(f),
  whole: () => tl.fitView(true),
  zoomToSelection: () => tl.zoomToSelection(),
  goStart: () => song && invoke("seek", { frame: 0 }),
  section(dir: number) {
    if (!song) return;
    const b = playBar();
    const starts = [1, ...song.song.sections.map((s) => s.bars[0])].sort((x, y) => x - y);
    const uniq = [...new Set(starts)];
    // a little slack so Previous from just past a section start goes to the one before
    const to = dir < 0 ? [...uniq].reverse().find((s) => s < b - 0.05) ?? 1 : uniq.find((s) => s > b + 1e-6);
    if (to != null) invoke("seek", { frame: tl.view.frameOf(to) });
  },
  loop() {
    if (!song) return;
    if (!isWholeLoop() && st.loop) {
      partLoop = [st.loop[0], st.loop[1]];
      invoke("set_loop", { a: 0, b: tl.view.frameOf(tl.view.songEnd()) });
      return;
    }
    let r = partLoop;
    if (!r) {
      const b = playBar();
      const s = song.song.sections.find((s) => b >= s.bars[0] && b < s.bars[1] + 1);
      const a = s ? s.bars[0] : Math.floor(b);
      const end = s ? s.bars[1] + 1 : Math.min(tl.view.songEnd(), a + 4);
      r = [tl.view.frameOf(a), tl.view.frameOf(end)];
    }
    invoke("set_loop", { a: r[0], b: r[1] });
  },
  looping: () => !!song && !isWholeLoop(),
  following: () => tl.view.following(),
  setFollow: (on: boolean) => tl.view.setFollow(on),
  settled: () => Promise.all([...fieldsBusy, tl.settled()]).then(() => {}),
  edits: tl.edits,
});

// for the browser panel: drop a sample on the timeline (playlist/timeline.ts; browser/drops.ts)
(window as unknown as { dropOnTimeline: typeof tl.dropOnTimeline; timelineSpotAt: typeof tl.timelineSpotAt }).dropOnTimeline = tl.dropOnTimeline;
(window as unknown as { timelineSpotAt: typeof tl.timelineSpotAt }).timelineSpotAt = tl.timelineSpotAt;
(window as unknown as { dropFiles: unknown }).dropFiles = { landAt: tl.filesLandAt, over: tl.showFileDrop, audio: tl.dropFilesOnTimeline, midi: tl.dropMidiOnTimeline };

// ------------------------------------------------------------------ loop
let busy = false;
const drawMs: number[] = ((window as unknown as { __drawMs: number[] }).__drawMs = []);
async function tick() {
  if (!busy) {
    busy = true;
    try {
      st = await invoke<State>("state");
      setPlayback(st.playback);
      tl.setState(st);
      if (st.song_version != null && st.song_version !== songVersion) await refreshSong();
      if (!POP && st.live_version != null && st.live_version !== liveVersion) await refreshLive();
      if (pickedN && pickedVersion !== songVersion) await refreshPicked(false);
      showState();
    } catch (err) {
      statusEl.textContent = String(err);
    }
    busy = false;
  }
  const t0 = performance.now();
  if (!POP) tl.draw();
  // the last 600 draw times, for frame time checks (read from the page's console)
  drawMs.push(performance.now() - t0);
  if (drawMs.length > 600) drawMs.shift();
  requestAnimationFrame(tick);
}

// the timeline fits the whole song to its width: wait for the saved layout first
if (!POP) layoutReady.then(initBrowser);
layoutReady.then(() => requestAnimationFrame(tick));
if (!POP) initWaveforms().catch((err) => console.error(err));
// a synth window (label `synth-<n>`): one synth track's screen
if (SYNTH) startSynth().catch((err) => console.error(err));
