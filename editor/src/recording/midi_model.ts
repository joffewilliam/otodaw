// The MIDI part of the recording panel with no page in it (so node can test it): which tracks a
// keyboard records on, the controls MIDI learn offers, and how a mapping reads. The panel is
// midi.ts; the commands are in src-tauri/src/midi.rs.

export type MidiTrack = { name: string; kind?: string; instrument?: string; fx?: string[] };
export type Mapping = { port: string; channel: number; controller: number; track: string; control: string; fx?: string };

/// A track records MIDI when it plays an instrument and a MIDI input is open.
export function recordsMidi(tracks: MidiTrack[], track: string, midiInput: string | null): boolean {
  if (!midiInput) return false;
  const t = tracks.find((x) => x.name === track);
  return !!t && (t.kind === "track" || !t.kind) && !!t.instrument;
}

/// One effect or plugin value MIDI learn can bind: `fx` is the effect's place in the chain or
/// "instrument", `control` the value's name (an effect) or id (a plugin).
export type FxControl = { fx: string; control: string; label: string };

/// An effect's values (`effect_params`) and a plugin's (`lane_params`), as the app returns them.
export type EffectParams = { name: string; params: { name: string }[] }[];
export type LaneParam = { fx: number | string; plugin: string; id: number; name: string };

/// The values of a track's effect chain and instrument plugin that MIDI learn can bind. `chain`
/// is the track's effect specs ("filter lp 2kHz", "plugin key"); built-in instrument values are
/// offered by `learnControls`, so `lanes` of a built-in instrument are left out via `builtin`.
export function fxControls(chain: string[], effects: EffectParams, lanes: LaneParam[], builtin: boolean): FxControl[] {
  const out: FxControl[] = [];
  chain.forEach((spec, i) => {
    const words = spec.trim().split(/\s+/);
    if (words[0] === "plugin") {
      for (const q of lanes.filter((l) => String(l.fx) === String(i + 1))) out.push({ fx: String(i + 1), control: String(q.id), label: `${i + 1} ${q.plugin}: ${q.name}` });
      return;
    }
    const kind = effects.find((e) => e.name === words[0]);
    for (const q of kind?.params ?? []) out.push({ fx: String(i + 1), control: q.name, label: `${i + 1} ${words[0]}: ${q.name}` });
  });
  if (!builtin) for (const q of lanes.filter((l) => l.fx === "instrument")) out.push({ fx: "instrument", control: String(q.id), label: `${q.plugin}: ${q.name}` });
  return out;
}

/// What MIDI learn can bind on a track: its volume and pan, the built-in instrument's values,
/// then its effects' and plugins' values. The option value is `volume`, `pan`, the instrument
/// value's name, or `fx:<place>:<control>` (`splitLearn` reads it back).
export function learnControls(builtinParams: { name: string }[], fx: FxControl[] = []): { value: string; label: string }[] {
  return [
    { value: "volume", label: "Volume" },
    { value: "pan", label: "Pan" },
    ...builtinParams.map((p) => ({ value: p.name, label: p.name })),
    ...fx.map((f) => ({ value: `fx:${f.fx}:${f.control}`, label: f.label })),
  ];
}

/// The `midi_learn` arguments of a learn option.
export function splitLearn(value: string): { control: string; fx: string | null } {
  const m = /^fx:([^:]+):(.*)$/s.exec(value);
  return m ? { control: m[2], fx: m[1] } : { control: value, fx: null };
}

/// "CC 7 ch 1: keys Volume". Channel 0 is any channel.
export function mappingText(m: Mapping): string {
  const ch = m.channel ? ` ch ${m.channel}` : "";
  const what = m.control === "volume" && !m.fx ? "Volume" : m.control === "pan" && !m.fx ? "Pan" : m.fx ? `${m.fx === "instrument" ? "instrument" : `effect ${m.fx}`} ${m.control}` : m.control;
  return `CC ${m.controller}${ch}: ${m.track} ${what}`;
}
