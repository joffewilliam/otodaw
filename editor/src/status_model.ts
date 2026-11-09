// The status line's text while the live engine builds samples (shown by main.ts).

/** One source in the word bank, as `words_progress` returns it. */
export type VocalSource = { name: string; status: string; words: number; error: string; progress?: number };

const VOCAL_STAGE: Record<string, string> = { queued: "Queued", downloading: "Downloading", separating: "Separating", transcribing: "Transcribing", cutting: "Cutting" };

/** `Separating song (1 more)`; empty when no vocals are being worked on. */
export function vocalsText(sources: readonly VocalSource[]): string {
  const active = sources.filter((s) => VOCAL_STAGE[s.status]);
  if (!active.length) return "";
  const now = active.find((s) => s.status !== "queued") ?? active[0];
  return `${VOCAL_STAGE[now.status]} ${now.name}${active.length > 1 ? ` (${active.length - 1} more)` : ""}`;
}

const VOCAL_SHARE: Record<string, [number, number]> = { separating: [0, 0.5], transcribing: [0.5, 0.95], cutting: [0.95, 1] };

/** How far the source being worked on has got, 0 to 1, across its stages. */
export function vocalsShare(sources: readonly VocalSource[]): number {
  const now = sources.find((s) => VOCAL_SHARE[s.status]);
  if (!now) return 0;
  const [from, to] = VOCAL_SHARE[now.status];
  return from + (to - from) * (now.progress ?? 0);
}

/** Failures not told yet, as lines. `seen` remembers them until the source is tried again. */
export function newVocalFailures(sources: readonly VocalSource[], seen: Set<string>): string[] {
  const out: string[] = [];
  for (const s of sources) {
    if (s.status !== "failed") seen.delete(s.name);
    else if (!seen.has(s.name)) {
      seen.add(s.name);
      out.push(`${s.name}: ${s.error}`);
    }
  }
  return out;
}

/** `Missing sample: hats` for samples whose source file is gone; empty when none. */
export function missingText(missing: readonly string[] | undefined): string {
  return missing && missing.length ? `Missing sample: ${missing.join(", ")}` : "";
}

/** The live engine's line: the sample count while samples build, else the missing ones. */
export function samplesText(hasSong: boolean, done: number, total: number, missing: readonly string[] | undefined): string {
  if (!hasSong) return "";
  if (done < total) return `Loading samples ${done} of ${total}`;
  return missingText(missing);
}
