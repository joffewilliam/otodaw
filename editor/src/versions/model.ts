// The Versions list's rules (docs/app_shell.md, "Versions"), with no page or Tauri in them so the
// tests run in Node: the order, the time each row shows, which row stays picked when the list
// reads again, and what the status line says after a restore. editor/core/src/versions.rs makes
// the versions; dialog.ts draws them.

/// One version, as `versions_list` returns it (editor_core::versions::Version).
export type Version = { hash: string; time: number; when: string; message: string; who: string };

/// What `versions_restore` did (editor_core::versions::Restored).
export type Restored = { before: string | null; restored: string | null; changed: boolean };

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const two = (n: number) => String(n).padStart(2, "0");

/// Newest first. Versions made in the same second keep the order they came in (newest first).
export function rows(list: Version[]): Version[] {
  return list.map((v, i) => ({ v, i })).sort((a, b) => b.v.time - a.v.time || a.i - b.i).map((x) => x.v);
}

/// The time a row shows: `Today 14:02`, `Yesterday 14:02`, else `7 Nov 2026 14:02`.
export function timeLabel(secs: number, now: Date): string {
  const d = new Date(secs * 1000);
  const hm = `${two(d.getHours())}:${two(d.getMinutes())}`;
  const day = (x: Date) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const days = Math.round((day(now) - day(d)) / 86400000);
  if (days === 0) return `Today ${hm}`;
  if (days === 1) return `Yesterday ${hm}`;
  return `${d.getDate()} ${MONTHS[d.getMonth()]} ${d.getFullYear()} ${hm}`;
}

/// The row to keep picked after the list reads again: the same version if it is still there,
/// else the newest. Null for an empty list.
export function keepPicked(list: Version[], picked: string | null): string | null {
  if (picked && list.some((v) => v.hash === picked)) return picked;
  return list[0]?.hash ?? null;
}

/// The row to pick after Up (-1) or Down (+1), stopping at the ends.
export function step(list: Version[], picked: string | null, dir: number): string | null {
  if (!list.length) return null;
  const i = list.findIndex((v) => v.hash === picked);
  const j = i < 0 ? 0 : Math.max(0, Math.min(list.length - 1, i + dir));
  return list[j].hash;
}

/// The status line after a restore.
export function restoredNote(r: Restored, label: string): string {
  if (!r.changed) return "The song already is that version";
  return `Restored the version from ${label}`;
}
