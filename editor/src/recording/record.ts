// The Record button and the recording panel (docs/editor.md, "Recording"). The panel picks the
// track, its input and channels, monitoring, the metronome, count-in, loop and punch bars and a
// latency offset. Record (R) starts a take, Record again or Space stops it and keeps it, Esc closes
// the panel or, with the panel closed, cancels the take. A song with no track ready gets one: the
// app adds a finished take to the song, and the track if it is new, through the hand-edit command
// path as one undo step (src-tauri/src/record.rs).

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { editor, showError, showNote } from "../shell";
import { midiState, onMessage, openMidi, refreshMidi, trackChangedMidi, usesMidi } from "./midi";
import { barAt, channelOptions, escapeAction, isAudio, meterLevel, readPicks, recordTarget, startArgs, type Panel, type Pick } from "./model";
import { commandFor } from "../shortcuts";
import { recordsMidi } from "./midi_model";

type Device = { name: string; default: boolean; channels: number; rate: number };
type Status = {
  input: string | null; input_rate: number; recording: boolean; track: string; takes: number;
  latency_frames: number; input_latency: number; output_latency: number; round_trip: number | null; manual: number; peak: number; lost: boolean;
};
type RecState = { status: Status; device: string | null; channels: string; monitor: boolean; metronome: boolean; message: string };
type Track = { name: string; kind?: string; instrument?: string };

const el = (id: string) => document.getElementById(id)!;
const SR = 48000;

const recBtn = el("rec") as HTMLButtonElement;
const openBtn = el("recopen") as HTMLButtonElement;
const box = el("recpanel");
const trackSel = el("rectrack") as HTMLSelectElement;
const inputSel = el("recinput") as HTMLSelectElement;
const chanSel = el("recchan") as HTMLSelectElement;
const monChk = el("recmon") as HTMLInputElement;
const metChk = el("recmet") as HTMLInputElement;
const countSel = el("reccount") as HTMLSelectElement;
const loopChk = el("recloop") as HTMLInputElement;
const loopIn = el("recloopbars") as HTMLInputElement;
const punchChk = el("recpunch") as HTMLInputElement;
const punchIn = el("recpunchbars") as HTMLInputElement;
const offsetIn = el("recoffset") as HTMLInputElement;
const latEl = el("reclat");
const meterEl = el("recmeter");
const msgEl = el("recmsg");
const cancelBtn = el("reccancel") as HTMLButtonElement;
const closeBtn = el("recclose") as HTMLButtonElement;

let devices: Device[] = [];
let state: RecState | null = null;
let picks: Record<string, Pick> = {};
let songName = "";
let bpm = 120;
let lastMessage = "";
let starting = false;

const picksKey = () => `rec.inputs.${songName}`;
const savePicks = () => localStorage.setItem(picksKey(), JSON.stringify(picks));

/// What the panel says. A closed panel says nothing, also when a failure arrives after it closed.
function setMessage(text: string) {
  const shown = box.hidden ? "" : text;
  msgEl.textContent = shown;
  msgEl.hidden = !shown;
}

/// A message from the recording thread, once. With the panel closed it goes to the status line.
function tell(text: string) {
  if (text === lastMessage) return;
  lastMessage = text;
  if (!text) return;
  if (!box.hidden) setMessage(text);
  else if (text.startsWith("Recorded on ")) showNote(text);
  else showError(text);
}

/// Fill the Track list and select the track Record will use.
async function loadSong() {
  const s = (await invoke("song")) as { song: { song?: { name: string; bpm?: number }; tracks?: Track[]; clips?: { track: string }[] } | null };
  const name = s.song?.song?.name ?? "";
  bpm = s.song?.song?.bpm || 120;
  if (name !== songName) {
    songName = name;
    picks = readPicks(localStorage.getItem(picksKey()));
  }
  const tracks = s.song?.tracks ?? [];
  const midiInput = midiState()?.status.input ?? null;
  const plain = tracks.filter((t) => isAudio(t) || recordsMidi(tracks, t.name, midiInput)).map((t) => t.name);
  const picked = localStorage.getItem(`rec.track.${songName}`) ?? "";
  const target = recordTarget(tracks, s.song?.clips ?? [], picked, midiInput);
  const names = target.create ? [target.track, ...plain] : plain;
  trackSel.replaceChildren(...names.map((n) => new Option(n, n)));
  trackSel.value = target.track;
}

async function loadDevices() {
  try {
    devices = (await invoke("rec_inputs")) as Device[];
  } catch (e) {
    devices = [];
    setMessage(String(e));
  }
  inputSel.replaceChildren(new Option("Default input", ""), ...devices.map((d) => new Option(d.name, d.name)));
}

function fillChannels(device: string, want: string) {
  const d = devices.find((x) => x.name === device) ?? devices.find((x) => x.default);
  const opts = channelOptions(d?.channels ?? 2);
  chanSel.replaceChildren(...opts.map((c) => new Option(c, c)));
  chanSel.value = opts.includes(want) ? want : opts[0];
}

/// Open the input the track uses (its last pick, or the default input on channel 1). Null, or
/// what went wrong.
async function useInput(device: string, channels: string): Promise<string | null> {
  let problem: string | null = null;
  try {
    await invoke("rec_input", { device: device || null, channels });
    setMessage("");
  } catch (e) {
    problem = String(e);
    setMessage(problem);
  }
  await refresh();
  return problem;
}

/// Show the picks of the track in the Track list and open its input.
async function useTrack(): Promise<string | null> {
  const t = trackSel.value;
  await trackChangedMidi();
  if (usesMidi(t)) return null;
  const p = picks[t] ?? { device: state?.device ?? null, channels: state?.channels || "1" };
  inputSel.value = p.device ?? "";
  fillChannels(inputSel.value, p.channels);
  return useInput(inputSel.value, chanSel.value);
}

/// The user picked a track in the panel.
async function trackChanged() {
  localStorage.setItem(`rec.track.${songName}`, trackSel.value);
  await useTrack();
}

async function inputChanged() {
  fillChannels(inputSel.value, chanSel.value);
  picks[trackSel.value] = { device: inputSel.value || null, channels: chanSel.value };
  savePicks();
  await useInput(inputSel.value, chanSel.value);
}

function panel(): Panel {
  const s = (window as unknown as { __recPos?: number }).__recPos;
  return {
    track: trackSel.value,
    fromBar: barAt(s ?? 0, SR, bpm),
    countIn: Number(countSel.value),
    loop: loopChk.checked,
    loopBars: loopIn.value,
    punch: punchChk.checked,
    punchBars: punchIn.value,
  };
}

async function refresh() {
  try {
    state = (await invoke("rec_state")) as RecState;
  } catch {
    return;
  }
  const st = state.status;
  await refreshMidi();
  const midi = midiState()?.status.recording ?? false;
  recBtn.classList.toggle("on", st.recording || midi);
  cancelBtn.disabled = !st.recording && !midi;
  for (const c of [trackSel, inputSel, chanSel, countSel, loopChk, loopIn, punchChk, punchIn]) c.disabled = st.recording || midi;
  monChk.checked = state.monitor;
  metChk.checked = state.metronome;
  if (st.input) {
    const ms = (f: number) => ((f / SR) * 1000).toFixed(1);
    latEl.textContent = `${st.input} · ${st.input_rate} Hz · latency ${ms(st.latency_frames)} ms`;
  } else {
    latEl.textContent = "No input";
  }
  meterEl.style.width = `${Math.round(meterLevel(st.peak) * 100)}%`;
  tell(state.message);
}

/// Something stopped a take from starting: say so in the panel, which has the input picks.
async function problem(text: string) {
  if (box.hidden) {
    box.hidden = false;
    await fillPanel().catch(() => undefined);
  }
  setMessage(text);
}

async function record() {
  if (!editor.songName() || starting) return;
  starting = true;
  try {
    await startOrStop();
  } catch (e) {
    await problem(String(e));
  } finally {
    starting = false;
  }
}

async function startOrStop() {
  await refresh();
  if (midiState()?.status.recording) {
    await invoke("midi_stop").catch((e) => showError(String(e)));
    await refresh();
    return;
  }
  if (state?.status.recording) {
    await invoke("rec_stop").catch((e) => showError(String(e)));
    await refresh();
    return;
  }
  await loadSong();
  const track = trackSel.value;
  localStorage.setItem(`rec.track.${songName}`, track);
  await trackChangedMidi();
  const midi = usesMidi(track);
  if (!midi) {
    picks[track] ??= { device: state?.device ?? null, channels: state?.channels || "1" };
    savePicks();
    const open = state?.status.input && !state.status.lost && (state.device ?? null) === picks[track].device && state.channels === picks[track].channels;
    if (!open) {
      if (!devices.length) await loadDevices();
      const failed = await useTrack();
      if (failed) return void (await problem(failed));
    }
  }
  const pos = ((await invoke("state")) as { pos?: number }).pos ?? 0;
  (window as unknown as { __recPos?: number }).__recPos = pos;
  const a = startArgs(panel());
  if (!a.ok) return void (await problem(a.error));
  try {
    await invoke(midi ? "midi_start" : "rec_start", a.args);
    setMessage("");
  } catch (e) {
    await problem(String(e));
  }
  await refresh();
}

async function cancel() {
  await invoke(midiState()?.status.recording ? "midi_cancel" : "rec_cancel").catch((e) => showError(String(e)));
  await refresh();
}

/// Load the panel's lists. It opens the input the track uses when none is open.
async function fillPanel() {
  await refreshMidi();
  await Promise.all([loadSong(), loadDevices()]);
  await openMidi();
  await refresh();
  if (state?.device !== undefined) inputSel.value = state.device ?? "";
  fillChannels(inputSel.value, state?.channels ?? "1");
  if (!state?.status.input && !state?.status.recording) await useTrack();
}

/// Close the panel and what it says. A take that is going goes on; the Record button shows it.
function closePanel() {
  box.hidden = true;
  setMessage("");
}

async function togglePanel() {
  if (!box.hidden) return closePanel();
  box.hidden = false;
  await fillPanel();
}

recBtn.addEventListener("click", () => void record());
openBtn.addEventListener("click", () => void togglePanel());
closeBtn.addEventListener("click", closePanel);
cancelBtn.addEventListener("click", () => void cancel());
// a list that keeps the focus would keep R, Space and Esc from the app
for (const s of box.querySelectorAll("select")) s.addEventListener("change", () => s.blur());
trackSel.addEventListener("change", () => void trackChanged());
inputSel.addEventListener("change", () => void inputChanged());
chanSel.addEventListener("change", () => void inputChanged());
monChk.addEventListener("change", () => void invoke("rec_set", { monitor: monChk.checked }).catch((e) => setMessage(String(e))));
metChk.addEventListener("change", () => void invoke("rec_set", { metronome: metChk.checked }).catch((e) => setMessage(String(e))));
offsetIn.addEventListener("change", () => {
  const v = Number(offsetIn.value || 0);
  void invoke("rec_set", { offsetMs: v }).then(() => setMessage(""), (e) => setMessage(String(e)));
});
const shown = (id: string) => !el(id).hidden;
window.addEventListener("keydown", (e) => {
  if (e.defaultPrevented) return;
  const blocked = shown("settings") || shown("wizard") || shown("dialog");
  const recording = !!(state?.status.recording || midiState()?.status.recording);
  // Esc always closes the panel, so it does not ask the shortcut table, which ignores a focused list
  if (e.key === "Escape" && escapeAction({ panelOpen: !box.hidden, recording, blocked }) === "close") {
    e.preventDefault();
    closePanel();
  } else if (!blocked && commandFor(e, "recording") === "recording.cancel" && recording) {
    e.preventDefault();
    void cancel();
  }
});
void listen("rec-changed", () => void refresh());
setInterval(() => {
  if (!box.hidden || state?.status.recording || midiState()?.status.recording) void refresh();
}, 100);

onMessage((text) => (text && box.hidden ? showError(text) : setMessage(text)));
editor.record = () => void record();
