// The sound options panel's logic (docs/editor.md part 6), kept free of the page so the tests
// run it in Node: which offers show, each option's row state, when the playing option must be
// made again (the song changed under it) or stopped (its offer went), and the status after a
// pick.

export type OptionView = { n: number; label: string; current: boolean; commands: string[] };
export type OfferView = {
  name: string; title: string; place: string; first: number; last: number; by: string;
  state: "open" | "picked" | "none" | string; picked: number; pick_time: string; options: OptionView[];
};
export type Playing = { offer: string; n: number; version: number; state: "waiting" | "playing" };
export type BuildFailure = { offer: string; n: number; why: string };
export type OptionsState = { offers: OfferView[]; stamp: string; song_version: number; playing: Playing | null; error: string; failed?: BuildFailure[] };

/** What a row shows: the option playing, waiting for its sound, not playable, or neither. */
export type RowState = "playing" | "waiting" | "cant" | "idle";

/** The offers the panel lists: the open ones, in the file's order. */
export function openOffers(st: OptionsState): OfferView[] {
  return st.offers.filter((o) => o.state === "open");
}

/** Errors are kept by offer and option number: `bass:2`. */
export const key = (offer: string, n: number) => `${offer}:${n}`;

export function rowState(st: OptionsState, offer: string, n: number, cant: ReadonlySet<string>): RowState {
  const p = st.playing;
  if (p && p.offer === offer && p.n === n) return p.state;
  return cant.has(key(offer, n)) ? "cant" : "idle";
}

/** The one line for an option whose background build failed ("" when it didn't). The other
 * options of the offer play as usual. */
export function buildFailure(st: OptionsState, offer: string, n: number): string {
  return st.failed?.find((f) => f.offer === offer && f.n === n)?.why ?? "";
}

/** Whether the playing option's offer and option are still open. */
function stillOpen(st: OptionsState, p: Playing): boolean {
  return openOffers(st).some((o) => o.name === p.offer && o.options.some((x) => x.n === p.n));
}

/** What to do about the option playing: make it again on the new song, stop it (its offer was
 * picked or taken back), or nothing. */
export function follow(st: OptionsState): "replay" | "stop" | null {
  const p = st.playing;
  if (!p) return null;
  if (!stillOpen(st, p)) return "stop";
  return p.version !== st.song_version ? "replay" : null;
}

/** A play error that means the option no longer works on the song shows as Can't play; any
 * other error is shown as it is. */
export function cantPlay(err: string): boolean {
  return /no longer works on the song/.test(err);
}

/** The redraw key: the panel rebuilds only when this changes. */
export function viewKey(st: OptionsState, cant: ReadonlySet<string>): string {
  const p = st.playing;
  const failed = (st.failed ?? []).map((f) => `${f.offer}:${f.n}:${f.why}`).join(",");
  return [st.stamp, st.error, p ? `${p.offer}:${p.n}:${p.state}` : "", [...cant].sort().join(","), failed].join("|");
}

/** The error to show when a pick fails: the first `error:` line of the pick's output, else
 * its last line. */
export function pickError(output: string[]): string {
  const e = output.find((l) => /^(\d+: )?error: /.test(l));
  if (e) return e.replace(/^(\d+: )?error: /, "");
  return output[output.length - 1] ?? "The pick failed.";
}

/** Can't play marks hold for one song and one options file: after either changes, the options
 * are tried again. */
export function cantStale(prev: { stamp: string; song_version: number } | null, st: OptionsState): boolean {
  return !prev || prev.stamp !== st.stamp || prev.song_version !== st.song_version;
}
