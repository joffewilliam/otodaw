// The Record button and the recording panel (docs/editor.md, "Recording"). The panel picks the
// track, its input and channels, monitoring, the metronome, count-in, loop and punch bars and a
// latency offset. Record (R) starts a take, Record again or Space stops it, Esc cancels it. The
// app adds a finished take to the song through the hand-edit command path (src-tauri/src/record.rs).

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { editor, showError } from "../shell";
import { midiState, onMessage, openMidi, refreshMidi, trackChangedMidi, usesMidi } from "./midi";
import { barAt, channelOptions, meterLevel, readPicks, startArgs, type Panel, type Pick } from "./model";
import { commandFor } from "../shortcuts";

type Device = { name: string; default: boolean; channels: number; rate: number };
type Status = {
  input: string | null; input_rate: number; recording: boolean; track: string; takes: number;
  latency_frames: number; input_latency: number; output_latency: number; round_trip: number | null; manual: number; peak: number; lost: boolean;
};
type RecState = { status: Status; device: string | null; channels: string; monitor: boolean; metronome: boolean; message: string };
type Track = { name: string; kind: string };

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

let devices: Device[] = [];
let state: RecState | null = null;
let picks: Record<string, Pick> = {};
let songName = "";
let bpm = 120;

const picksKey = () => `rec.inputs.${songName}`;
const savePicks = () => localStorage.setItem(picksKey(), JSON.stringify(picks));

function setMessage(text: string) {
  msgEl.textContent = text;
  msgEl.hidden = !text;
}

async function loadSong() {
  const s = (await invoke("song")) as { song: { song?: { name: string; bpm?: number }; tracks?: Track[] } | null };
  const name = s.song?.song?.name ?? "";
  bpm = s.song?.song?.bpm || 120;
  if (name !== songName) {
    songName = name;
    picks = readPicks(localStorage.getItem(picksKey()));
  }
  const plain = (s.song?.tracks ?? []).filter((t) => t.kind === "track" || !t.kind).map((t) => t.name);
  const cur = trackSel.value || localStorage.getItem(`rec.track.${songName}`) || "";
  trackSel.replaceChildren(...plain.map((n) => new Option(n, n)));
  if (plain.includes(cur)) trackSel.value = cur;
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

/// Open the input the track uses (its last pick, or the default input on channel 1).
async function useInput(device: string, channels: string) {
  try {
    await invoke("rec_input", { device: device || null, channels });
    setMessage("");
  } catch (e) {
    setMessage(String(e));
  }
  await refresh();
}

async function trackChanged() {
  const t = trackSel.value;
  localStorage.setItem(`rec.track.${songName}`, t);
  await trackChangedMidi();
  if (usesMidi(t)) return;
  const p = picks[t] ?? { device: null, channels: "1" };
  inputSel.value = p.device ?? "";
  fillChannels(inputSel.value, p.channels);
  await useInput(inputSel.value, chanSel.value);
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
  for (const c of [trackSel, inputSel, chanSel, countSel, loopChk, loopIn, punchChk, punchIn]) c.disabled = st.recording;
  monChk.checked = state.monitor;
  metChk.checked = state.metronome;
  if (st.input) {
    const ms = (f: number) => ((f / SR) * 1000).toFixed(1);
    latEl.textContent = `${st.input} · ${st.input_rate} Hz · latency ${ms(st.latency_frames)} ms`;
  } else {
    latEl.textContent = "No input";
  }
  meterEl.style.width = `${Math.round(meterLevel(st.peak) * 100)}%`;
  if (state.message) setMessage(state.message);
}

async function record() {
  if (!editor.songName()) return;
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
  if (!trackSel.options.length) await loadSong();
  const midi = usesMidi(trackSel.value);
  if (!midi && !state?.status.input) {
    if (!devices.length) await loadDevices();
    await trackChanged();
  }
  const pos = ((await invoke("state")) as { pos?: number }).pos ?? 0;
  (window as unknown as { __recPos?: number }).__recPos = pos;
  const a = startArgs(panel());
  if (!a.ok) {
    box.hidden = false;
    setMessage(a.error);
    return;
  }
  try {
    await invoke(midi ? "midi_start" : "rec_start", a.args);
    setMessage("");
  } catch (e) {
    box.hidden = false;
    setMessage(String(e));
  }
  await refresh();
}

async function cancel() {
  await invoke(midiState()?.status.recording ? "midi_cancel" : "rec_cancel").catch((e) => showError(String(e)));
  await refresh();
}

async function openPanel() {
  box.hidden = !box.hidden;
  if (box.hidden) return;
  await Promise.all([loadSong(), loadDevices()]);
  await openMidi();
  await refresh();
  if (state?.device !== undefined) inputSel.value = state.device ?? "";
  fillChannels(inputSel.value, state?.channels ?? "1");
  if (!state?.status.input && trackSel.value && !usesMidi(trackSel.value)) await trackChanged();
}

recBtn.addEventListener("click", () => void record());
openBtn.addEventListener("click", () => void openPanel());
cancelBtn.addEventListener("click", () => void cancel());
trackSel.addEventListener("change", () => void trackChanged());
inputSel.addEventListener("change", () => void inputChanged());
chanSel.addEventListener("change", () => void inputChanged());
monChk.addEventListener("change", () => void invoke("rec_set", { monitor: monChk.checked }).catch((e) => setMessage(String(e))));
metChk.addEventListener("change", () => void invoke("rec_set", { metronome: metChk.checked }).catch((e) => setMessage(String(e))));
offsetIn.addEventListener("change", () => {
  const v = Number(offsetIn.value || 0);
  void invoke("rec_set", { offsetMs: v }).then(() => setMessage(""), (e) => setMessage(String(e)));
});
document.addEventListener("keydown", (e) => {
  if (commandFor(e, "recording") === "recording.cancel" && (state?.status.recording || midiState()?.status.recording)) {
    e.preventDefault();
    void cancel();
  }
});
void listen("rec-changed", () => void refresh());
setInterval(() => {
  if (!box.hidden || state?.status.recording || midiState()?.status.recording) void refresh();
}, 100);

onMessage(setMessage);
editor.record = () => void record();
