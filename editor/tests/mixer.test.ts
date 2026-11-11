import test from "node:test";
import assert from "node:assert/strict";
import {
  DUCK_VALUES, FADER_MAX_DB, Meter, PALETTE, UNITY, cmd, duckText, duckToPos, duckValue, posToDuck, commitDb, commitPan, dbText, dbToPos, dragPos, feeds, freeReturns, freeTargets, insert, keys, effectKeys, posToStereo, stereoText, stereoToPos,
  lufsText, meterPos, moveTarget, panText, parseListen, posToDb, routes, strips, word, type SongFile, type SongTrack,
  OSC_A, instSlot, oscA, slotAction, slotSpace, wavePath,
} from "../src/mixer/model.ts";
import type { Info } from "../src/rack/instrument_model.ts";

const t = (name: string, more: Partial<SongTrack> = {}): SongTrack => ({
  name, kind: "track", group: "", volume_db: 0, pan: 0, mute: false, ...more,
});

const song: SongFile = {
  tracks: [
    t("kick", { group: "drums", fx: ["eq lowcut 120Hz", "ott 35% bypass"], sends: { verb: -12 } }),
    t("clap", { group: "drums", sends: { verb: -20, delay: -30 } }),
    t("drums", { kind: "group", volume_db: -3 }),
    t("verb", { kind: "return", fx: ["reverb size=60%"] }),
    t("bass", { sidechain: { from: "kick", depth_db: 8, release_ms: 200 }, pan: -0.25 }),
    t("delay", { kind: "return" }),
    t("lead", { mute: true }),
  ],
};

test("strips run in song order with a group's tracks under it, then returns, then the master", () => {
  const s = strips(song);
  assert.deepEqual(s.map((x) => x.name), ["drums", "kick", "clap", "bass", "lead", "verb", "delay", "Master"]);
  assert.deepEqual(s.map((x) => x.depth), [0, 1, 1, 0, 0, 0, 0, 0]);
  assert.deepEqual(s.map((x) => x.kind), ["group", "track", "track", "track", "track", "return", "return", "master"]);
});

test("strips take the colors of the timeline rows", () => {
  // top-level rows in the timeline: drums (first track is kick), verb, bass, delay, lead
  const s = strips(song);
  const c = (n: string) => s.find((x) => x.name === n)!.color;
  assert.equal(c("drums"), PALETTE[0]);
  assert.equal(c("kick"), PALETTE[0]);
  assert.equal(c("clap"), PALETTE[0]);
  assert.equal(c("verb"), PALETTE[1]);
  assert.equal(c("bass"), PALETTE[2]);
  assert.equal(c("delay"), PALETTE[3]);
  assert.equal(c("lead"), PALETTE[4]);
});

test("only the strips the player mixes as outputs are marked as outputs", () => {
  const s = strips(song);
  const out = s.filter((x) => x.output).map((x) => x.name);
  assert.deepEqual(out, ["drums", "bass", "lead", "verb", "delay", "Master"]);
});

test("a strip carries its inserts, sends and sidechain", () => {
  const s = strips(song);
  const kick = s.find((x) => x.name === "kick")!;
  assert.deepEqual(kick.inserts.map((i) => [i.name, i.bypass]), [["eq", false], ["ott", true]]);
  assert.deepEqual(kick.sends, [{ to: "verb", db: -12, pre: false }]);
  assert.deepEqual(s.find((x) => x.name === "bass")!.sidechain, { from: "kick", depth_db: 8, attack_ms: undefined, release_ms: 200 });
  assert.equal(s.find((x) => x.name === "kick")!.sidechain, null);
  assert.equal(strips({ tracks: [t("a", { sidechain: {} })] })[0].sidechain, null);
});

test("no song, no strips", () => {
  assert.deepEqual(strips(null), []);
  assert.equal(strips({ tracks: [] }).length, 1); // the master
});

test("a track whose group is missing counts as outside any group", () => {
  const s = strips({ tracks: [t("a", { group: "gone" })] });
  assert.equal(s[0].group, "");
  assert.equal(s[0].output, true);
});

test("a loop of groups does not hang", () => {
  const s = strips({ tracks: [t("a", { kind: "group", group: "b" }), t("b", { kind: "group", group: "a" })] });
  assert.equal(s[s.length - 1].name, "Master");
});

test("routing offers groups that are not the track or below it", () => {
  const nested: SongFile = {
    tracks: [t("a"), t("g1", { kind: "group" }), t("g2", { kind: "group", group: "g1" }), t("g3", { kind: "group" }), t("r", { kind: "return" })],
  };
  const s = strips(nested);
  assert.deepEqual(routes(s, "a"), ["g1", "g2", "g3"]);
  assert.deepEqual(routes(s, "g1"), ["g3"]);
  assert.deepEqual(routes(s, "g2"), ["g1", "g3"]);
  assert.deepEqual(routes(s, "r"), []);
});

test("sidechain keys are other tracks and groups, never returns", () => {
  const s = strips(song);
  assert.deepEqual(keys(s, "bass"), ["drums", "kick", "clap", "lead"]);
});

test("a send can go to any return the track does not send to yet", () => {
  const s = strips(song);
  assert.deepEqual(freeReturns(s, "kick"), ["delay"]);
  assert.deepEqual(freeReturns(s, "clap"), []);
  assert.deepEqual(freeReturns(s, "verb"), []);
});

test("a send reads as a plain level or as a table with pre", () => {
  const s = strips({
    tracks: [
      t("a", { sends: { r: -6, q: { db: -3.5, pre: true }, p: { db: -9 } } }),
      t("r", { kind: "return" }), t("q", { kind: "return" }), t("p", { kind: "return" }),
    ],
  });
  assert.deepEqual(s[0].sends, [{ to: "r", db: -6, pre: false }, { to: "q", db: -3.5, pre: true }, { to: "p", db: -9, pre: false }]);
});

test("a send can go to a group unless the group feeds back into the sender", () => {
  const s = strips({
    tracks: [
      t("kick", { group: "drums" }), t("snare", { group: "drums" }), t("bass"),
      t("drums", { kind: "group", group: "all" }), t("all", { kind: "group" }), t("side", { kind: "group", sends: { all: -6 } }),
      t("verb", { kind: "return" }),
    ],
  });
  // a track can send into its own group; no group sends into a group below it or into itself
  assert.deepEqual(freeTargets(s, "kick"), ["all", "drums", "snare", "bass", "side", "verb"]);
  assert.deepEqual(freeTargets(s, "bass"), ["all", "drums", "kick", "snare", "side", "verb"]);
  assert.deepEqual(freeTargets(s, "all"), ["bass", "verb"]);
  assert.deepEqual(freeTargets(s, "drums"), ["all", "bass", "side", "verb"]);
  assert.deepEqual(freeTargets(s, "side"), ["drums", "kick", "snare", "bass", "verb"]);
  assert.deepEqual(freeTargets(s, "verb"), ["all", "drums", "kick", "snare", "bass", "side"]);
  assert.equal(feeds(s, "drums", "kick"), false);
  assert.equal(feeds(s, "kick", "all"), true);
  assert.equal(feeds(s, "side", "all"), true);
  assert.equal(feeds(s, "all", "all"), true);
});

test("a group that feeds another through a send can't be sent to by it", () => {
  // g2 sends into g1: g1 can't send into g2, and g2 has no send left to add
  const s = strips({
    tracks: [t("a", { sends: { g2: -6 } }), t("g1", { kind: "group" }), t("g2", { kind: "group", sends: { g1: -6 } })],
  });
  assert.deepEqual(freeTargets(s, "g1"), []);
  assert.deepEqual(freeTargets(s, "g2"), []);
});

test("a send can go to any track that doesn't feed back", () => {
  const s = strips({ tracks: [t("a", { fx: ["comp -20dB key=b"] }), t("b"), t("c", { sends: { a: -6 } })] });
  // b keys a's comp, so a can't send to b; c sends to a, so a can't send to c
  assert.deepEqual(freeTargets(s, "a"), []);
  assert.deepEqual(freeTargets(s, "b"), ["a", "c"]);
  assert.equal(feeds(s, "b", "a"), true);
  assert.deepEqual(s[0].keysFrom, ["b"]);
});

test("a key comes from a track the strip doesn't feed, with a plain name", () => {
  const s = strips({ tracks: [t("a", { sends: { b: -6 } }), t("b"), t("c"), t("d e")] });
  assert.deepEqual(effectKeys(s, "a"), ["c"]);
  assert.deepEqual(effectKeys(s, "c"), ["a", "b"]);
});

test("a strip reads polarity, stereo separation and its plugins", () => {
  const s = strips({
    plugins: { m1: { name: "Synth", multi_out: true }, k1: { name: "Keyed", key_from: "b" } },
    tracks: [t("a", { instrument: "m1", fx: ["plugin k1"], polarity: true, stereo_sep: -40 }), t("b"), t("a_Aux", { output_of: { plugin: "m1", bus: 1 } })],
  });
  assert.equal(s[0].polarity, true);
  assert.equal(s[0].stereo_sep, -40);
  assert.deepEqual(s[0].plugins, [
    { key: "m1", name: "Synth", at: "instrument", multi: true, keyFrom: "", keyable: true },
    { key: "k1", name: "Keyed", at: "1", multi: false, keyFrom: "b", keyable: true },
  ]);
  assert.deepEqual(s[0].keysFrom, ["b"]);
  assert.equal(s[2].outputFrom, "a");
  assert.equal(s[1].polarity, false);
  // the output strip plays from a, so it can't send back to a
  assert.equal(feeds(s, "a", "a_Aux"), true);
  assert.equal(freeTargets(s, "a_Aux").includes("a"), false);
});

test("an output strip has a plain name, so it can key another track's comp or gate", () => {
  const s = strips({
    plugins: { m1: { name: "Orchestra", multi_out: true } },
    tracks: [t("a", { instrument: "m1" }), t("b"), t("a_St-2", { output_of: { plugin: "m1", bus: 1 } })],
  });
  assert.deepEqual(effectKeys(s, "b"), ["a", "a_St-2"]);
  assert.deepEqual(keys(s, "b"), ["a", "a_St-2"]);
  assert.deepEqual(effectKeys(s, "a"), ["b"], "a feeds its own output strip");
});

test("a built-in instrument has no side-chain input, so no key", () => {
  const s = strips({
    plugins: { b1: { name: "Synth", format: "builtin" }, v1: { name: "Verb", format: "vst3" } },
    tracks: [t("a", { instrument: "b1", fx: ["plugin v1"] })],
  });
  assert.deepEqual(s[0].plugins.map((p) => [p.name, p.keyable]), [["Synth", false], ["Verb", true]]);
});

test("the new controls send their command lines", () => {
  assert.equal(cmd.polarity("a b", true), 'track set "a b" polarity=on');
  assert.equal(cmd.polarity("a", false), "track set a polarity=off");
  assert.equal(cmd.stereo("a", -40), "track set a stereo=-40");
  assert.equal(cmd.fxKey("pad", 2, "kick"), "fx pad key 2 kick");
  assert.equal(cmd.fxKey("pad", 2, null), "fx pad key 2 off");
  assert.equal(cmd.fxKey("pad", "instrument", "kick"), "fx pad key instrument kick");
  assert.equal(cmd.outputs("drums", "instrument", true), "outputs drums instrument on");
  assert.equal(cmd.outputs("drums", "1", false), "outputs drums 1 off");
});

test("stereo separation maps to its rail both ways", () => {
  assert.equal(stereoToPos(-100), 0);
  assert.equal(stereoToPos(0), 0.5);
  assert.equal(posToStereo(1), 100);
  assert.equal(posToStereo(stereoToPos(35)), 35);
  assert.equal(stereoText(40), "+40%");
  assert.equal(stereoText(-40), "-40%");
  assert.equal(stereoText(0), "0%");
});

test("inserts read the key word", () => {
  assert.equal(insert("gate -30dB key=kick").key, "kick");
  assert.equal(insert("gate -30dB key=none").key, undefined);
  assert.equal(insert("comp -20dB").key, undefined);
});

test("inserts read the name and the bypass word", () => {
  assert.deepEqual(insert("ott 35% bypass"), { name: "ott", text: "ott 35% bypass", bypass: true });
  assert.deepEqual(insert("bypass"), { name: "bypass", text: "bypass", bypass: false });
  assert.equal(insert("eq lowcut 120Hz").bypass, false);
});

// ------------------------------------------------------------------ faders

test("0 dB sits at the unity mark and +6 dB at the top", () => {
  assert.equal(dbToPos(0), UNITY);
  assert.equal(dbToPos(FADER_MAX_DB), 1);
  assert.equal(dbToPos(20), 1);
  assert.equal(dbToPos(-60), 0);
  assert.equal(dbToPos(-90), 0);
  assert.equal(posToDb(UNITY), 0);
  assert.equal(posToDb(1), FADER_MAX_DB);
  assert.equal(posToDb(0), -Infinity);
});

test("the fader maps dB to a position and back", () => {
  for (const db of [-59, -48, -24, -12, -6, -3, -1, 0, 1, 3, 5.5]) {
    assert.ok(Math.abs(posToDb(dbToPos(db)) - db) < 1e-9, `${db}`);
  }
  for (let p = 0.01; p < 1; p += 0.037) assert.ok(Math.abs(dbToPos(posToDb(p)) - p) < 1e-9, `${p}`);
});

test("the fader rises with its position", () => {
  let last = -Infinity;
  for (let p = 0; p <= 1.0001; p += 0.01) {
    const db = posToDb(p);
    assert.ok(db >= last);
    last = db;
  }
});

test("a fine drag moves a tenth as far and stays on the fader", () => {
  assert.equal(dragPos(0.5, 0.2, false), 0.7);
  assert.ok(Math.abs(dragPos(0.5, 0.2, true) - 0.52) < 1e-12);
  assert.equal(dragPos(0.9, 0.5, false), 1);
  assert.equal(dragPos(0.1, -0.5, false), 0);
});

test("the song gets the fader value to a tenth of a dB, -120 at the bottom", () => {
  assert.equal(commitDb(-3.04), -3);
  assert.equal(commitDb(-3.06), -3.1);
  assert.equal(commitDb(9), 6);
  assert.equal(commitDb(-Infinity), -120);
  assert.equal(commitDb(-200), -120);
});

test("readouts", () => {
  assert.equal(dbText(0), "0.0");
  assert.equal(dbText(-3.04), "-3.0");
  assert.equal(dbText(2.5), "+2.5");
  assert.equal(dbText(-120), "-inf");
  assert.equal(dbText(-Infinity), "-inf");
  assert.equal(panText(0), "C");
  assert.equal(panText(-0.25), "L25");
  assert.equal(panText(1), "R100");
  assert.equal(lufsText(null), "-inf");
  assert.equal(lufsText(-14.04), "-14.0");
});

test("pan holds at the center unless the drag is fine", () => {
  assert.equal(commitPan(0.02), 0);
  assert.equal(commitPan(0.02, true), 0.02);
  assert.equal(commitPan(0.337), 0.34);
  assert.equal(commitPan(-3), -1);
});

// ------------------------------------------------------------------ meters

test("a meter jumps to a peak, falls back at a steady rate and holds the highest peak", () => {
  const m = new Meter();
  m.update(0.5, 0.05);
  assert.ok(Math.abs(m.db - -6.02) < 0.01);
  m.update(0, 0.25); // 24 dB/s for a quarter second: 6 dB
  assert.ok(Math.abs(m.db - (-6.02 - 6)) < 0.01);
  assert.ok(Math.abs(m.hold - -6.02) < 0.01, "the line stays");
  m.update(0, 2);
  assert.ok(m.hold < -6.02, "the line falls after its hold");
  assert.ok(m.hold >= m.db);
});

test("a meter reads silence as nothing", () => {
  const m = new Meter();
  m.update(0, 0.1);
  assert.equal(m.db, -Infinity);
  assert.equal(meterPos(m.db), 0);
  m.update(1, 0.1);
  assert.ok(Math.abs(meterPos(m.db) - 60 / 66) < 1e-9);
});

test("going over 0 dB marks a clip until reset", () => {
  const m = new Meter();
  m.update(1, 0.1);
  assert.equal(m.clip, false);
  m.update(1.2, 0.1);
  assert.equal(m.clip, true);
  m.update(0.1, 5);
  assert.equal(m.clip, true);
  m.reset();
  assert.equal(m.clip, false);
});

// ------------------------------------------------------------------ commands

test("each gesture is one command line", () => {
  assert.equal(cmd.volume("bass", -3.04), "track set bass vol=-3");
  assert.equal(cmd.volume("bass", -Infinity), "track set bass vol=-120");
  assert.equal(cmd.pan("bass", -0.25), "track set bass pan=-0.25");
  assert.equal(cmd.mute("bass", true), "track set bass mute");
  assert.equal(cmd.mute("bass", false), "track set bass unmute");
  assert.equal(cmd.route("kick", "drums"), "track set kick group=drums");
  assert.equal(cmd.route("kick", ""), "track set kick group=none");
  assert.equal(cmd.send("clap", "verb", -14), "send clap verb -14");
  assert.equal(cmd.send("clap", "verb", null), "send clap verb off");
  assert.equal(cmd.send("clap", "verb", 40), "send clap verb 6");
  assert.equal(cmd.sendMode("clap", "verb", true), "send clap verb pre");
  assert.equal(cmd.sendMode("clap", "verb", false), "send clap verb post");
  assert.equal(cmd.sendMode("my track", "my group", true), 'send "my track" "my group" pre');
  assert.equal(cmd.fxAdd("bass", "ott"), "fx bass add ott");
  assert.equal(cmd.fxRemove("bass", 2), "fx bass remove 2");
  assert.equal(cmd.fxBypass("bass", 1, true), "fx bass bypass 1");
  assert.equal(cmd.fxBypass("bass", 1, false), "fx bass enable 1");
  assert.equal(cmd.fxMove("bass", 3, 1), "fx bass move 3 to 1");
});

test("a sidechain value changes alone, in one line, the others kept", () => {
  const sc = { from: "kick", depth_db: 8, release_ms: 200 };
  assert.equal(cmd.sidechainValue("bass", sc, "attack_ms", 2.5), "sidechain bass from kick depth=8dB attack=2.5ms release=200ms");
  assert.equal(cmd.sidechainValue("bass", sc, "depth_db", 12), "sidechain bass from kick depth=12dB release=200ms");
  assert.equal(cmd.sidechainValue("my bass", { from: "the kick" }, "release_ms", 80), 'sidechain "my bass" from "the kick" release=80ms');
});

test("sidechain values: defaults, rail ends, log scale and rounding", () => {
  const [depth, attack, release] = DUCK_VALUES;
  assert.deepEqual(DUCK_VALUES.map((v) => [v.key, v.lo, v.hi, v.def]), [["depth_db", 0, 48, 6], ["attack_ms", 0.1, 100, 1], ["release_ms", 5, 2000, 120]]);
  assert.equal(duckValue({ from: "k" }, release), 120);
  assert.equal(duckValue({ from: "k", release_ms: 300 }, release), 300);
  for (const v of DUCK_VALUES) {
    assert.equal(posToDuck(v, 0), v.lo);
    assert.equal(posToDuck(v, 1), v.hi);
    assert.equal(posToDuck(v, -1), v.lo);
    assert.equal(posToDuck(v, 2), v.hi);
    // a default on the rail comes back as itself
    assert.equal(posToDuck(v, duckToPos(v, v.def)), v.def);
  }
  assert.equal(duckToPos(depth, 24), 0.5);
  // attack and release are on a log scale: the middle is the geometric mean
  assert.ok(Math.abs(duckToPos(attack, Math.sqrt(0.1 * 100)) - 0.5) < 1e-9);
  assert.equal(posToDuck(release, 0.5), 100);
  assert.equal(duckText(attack, 2.5), "2.5 ms");
  assert.equal(duckText(depth, 6), "6 dB");
});

test("a sidechain keeps the depth, attack and release the track has", () => {
  assert.equal(cmd.sidechain("bass", "kick"), "sidechain bass from kick");
  assert.equal(cmd.sidechain("bass", "kick", { from: "clap", depth_db: 8, release_ms: 200 }), "sidechain bass from kick depth=8dB release=200ms");
  assert.equal(cmd.sidechain("bass", "kick", { from: "clap", depth_db: 8, attack_ms: 2, release_ms: 150.5 }), "sidechain bass from kick depth=8dB attack=2ms release=150.5ms");
  assert.equal(cmd.sidechain("bass", null), "sidechain bass off");
});

test("names with spaces or quotes are quoted", () => {
  assert.equal(word("bass"), "bass");
  assert.equal(word("lead 2"), '"lead 2"');
  assert.equal(word('a"b'), '"a\\"b"');
  assert.equal(cmd.volume("lead 2", -1), 'track set "lead 2" vol=-1');
});

test("dropping an effect in a gap gives its new place, or nothing when it stays", () => {
  // a chain of 4: gaps 0..4; the effect at index 1 (second)
  assert.equal(moveTarget(1, 0, 4), 1);
  assert.equal(moveTarget(1, 1, 4), null);
  assert.equal(moveTarget(1, 2, 4), null);
  assert.equal(moveTarget(1, 3, 4), 3);
  assert.equal(moveTarget(1, 4, 4), 4);
  assert.equal(moveTarget(3, 0, 4), 1);
  assert.equal(moveTarget(3, 4, 4), null);
  assert.equal(moveTarget(0, 99, 4), 4);
});

test("a frozen track's strip shows it", () => {
  const list = strips({ tracks: [t("bass", { frozen: "bass_frozen" }), t("lead")] } as SongFile);
  assert.equal(list.find((s) => s.name === "bass")!.frozen, true);
  assert.equal(list.find((s) => s.name === "lead")!.frozen, false);
});

test("the stored listening level is read back, and anything else is 0 dB", () => {
  assert.equal(parseListen("-12.5"), -12.5);
  assert.equal(parseListen("0"), 0);
  assert.equal(parseListen("3"), 3);
  assert.equal(parseListen(null), 0);
  assert.equal(parseListen(""), 0);
  assert.equal(parseListen("loud"), 0);
  assert.equal(parseListen("40"), FADER_MAX_DB, "no louder than the top of the fader");
  assert.equal(parseListen("-200"), -120, "silent");
});

// ------------------------------------------------------------------ the instrument slot

const instSong: SongFile = {
  plugins: {
    s1: { name: "Synth", id: "builtin:synth", format: "builtin", preset: "Glass pad", params: [{ id: 2, name: "A table", value: 3 }] },
    s2: { name: "Synth", id: "builtin:synth", format: "builtin" },
    d1: { name: "Drum sampler", id: "builtin:drums", format: "builtin", samples: ["kick"] },
    m1: { name: "Sampler", id: "builtin:sampler", format: "builtin", samples: ["choir"] },
    m2: { name: "Sampler", id: "builtin:sampler", format: "builtin" },
    v1: { name: "Surge XT", id: "vst3:ABC", format: "vst3" },
    v2: { format: "clap" },
    n1: { name: "Grand piano", id: "builtin:grand_piano", format: "builtin" },
  },
  tracks: [
    t("pad", { instrument: "s1" }), t("bass", { instrument: "s2" }), t("beat", { instrument: "d1" }), t("vox", { instrument: "m1" }),
    t("chop", { instrument: "m2" }), t("keys", { instrument: "v1" }), t("odd", { instrument: "v2" }), t("loop"),
    t("piano", { instrument: "n1" }), t("stack", { layer: [{ track: "pad" }] }), t("bus", { kind: "group" }), t("verb", { kind: "return" }),
  ],
};

test("the instrument slot shows the instrument and its preset or sample", () => {
  assert.deepEqual(instSlot(instSong, "pad"), { kind: "synth", name: "Synth", detail: "Glass pad" });
  assert.deepEqual(instSlot(instSong, "bass"), { kind: "synth", name: "Synth", detail: "Default" }, "no preset");
  assert.deepEqual(instSlot(instSong, "beat"), { kind: "drums", name: "Drums", detail: "" });
  assert.deepEqual(instSlot(instSong, "vox"), { kind: "sampler", name: "Sampler", detail: "choir" });
  assert.deepEqual(instSlot(instSong, "chop"), { kind: "sampler", name: "Sampler", detail: "" }, "no sample yet");
  assert.deepEqual(instSlot(instSong, "keys"), { kind: "plugin", name: "Surge XT", detail: "" });
  assert.deepEqual(instSlot(instSong, "odd"), { kind: "plugin", name: "v2", detail: "" }, "a plugin with no name shows its key");
  const piano = instSlot(instSong, "piano")!;
  assert.deepEqual(piano, { kind: "instrument", name: "Grand piano", detail: "" }, "an instrument by name");
  assert.equal(slotAction(piano), "instrument panel");
});

test("a track that plays samples, a layer track, a group and a return have no slot", () => {
  assert.equal(instSlot(instSong, "loop"), null);
  assert.equal(instSlot(instSong, "stack"), null);
  assert.equal(instSlot(instSong, "nope"), null);
  assert.equal(instSlot(null, "pad"), null);
  const list = strips(instSong);
  const of = (n: string) => list.find((s) => s.name === n)!;
  assert.equal(of("pad").inst?.detail, "Glass pad");
  for (const n of ["loop", "stack", "bus", "verb", "Master"]) assert.equal(of(n).inst, null, n);
});

test("a click on the slot opens the synth window, the plugin window or the instrument panel", () => {
  const act = (n: string) => slotAction(instSlot(instSong, n)!);
  assert.equal(act("pad"), "synth window");
  assert.equal(act("keys"), "plugin window");
  assert.equal(act("beat"), "instrument panel");
  assert.equal(act("vox"), "instrument panel");
});

test("every strip keeps the same room for the slot, so the parts under it line up", () => {
  assert.equal(slotSpace(strips(instSong)), "wave", "a synth's picture sets the height");
  assert.equal(slotSpace(strips({ ...instSong, tracks: [t("beat", { instrument: "d1" }), t("loop")] })), "row");
  assert.equal(slotSpace(strips({ tracks: [t("loop"), t("bus", { kind: "group" })] })), "none", "no strip has an instrument");
  assert.equal(slotSpace([]), "none");
});

test("the slot follows the song: a new preset, a new instrument, undo", () => {
  const withPreset = (preset: string | undefined, instrument = "s1"): SongFile => ({
    ...instSong, plugins: { ...instSong.plugins, s1: { ...instSong.plugins!.s1, preset } }, tracks: [t("pad", { instrument })],
  });
  assert.equal(strips(withPreset("Glass pad"))[0].inst?.detail, "Glass pad");
  assert.equal(strips(withPreset("Warm bass"))[0].inst?.detail, "Warm bass");
  assert.equal(strips(withPreset(undefined))[0].inst?.detail, "Default");
  assert.equal(strips(withPreset("Glass pad", "d1"))[0].inst?.name, "Drums");
  assert.equal(strips(withPreset("Glass pad", ""))[0].inst, null);
});

const synthInfo = (presetShape: number): Info => {
  const names = Object.values(OSC_A);
  const params = names.map((name, id) => ({ id, name, unit: "", min: 0, max: 1, default: 0.5, steps: 0, group: "Osc A" }));
  // the preset sets the shape (id 1) and leaves the rest at their defaults
  const values = params.map((p) => p.default);
  values[1] = presetShape;
  return { params, presets: [], values };
};

test("oscillator A's values: set on the track, else the preset's, else the default", () => {
  // the song sets id 2 (A table, here) to 3; the preset's shape is 1
  const o = oscA(instSong, "pad", synthInfo(1));
  assert.deepEqual(o, { mode: 0.5, shape: 1, table: 3, pos: 0.5, pw: 0.5 });
  assert.equal(oscA(instSong, "beat", synthInfo(1)), null, "not a synth");
  assert.equal(oscA(instSong, "pad", { params: [], presets: [], values: [] }), null, "no such parameters");
});

test("the wave picture draws the cycle twice across the box, +1 at the top", () => {
  const d = wavePath([0, 1, 0, -1], 120, 30);
  const pts = d.slice(1).split("L").map((p) => p.split(" ").map(Number));
  assert.equal(pts.length, 9);
  assert.deepEqual(pts[0], [0, 15]);
  assert.deepEqual(pts[1], [15, 3]);
  assert.deepEqual(pts[3], [45, 27]);
  assert.deepEqual(pts[8], [120, 15]);
  assert.equal(wavePath([], 120, 30), "");
  assert.ok(!wavePath([5, -5], 120, 30).includes("NaN"));
  assert.deepEqual(wavePath([5, -5], 120, 30, 1).slice(1).split("L").map((p) => Number(p.split(" ")[1])), [3, 27, 3], "values past -1..1 stay in the box");
});
