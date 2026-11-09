// The MIDI part of the recording panel (docs/recording.md, "In the app"): the MIDI input, the
// keyboard playing the picked track, MIDI learn and MIDI file import. Record (record.ts) records
// MIDI instead of sound when the track plays an instrument and a MIDI input is open.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { showError } from "../shell";
import { fxControls, learnControls, mappingText, recordsMidi, splitLearn, type EffectParams, type LaneParam, type Mapping, type MidiTrack } from "./midi_model";
import { barAt } from "./model";

type Status = { input: string | null; thru: string | null; recording: boolean; track: string; takes: number; received: number; learning: unknown; mappings: Mapping[] };
export type MidiState = { status: Status; saved: string | null; message: string };

const el = (id: string) => document.getElementById(id)!;
const trackSel = el("rectrack") as HTMLSelectElement;
const midiSel = el("recmidi") as HTMLSelectElement;
const thruChk = el("recthru") as HTMLInputElement;
const learnSel = el("reclearn") as HTMLSelectElement;
const learnBtn = el("reclearnbtn") as HTMLButtonElement;
const mapsEl = el("recmaps");
const importBtn = el("recmidiimport") as HTMLButtonElement;

let tracks: MidiTrack[] = [];
let state: MidiState | null = null;
let say: (text: string) => void = () => {};
let said = "";

export function onMessage(f: (text: string) => void) {
  say = f;
}

export function midiState(): MidiState | null {
  return state;
}

/// Record on this track records MIDI.
export function usesMidi(track: string): boolean {
  return recordsMidi(tracks, track, state?.status.input ?? null);
}

async function loadTracks() {
  const s = (await invoke("song")) as { song: { tracks?: (MidiTrack & { fx?: string[] })[]; plugins?: Record<string, { id?: string; format?: string }> } | null };
  tracks = s.song?.tracks ?? [];
  const t = tracks.find((x) => x.name === trackSel.value);
  const p = t?.instrument ? s.song?.plugins?.[t.instrument] : undefined;
  let params: { name: string }[] = [];
  const builtin = p?.format === "builtin";
  if (builtin) {
    const info = (await invoke("builtin_instrument", { kind: (p.id ?? "").replace(/^builtin:/, ""), preset: "" })) as { params: { name: string }[] };
    params = info.params;
  }
  // the track's effects and plugins: their values can be learned too
  let fx: ReturnType<typeof fxControls> = [];
  if (t) {
    try {
      const effects = (await invoke("effect_params")) as EffectParams;
      const lanes = ((await invoke("lane_params", { track: t.name })) as { params: LaneParam[] }).params;
      fx = fxControls(t.fx ?? [], effects, lanes, builtin);
    } catch {
      fx = [];
    }
  }
  const cur = learnSel.value;
  learnSel.replaceChildren(...learnControls(params, fx).map((c) => new Option(c.label, c.value)));
  if ([...learnSel.options].some((o) => o.value === cur)) learnSel.value = cur;
}

async function loadPorts() {
  let ports: { name: string }[] = [];
  try {
    ports = (await invoke("midi_ports")) as { name: string }[];
  } catch (e) {
    say(String(e));
  }
  const cur = state?.status.input ?? "";
  midiSel.replaceChildren(new Option("None", ""), ...ports.map((p) => new Option(p.name, p.name)));
  midiSel.value = ports.some((p) => p.name === cur) ? cur : "";
}

export async function refreshMidi() {
  try {
    state = (await invoke("midi_state")) as MidiState;
  } catch {
    return;
  }
  const st = state.status;
  thruChk.checked = !!st.thru && st.thru === trackSel.value;
  thruChk.disabled = !st.input || !usesMidi(trackSel.value);
  learnBtn.textContent = st.learning ? "Cancel" : "Learn";
  learnBtn.disabled = !st.input;
  midiSel.disabled = st.recording;
  mapsEl.replaceChildren(
    ...st.mappings.map((m, i) => {
      const row = document.createElement("div");
      const text = document.createElement("span");
      text.textContent = mappingText(m);
      const rm = document.createElement("button");
      rm.textContent = "Remove";
      rm.addEventListener("click", () => void invoke("midi_forget", { index: i }).then(refreshMidi));
      row.append(text, rm);
      return row;
    }),
  );
  // once per message: a message the user has closed doesn't come back
  if (state.message !== said) {
    said = state.message;
    if (said) say(said);
  }
}

/// The keyboard plays the picked track when it can.
async function arm() {
  const on = thruChk.checked && usesMidi(trackSel.value);
  await invoke("midi_arm", { track: on ? trackSel.value : null }).catch((e) => say(String(e)));
  await refreshMidi();
}

export async function openMidi() {
  await refreshMidi();
  await Promise.all([loadPorts(), loadTracks()]);
  await refreshMidi();
}

export async function trackChangedMidi() {
  await loadTracks();
  if (state?.status.thru) {
    thruChk.checked = true;
    await arm();
  } else await refreshMidi();
}

midiSel.addEventListener("change", async () => {
  try {
    await invoke("midi_input", { name: midiSel.value || null });
    say("");
  } catch (e) {
    say(String(e));
  }
  await refreshMidi();
  if (state?.status.input && usesMidi(trackSel.value)) {
    thruChk.checked = true;
    await arm();
  }
});
thruChk.addEventListener("change", () => void arm());
learnBtn.addEventListener("click", async () => {
  if (state?.status.learning) await invoke("midi_learn_cancel");
  else await invoke("midi_learn", { track: trackSel.value, ...splitLearn(learnSel.value) }).catch((e) => say(String(e)));
  await refreshMidi();
});

/// Right-click on a knob: the next controller moved binds to it (the same learn as the panel's
/// button, with the same soft takeover). `fx` is an effect's or plugin's place for their values.
export async function learnControl(track: string, control: string, fx: string | null = null) {
  try {
    await invoke("midi_learn", { track, control, fx });
  } catch (e) {
    showError(String(e));
  }
  await refreshMidi();
}
importBtn.addEventListener("click", async () => {
  const pos = ((await invoke("state")) as { pos?: number }).pos ?? 0;
  const song = (await invoke("song")) as { song: { song?: { bpm?: number } } | null };
  const atBar = barAt(pos, 48000, song.song?.song?.bpm || 120);
  try {
    await invoke("midi_import", { track: trackSel.value, atBar });
    say("");
  } catch (e) {
    say(String(e));
  }
});
void listen("midi-changed", () => void refreshMidi());
