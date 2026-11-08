// The MIDI part of the recording panel with no page in it (so node can test it): which tracks a
// keyboard records on, the controls MIDI learn offers, and how a mapping reads. The panel is
// midi.ts; the commands are in src-tauri/src/midi.rs.

export type MidiTrack = { name: string; kind?: string; instrument?: string };
export type Mapping = { port: string; channel: number; controller: number; track: string; control: string };

/// A track records MIDI when it plays an instrument and a MIDI input is open.
export function recordsMidi(tracks: MidiTrack[], track: string, midiInput: string | null): boolean {
  if (!midiInput) return false;
  const t = tracks.find((x) => x.name === track);
  return !!t && (t.kind === "track" || !t.kind) && !!t.instrument;
}

/// What MIDI learn can bind on a track: its volume, then the built-in instrument's values.
export function learnControls(builtinParams: { name: string }[]): { value: string; label: string }[] {
  return [{ value: "volume", label: "Volume" }, ...builtinParams.map((p) => ({ value: p.name, label: p.name }))];
}

/// "CC 7 ch 1: keys Volume". Channel 0 is any channel.
export function mappingText(m: Mapping): string {
  const ch = m.channel ? ` ch ${m.channel}` : "";
  const what = m.control === "volume" ? "Volume" : m.control;
  return `CC ${m.controller}${ch}: ${m.track} ${what}`;
}
