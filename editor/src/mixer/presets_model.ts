// The preset list of a hosted plugin, without the page (docs/editor.md, "Plugin presets"): what
// `plugin_presets` returns, the order (starred first), the search, previous and next, and the
// command line that loads one. The list is presets.ts.
import { word } from "./model.ts";
import type { Place } from "./knobs_model.ts";

/** What `plugin_presets` returns: the plugin's preset names and the ones starred for it. */
export type Presets = { names: string[]; favourites: string[] };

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
