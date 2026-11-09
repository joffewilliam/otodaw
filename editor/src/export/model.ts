// The Export audio dialog's choices, its states and its text (docs/app_shell.md, File > Export
// audio...). No DOM and no Tauri here, so the tests run it as it is (tests/export.test.ts).

export type FormatId = "wav16" | "wav24" | "wav32f" | "mp3" | "flac" | "ogg" | "midi";
export type StemsId = "none" | "outputs" | "tracks";

export const FORMATS: { id: FormatId; label: string }[] = [
  { id: "wav16", label: "WAV 16-bit" },
  { id: "wav24", label: "WAV 24-bit" },
  { id: "wav32f", label: "WAV 32-bit float" },
  { id: "mp3", label: "MP3" },
  { id: "flac", label: "FLAC 24-bit" },
  { id: "ogg", label: "Ogg Vorbis" },
  { id: "midi", label: "MIDI file" },
];

export const STEMS: { id: StemsId; label: string }[] = [
  { id: "none", label: "None" },
  { id: "outputs", label: "Per output" },
  { id: "tracks", label: "Per track" },
];

export type DitherId = "off" | "tpdf";

/// The sample rates in Hz. The renderer works at 48 kHz; the others resample the mix.
export const RATES: { id: number; label: string }[] = [
  { id: 44100, label: "44.1 kHz" },
  { id: 48000, label: "48 kHz" },
  { id: 88200, label: "88.2 kHz" },
  { id: 96000, label: "96 kHz" },
];
/// MPEG-1 Layer III holds only these two.
const MP3_RATES = [44100, 48000];
export const DITHERS: { id: DitherId; label: string }[] = [
  { id: "tpdf", label: "TPDF" },
  { id: "off", label: "Off" },
];
export const BITRATES: { id: number; label: string }[] = [128, 192, 256, 320].map((k) => ({ id: k, label: `${k} kbps` }));

export const DEFAULT_RATE = 48000;
export const DEFAULT_KBPS = 320;

/// The rates a format can be written at: none for a MIDI file.
export const ratesFor = (f: FormatId) => (f === "midi" ? [] : f === "mp3" ? RATES.filter((r) => MP3_RATES.includes(r.id)) : RATES);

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

export type Choices = {
  format: FormatId;
  range: string;
  stems: StemsId;
  folder: string;
  rate: number;
  dither: DitherId;
  kbps: number;
};

/// The rate that counts for the format: the chosen one when the format has it, else 48 kHz.
export const rateFor = (c: Choices) => (ratesFor(c.format).some((r) => r.id === c.rate) ? c.rate : DEFAULT_RATE);

/// The options the export command takes, only those that apply to the format.
export function optionsFor(c: Choices): { rate?: number; dither?: DitherId; kbps?: number } {
  const o: { rate?: number; dither?: DitherId; kbps?: number } = {};
  if (c.format !== "midi") o.rate = rateFor(c);
  if (c.format === "wav16") o.dither = c.dither;
  if (c.format === "mp3") o.kbps = c.kbps;
  return o;
}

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
    choices: {
      format: kept.format ?? "wav24",
      range,
      stems: kept.stems ?? "none",
      folder,
      rate: kept.rate ?? DEFAULT_RATE,
      dither: kept.dither ?? "tpdf",
      kbps: kept.kbps ?? DEFAULT_KBPS,
    },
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
  const row = (id: string, label: string, list: { id: string | number; label: string }[], on: string | number) =>
    `<div class="row"><label for="${id}">${label}</label><select id="${id}">${options(list.map((o) => ({ id: String(o.id), label: o.label })), String(on))}</select></div>`;
  const rates = ratesFor(c.format);
  return `<h3>Export audio</h3>`
    + `<div class="row"><label for="xformat">Format</label><select id="xformat">${options(FORMATS, c.format)}</select></div>`
    + (rates.length ? row("xrate", "Sample rate", rates, rateFor(c)) : "")
    + (c.format === "wav16" ? row("xdither", "Dither", DITHERS, c.dither) : "")
    + (c.format === "mp3" ? row("xkbps", "Bit rate", BITRATES, c.kbps) : "")
    + `<div class="row"><label for="xrange">Range</label><select id="xrange">${options(s.ranges, c.range)}</select></div>`
    + stems
    + `<div class="row"><label for="xfolder">Folder</label><div class="pair"><input class="text" id="xfolder" value="${esc(c.folder)}" spellcheck="false" autocomplete="off"><button data-b="change">Change</button></div></div>`
    + `${err}<div class="btns"><button data-b="close">Cancel</button><button class="main" data-b="start">Export</button></div>`;
}
