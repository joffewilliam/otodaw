// Tests for src/options/model.ts: which offers the sound options panel lists, each option row's
// state, following the playing option when the song or the offers change, Can't play, the pick
// error and the redraw key.
// Run: npm test (node --experimental-strip-types --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import { buildFailure, cantPlay, cantStale, follow, openOffers, pickError, rowState, viewKey, type OfferView, type OptionsState } from "../src/options/model.ts";

const offer = (name: string, state = "open", n = 3): OfferView => ({
  name, title: name[0].toUpperCase() + name.slice(1), place: "drop1", first: 9, last: 16, by: "claude", state, picked: 0, pick_time: "",
  options: Array.from({ length: n }, (_, i) => ({ n: i + 1, label: `Take ${i + 1}`, current: i === n - 1, commands: i === n - 1 ? [] : ["track set bass vol=-3"] })),
});
const state = (offers: OfferView[], extra: Partial<OptionsState> = {}): OptionsState => ({ offers, stamp: "1:100", song_version: 4, playing: null, error: "", ...extra });

test("the panel lists the open offers in the file's order", () => {
  const st = state([offer("bass"), offer("hats", "picked"), offer("pads"), offer("lead", "none")]);
  assert.deepEqual(openOffers(st).map((o) => o.name), ["bass", "pads"]);
  assert.deepEqual(openOffers(state([])), []);
});

test("a row is playing, waiting for its sound, can't play, or idle", () => {
  const none = new Set<string>();
  const st = state([offer("bass")], { playing: { offer: "bass", n: 2, version: 4, state: "waiting" } });
  assert.equal(rowState(st, "bass", 2, none), "waiting");
  assert.equal(rowState({ ...st, playing: { ...st.playing!, state: "playing" } }, "bass", 2, none), "playing");
  assert.equal(rowState(st, "bass", 1, none), "idle");
  assert.equal(rowState(st, "bass", 1, new Set(["bass:1"])), "cant");
  assert.equal(rowState(st, "hats", 2, none), "idle", "the same number in another offer is not playing");
});

test("the playing option is made again when the song changes and stopped when its offer goes", () => {
  const playing = { offer: "bass", n: 2, version: 4, state: "playing" as const };
  assert.equal(follow(state([offer("bass")], { playing })), null);
  assert.equal(follow(state([offer("bass")], { playing, song_version: 5 })), "replay", "an edit or an agent line changed the song");
  assert.equal(follow(state([offer("bass", "picked")], { playing })), "stop", "picked by the agent or another window");
  assert.equal(follow(state([], { playing })), "stop", "taken back with offer remove");
  assert.equal(follow(state([offer("bass", "open", 1)], { playing })), "stop", "the agent offered again with fewer options");
  assert.equal(follow(state([offer("bass")])), null);
});

test("only an option whose commands fail on the song shows Can't play", () => {
  assert.ok(cantPlay("option 2 no longer works on the song (track set gone vol=-3): no track 'gone'"));
  assert.ok(!cantPlay("Set the BPM first."));
  assert.ok(!cantPlay("no open offer 'bass'"));
});

test("Can't play marks clear when the song or the options file changes", () => {
  const st = state([offer("bass")]);
  assert.ok(cantStale(null, st));
  assert.ok(!cantStale({ stamp: "1:100", song_version: 4 }, st));
  assert.ok(cantStale({ stamp: "1:100", song_version: 3 }, st));
  assert.ok(cantStale({ stamp: "0:90", song_version: 4 }, st));
});

test("a failed pick shows its error line", () => {
  assert.equal(pickError(["1: error: option 2 no longer works on the song (x): no track 'x'", "  usage: pick <offer> <n>", "stopped: 0 commands"]),
    "option 2 no longer works on the song (x): no track 'x'");
  assert.equal(pickError(["error: no open offer 'bass'; open offers: none"]), "no open offer 'bass'; open offers: none");
  assert.equal(pickError(["the song commands stopped; restart the editor"]), "the song commands stopped; restart the editor");
  assert.equal(pickError([]), "The pick failed.");
});

test("the panel redraws when the offers file, the playing option or Can't play change, and not otherwise", () => {
  const st = state([offer("bass")]);
  const none = new Set<string>();
  const k = viewKey(st, none);
  assert.equal(viewKey({ ...st, song_version: 9 }, none), k, "a song change alone redraws nothing");
  assert.notEqual(viewKey({ ...st, stamp: "2:120" }, none), k, "the agent changed the offers during its batch");
  const p = { offer: "bass", n: 1, version: 4, state: "waiting" as const };
  assert.notEqual(viewKey({ ...st, playing: p }, none), k);
  assert.notEqual(viewKey({ ...st, playing: { ...p, state: "playing" } }, none), viewKey({ ...st, playing: p }, none));
  assert.notEqual(viewKey(st, new Set(["bass:1"])), k);
  assert.notEqual(viewKey({ ...st, error: "t.options.toml: not valid TOML" }, none), k);
});

test("a failed background build shows on its option only", () => {
  const st = state([offer("bass")], { failed: [{ offer: "bass", n: 2, why: "sample lead: no such file" }] });
  assert.equal(buildFailure(st, "bass", 2), "sample lead: no such file");
  assert.equal(buildFailure(st, "bass", 1), "");
  assert.equal(buildFailure(st, "hats", 2), "");
  assert.equal(buildFailure(state([offer("bass")]), "bass", 2), "", "an older engine sends none");
  const quiet = viewKey(state([offer("bass")]), new Set());
  assert.notEqual(viewKey(st, new Set()), quiet, "the panel redraws when a build fails");
});
