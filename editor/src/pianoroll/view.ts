// The piano roll panel (docs/editor.md part 11): the note clip picked in the playlist, drawn as
// notes on a keyboard grid, with a lane under it for velocity, pan, fine pitch or the clip's pitch
// bend curve (the switch is on the lane's left). Every gesture is one `roll` command line sent
// on mouse-up through `edit` (one undo step); while dragging, the notes (or bend points) on
// screen are a preview. The logic is in model.ts.
//
// openPianoRoll(track, clip) shows a clip and opens the panel: the playlist calls it on
// double-click.
import { invoke } from "@tauri-apps/api/core";
import { mountPanel, onPanelShown, panelShown, togglePanel } from "../layout";
import { barStarts } from "../rack/rack_model";
import { altUsedByMouse, showError } from "../shell";
import { forgetSamples, playKey, playNote, prepare } from "./audition";
import {
  AMOUNTS, CHORDS, LANES, NOTE_TOOLS, SNAPS, followTool, TPB, TPBAR, atText, auditionWay, chordNotes, gestureLine, gridStep, hitNote, inScale, isBlack, lane, laneFrac,
  laneValue, midiAt, noteName, notesInBox, clipKey, parseKey, parseNotes, quantize, repeats, scaleStep, snapTick, snapToScale, sortNotes,
  bendAdd, bendAt, bendBeatAt, bendHit, bendMid, bendMidHit, bendMove, bendRangeOf, bendRemove, bendSame, bendSegAt, bendSetShape, bendShapeFor,
  bendToggleHold, bendValueAt, bendX, bendY, ctlChoices, ctlStroke, readBend, readCtl, BEND_RANGE_MAX,
  type BendLane, type BendPoint, type BendRaw, type CtlRaw,
  tickAt, xOf, yOf, type ClipAt, type Gesture, type Key, type LaneId, type Note, type View,
  COMMON, meterBarAt, meterLen, meterOf, meterStart, type Meter,
} from "./model";
import { addLines, cleanRiffName, deleteRiff, invertNotes, loadRiffs, makeRiff, saveRiff, stampRiff, type Direction, type Riff } from "./chords";
import "./pianoroll.css";
import { timingOf, type SigMark, type TempoMark } from "../playlist/timing";
import { C, alpha, ink } from "../theme";
import { commandFor, onKeys, tipOf } from "../shortcuts";
import { emit, listen } from "@tauri-apps/api/event";
import { POP, popped } from "../popout";

type SongClip = {
  track: string; bars: [number, number]; key?: string; sample: string; beat: number; beats: number | null; notes: string | null;
  octave?: number; velocity?: number; bend?: BendRaw; bend_range?: number; controllers?: CtlRaw[];
};
type Song = {
  song: { name: string; bpm: number; key: string; bars: number; sections: { bars: [number, number]; key?: string }[] }; tracks: { name: string; instrument?: string }[]; clips: SongClip[];
  patterns?: { name: string; bars: number; step: string; sig?: string[]; notes?: { track: string; sample?: string; notes: string; octave?: number }[] }[];
  tempo?: TempoMark[]; signature?: SigMark[];
};
type State = { sr: number; pos?: number; playing?: boolean; song_version?: number };

/** A note clip: its track and where it starts. A number is an index in the song's clips. */
export type ClipRef = { track: string; bar: number; beat?: number; pattern?: string } | number;

const KEYS_W = 56, RULER_H = 18, VEL_H = 72, SPLIT = 4;
const MIN_MIDI = 0, MAX_MIDI = 127;
const TOOLS = ["Draw", "Select", "Delete", "Slice", "Mute", "Slide"] as const;
type Tool = (typeof TOOLS)[number];
const TOOL_COMMANDS: Record<string, Tool> = { "piano.draw": "Draw", "piano.select": "Select", "piano.delete": "Delete", "piano.slice": "Slice", "piano.mute": "Mute", "piano.slide": "Slide" };
const toolCommand = (t: Tool) => Object.keys(TOOL_COMMANDS).find((k) => TOOL_COMMANDS[k] === t)!;

// ------------------------------------------------------------------ DOM
const body = document.createElement("div");
body.className = "pr";
body.innerHTML = `
  <div class="prbar">
    <select class="prclip" title="Clip"></select>
    <span class="prtools">${TOOLS.map((t) => `<button data-tool="${t}" title="${tipOf(t, toolCommand(t))}">${t}</button>`).join("")}</span>
    <select class="prsnap" title="Snap">${SNAPS.map((s, i) => `<option value="${i}">${s.label}</option>`).join("")}</select>
    <button class="prkey" title="Snap to key">Key</button>
    <select class="prchord" title="Chord">${CHORDS.map((c, i) => `<option value="${i}">${c.label}</option>`).join("")}</select>
    <button class="prinv" data-dir="1" title="Chord up an inversion">Invert up</button>
    <button class="prinv" data-dir="-1" title="Chord down an inversion">Invert down</button>
    <select class="prriff" title="Riff"></select>
    <input class="prriffname" type="text" maxlength="40" placeholder="Riff name" spellcheck="false" hidden>
    <button class="prsaveriff" title="Save the selected notes as a riff">Save riff</button>
    <button class="prdelriff" title="Delete this riff" hidden>Delete riff</button>
    <button class="prq" title="Quantize">Quantize</button>
    <select class="prstr" title="Strength"><option value="1">100%</option><option value="0.75">75%</option><option value="0.5">50%</option><option value="0.25">25%</option></select>
    <button class="prends" title="Quantize ends too">Ends</button>
    <select class="prfx" title="Tools"><option value="">Tools</option>${NOTE_TOOLS.map((n, i) => `<option value="${i}">${n.label}</option>`).join("")}</select>
    <select class="prfxamt" title="Amount">${AMOUNTS.map((a, i) => `<option value="${i}">${a.label}</option>`).join("")}</select>
    <label class="prbars" title="Bars before the notes repeat">Bars <input type="number" min="1" step="1"></label>
    <button class="prghost" title="Notes of other clips">Ghosts</button>
    <button class="prfollow" title="Follow playhead">Follow</button>
  </div>
  <div class="prwrap"><canvas class="prcv" tabindex="0"></canvas><input class="prrange" type="number" min="1" max="${BEND_RANGE_MAX}" step="1" title="Bend range (semitones)" hidden><select class="prctl" title="Controller" hidden></select><div class="prempty">Double-click a note clip</div></div>`;
mountPanel("piano", body);
const $ = <T extends HTMLElement>(sel: string) => body.querySelector(sel) as T;
const cv = $<HTMLCanvasElement>(".prcv");
const g = cv.getContext("2d")!;
const clipSel = $<HTMLSelectElement>(".prclip"), snapSel = $<HTMLSelectElement>(".prsnap"), chordSel = $<HTMLSelectElement>(".prchord");
const strSel = $<HTMLSelectElement>(".prstr"), barsIn = $<HTMLInputElement>(".prbars input"), empty = $<HTMLElement>(".prempty");
const keyBtn = $<HTMLButtonElement>(".prkey"), ghostBtn = $<HTMLButtonElement>(".prghost"), followBtn = $<HTMLButtonElement>(".prfollow");
const fxSel = $<HTMLSelectElement>(".prfx"), amountSel = $<HTMLSelectElement>(".prfxamt");
const endsBtn = $<HTMLButtonElement>(".prends"), rangeIn = $<HTMLInputElement>(".prrange"), ctlIn = $<HTMLSelectElement>(".prctl");
const riffSel = $<HTMLSelectElement>(".prriff"), riffName = $<HTMLInputElement>(".prriffname");
const saveRiffBtn = $<HTMLButtonElement>(".prsaveriff"), delRiffBtn = $<HTMLButtonElement>(".prdelriff");
snapSel.value = "4"; // 1/4 beat

// ------------------------------------------------------------------ state
let song: Song | null = null;
let songVersion = -1;
let st: State = { sr: 48000 };
let ref: { track: string; bar: number; beat: number; pattern?: string } | null = null;
/** The open clip as read from the song. */
let clip: {
  index: number; at: ClipAt; c: SongClip; key: Key | null; octave: number; bars: number; notes: Note[];
  start: number; len: number; error: string;
  /** The bars the clip's text lands on (a pattern's notes are 4/4). */
  meter: Meter;
} | null = null;
/** Notes on screen instead of the clip's while dragging, and after mouse-up until the song changes. */
let preview: Note[] | null = null;
/** Bend points on screen instead of the clip's, while dragging and until the song shows the edit. */
let bendPreview: BendPoint[] | null = null;
let pendingVersion = -1;
/** Notes to select once the song shows an edit (new or moved notes). */
let pendingSelect: { start: number; midi: number }[] | null = null;
let sel = new Set<number>();
let tool: Tool = "Draw";
let keySnap = false, ghosts = true, follow = true, ends = false;
let lastLen = 12, lastVel = 127;
/** What the lane under the notes edits. */
let laneId: LaneId = "vel";
/** A click in the lane waits this long before it is sent, so a double-click (reset) is one edit. */
const DBL_MS = 280;
let laneClick: { timer: number; ids: number[]; vals: number[] } | null = null;
let view: View = { left: KEYS_W, x0: 0, ppt: 1.2, top: 72, rowH: 11, gridTop: RULER_H };
let dirty = true;
const drawMs: number[] = ((window as unknown as { __rollMs: number[] }).__rollMs = []);

const snap = () => SNAPS[Number(snapSel.value)]?.ticks ?? 12;
const shown = (): Note[] => preview ?? clip?.notes ?? [];
const W = () => cv.clientWidth, H = () => cv.clientHeight;
const gridBottom = () => H() - VEL_H - SPLIT;
const velTop = () => H() - VEL_H;
/** The controller lane showing (a lane name of the song file). */
let ctlName = "cc1";
const curveLane = () => laneId === "bend" || laneId === "ctl";
const bendLane = (): BendLane => (laneId === "ctl" ? { top: velTop(), h: VEL_H, range: 127, low: true } : { top: velTop(), h: VEL_H, range: clip?.c.bend_range ?? 2 });
const savedCurve = (): BendPoint[] => (laneId === "ctl" ? readCtl(clip?.c.controllers, ctlName) : readBend(clip?.c.bend));
const shownBend = (): BendPoint[] => bendPreview ?? savedCurve();
/** The switch rows on the lane's left: one per lane. */
const SWITCH_H = (VEL_H - 4) / LANES.length;
const laneY = (frac: number) => velTop() + VEL_H - 3 - frac * (VEL_H - 6);
const laneOf = (n: Note) => (laneId === "vel" ? n.vel : laneId === "pan" ? n.pan : laneId === "rel" ? n.rel : n.fine);
const withLane = (n: Note, v: number): Note => ({ ...n, [laneId]: v });

// ------------------------------------------------------------------ the clip
// places in beats under the song's tempo changes and time signatures (playlist/timing.ts)
const songTiming = () => timingOf(song ?? { song: { bpm: 120 } });
function clipStartBeats(c: SongClip) {
  return songTiming().beatAt(c.bars[0]) + (c.beat - 1);
}
function clipLenBeats(c: SongClip) {
  const t = songTiming();
  return c.beats ?? (t.steady ? (c.bars[1] - c.bars[0] + 1) * 4 - (c.beat - 1) : t.beatAt(c.bars[1] + 1) - clipStartBeats(c));
}
/** The song's bar lines from the clip's first bar on, in ticks from the clip start, up to `to`. */
function barTicks(to: number): { bar: number; t: number }[] {
  if (!clip) return [];
  const tm = songTiming(), out: { bar: number; t: number }[] = [];
  for (let b = clip.c.bars[0]; out.length < 10000; b++) {
    const t = Math.round(tm.beatAt(b) * TPB) - clip.start;
    if (t > to) break;
    out.push({ bar: b, t });
  }
  return out;
}

/** The notes of a pattern's channel, as a note clip that lasts the pattern. Null when `ref` is a
 * song clip or the part is gone. */
function patternPart(): SongClip | null {
  if (!song || !ref?.pattern) return null;
  const p = song.patterns?.find((x) => x.name === ref!.pattern);
  const n = p?.notes?.find((x) => x.track === ref!.track);
  if (!p || !n) return null;
  const beats = barStarts({ bars: p.bars, step: p.step, sig: p.sig })[p.bars];
  return { track: n.track, bars: [1, 1], sample: n.sample ?? "", beat: 1, beats, notes: n.notes, octave: n.octave ?? 1 } as SongClip;
}

function findClip(): number {
  if (!song || !ref || ref.pattern) return -1;
  return song.clips.findIndex((c) => c.track === ref!.track && c.bars[0] === ref!.bar && Math.abs(c.beat - ref!.beat) < 1e-6 && c.notes != null);
}

/** Read the open clip from the song again (a new song version, or another clip). */
function readClip() {
  const old = clip ? shown() : null;
  const oldSel = old ? [...sel].map((i) => old[i]).filter(Boolean) : [];
  const part = patternPart();
  const i = part ? -1 : findClip();
  if (!song || (i < 0 && !part)) {
    clip = null;
    preview = null;
    bendPreview = null;
    sel.clear();
    fillClipList();
    dirty = true;
    return;
  }
  const c = part ?? song.clips[i];
  const key = parseKey(part ? song.song.key : clipKey(song, c));
  const octave = c.octave ?? 1;
  const meter = part ? COMMON : meterOf(c.bars[0], song.signature);
  const same = song.clips.filter((x) => x.track === c.track && x.bars[0] === c.bars[0]);
  const exact = same.filter((x) => Math.abs(x.beat - c.beat) < 1e-6);
  const at: ClipAt = part ? { track: c.track, where: `pattern:${ref!.pattern}` } : {
    track: c.track,
    where: same.length > 1 || c.beat !== 1 ? `${c.bars[0]}:${c.beat}` : `${c.bars[0]}`,
    index: exact.length > 1 ? i : undefined,
    meter,
  };
  let bars = 1, notes: Note[] = [], error = "";
  if (!key) error = "Set the song key to edit notes";
  else {
    try {
      const r = parseNotes(c.notes!, key, octave, meter);
      bars = r.bars;
      notes = sortNotes(r.notes);
    } catch (e) {
      error = String((e as Error).message ?? e);
    }
  }
  const prev = clip;
  if (part && curveLane()) laneId = "vel";
  barsIn.disabled = !!part;
  if (prev?.index !== i) bendPreview = null;
  clip = { index: i, at, c, key, octave, bars, notes, start: Math.round(clipStartBeats(c) * TPB), len: Math.round(clipLenBeats(c) * TPB), error, meter };
  // keep the selection on the same notes (by place and pitch) after an edit
  sel = new Set();
  for (const n of oldSel) {
    const k = notes.findIndex((m, j) => !sel.has(j) && m.start === n.start && m.midi === n.midi);
    if (k >= 0) sel.add(k);
  }
  if ((!prev || prev.c.sample !== c.sample || prev.at.track !== at.track) && auditionWay(song, at.track) === "sample") prepareSample(c.sample);
  if (document.activeElement !== barsIn) barsIn.value = String(bars);
  fillClipList();
  dirty = true;
}

let audMs = -1;
function prepareSample(sample: string) {
  prepare(sample).then((ms) => {
    audMs = ms;
    console.info(`piano roll: ${sample} ready to audition in ${ms.toFixed(0)} ms`);
  }, (err) => console.error(`piano roll: ${sample} can't audition: ${err}`));
}

/** The clip list in the toolbar: every note clip, the open one picked. */
function fillClipList() {
  const opts: string[] = ['<option value="">Clip</option>'];
  if (song) {
    song.clips.forEach((c, i) => {
      if (c.notes == null) return;
      const at = `${c.bars[0]}${c.beat !== 1 ? `:${c.beat}` : ""}`;
      opts.push(`<option value="${i}">${esc(c.track)} ${at}</option>`);
    });
    for (const p of song.patterns ?? []) {
      for (const n of p.notes ?? []) opts.push(`<option value="pat:${esc(p.name)}:${esc(n.track)}">${esc(p.name)}: ${esc(n.track)}</option>`);
    }
  }
  const html = opts.join("");
  if (clipSel.dataset.html !== html) {
    clipSel.innerHTML = html;
    clipSel.dataset.html = html;
  }
  clipSel.value = ref?.pattern && clip ? `pat:${ref.pattern}:${ref.track}` : clip ? String(clip.index) : "";
  empty.hidden = !!clip;
  empty.textContent = song && (song.clips.some((c) => c.notes != null) || song.patterns?.some((p) => p.notes?.length)) ? "Pick a note clip" : "No note clips";
}

const esc = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");

/** A clip the playlist asked for before the piano roll had the song version with it. */
let pendingOpen: { track: string; clip: number } | null = null;

/** Show a pattern's notes on a track in the piano roll and open the panel. */
export function openPatternRoll(pattern: string, track: string) {
  openPianoRoll({ track, bar: 0, beat: 1, pattern });
}

/** Show a note clip in the piano roll and open the panel. The playlist calls this on
 * double-click: `openPianoRoll(track, clip)`, clip being the clip's index in the song's clips
 * (as in `roll ... clip=`). Also takes a ClipRef alone. */
export function openPianoRoll(r: ClipRef | string, index?: number) {
  if (typeof r === "string") {
    const c = index != null ? song?.clips[index] : undefined;
    if (!c || c.track !== r) {
      // the song here is older than the playlist's: open it when the next version arrives
      pendingOpen = index != null ? { track: r, clip: index } : null;
      songVersion = -1;
      if (!panelShown("piano")) togglePanel("piano");
      return;
    }
    r = index!;
  }
  pendingOpen = null;
  if (typeof r === "number") {
    const c = song?.clips[r];
    if (!c) return;
    ref = { track: c.track, bar: c.bars[0], beat: c.beat };
  } else {
    ref = { track: r.track, bar: r.bar, beat: r.beat ?? 1, pattern: r.pattern };
  }
  if (!POP && popped("piano")) {
    // the piano roll is in its own window: that window opens the clip
    void emit("piano-ref", ref);
    return;
  }
  preview = null;
  sel.clear();
  if (!panelShown("piano")) togglePanel("piano");
  readClip();
  if (clip) {
    // the panel may have only just opened: fit once it has its size
    if (W() - KEYS_W > 0) fitClip();
    else fitOnShow = true;
  }
}
let fitOnShow = false;
window.addEventListener("themechange", () => (dirty = true));

// the piano roll in its own window: the main window says which clip to show, and answers when the
// window opens and asks
const gotRef = listen<ClipRef>("piano-ref", (e) => {
  if (POP === "piano") openPianoRoll(e.payload);
});
// ask only once the answer can be heard
if (POP === "piano") void gotRef.then(() => emit("pop-ready", "piano"));
else void listen<string>("pop-ready", (e) => e.payload === "piano" && ref && void emit("piano-ref", ref));
(window as unknown as { openPianoRoll: typeof openPianoRoll }).openPianoRoll = openPianoRoll;

/** The view to the clip: its first bars across the width, its notes in the middle. */
function fitClip() {
  if (!clip) return;
  const w = W() - KEYS_W;
  if (w <= 0) return;
  const span = Math.min(clip.len, Math.max(meterLen(clip.meter, 0), meterStart(clip.meter, clip.bars)));
  view.ppt = w / span;
  view.x0 = 0;
  const ms = clip.notes.map((n) => n.midi);
  const mid = ms.length ? (Math.min(...ms) + Math.max(...ms)) / 2 : 12 * (clip.octave + 2);
  const rows = (gridBottom() - RULER_H) / view.rowH;
  view.top = Math.round(mid + rows / 2);
  clampView();
}

function clampView() {
  const rows = Math.max(1, (gridBottom() - RULER_H) / view.rowH);
  view.top = Math.max(Math.ceil(MIN_MIDI + rows - 1), Math.min(MAX_MIDI, view.top));
  const len = clip?.len ?? TPBAR * 4;
  const w = W() - KEYS_W;
  view.ppt = Math.max(w / (len + TPBAR), Math.min(12, view.ppt));
  view.x0 = Math.max(0, Math.min(view.x0, Math.max(0, len - w / view.ppt + TPB)));
}

// ------------------------------------------------------------------ edits
/** Send one gesture as one command line; the preview stays until the song shows the change. */
async function send(gs: Gesture, next: Note[] | null): Promise<boolean> {
  if (!clip) return false;
  const line = gestureLine(clip.at, gs);
  return sendLines(line ? [line] : [], next);
}

/** Send lines as one batch (one undo step). */
async function sendLines(lines: string[], next: Note[] | null): Promise<boolean> {
  if (!clip) return false;
  if (!lines.length) {
    preview = null;
    dirty = true;
    return false;
  }
  preview = next;
  pendingVersion = songVersion;
  dirty = true;
  try {
    const r = await invoke<{ ok: boolean; output: string[] }>("edit", { lines });
    if (!r.ok) {
      const lines = r.output.flatMap((o) => o.split("\n"));
      throw new Error(lines.find((l) => l.includes("error")) ?? lines.join(" "));
    }
  } catch (err) {
    showError(String((err as Error).message ?? err).replace(/^\s*error:\s*/, ""));
    preview = null;
    pendingVersion = -1;
    dirty = true;
    return false;
  }
  return true;
}

/** The clip's whole bend curve as one `roll ... bend` line; the points show until the song does. */
async function sendBend(points: BendPoint[]) {
  if (!clip || bendSame(points, savedCurve())) {
    bendPreview = null;
    dirty = true;
    return;
  }
  bendPreview = points;
  if (!(await send(laneId === "ctl" ? { kind: "ctl", lane: ctlName, points } : { kind: "bend", points }, null))) {
    bendPreview = null;
    dirty = true;
  }
}

// ------------------------------------------------------------------ drawing
function draw() {
  const dpr = window.devicePixelRatio || 1;
  const w = W(), h = H();
  if (cv.width !== Math.round(w * dpr) || cv.height !== Math.round(h * dpr)) {
    cv.width = Math.round(w * dpr);
    cv.height = Math.round(h * dpr);
  }
  g.setTransform(dpr, 0, 0, dpr, 0, 0);
  g.fillStyle = C.page;
  g.fillRect(0, 0, w, h);
  placeRange();
  placeCtl();
  if (!clip || w <= KEYS_W) return;
  clampView();
  const v = view, key = clip.key;
  const gb = gridBottom();
  const lastTick = tickAt(v, w);
  // rows
  g.save();
  g.beginPath();
  g.rect(KEYS_W, RULER_H, w - KEYS_W, gb - RULER_H);
  g.clip();
  const mTop = v.top, mBot = midiAt(v, gb - 1);
  for (let m = mTop; m >= Math.max(0, mBot); m--) {
    const y = yOf(v, m);
    let c = isBlack(m) ? C.page : C.panel;
    if (key && inScale(key, m)) c = (m - key.root) % 12 === 0 ? C.line : C.bar;
    g.fillStyle = c;
    g.fillRect(KEYS_W, y, w - KEYS_W, v.rowH);
    if (m % 12 === 0) {
      g.fillStyle = C.edge;
      g.fillRect(KEYS_W, y + v.rowH - 1, w - KEYS_W, 1);
    }
  }
  // past the clip end
  const endX = xOf(v, clip.len);
  if (endX < w) {
    g.fillStyle = alpha(C.deep, 0.6);
    g.fillRect(endX, RULER_H, w - endX, gb - RULER_H);
  }
  // grid lines
  const step = gridStep(v.ppt, snap());
  if (songTiming().steady) {
    for (let t = Math.floor(v.x0 / step) * step; t <= lastTick; t += step) {
      const x = Math.round(xOf(v, t));
      g.fillStyle = t % TPBAR === 0 ? C.edge : t % TPB === 0 ? C.hover : C.raised;
      g.fillRect(x, RULER_H, 1, gb - RULER_H);
    }
  } else {
    // the grid starts again at each of the song's bar lines
    const bars = barTicks(lastTick);
    for (let k = 0; k < bars.length; k++) {
      const a = bars[k].t, b = k + 1 < bars.length ? bars[k + 1].t : lastTick + 1;
      for (let t = a; t < b; t += step) {
        if (t < v.x0 - step) continue;
        g.fillStyle = t === a ? C.edge : (t - a) % TPB === 0 ? C.hover : C.raised;
        g.fillRect(Math.round(xOf(v, t)), RULER_H, 1, gb - RULER_H);
      }
    }
  }
  // where the note text repeats
  const period = meterStart(clip.meter, clip.bars);
  if (period < clip.len) {
    g.fillStyle = alpha(C.onClip, 0.03);
    const x = xOf(v, period);
    g.fillRect(x, RULER_H, Math.min(endX, w) - x, gb - RULER_H);
    g.fillStyle = C.fg5;
    g.fillRect(Math.round(x), RULER_H, 1, gb - RULER_H);
  }
  // ghost notes: other note clips that play at the same time
  if (ghosts && song) {
    g.strokeStyle = alpha(C.fg3, 0.35);
    g.lineWidth = 1;
    for (const gn of ghostNotes()) {
      const x = xOf(v, gn.start), y = yOf(v, gn.midi);
      if (x > w || x + gn.len * v.ppt < KEYS_W || y > gb || y + v.rowH < RULER_H) continue;
      g.strokeRect(x + 0.5, y + 0.5, Math.max(2, gn.len * v.ppt - 1), v.rowH - 1);
    }
  }
  // the notes: the text's own, then its repeats dimmed
  const notes = shown();
  const reps = repeats({ bars: clip.bars, notes }, clip.len, clip.meter);
  const color = (n: Note, on: boolean) => {
    if (n.mute) return on ? C.fg4 : C.lineHi;
    const a = 0.45 + 0.55 * (n.vel / 127);
    return on ? alpha(C.noteHi, a) : alpha(C.note, a);
  };
  g.font = "9px 'Segoe UI', system-ui, sans-serif";
  g.textBaseline = "middle";
  reps.forEach(({ note: n, rep }, k) => {
    const x = xOf(v, n.start), nw = Math.max(2, n.len * v.ppt - 1), y = yOf(v, n.midi);
    if (x > w || x + nw < KEYS_W || y > gb || y + v.rowH < RULER_H) return;
    const i = rep === 0 ? k % Math.max(1, notes.length) : -1;
    const on = rep === 0 && sel.has(i);
    g.globalAlpha = rep === 0 ? 1 : 0.35;
    g.fillStyle = color(n, on);
    g.fillRect(x, y + 1, nw, v.rowH - 2);
    g.fillStyle = on ? C.noteHi : C.onAccent;
    g.fillRect(x, y + 1, 1, v.rowH - 2);
    if (n.slide) {
      g.fillStyle = C.onClip;
      g.beginPath();
      g.moveTo(x + 1, y + v.rowH - 1);
      g.lineTo(x + Math.min(8, nw), y + 1);
      g.lineTo(x + 1, y + 1);
      g.fill();
    }
    if (nw > 26 && v.rowH >= 9 && rep === 0) {
      g.fillStyle = alpha(C.deep, 0.85);
      g.fillText(noteName(n.midi), x + 3, y + v.rowH / 2);
    }
  });
  g.globalAlpha = 1;
  // box select and slice line
  if (drag?.kind === "box") {
    g.strokeStyle = C.onClip;
    g.setLineDash([3, 3]);
    g.strokeRect(Math.min(drag.x1, drag.x2) + 0.5, Math.min(drag.y1, drag.y2) + 0.5, Math.abs(drag.x2 - drag.x1), Math.abs(drag.y2 - drag.y1));
    g.setLineDash([]);
  }
  if (drag?.kind === "slice") {
    g.fillStyle = C.bad;
    g.fillRect(Math.round(xOf(v, drag.t)), Math.min(drag.y1, drag.y2) - 4, 1, Math.abs(drag.y2 - drag.y1) + 8);
  }
  g.restore();

  // the keyboard
  g.save();
  g.beginPath();
  g.rect(0, RULER_H, KEYS_W, gb - RULER_H);
  g.clip();
  for (let m = mTop; m >= Math.max(0, mBot); m--) {
    const y = yOf(v, m);
    const black = isBlack(m);
    g.fillStyle = heldKey === m ? C.accentHi : black ? C.keyBlack : C.keyWhite;
    g.fillRect(0, y, KEYS_W - 1, v.rowH - (black ? 0 : 1));
    if (key && inScale(key, m)) {
      g.fillStyle = C.accent;
      g.fillRect(KEYS_W - 5, y + 1, 4, v.rowH - 2);
    }
    if (m % 12 === 0 && v.rowH >= 8) {
      g.fillStyle = ink(black ? C.keyBlack : C.keyWhite, [C.line, C.fg0]);
      g.font = "9px 'Segoe UI', system-ui, sans-serif";
      g.fillText(noteName(m), 4, y + v.rowH / 2);
    }
  }
  g.restore();

  // ruler
  g.fillStyle = C.raised;
  g.fillRect(0, 0, w, RULER_H);
  g.save();
  g.beginPath();
  g.rect(KEYS_W, 0, w - KEYS_W, RULER_H);
  g.clip();
  g.fillStyle = C.fg4;
  g.font = "10px 'Segoe UI', system-ui, sans-serif";
  const barStep = [1, 2, 4, 8, 16].find((b) => b * TPBAR * v.ppt >= 30) ?? 32;
  if (songTiming().steady) {
    for (let b = 0; b * TPBAR <= Math.min(lastTick, clip.len); b += barStep) {
      const x = xOf(v, b * TPBAR);
      g.fillRect(Math.round(x), RULER_H - 6, 1, 6);
      g.fillText(String(clip.c.bars[0] + b), x + 3, RULER_H / 2);
    }
  } else {
    for (const { bar, t } of barTicks(Math.min(lastTick, clip.len))) {
      if ((bar - clip.c.bars[0]) % barStep) continue;
      const x = xOf(v, t);
      g.fillRect(Math.round(x), RULER_H - 6, 1, 6);
      g.fillText(String(bar), x + 3, RULER_H / 2);
    }
  }
  g.restore();

  // the lane: velocity, pan, fine pitch or release velocity, picked on its left
  const vt = velTop();
  g.fillStyle = C.line;
  g.fillRect(0, vt - SPLIT, w, SPLIT);
  g.fillStyle = C.well;
  g.fillRect(KEYS_W, vt, w - KEYS_W, VEL_H);
  g.fillStyle = C.raised;
  g.fillRect(0, vt, KEYS_W, VEL_H);
  g.textBaseline = "middle";
  LANES.forEach((l, k) => {
    const y = vt + 2 + k * SWITCH_H;
    if (l.id === laneId) {
      g.fillStyle = C.edge;
      g.fillRect(2, y, KEYS_W - 4, SWITCH_H);
    }
    g.fillStyle = l.id === laneId ? ink(C.edge, [C.onClip, C.fg0]) : C.fg4;
    g.fillText(l.label, 6, y + SWITCH_H / 2);
  });
  g.save();
  g.beginPath();
  g.rect(KEYS_W, vt, w - KEYS_W, VEL_H);
  g.clip();
  const zero = laneY(laneFrac(laneId, 0));
  if (laneId !== "vel" && laneId !== "rel" && laneId !== "ctl") {
    g.fillStyle = C.hover;
    g.fillRect(KEYS_W, Math.round(zero), w - KEYS_W, 1);
  }
  if (curveLane()) drawBend(w);
  else notes.forEach((n, i) => {
    const x = xOf(v, n.start);
    if (x < KEYS_W - 4 || x > w) return;
    const on = sel.has(i);
    g.fillStyle = n.mute ? C.lineHi : on ? C.noteHi : C.note;
    const y = laneY(laneFrac(laneId, laneOf(n)));
    const base = laneId === "vel" || laneId === "rel" ? vt + VEL_H : zero;
    g.fillRect(Math.round(x), Math.min(y, base), 2, Math.abs(base - y));
    g.fillRect(Math.round(x) - 2, Math.round(y) - 1, 6, 2);
  });
  g.restore();

  // playhead
  const ph = playTick();
  if (ph != null) {
    const x = xOf(v, ph);
    if (x >= KEYS_W && x <= w) {
      g.fillStyle = C.onClip;
      g.fillRect(Math.round(x) - 1, 0, 2, h);
    }
  }
  if (clip.error) {
    g.fillStyle = C.bad;
    g.font = "12px 'Segoe UI', system-ui, sans-serif";
    g.fillText(clip.error, KEYS_W + 10, RULER_H + 14);
  }
}

/** The bend lane: the curve across the clip (held outside its points) and its points. */
function drawBend(w: number) {
  if (!clip) return;
  const pts = shownBend();
  const l = bendLane();
  const x0 = Math.max(KEYS_W, xOf(view, 0)), x1 = Math.min(w, xOf(view, clip.len));
  if (x1 <= x0) return;
  g.strokeStyle = C.note;
  g.lineWidth = 1.5;
  g.beginPath();
  for (let x = x0; x <= x1; x += 1) {
    const y = bendY(l, bendAt(pts, bendBeatAt(view, x)));
    if (x === x0) g.moveTo(x, y);
    else g.lineTo(x, y);
  }
  g.stroke();
  g.fillStyle = C.noteHi;
  for (const p of pts) {
    const x = bendX(view, p.beat), y = bendY(l, p.semis);
    if (x < KEYS_W - 4 || x > w + 4) continue;
    g.fillRect(Math.round(x) - 3, Math.round(y) - 3, 6, 6);
  }
  // each segment's middle: drag it to curve the segment (hollow; filled while curved or held)
  g.strokeStyle = C.note;
  g.fillStyle = C.note;
  g.lineWidth = 1;
  for (let k = 0; k + 1 < pts.length; k++) {
    const m = bendMid(pts, k);
    if (!m) continue;
    const x = bendX(view, m.beat), y = bendY(l, m.semis);
    if (x < KEYS_W - 4 || x > w + 4) continue;
    if (pts[k].shape === "line") g.strokeRect(Math.round(x) - 2.5, Math.round(y) - 2.5, 5, 5);
    else g.fillRect(Math.round(x) - 2.5, Math.round(y) - 2.5, 5, 5);
  }
}

/** The range field sits in the lane's top right corner while the bend lane shows. */
function placeRange() {
  const show = laneId === "bend" && !!clip;
  rangeIn.hidden = !show;
  if (!show) return;
  rangeIn.style.left = `${Math.max(KEYS_W + 4, W() - 56)}px`;
  rangeIn.style.top = `${velTop() + 3}px`;
  if (document.activeElement !== rangeIn) rangeIn.value = String(clip!.c.bend_range ?? 2);
}

/** The list of controller lanes sits in the same corner while the controller lane shows. */
let ctlListed = "";
function placeCtl() {
  const show = laneId === "ctl" && !!clip;
  ctlIn.hidden = !show;
  if (!show) return;
  ctlIn.style.left = `${Math.max(KEYS_W + 4, W() - 134)}px`;
  ctlIn.style.top = `${velTop() + 3}px`;
  const first = [...sel][0];
  const key = first != null && clip!.notes[first] ? clip!.notes[first].midi : null;
  const choices = ctlChoices((clip!.c.controllers ?? []).map((l) => l.lane), key, ctlName);
  const listed = choices.map((c) => c.name).join();
  if (listed !== ctlListed) {
    ctlListed = listed;
    ctlIn.replaceChildren(...choices.map((c) => new Option(c.label, c.name)));
  }
  if (ctlIn.value !== ctlName) ctlIn.value = ctlName;
}

/** The playhead in ticks from the clip start, or null. */
function playTick(): number | null {
  if (!clip || !song || st.pos == null) return null;
  const tm = songTiming();
  if (!tm.steady) return tm.timeBeat(st.pos / st.sr) * TPB - clip.start;
  const beatFrames = (60 / (song.song.bpm || 120)) * st.sr;
  return (st.pos / beatFrames) * TPB - clip.start;
}

let ghostCache: { version: number; index: number; notes: Note[] } | null = null;
/** Notes of the other note clips that overlap this clip, in this clip's ticks. */
function ghostNotes(): Note[] {
  if (!song || !clip) return [];
  if (ghostCache && ghostCache.version === songVersion && ghostCache.index === clip.index) return ghostCache.notes;
  const out: Note[] = [];
  const all = song;
  all.clips.forEach((c, i) => {
    const key = parseKey(clipKey(all, c));
    if (!key || i === clip!.index || c.notes == null) return;
    const s = Math.round(clipStartBeats(c) * TPB), len = Math.round(clipLenBeats(c) * TPB);
    if (s >= clip!.start + clip!.len || s + len <= clip!.start) return;
    try {
      const meter = meterOf(c.bars[0], all.signature);
      const r = parseNotes(c.notes, key, c.octave ?? 1, meter);
      for (const { note } of repeats(r, len, meter)) {
        const t = s + note.start - clip!.start;
        if (t + note.len > 0 && t < clip!.len) out.push({ ...note, start: t });
      }
    } catch {
      /* a clip whose text doesn't read shows no ghosts */
    }
  });
  ghostCache = { version: songVersion, index: clip.index, notes: out };
  return out;
}

// ------------------------------------------------------------------ input
type Drag =
  | { kind: "draw"; start: number; midis: number[]; len: number; slide: boolean }
  | { kind: "move"; ids: number[]; anchor: number; t0: number; m0: number; by: number; pitch: number; copy: boolean; base: Note[] }
  | { kind: "resize"; ids: number[]; anchor: number; t0: number; d: number; base: Note[] }
  | { kind: "box"; x1: number; y1: number; x2: number; y2: number; add: boolean; before: Set<number> }
  | { kind: "erase"; ids: Set<number> }
  | { kind: "lane"; vals: Map<number, number>; px: number; sx: number; sy: number; moved: boolean }
  | { kind: "bend"; base: BendPoint[]; i: number; sx: number; sy: number; moved: boolean; added: boolean }
  | { kind: "ctlstroke"; base: BendPoint[]; stroke: { beat: number; semis: number }[]; px: number }
  | { kind: "bendseg"; base: BendPoint[]; k: number; sx: number; sy: number; moved: boolean }
  | { kind: "slice"; t: number; y1: number; y2: number }
  | { kind: "keys" };
let drag: Drag | null = null;
let heldKey = -1;
let stopKey: (() => void) | null = null;

function audition(midi: number, vel = 127) {
  stopKey?.();
  if (!clip) stopKey = null;
  else if (auditionWay(song, clip.at.track) === "instrument") stopKey = playKey(clip.at.track, midi, vel);
  else stopKey = playNote(clip.c.sample, midi, vel);
}
function releaseKey() {
  stopKey?.();
  stopKey = null;
  heldKey = -1;
}

const pos = (e: MouseEvent) => {
  const r = cv.getBoundingClientRect();
  return { x: e.clientX - r.left, y: e.clientY - r.top };
};
const clampMidi = (m: number) => Math.max(MIN_MIDI, Math.min(MAX_MIDI, m));

cv.addEventListener("contextmenu", (e) => e.preventDefault());

cv.addEventListener("mousedown", (e) => {
  cv.focus();
  if (e.altKey) altUsedByMouse();
  if (!clip || clip.error) return;
  const { x, y } = pos(e);
  const notes = clip.notes;
  const grid = e.shiftKey ? 1 : snap();
  if (y < RULER_H) return;
  // a lane click still waiting goes out before any other gesture (not before its double-click)
  if (!(y >= velTop() && e.detail >= 2)) flushLaneClick();
  // the keyboard: hear the note
  if (x < KEYS_W && y < gridBottom()) {
    heldKey = midiAt(view, y);
    audition(heldKey);
    drag = { kind: "keys" };
    dirty = true;
    return;
  }
  // the lane under the notes
  if (y >= velTop()) {
    if (x < KEYS_W - 6) {
      // the switch: which value the lane edits
      const k = Math.floor((y - velTop() - 2) / SWITCH_H);
      if (k >= 0 && k < LANES.length && LANES[k].id !== laneId && !(ref?.pattern && (LANES[k].id === "bend" || LANES[k].id === "ctl"))) {
        flushLaneClick();
        laneId = LANES[k].id;
        bendPreview = null;
        dirty = true;
      }
      return;
    }
    if (curveLane()) {
      bendDown(e, x, y);
      return;
    }
    // (a note at the clip start has its bar on the lane's left edge: it can be grabbed there)
    if (e.detail >= 2) {
      // double-click: the notes under the pointer go back to the default, as one edit
      if (laneClick) {
        clearTimeout(laneClick.timer);
        laneClick = null;
      }
      const ids = laneNotesAt(x, x);
      if (!ids.length) {
        preview = null;
        dirty = true;
        return;
      }
      const def = lane(laneId).def;
      sendLane(ids, ids.map(() => def), clip.notes.map((n, i) => (ids.includes(i) ? withLane(n, def) : n)));
      return;
    }
    flushLaneClick();
    drag = { kind: "lane", vals: new Map(), px: x, sx: x, sy: y, moved: false };
    laneAt(x, y);
    return;
  }
  if (y >= gridBottom()) return;
  const hit = hitNote(notes, view, x, y);
  const t = tickAt(view, x), m = clampMidi(midiAt(view, y));
  if (e.button === 2 || tool === "Delete") {
    drag = { kind: "erase", ids: new Set(hit ? [hit.i] : []) };
    preview = notes.filter((_, i) => !(drag as { ids: Set<number> }).ids.has(i));
    dirty = true;
    return;
  }
  if (e.button !== 0) return;
  if (tool === "Mute" || (tool === "Slide" && hit)) {
    if (!hit) return;
    const ids = sel.has(hit.i) ? [...sel] : [hit.i];
    const flagOn = tool === "Mute" ? !ids.every((i) => notes[i].mute) : !ids.every((i) => notes[i].slide);
    const flag = tool === "Mute" ? (flagOn ? "mute" : "unmute") : flagOn ? "slide" : "noslide";
    const next = notes.map((n, i) => (ids.includes(i) ? (tool === "Mute" ? { ...n, mute: flagOn } : { ...n, slide: flagOn }) : n));
    send({ kind: "flag", ids, flag }, next);
    return;
  }
  if (tool === "Slice") {
    drag = { kind: "slice", t: Math.max(0, snapTick(t, grid)), y1: y, y2: y };
    dirty = true;
    return;
  }
  if (hit && hit.zone === "end") {
    if (!sel.has(hit.i)) sel = new Set([hit.i]);
    drag = { kind: "resize", ids: [...sel], anchor: hit.i, t0: t, d: 0, base: notes };
    return;
  }
  if (hit) {
    if (e.ctrlKey) {
      sel.has(hit.i) ? sel.delete(hit.i) : sel.add(hit.i);
      dirty = true;
      return;
    }
    if (!sel.has(hit.i)) sel = new Set([hit.i]);
    const n = notes[hit.i];
    lastLen = n.len;
    lastVel = n.vel;
    audition(n.midi, n.vel);
    drag = { kind: "move", ids: [...sel], anchor: hit.i, t0: t, m0: n.midi, by: 0, pitch: 0, copy: e.altKey, base: notes };
    dirty = true;
    return;
  }
  // empty grid: a box with Select (or Ctrl), else a new note
  if (tool === "Select" || e.ctrlKey) {
    drag = { kind: "box", x1: x, y1: y, x2: x, y2: y, add: e.ctrlKey, before: new Set(sel) };
    if (!e.ctrlKey) sel.clear();
    dirty = true;
    return;
  }
  const start = Math.max(0, snapTick(t, grid, "floor"));
  if (start >= clip.len) return;
  const root = keySnap && clip.key ? snapToScale(clip.key, m) : m;
  const riff = riffs.find((r) => r.name === riffSel.value);
  if (riff) {
    stampPicked(riff, start, root);
    return;
  }
  const midis = chordNotes(CHORDS[Number(chordSel.value)], root, clip.key).map(clampMidi);
  const len = Math.max(1, Math.min(lastLen, clip.len - start));
  sel.clear();
  drag = { kind: "draw", start, midis, len, slide: tool === "Slide" };
  audition(root, lastVel);
  drawPreview();
});

/** Put the picked riff in the clip with its first note at `root`, starting at tick `start`. */
function stampPicked(riff: Riff, start: number, root: number) {
  if (!clip || clip.error) return;
  const notes = stampRiff(riff, start, root, clip.key, clip.len);
  if (!notes) {
    showError("The riff does not fit here.");
    return;
  }
  sel.clear();
  pendingSelect = notes.map((n) => ({ start: n.start, midi: n.midi }));
  audition(root, lastVel);
  sendLines(addLines(clip.at, notes), [...clip.notes, ...notes]);
}

/** One inversion of every chord among the selected notes. */
function doInvert(dir: Direction) {
  if (!clip || clip.error) return;
  const r = invertNotes(clip.notes, [...sel], dir);
  if (!r) {
    showError("Select the notes of a chord.");
    return;
  }
  pendingSelect = [...sel].map((i) => ({ start: r.next[i].start, midi: r.next[i].midi }));
  send({ kind: "notes", ids: r.ids, midis: r.midis }, r.next);
}

// ------------------------------------------------------------------ riffs
let riffs: Riff[] = loadRiffs(localStorage);
function fillRiffs(pick = riffSel.value) {
  riffSel.innerHTML = `<option value="">No riff</option>${riffs.map((r) => `<option value="${r.name.replace(/&/g, "&amp;").replace(/"/g, "&quot;").replace(/</g, "&lt;")}">${r.name.replace(/&/g, "&amp;").replace(/</g, "&lt;")}</option>`).join("")}`;
  riffSel.value = riffs.some((r) => r.name === pick) ? pick : "";
  delRiffBtn.hidden = !riffSel.value;
}
fillRiffs();
function saveRiffNamed() {
  const name = cleanRiffName(riffName.value);
  riffName.hidden = true;
  if (!clip || !name) return;
  const r = makeRiff(name, clip.notes, [...sel], clip.key);
  if (!r) return;
  riffs = saveRiff(localStorage, r);
  fillRiffs(r.name);
  cv.focus();
}
saveRiffBtn.addEventListener("click", () => {
  if (!clip || !sel.size) {
    showError("Select the notes to keep as a riff.");
    return;
  }
  riffName.hidden = false;
  riffName.value = "";
  riffName.focus();
});
riffName.addEventListener("keydown", (e) => {
  e.stopPropagation();
  if (e.key === "Enter") saveRiffNamed();
  if (e.key === "Escape") {
    riffName.hidden = true;
    cv.focus();
  }
});
riffName.addEventListener("blur", () => {
  riffName.hidden = true;
});
riffSel.addEventListener("change", () => {
  delRiffBtn.hidden = !riffSel.value;
  cv.focus();
});
delRiffBtn.addEventListener("click", () => {
  riffs = deleteRiff(localStorage, riffSel.value);
  fillRiffs("");
  cv.focus();
});
body.querySelectorAll<HTMLButtonElement>(".prinv").forEach((b) => b.addEventListener("click", () => (doInvert(Number(b.dataset.dir) as Direction), cv.focus())));

function drawPreview() {
  if (!clip || drag?.kind !== "draw") return;
  const d = drag;
  preview = [...clip.notes, ...d.midis.map((midi) => ({ start: d.start, len: d.len, midi, vel: lastVel, pan: 0, fine: 0, rel: 0, mute: false, slide: d.slide }))];
  dirty = true;
}

/** The notes whose lane bar is between x1 and x2 (3 px either side); only the selected notes
 * when some are selected. */
function laneNotesAt(x1: number, x2: number): number[] {
  if (!clip) return [];
  const [a, b] = [Math.min(x1, x2) - 3, Math.max(x1, x2) + 3];
  const onlySel = sel.size > 0;
  const out: number[] = [];
  clip.notes.forEach((n, i) => {
    const nx = xOf(view, n.start);
    if (nx >= a && nx <= b && (!onlySel || sel.has(i))) out.push(i);
  });
  return out;
}

/** The lane: the notes the pointer passes over get the value at its height. */
function laneAt(x: number, y: number) {
  if (!clip || drag?.kind !== "lane") return;
  const val = laneValue(laneId, (velTop() + VEL_H - 3 - y) / (VEL_H - 6));
  const vals = drag.vals;
  for (const i of laneNotesAt(drag.px, x)) vals.set(i, val);
  drag.px = x;
  preview = clip.notes.map((n, i) => (vals.has(i) ? withLane(n, vals.get(i)!) : n));
  dirty = true;
}

/** One lane edit: velocities, pans, fine pitches or release velocities of notes, sent as one `roll set` line. */
function sendLane(ids: number[], vals: number[], next: Note[]) {
  if (laneId === "vel") send({ kind: "vel", ids, vels: vals }, next);
  else if (laneId !== "bend" && laneId !== "ctl") send({ kind: laneId, ids, vals }, next);
}

/** The beat a bend point goes to at x: on the snap grid (Shift: free), inside the clip. */
function bendBeat(x: number, free: boolean): number {
  if (!clip) return 0;
  const t = tickAt(view, x);
  const k = free ? t : snapTick(t, snap());
  return Math.max(0, Math.min(clip.len, k)) / TPB;
}

/** A press in the bend lane: on a point, double-click deletes it, right-click switches its
 * segment between line and hold, a drag moves it; on empty space, a new point (dragged until
 * release). Each sends the whole curve once. */
function bendDown(e: MouseEvent, x: number, y: number) {
  if (!clip) return;
  const pts = shownBend(), l = bendLane();
  // Ctrl in the controller lane: draw, even over points
  if (laneId === "ctl" && e.ctrlKey && e.button === 0) {
    ctlStrokeStart(pts, e, x, y);
    return;
  }
  const hit = bendHit(pts, view, l, x, y);
  if (hit >= 0 && e.detail >= 2) {
    void sendBend(bendRemove(pts, hit));
    return;
  }
  if (hit >= 0 && e.button === 2) {
    void sendBend(bendToggleHold(pts, hit));
    return;
  }
  if (e.button !== 0) return;
  if (hit >= 0) {
    drag = { kind: "bend", base: pts, i: hit, sx: x, sy: y, moved: false, added: false };
    return;
  }
  // a segment's middle handle, or Alt on the segment: drag up or down to curve it
  const seg = e.altKey ? bendSegAt(pts, bendBeatAt(view, x)) : bendMidHit(pts, view, l, x, y);
  if (seg >= 0) {
    drag = { kind: "bendseg", base: pts, k: seg, sx: x, sy: y, moved: false };
    return;
  }
  if (laneId === "ctl") {
    ctlStrokeStart(pts, e, x, y);
    return;
  }
  const r = bendAdd(pts, { beat: bendBeat(x, e.shiftKey), semis: bendValueAt(l, y, e.ctrlKey), shape: "line" });
  bendPreview = r.points;
  drag = { kind: "bend", base: r.points, i: r.i, sx: x, sy: y, moved: false, added: true };
  dirty = true;
}

/** A stroke in the controller lane: points on the snap grid (Shift: free) where the mouse goes,
 * replacing what it passes over, sent as one line on release. */
function ctlStrokeStart(pts: BendPoint[], e: MouseEvent, x: number, y: number) {
  const stroke = [{ beat: bendBeat(x, e.shiftKey), semis: bendValueAt(bendLane(), y) }];
  bendPreview = ctlStroke(pts, stroke);
  drag = { kind: "ctlstroke", base: pts, stroke, px: x };
  dirty = true;
}
function ctlStrokeDrag(e: MouseEvent, x: number, y: number) {
  if (drag?.kind !== "ctlstroke" || Math.abs(x - drag.px) < 3) return;
  drag.px = x;
  drag.stroke.push({ beat: bendBeat(x, e.shiftKey), semis: bendValueAt(bendLane(), y) });
  bendPreview = ctlStroke(drag.base, drag.stroke);
  dirty = true;
}

/** Drag a bend point (Shift: off the grid; Ctrl: whole semitones). */
function bendDrag(e: MouseEvent, x: number, y: number) {
  if (drag?.kind !== "bend") return;
  if (Math.abs(x - drag.sx) > 2 || Math.abs(y - drag.sy) > 2) drag.moved = true;
  if (!drag.moved) return;
  bendPreview = bendMove(drag.base, drag.i, bendBeat(x, e.shiftKey), bendValueAt(bendLane(), y, e.ctrlKey)).points;
  dirty = true;
}

/** Drag a segment's middle: the curve that puts the middle where the pointer is. */
function bendSegDrag(x: number, y: number) {
  if (drag?.kind !== "bendseg") return;
  if (Math.abs(x - drag.sx) > 2 || Math.abs(y - drag.sy) > 2) drag.moved = true;
  if (!drag.moved) return;
  const mid = bendValueAt(bendLane(), y);
  bendPreview = bendSetShape(drag.base, drag.k, bendShapeFor(drag.base, drag.k, mid));
  dirty = true;
}

/** Send a waiting lane click now (another gesture starts, or the lane changes). */
function flushLaneClick() {
  if (!laneClick) return;
  const c = laneClick;
  laneClick = null;
  clearTimeout(c.timer);
  sendLane(c.ids, c.vals, preview ?? clip?.notes ?? []);
}

window.addEventListener("mousemove", (e) => {
  if (!drag || !clip) return;
  const { x, y } = pos(e);
  const t = tickAt(view, x);
  const grid = e.shiftKey ? 1 : snap();
  switch (drag.kind) {
    case "keys": {
      const m = clampMidi(midiAt(view, Math.min(y, gridBottom() - 1)));
      if (m !== heldKey) {
        heldKey = m;
        audition(m);
        dirty = true;
      }
      break;
    }
    case "draw": {
      const end = Math.max(drag.start + grid, snapTick(t, grid, "round"));
      drag.len = Math.max(1, Math.min(end - drag.start, clip.len - drag.start));
      drawPreview();
      break;
    }
    case "move": {
      const base = drag.base, ids = new Set(drag.ids);
      const a = base[drag.anchor];
      const minStart = Math.min(...drag.ids.map((i) => base[i].start));
      const maxEnd = Math.max(...drag.ids.map((i) => base[i].start + base[i].len));
      const by = Math.max(-minStart, Math.min(clip.len - maxEnd, snapTick(a.start + (t - drag.t0), grid) - a.start));
      let target = clampMidi(midiAt(view, y));
      if (keySnap && clip.key) target = snapToScale(clip.key, target);
      const pitch = target - drag.m0;
      if (pitch !== drag.pitch) audition(target, a.vel);
      drag.by = by;
      drag.pitch = pitch;
      drag.copy = e.altKey;
      if (e.altKey) altUsedByMouse();
      const moved = base.filter((_, i) => ids.has(i)).map((n) => ({ ...n, start: n.start + by, midi: clampMidi(n.midi + pitch) }));
      preview = drag.copy ? [...base, ...moved] : [...base.filter((_, i) => !ids.has(i)), ...moved];
      dirty = true;
      break;
    }
    case "resize": {
      const a = drag.base[drag.anchor];
      const end = snapTick(a.start + a.len + (t - drag.t0), grid);
      drag.d = end - (a.start + a.len);
      const d = drag.d, ids = new Set(drag.ids);
      preview = drag.base.map((n, i) => (ids.has(i) ? { ...n, len: Math.max(grid, Math.min(n.len + d, clip!.len - n.start)) } : n));
      dirty = true;
      break;
    }
    case "box": {
      drag.x2 = x;
      drag.y2 = y;
      const inBox = notesInBox(clip.notes, view, drag.x1, drag.y1, x, y);
      sel = new Set(drag.add ? [...drag.before, ...inBox] : inBox);
      dirty = true;
      break;
    }
    case "erase": {
      const hit = hitNote(clip.notes, view, x, y);
      if (hit && !drag.ids.has(hit.i)) {
        drag.ids.add(hit.i);
        const ids = drag.ids;
        preview = clip.notes.filter((_, i) => !ids.has(i));
        dirty = true;
      }
      break;
    }
    case "bendseg":
      bendSegDrag(x, y);
      break;
    case "ctlstroke":
      ctlStrokeDrag(e, x, y);
      break;
    case "bend":
      bendDrag(e, x, y);
      break;
    case "lane":
      // past 2 px it is a drag, sent at once; less is a click that may be half a double-click
      if (Math.abs(x - drag.sx) > 2 || Math.abs(y - drag.sy) > 2) drag.moved = true;
      laneAt(x, y);
      break;
    case "slice":
      drag.y2 = y;
      dirty = true;
      break;
  }
});

window.addEventListener("mouseup", () => {
  if (!drag || !clip) {
    // a drag the song dropped (an edit came in) still lets go of its key: an instrument holds it
    if (stopKey) releaseKey();
    drag = null;
    return;
  }
  const d = drag;
  drag = null;
  releaseKey();
  dirty = true;
  const notes = clip.notes;
  switch (d.kind) {
    case "draw":
      lastLen = d.len;
      send({ kind: "add", at: d.start, midis: d.midis, len: d.len, vel: lastVel, slide: d.slide }, preview);
      // the new notes are selected once the song shows them
      sel = new Set();
      pendingSelect = d.midis.map((midi) => ({ start: d.start, midi }));
      break;
    case "move":
      if (!d.by && !d.pitch && !d.copy) {
        preview = null;
        break;
      }
      pendingSelect = d.ids.map((i) => ({ start: d.base[i].start + d.by, midi: clampMidi(d.base[i].midi + d.pitch) }));
      send({ kind: d.copy ? "copy" : "move", ids: d.ids, by: d.by, pitch: d.pitch }, preview);
      break;
    case "resize": {
      if (!d.d || !preview) {
        preview = null;
        break;
      }
      const lens = d.ids.map((i) => preview![i].len);
      lastLen = preview[d.anchor].len;
      send({ kind: "len", ids: d.ids, lens }, preview);
      break;
    }
    case "box":
      break;
    case "erase":
      if (!d.ids.size) {
        preview = null;
        break;
      }
      sel.clear();
      send({ kind: "remove", ids: [...d.ids] }, preview);
      break;
    case "ctlstroke":
      void sendBend(bendPreview ?? d.base);
      break;
    case "bend":
      if (d.moved || d.added) void sendBend(bendPreview ?? d.base);
      else bendPreview = null;
      break;
    case "bendseg":
      if (d.moved) void sendBend(bendPreview ?? d.base);
      else bendPreview = null;
      break;
    case "lane": {
      if (!d.vals.size) {
        preview = null;
        break;
      }
      const ids = [...d.vals.keys()];
      const vals = ids.map((i) => d.vals.get(i)!);
      if (laneId === "vel") lastVel = vals[vals.length - 1];
      if (d.moved) {
        sendLane(ids, vals, preview ?? clip.notes);
        break;
      }
      // a click: wait to see whether it is the first half of a double-click
      const id = laneId;
      const timer = window.setTimeout(() => {
        if (laneClick?.timer === timer && laneId === id) flushLaneClick();
      }, DBL_MS);
      laneClick = { timer, ids, vals };
      break;
    }
    case "slice": {
      const [a, b] = [Math.min(d.y1, d.y2), Math.max(d.y1, d.y2)];
      const top = midiAt(view, a), bot = midiAt(view, b);
      const ids = notes.map((n, i) => ({ n, i })).filter(({ n }) => n.midi <= top && n.midi >= bot && d.t > n.start && d.t < n.start + n.len).map(({ i }) => i);
      if (!ids.length) break;
      const next = notes.flatMap((n, i) => (ids.includes(i) ? [{ ...n, len: d.t - n.start }, { ...n, start: d.t, len: n.start + n.len - d.t, slide: false }] : [n]));
      send({ kind: "slice", ids, at: d.t }, next);
      break;
    }
    case "keys":
      break;
  }
});

cv.addEventListener("wheel", (e) => {
  if (!clip) return;
  e.preventDefault();
  if (e.altKey) altUsedByMouse();
  const { x, y } = pos(e);
  if (e.ctrlKey) {
    const at = tickAt(view, Math.max(KEYS_W, x));
    view.ppt *= Math.exp(-e.deltaY * 0.0015);
    clampView();
    view.x0 = at - (Math.max(KEYS_W, x) - KEYS_W) / view.ppt;
  } else if (e.altKey) {
    const at = midiAt(view, y);
    view.rowH = Math.max(5, Math.min(28, view.rowH * Math.exp(-e.deltaY * 0.0015)));
    view.top = Math.round(at + (y - RULER_H) / view.rowH);
  } else if (e.shiftKey || Math.abs(e.deltaX) > Math.abs(e.deltaY)) {
    view.x0 += (e.shiftKey ? e.deltaY : e.deltaX) / view.ppt;
  } else {
    view.top -= Math.sign(e.deltaY) * Math.max(1, Math.round(Math.abs(e.deltaY) / 40));
  }
  clampView();
  dirty = true;
}, { passive: false });

// keys while the piano roll has focus; the rest go on to the menus (Ctrl+Z is Undo there)
cv.addEventListener("keydown", (e) => {
  if (!clip || clip.error) return;
  const id = commandFor(e, "piano");
  if (!id) return;
  const notes = clip.notes;
  const ids = [...sel].sort((a, b) => a - b);
  const stop = () => {
    e.preventDefault();
    e.stopPropagation();
  };
  const tool = TOOL_COMMANDS[id];
  if (tool) {
    stop();
    setTool(tool);
  } else if (id === "edit.delete" || id === "piano.delete2") {
    stop();
    if (!ids.length) return;
    sel.clear();
    send({ kind: "remove", ids }, notes.filter((_, i) => !ids.includes(i)));
  } else if (id === "edit.selectall") {
    stop();
    sel = new Set(notes.map((_, i) => i));
    dirty = true;
  } else if (id === "piano.clear") {
    stop();
    sel.clear();
    dirty = true;
  } else if (id === "piano.up" || id === "piano.down" || id === "piano.octaveup" || id === "piano.octavedown") {
    stop();
    if (!ids.length) return;
    const dir = id === "piano.up" || id === "piano.octaveup" ? 1 : -1;
    const octave = id === "piano.octaveup" || id === "piano.octavedown";
    if (keySnap && clip.key && !octave) {
      const midis = ids.map((i) => clampMidi(scaleStep(clip!.key!, notes[i].midi, dir)));
      pendingSelect = ids.map((i, j) => ({ start: notes[i].start, midi: midis[j] }));
      send({ kind: "notes", ids, midis }, notes.map((n, i) => (ids.includes(i) ? { ...n, midi: midis[ids.indexOf(i)] } : n)));
    } else {
      const p = dir * (octave ? 12 : 1);
      if (ids.some((i) => notes[i].midi + p < MIN_MIDI || notes[i].midi + p > MAX_MIDI)) return;
      pendingSelect = ids.map((i) => ({ start: notes[i].start, midi: notes[i].midi + p }));
      send({ kind: "move", ids, by: 0, pitch: p }, notes.map((n, i) => (ids.includes(i) ? { ...n, midi: n.midi + p } : n)));
    }
  } else if (id === "piano.left" || id === "piano.right" || id === "piano.barleft" || id === "piano.barright") {
    stop();
    if (!ids.length) return;
    // a bar: the length of the clip's bar that holds the first picked note
    const bar = meterLen(clip!.meter, meterBarAt(clip!.meter, Math.min(...ids.map((i) => notes[i].start)))[0]);
    const by = (id === "piano.right" || id === "piano.barright" ? 1 : -1) * (id === "piano.barleft" || id === "piano.barright" ? bar : snap());
    if (ids.some((i) => notes[i].start + by < 0 || notes[i].start + notes[i].len + by > clip!.len)) return;
    pendingSelect = ids.map((i) => ({ start: notes[i].start + by, midi: notes[i].midi }));
    send({ kind: "move", ids, by, pitch: 0 }, notes.map((n, i) => (ids.includes(i) ? { ...n, start: n.start + by } : n)));
  } else if (id === "piano.copy") {
    // duplicate the selection after itself
    stop();
    if (!ids.length) return;
    const a = Math.min(...ids.map((i) => notes[i].start)), b = Math.max(...ids.map((i) => notes[i].start + notes[i].len));
    const by = snapTick(b - a, snap()) || snap();
    if (b + by > clip.len) return;
    pendingSelect = ids.map((i) => ({ start: notes[i].start + by, midi: notes[i].midi }));
    send({ kind: "copy", ids, by, pitch: 0 }, [...notes, ...ids.map((i) => ({ ...notes[i], start: notes[i].start + by }))]);
  } else if (id === "piano.quantize") {
    stop();
    doQuantize();
  }
});

function doQuantize() {
  if (!clip || clip.error || !clip.notes.length) return;
  const ids = sel.size ? [...sel].sort((a, b) => a - b) : clip.notes.map((_, i) => i);
  const strength = Number(strSel.value);
  const next = quantize(clip.notes, ids, snap(), strength, ends, clip.len);
  pendingSelect = sel.size ? ids.map((i) => ({ start: next[i].start, midi: next[i].midi })) : null;
  send({ kind: "quantize", ids: sel.size ? ids : "all", grid: snap(), strength, ends }, next);
}

/** One of the Tools list on the selected notes (all notes when none is selected). */
function doNoteTool(i: number) {
  const entry = NOTE_TOOLS[i];
  if (!clip || clip.error || !clip.notes.length || !entry) return;
  const ids = sel.size ? [...sel].sort((a, b) => a - b) : null;
  const g = entry.gesture({ ids: ids ?? "all", grid: snap(), amount: Number(amountSel.value), seed: 1 + Math.floor(Math.random() * 999_999) });
  const after = followTool(clip.notes, ids ?? clip.notes.map((_, k) => k), g);
  pendingSelect = ids && after ? after : null;
  if (!ids || !after) sel.clear();
  send(g, null);
}

// ------------------------------------------------------------------ toolbar
function setTool(t: Tool) {
  tool = t;
  body.querySelectorAll<HTMLButtonElement>(".prtools button").forEach((b) => b.classList.toggle("on", b.dataset.tool === t));
  cv.dataset.tool = t;
}
setTool("Draw");
onKeys(() => (body.querySelector<HTMLElement>(".prq")!.title = tipOf("Quantize", "piano.quantize")));
onKeys(() => body.querySelectorAll<HTMLButtonElement>(".prtools button").forEach((b) => (b.title = tipOf(b.dataset.tool!, toolCommand(b.dataset.tool as Tool)))));
body.querySelector(".prtools")!.addEventListener("click", (e) => {
  const b = (e.target as HTMLElement).closest("button") as HTMLButtonElement | null;
  if (b?.dataset.tool) setTool(b.dataset.tool as Tool);
  cv.focus();
});
const toggle = (b: HTMLButtonElement, on: boolean) => b.classList.toggle("on", on);
toggle(ghostBtn, ghosts);
toggle(followBtn, follow);
keyBtn.addEventListener("click", () => toggle(keyBtn, (keySnap = !keySnap)));
ghostBtn.addEventListener("click", () => {
  toggle(ghostBtn, (ghosts = !ghosts));
  dirty = true;
});
followBtn.addEventListener("click", () => toggle(followBtn, (follow = !follow)));
endsBtn.addEventListener("click", () => toggle(endsBtn, (ends = !ends)));
$(".prq").addEventListener("click", doQuantize);
fxSel.addEventListener("change", () => {
  if (fxSel.value !== "") doNoteTool(Number(fxSel.value));
  fxSel.value = "";
  cv.focus();
});
snapSel.addEventListener("change", () => {
  lastLen = Math.max(1, snap());
  dirty = true;
  cv.focus();
});
clipSel.addEventListener("change", () => {
  const pick = /^pat:([^:]+):(.+)$/.exec(clipSel.value);
  if (pick) openPatternRoll(pick[1], pick[2]);
  else if (clipSel.value !== "") openPianoRoll(Number(clipSel.value));
  else {
    ref = null;
    readClip();
  }
});
barsIn.addEventListener("keydown", (e) => {
  if (e.key === "Enter") barsIn.blur();
  if (e.key === "Escape") {
    barsIn.value = String(clip?.bars ?? "");
    barsIn.blur();
  }
});
barsIn.addEventListener("change", () => {
  const n = Math.round(Number(barsIn.value));
  if (!clip || !(n >= 1) || n === clip.bars) {
    barsIn.value = String(clip?.bars ?? "");
    return;
  }
  send({ kind: "bars", bars: n }, null);
});

ctlIn.addEventListener("keydown", (e) => e.stopPropagation());
ctlIn.addEventListener("change", () => {
  ctlName = ctlIn.value;
  bendPreview = null;
  dirty = true;
});
rangeIn.addEventListener("keydown", (e) => {
  e.stopPropagation();
  if (e.key === "Enter") rangeIn.blur();
  if (e.key === "Escape") {
    rangeIn.value = String(clip?.c.bend_range ?? 2);
    rangeIn.blur();
  }
});
rangeIn.addEventListener("change", () => {
  const n = bendRangeOf(rangeIn.value);
  if (!clip || n == null || n === (clip.c.bend_range ?? 2)) {
    rangeIn.value = String(clip?.c.bend_range ?? 2);
    return;
  }
  rangeIn.value = String(n);
  send({ kind: "bendrange", range: n }, null);
});

// ------------------------------------------------------------------ the loop
let busy = false;
async function poll() {
  if (busy) return;
  busy = true;
  try {
    st = await invoke<State>("state");
    if (st.song_version != null && st.song_version !== songVersion) {
      const r = await invoke<{ version: number; song: Song | null }>("song");
      if (song?.song.name !== r.song?.song.name) {
        forgetSamples();
        // the first song of a window isn't another song: the clip the main window sent stays
        if (song) ref = null;
      }
      songVersion = r.version;
      song = r.song;
      // the song changed under a drag (the agent, or an undo): its note numbers are stale
      if (drag && drag.kind !== "keys") {
        drag = null;
        preview = null;
        bendPreview = null;
      }
      if (laneClick) {
        clearTimeout(laneClick.timer);
        laneClick = null;
        preview = null;
      }
      if (pendingVersion >= 0 && songVersion !== pendingVersion) {
        preview = null;
        bendPreview = null;
        pendingVersion = -1;
      }
      readClip();
      if (pendingOpen) {
        const p = pendingOpen;
        if (song?.clips[p.clip]?.track === p.track) openPianoRoll(p.track, p.clip);
        else pendingOpen = null;
      }
      if (pendingSelect && clip) {
        sel = new Set();
        for (const p of pendingSelect) {
          const k = clip.notes.findIndex((n, j) => !sel.has(j) && n.start === p.start && n.midi === p.midi);
          if (k >= 0) sel.add(k);
        }
        pendingSelect = null;
      }
    }
    if (st.playing) dirty = true;
    if (follow && st.playing && clip) {
      const t = playTick();
      const vis = (W() - KEYS_W) / view.ppt;
      if (t != null && t >= 0 && t <= clip.len && (t > view.x0 + vis * 0.95 || t < view.x0)) {
        view.x0 = t - vis * 0.05;
        dirty = true;
      }
    }
  } catch (err) {
    console.error(err);
  }
  busy = false;
}

let lastW = 0, lastH = 0;
// the loop runs while the panel is shown
let shownNow = false;
function frame() {
  if (!shownNow) return;
  if (body.offsetWidth > 0 && body.offsetHeight > 0) {
    poll();
    if (W() !== lastW || H() !== lastH) {
      lastW = W();
      lastH = H();
      dirty = true;
      if (fitOnShow && clip && W() - KEYS_W > 0) {
        fitOnShow = false;
        fitClip();
      }
    }
    if (dirty) {
      const t0 = performance.now();
      draw();
      drawMs.push(performance.now() - t0);
      if (drawMs.length > 600) drawMs.shift();
      dirty = false;
    }
  }
  requestAnimationFrame(frame);
}
onPanelShown("piano", (on) => {
  const was = shownNow;
  shownNow = on;
  if (on && !was) requestAnimationFrame(frame);
});

/** For checks from the page console: the open clip, its notes on screen and the selection. */
(window as unknown as { pianoRoll: unknown }).pianoRoll = {
  state: () => ({ clip: clip && { at: clip.at, bars: clip.bars, len: clip.len, notes: shown() }, sel: [...sel], tool, audMs }),
  view: () => ({ ...view }),
  at: (t: number) => atText(t, clip?.meter),
};
