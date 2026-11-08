// The Export audio dialog's choices, its states and its text (docs/app_shell.md, File > Export
// audio...). No DOM and no Tauri here, so the tests run it as it is (tests/export.test.ts).

export type FormatId = "wav24" | "wav32f" | "mp3" | "flac" | "ogg" | "midi";
export type StemsId = "none" | "outputs" | "tracks";

export const FORMATS: { id: FormatId; label: string }[] = [
  { id: "wav24", label: "WAV 24-bit" },
  { id: "wav32f", label: "WAV 32-bit float" },
  { id: "mp3", label: "MP3 320 kbps" },
  { id: "flac", label: "FLAC 24-bit" },
  { id: "ogg", label: "Ogg Vorbis" },
  { id: "midi", label: "MIDI file" },
];

export const STEMS: { id: StemsId; label: string }[] = [
  { id: "none", label: "None" },
  { id: "outputs", label: "Per output" },
  { id: "tracks", label: "Per track" },
];

/// What the timeline knows: the song's length, its sections, and the part loop (in bars, 1 is
/// the start of bar 1; the end is where the loop stops) or null while the loop is the whole song.
export type ExportInfo = {
  bars: number;
  sections: { name: string; first: number; last: number }[];
  loop: [number, number] | null;
};

export type RangeChoice = { id: string; label: string; first: number; last: number };

/// The whole bars a loop covers: from the bar it starts in to the last bar it reaches into.
export function loopBars(loop: [number, number], bars: number): { first: number; last: number } | null {
  const eps = 1e-6;
  const first = Math.max(1, Math.floor(loop[0] + eps));
  const last = Math.min(bars, Math.ceil(loop[1] - eps) - 1);
  return last >= first ? { first, last } : null;
}

/// Whole song, the loop when part of the song loops, then each section.
export function rangeChoices(info: ExportInfo): RangeChoice[] {
  const out: RangeChoice[] = [{ id: "song", label: "Whole song", first: 1, last: info.bars }];
  const l = info.loop ? loopBars(info.loop, info.bars) : null;
  if (l) out.push({ id: "loop", label: "Loop", ...l });
  info.sections.forEach((s, i) => out.push({ id: `section:${i}`, label: s.name, first: s.first, last: s.last }));
  return out;
}

export type Choices = { format: FormatId; range: string; stems: StemsId; folder: string };

export type Progress = { stage: string; done: number };

/// What a finished export returns (src-tauri/src/export.rs).
export type Result = {
  cancelled: boolean;
  folder?: string;
  files?: string[];
  seconds?: number;
  problems?: number;
  measureError?: string | null;
  notes?: string[];
};

export type State = {
  phase: "form" | "running" | "done";
  choices: Choices;
  ranges: RangeChoice[];
  progress: Progress;
  cancelling: boolean;
  /// An error to show in the dialog, or "".
  error: string;
  result: Result | null;
};

export function initial(info: ExportInfo, folder: string, kept: Partial<Choices> = {}): State {
  const ranges = rangeChoices(info);
  const range = kept.range && ranges.some((r) => r.id === kept.range) ? kept.range : "song";
  return {
    phase: "form",
    choices: { format: kept.format ?? "wav24", range, stems: kept.stems ?? "none", folder },
    ranges,
    progress: { stage: "Rendering", done: 0 },
    cancelling: false,
    error: "",
    result: null,
  };
}

/// The bars of the chosen range.
export function chosenRange(s: State): RangeChoice {
  return s.ranges.find((r) => r.id === s.choices.range) ?? s.ranges[0];
}

/// The stems the export asks for: none for a MIDI file.
export const stemsFor = (c: Choices): StemsId => (c.format === "midi" ? "none" : c.stems);

/// Why the choices can't be exported, or "".
export function problem(s: State): string {
  if (!s.choices.folder.trim()) return "Choose a folder.";
  return "";
}

export const percent = (p: Progress) => Math.max(0, Math.min(100, Math.round(p.done * 100)));

/// The stage and the percent, for the line over the bar.
export function progressText(s: State): string {
  if (s.cancelling) return "Cancelling";
  return s.progress.stage === "Waiting" ? "Waiting" : `${s.progress.stage} ${percent(s.progress)}%`;
}

/// The lines the dialog shows after an export that worked.
export function resultLines(r: Result): string[] {
  const n = r.files?.length ?? 0;
  const out = [`Exported ${n} ${n === 1 ? "file" : "files"}.`];
  if (r.problems) out.push(`The report lists ${r.problems} ${r.problems === 1 ? "problem" : "problems"}.`);
  if (r.measureError) out.push(`The report could not be made: ${r.measureError}`);
  out.push(...(r.notes ?? []));
  return out;
}

/// The last folder or file name of a path.
export const leaf = (p: string) => p.replace(/[\\/]+$/, "").split(/[\\/]/).pop() ?? p;

const esc = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
const options = (list: { id: string; label: string }[], on: string) =>
  list.map((o) => `<option value="${esc(o.id)}"${o.id === on ? " selected" : ""}>${esc(o.label)}</option>`).join("");

/// The dialog's body for the state. Short labels, no helper text.
export function view(s: State): string {
  const err = `<div class="err">${esc(s.error)}</div>`;
  if (s.phase === "running") {
    return `<h3>Export audio</h3><div class="xtext">${esc(progressText(s))}</div>`
      + `<div class="xbar"><div class="xfill" style="width:${percent(s.progress)}%"></div></div>${err}`
      + `<div class="btns"><button data-b="cancel"${s.cancelling ? " disabled" : ""}>Cancel</button></div>`;
  }
  if (s.phase === "done" && s.result) {
    return `<h3>Export audio</h3>${resultLines(s.result).map((l) => `<p>${esc(l)}</p>`).join("")}`
      + `<p class="xfolder">${esc(s.result.folder ?? "")}</p>${err}`
      + `<div class="btns"><button data-b="show">Show folder</button><button class="main" data-b="close">Close</button></div>`;
  }
  const c = s.choices;
  // a MIDI file has no stems
  const stems = c.format === "midi" ? "" : `<div class="row"><label for="xstems">Stems</label><select id="xstems">${options(STEMS, c.stems)}</select></div>`;
  return `<h3>Export audio</h3>`
    + `<div class="row"><label for="xformat">Format</label><select id="xformat">${options(FORMATS, c.format)}</select></div>`
    + `<div class="row"><label for="xrange">Range</label><select id="xrange">${options(s.ranges, c.range)}</select></div>`
    + stems
    + `<div class="row"><label for="xfolder">Folder</label><div class="pair"><input class="text" id="xfolder" value="${esc(c.folder)}" spellcheck="false" autocomplete="off"><button data-b="change">Change</button></div></div>`
    + `${err}<div class="btns"><button data-b="close">Cancel</button><button class="main" data-b="start">Export</button></div>`;
}
