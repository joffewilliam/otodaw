// Solo, shared by the mixer view and the playlist's track names: the outputs being soloed. Solo is
// for listening only; the song file doesn't hold it. The player solos outputs (groups, returns
// and tracks outside a group).
import { invoke } from "@tauri-apps/api/core";
import { showError } from "./shell";

const names = new Set<string>();
const listeners = new Set<() => void>();

export const soloed = (name: string) => names.has(name);

/// Solo or unsolo one output.
export function toggleSolo(name: string) {
  if (names.has(name)) names.delete(name);
  else names.add(name);
  send();
}

/// Drop the solos of outputs that are gone (`keep` says which still exist).
export function keepSolo(keep: (name: string) => boolean) {
  const before = names.size;
  for (const n of [...names]) if (!keep(n)) names.delete(n);
  if (names.size !== before) send();
}

/// Call f after every solo change.
export function onSolo(f: () => void) {
  listeners.add(f);
}

function send() {
  invoke("solo", { names: [...names] }).catch((err) => showError(String(err)));
  for (const f of listeners) f();
}
