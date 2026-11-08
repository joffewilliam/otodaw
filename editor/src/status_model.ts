// The status line's text while the live engine builds samples (shown by main.ts).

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
