// The preset list of a hosted plugin, without the page (docs/editor.md, "Plugin presets"): what
// `plugin_presets` returns, the order (starred first), the search, previous and next, and the
// command line that loads one. The list is presets.ts.
import { word } from "./model.ts";
import type { Place } from "./knobs_model.ts";

/** What `plugin_presets` returns: the plugin's preset names, the ones starred for it and its state file. */
export type Presets = { names: string[]; favourites: string[]; state: string };

/**
 * Which preset each of a plugin's states came from. A hosted plugin's preset is kept in its state,
 * so the song has no name for it; a state file's name holds a hash of its bytes, so undo and redo
 * come back to a state seen here. `last` is where previous and next count from.
 */
export type Loaded = { byState: Map<string, string>; pending: { from: string; name: string } | null; last: string | null };

export function noneLoaded(): Loaded {
  return { byState: new Map(), pending: null, last: null };
}

/** Preset `name` is being loaded into a plugin whose state is now `from`. */
export function loading(l: Loaded, from: string, name: string) {
  l.pending = { from, name };
  l.last = name;
}

/** The name of the preset the plugin's `state` came from, null if it did not come from one. A load
 *  that left the state as it was failed, so its name goes to no state. */
export function loadedName(l: Loaded, state: string): string | null {
  if (l.pending && l.pending.from !== state) l.byState.set(state, l.pending.name);
  l.pending = null;
  return l.byState.get(state) ?? null;
}

/** From this many presets on, the list has a search box and previous and next buttons. */
export const LONG = 12;
/** The most rows the list draws at once; a search narrows the rest. */
export const SHOWN = 300;

/** The starred presets first (in the plugin's order), then the others. */
export function ordered(p: Presets): string[] {
  const star = new Set(p.favourites);
  return [...p.names.filter((n) => star.has(n)), ...p.names.filter((n) => !star.has(n))];
}

/** The presets whose name has every word of `query` (case does not matter), in list order. */
export function matches(p: Presets, query: string): string[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  return ordered(p).filter((n) => {
    const l = n.toLowerCase();
    return words.every((w) => l.includes(w));
  });
}

/** The preset after (`dir` 1) or before (-1) `current` in `list`, wrapping round. With no current
 *  one in the list, next is the first and previous the last. Null for an empty list. */
export function step(list: string[], current: string | null, dir: 1 | -1): string | null {
  if (!list.length) return null;
  const i = current == null ? -1 : list.indexOf(current);
  if (i < 0) return dir === 1 ? list[0] : list[list.length - 1];
  return list[(i + dir + list.length) % list.length];
}

/** The `fx` line that loads preset `name` into the plugin at `place` on `track`. */
export function presetLine(track: string, place: Place, name: string): string {
  return `fx ${word(track)} set ${place} ${word(`preset=${name}`)}`;
}

/** The list wants a search box and previous and next buttons. */
export function isLong(p: Presets): boolean {
  return p.names.length >= LONG;
}
