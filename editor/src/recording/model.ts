// The recording panel's logic (docs/editor.md, "Recording"): channel choices, bar ranges, the
// per-track input picks and the arguments for rec_start. No DOM and no Tauri, so the tests run in
// node (tests/recording.test.ts).

import { freeName } from "../sample_editor_model.ts";
import { recordsMidi, type MidiTrack } from "./midi_model.ts";

export type Pick = { device: string | null; channels: string };
export type Panel = {
  track: string;
  fromBar: number;
  countIn: number;
  loop: boolean;
  loopBars: string;
  punch: boolean;
  punchBars: string;
};

/// One channel each ("1", "2", ...) then the stereo pairs ("1-2", "3-4", ...), 1-based.
export function channelOptions(channels: number): string[] {
  const n = Math.max(1, Math.min(64, Math.floor(channels) || 1));
  const out: string[] = [];
  for (let c = 1; c <= n; c++) out.push(String(c));
  for (let c = 1; c + 1 <= n; c += 2) out.push(`${c}-${c + 1}`);
  return out;
}

/// "3-4" or "5" as first and last bar (both included); null when it isn't a range from bar 1.
export function parseBars(text: string): [number, number] | null {
  const m = text.trim().match(/^(\d+)(?:\s*-\s*(\d+))?$/);
  if (!m) return null;
  const a = Number(m[1]), b = m[2] != null ? Number(m[2]) : a;
  return a >= 1 && b >= a ? [a, b] : null;
}

/// The arguments for `invoke('rec_start')`, or an error to show.
export function startArgs(p: Panel): { ok: true; args: Record<string, unknown> } | { ok: false; error: string } {
  if (!p.track) return { ok: false, error: "Pick a track to record on." };
  const loopBars = p.loop ? parseBars(p.loopBars) : null;
  if (p.loop && !loopBars) return { ok: false, error: "Loop bars are like 5-8." };
  const punch = p.punch ? parseBars(p.punchBars) : null;
  if (p.punch && !punch) return { ok: false, error: "Punch bars are like 5-8." };
  // a loop starts the take at its first bar; a punch starts the music a bar before it
  let fromBar = Math.max(1, Math.floor(p.fromBar) || 1);
  if (loopBars) fromBar = loopBars[0];
  else if (punch) fromBar = Math.min(fromBar, Math.max(1, punch[0] - 1));
  return { ok: true, args: { track: p.track, fromBar, punch, loopBars, countIn: Math.max(0, Math.min(4, Math.floor(p.countIn) || 0)) } };
}

/// The bar the playhead is in (1-based), at `bpm` in 4/4.
export function barAt(frame: number, sr: number, bpm: number): number {
  return Math.floor(((frame / sr) * bpm) / 60 / 4 + 1e-9) + 1;
}

/// A level from 0 to 1 for the meter: -60 dBFS to 0 dBFS.
export function meterLevel(peak: number): number {
  if (!(peak > 0)) return 0;
  const db = 20 * Math.log10(peak);
  return Math.max(0, Math.min(1, (db + 60) / 60));
}

/// The track a new take goes on. `create`: the song doesn't have it yet; the app adds it with the
/// take, so one undo removes both.
export type Target = { track: string; create: boolean };

/// A plain track with no instrument: a recording of sound goes here.
export const isAudio = (t: MidiTrack) => (t.kind === "track" || !t.kind) && !t.instrument;

/// Where Record goes. The track the user picked, while it can take a recording. Else an audio
/// track named vocals, else the first audio track with no clips, else a new track named vocals
/// (`vocals_2` and so on if something else has that name).
export function recordTarget(tracks: MidiTrack[], clips: { track: string }[], picked: string, midiInput: string | null): Target {
  const p = tracks.find((t) => t.name === picked);
  if ((p && isAudio(p)) || recordsMidi(tracks, picked, midiInput)) return { track: picked, create: false };
  const named = tracks.find((t) => isAudio(t) && t.name.toLowerCase() === "vocals");
  if (named) return { track: named.name, create: false };
  const empty = tracks.find((t) => isAudio(t) && !clips.some((c) => c.track === t.name));
  if (empty) return { track: empty.name, create: false };
  return { track: freeName(tracks.map((t) => t.name), "vocals"), create: true };
}

/// What Esc does: closes the panel when it is open, whatever has focus (a take goes on); with the
/// panel closed, cancels a running take; `blocked` when a dialog on top has the keys.
export function escapeAction(s: { panelOpen: boolean; recording: boolean; blocked: boolean }): "close" | "cancel" | null {
  if (s.blocked) return null;
  if (s.panelOpen) return "close";
  return s.recording ? "cancel" : null;
}

/// Remembered input picks per track, as stored (JSON) for one song.
export function readPicks(text: string | null): Record<string, Pick> {
  try {
    const v = JSON.parse(text ?? "{}");
    return v && typeof v === "object" ? v : {};
  } catch {
    return {};
  }
}
