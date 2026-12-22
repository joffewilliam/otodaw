// Tests for the playlist under tempo changes and time signatures: the row above the ruler
// (src/playlist/marks.ts) and clip places, snapping and moves (src/playlist/model.ts) with a
// song's timing. The command lines run through the Rust model (daw-rs) on a scratch copy of
// riddim_01. Needs daw-rs: `cargo build --release -p music-songrender --bin daw-rs-rust` in editor/. Run: npm test.
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import * as M from "../src/playlist/model.ts";
import * as K from "../src/playlist/marks.ts";
import { Timing } from "../src/playlist/timing.ts";
import type { Clip, Song } from "../src/playlist/model.ts";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, "../..");
const exe = path.join(repo, "editor/target/release", process.platform === "win32" ? "daw-rs-rust.exe" : "daw-rs-rust");

/// The song line, clips, tempo changes, signatures and markers of a song file.
function readSong(file: string): Song {
  const tables: { kind: string; kv: Record<string, any> }[] = [];
  let cur: { kind: string; kv: Record<string, any> } | null = null;
  for (const line of fs.readFileSync(file, "utf8").split(/\r?\n/)) {
    const h = line.match(/^\[\[?([a-z_.]+)\]\]?$/);
    if (h) {
      cur = { kind: h[1], kv: {} };
      tables.push(cur);
      continue;
    }
    const m = line.match(/^([A-Za-z_]+) = (.*)$/);
    if (!m || !cur) continue;
    const v = m[2];
    cur.kv[m[1]] = v.startsWith('"') ? JSON.parse(v) : v === "true" || v === "false" ? v === "true" : /^\[[\d, ]+\]$/.test(v) ? JSON.parse(v) : /^-?[\d.]+$/.test(v) ? Number(v) : v;
  }
  const info = tables.find((t) => t.kind === "song")!.kv;
  const of = (kind: string) => tables.filter((t) => t.kind === kind).map((t) => t.kv);
  const clips: Clip[] = of("clips").map((k) => ({
    track: k.track, bars: k.bars, sample: k.sample, beat: k.beat ?? 1, beats: k.beats ?? null, notes: k.notes ?? null, start: k.start ?? 0,
    loop: k.loop ?? false, reverse: k.reverse ?? false, gain_db: k.gain_db ?? 0, fade_in_ms: k.fade_in_ms ?? 2, fade_out_ms: k.fade_out_ms ?? 2,
  }));
  const tracks = of("tracks").map((k) => ({ name: k.name, kind: k.kind ?? "track", group: k.group ?? "", volume_db: 0, pan: 0, mute: false }));
  return {
    song: { name: String(info.name), bpm: Number(info.bpm), key: String(info.key ?? ""), bars: Number(info.bars), sections: [] },
    tracks, clips,
    tempo: of("tempo").map((k) => ({ bar: k.bar, bpm: k.bpm, ...(k.ramp ? { ramp: true } : {}) })),
    signature: of("signature").map((k) => ({ bar: k.bar, num: k.num, den: k.den })),
    marker: of("marker").map((k) => ({ bar: k.bar, name: k.name })),
  };
}

function scratch(): { run: (lines: string[]) => string; song: () => Song } {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "marks-"));
  const proj = path.join(dir, "riddim_01");
  fs.mkdirSync(proj);
  const file = path.join(proj, "riddim_01.song.toml");
  fs.copyFileSync(path.join(repo, "tools/music/songs/riddim_01.song.toml"), file);
  const settings = path.join(dir, "settings.toml");
  fs.writeFileSync(settings, `tools = ${JSON.stringify(path.join(dir, "tools").replace(/\\/g, "/"))}\nreports = ${JSON.stringify(path.join(dir, "reports").replace(/\\/g, "/"))}\n`);
  const run = (lines: string[]) => {
    const r = spawnSync(exe, ["--who", "user", file, "-"], { input: lines.join("\n") + "\n", encoding: "utf8", env: { ...process.env, MUSIC_SETTINGS: settings, MUSIC_CODE: repo } });
    assert.equal(r.status, 0, `the lines failed:\n${lines.join("\n")}\n---\n${r.stdout}${r.stderr}`);
    return r.stdout;
  };
  return { run, song: () => readSong(file) };
}

const songWith = (extra: Partial<Song>): Song => ({
  song: { name: "t", bpm: 120, key: "", bars: 32, sections: [] }, tracks: [], clips: [], ...extra,
});

test("the row lists changes and markers by bar and lays them side by side", () => {
  const s = songWith({ tempo: [{ bar: 9, bpm: 150 }], signature: [{ bar: 9, num: 7, den: 8 }, { bar: 3, num: 3, den: 4 }], marker: [{ bar: 9, name: "Drop" }] });
  const list = K.items(s);
  assert.deepEqual(list.map((it) => `${it.kind} ${it.bar} ${it.text}`), ["signature 3 3/4", "tempo 9 150", "signature 9 7/8", "marker 9 Drop"]);
  const boxes = K.layout(list, (b) => b * 10, () => 20);
  assert.deepEqual(boxes.map((b) => b.x), [30, 90, 112, 134]);
  assert.equal(K.itemAt(boxes, 115)?.kind, "signature");
  assert.equal(K.itemAt(boxes, 60), null);
});

test("typed values become command lines, bad ones none", () => {
  assert.equal(K.setLine("tempo", 17, "150"), "tempo 17 150");
  assert.equal(K.setLine("tempo", 17, "87.5 bpm"), "tempo 17 87.5");
  assert.equal(K.setLine("tempo", 17, "20"), null);
  assert.equal(K.setLine("tempo", 1, "150"), null);
  assert.equal(K.setLine("signature", 9, "7/8"), "signature 9 7/8");
  assert.equal(K.setLine("signature", 9, "7/7"), null);
  assert.equal(K.setLine("signature", 9, "x"), null);
  assert.equal(K.setLine("marker", 9, "Big drop"), 'marker 9 "Big drop"');
  assert.equal(K.setLine("marker", 9, " "), null);
  assert.equal(K.removeLine({ kind: "marker", bar: 9, text: "Drop" }), "marker 9 off");
  const s = songWith({ tempo: [{ bar: 9, bpm: 150 }, { bar: 13, bpm: 90 }], marker: [{ bar: 9, name: "Drop" }] });
  const t9 = K.items(s).find((it) => it.kind === "tempo" && it.bar === 9)!;
  assert.equal(K.moveLine(s, t9, 11), "tempo move 9 to 11");
  assert.equal(K.moveLine(s, t9, 13), null);
  assert.equal(K.moveLine(s, t9, 1), null);
  assert.equal(K.moveLine(s, t9, 9), null);
  assert.equal(K.moveLine(s, t9, 33), null);
  assert.equal(K.valueAt(s, "tempo", 10), "150");
  assert.equal(K.valueAt(s, "signature", 10), "4/4");
});

test("places, snapping and point text follow the signatures", () => {
  // bars 1-8 in 4/4 (32 beats), bar 9 on in 7/8 (3.5 beats)
  const t = new Timing(120, [], [{ bar: 9, num: 7, den: 8 }]);
  const c: Clip = { track: "k", bars: [10, 11], sample: "s", beat: 2, beats: null, notes: null, start: 0, loop: false, reverse: false, gain_db: 0, fade_in_ms: 2, fade_out_ms: 2 };
  assert.equal(M.clipStart(c, t), 36.5);
  assert.equal(M.clipLen(c, t), 6);
  assert.equal(M.pointText(35.5, t), "10");
  assert.equal(M.pointText(38.5, t), "10:4");
  assert.equal(M.pointText(38.9999999, t), "11");
  assert.equal(M.barOf(39, t), 11);
  assert.equal(M.snapTo(33.8, "bar", false, t), 32 + 3.5);
  assert.equal(M.snapTo(33.4, "bar", false, t), 32);
  assert.equal(M.snapTo(35.3, "beat", false, t), 35.5);
  assert.equal(M.snapTo(34.9, "beat", false, t), 35);
  assert.equal(M.snapDown(38.2, "beat", false, t), 37.5);
  assert.equal(M.snapDown(38.2, "bar", false, t), 35.5);
  // a steady song keeps the plain grid
  assert.equal(M.snapTo(33.6, "bar"), 32);
  assert.equal(M.pointText(38.5), "10:3.5");
});

test("the row's lines work in the model, each on its own", () => {
  const sc = scratch();
  sc.run([K.setLine("signature", 9, "7/8")!]);
  sc.run([K.setLine("tempo", 17, "150")!]);
  sc.run([K.setLine("marker", 9, "Drop")!]);
  let s = sc.song();
  assert.deepEqual(s.signature, [{ bar: 9, num: 7, den: 8 }]);
  assert.deepEqual(s.tempo, [{ bar: 17, bpm: 150 }]);
  assert.deepEqual(s.marker, [{ bar: 9, name: "Drop" }]);
  for (const it of K.items(s)) sc.run([K.moveLine(s, it, it.bar + 4)!]);
  s = sc.song();
  assert.deepEqual(K.items(s).map((it) => `${it.kind} ${it.bar}`), ["signature 13", "marker 13", "tempo 21"]);
  sc.run([K.setLine("marker", 13, "Big drop")!]);
  assert.deepEqual(sc.song().marker, [{ bar: 13, name: "Big drop" }]);
  for (const it of K.items(sc.song())) sc.run([K.removeLine(it)]);
  s = sc.song();
  assert.deepEqual([s.tempo, s.signature, s.marker], [[], [], []]);
});

test("clip moves and copies land where the window shows them in a 7/8 song", () => {
  const sc = scratch();
  sc.run(["signature 9 7/8", "tempo 13 160"]);
  const s = sc.song();
  const t = M.timingOf(s);
  const i = s.clips.findIndex((c) => c.bars[0] >= 10 && c.bars[0] < 30 && c.notes == null);
  assert.ok(i >= 0);
  const c = s.clips[i], p0 = M.clipStart(c, t), len = M.clipLen(c, t);
  // one bar of 7/8 later, by the bar grid
  const delta = M.snapDelta(p0, 3.4, "bar", false, t);
  sc.run(M.moveLines(s, [i], delta, (tr) => tr));
  const after = sc.song();
  const moved = after.clips.find((x) => x.track === c.track && Math.abs(M.clipStart(x, M.timingOf(after)) - (p0 + delta)) < 1e-6 && x.sample === c.sample);
  assert.ok(moved, `no clip at ${M.pointText(p0 + delta, t)}`);
  assert.ok(Math.abs(M.clipLen(moved!, M.timingOf(after)) - len) < 1e-6);
});

test("a tempo ramp: listed, kept when its BPM changes, and drawn as a slope", () => {
  const song = { song: { bpm: 120, bars: 32 }, tempo: [{ bar: 9, bpm: 100 }, { bar: 17, bpm: 160, ramp: true }] } as unknown as M.Song;
  const tempos = K.items(song).filter((i) => i.kind === "tempo");
  assert.deepEqual(tempos, [{ kind: "tempo", bar: 9, text: "100" }, { kind: "tempo", bar: 17, text: "160", ramp: true }]);
  assert.equal(K.setLine("tempo", 17, "150", true), "tempo 17 150 ramp");
  assert.equal(K.setLine("tempo", 17, "150"), "tempo 17 150");
  assert.equal(K.setLine("signature", 9, "7/8", true), "signature 9 7/8");
  assert.deepEqual(K.slopes(song), [{ from: 9, to: 17, bpm0: 100, bpm1: 160 }]);
  // the first change ramps from bar 1 at the song BPM
  assert.deepEqual(K.slopes({ ...song, tempo: [{ bar: 5, bpm: 90, ramp: true }] } as unknown as M.Song), [{ from: 1, to: 5, bpm0: 120, bpm1: 90 }]);
  assert.deepEqual(K.slopes({ ...song, tempo: [{ bar: 5, bpm: 90 }] } as unknown as M.Song), []);
  // the box for a new change starts at the tempo there, half way up the ramp at bar 13
  assert.equal(K.valueAt(song, "tempo", 13), "130");
});

test("the ramp switch: one line turns a tempo change's ramp on and off, one undo step each", () => {
  const sc = scratch();
  sc.run(["tempo 9 100", "tempo 17 160"]);
  const at17 = () => K.items(sc.song()).find((i) => i.kind === "tempo" && i.bar === 17)!;
  assert.equal(K.rampLine(at17()), "tempo 17 160 ramp");
  sc.run([K.rampLine(at17())!]);
  assert.deepEqual(sc.song().tempo, [{ bar: 9, bpm: 100 }, { bar: 17, bpm: 160, ramp: true }]);
  assert.deepEqual(K.slopes(sc.song()), [{ from: 9, to: 17, bpm0: 100, bpm1: 160 }]);
  assert.equal(K.rampLine(at17()), "tempo 17 160");
  sc.run([K.rampLine(at17())!]);
  assert.deepEqual(sc.song().tempo, [{ bar: 9, bpm: 100 }, { bar: 17, bpm: 160 }]);
  sc.run(["undo"]);
  assert.deepEqual(sc.song().tempo, [{ bar: 9, bpm: 100 }, { bar: 17, bpm: 160, ramp: true }]);
  sc.run(["undo"]);
  assert.deepEqual(sc.song().tempo, [{ bar: 9, bpm: 100 }, { bar: 17, bpm: 160 }]);
  // a BPM with decimals is kept as it is
  sc.run(["tempo 13 87.25"]);
  sc.run([K.rampLine(K.items(sc.song()).find((i) => i.kind === "tempo" && i.bar === 13)!)!]);
  assert.deepEqual(sc.song().tempo.find((t) => t.bar === 13), { bar: 13, bpm: 87.25, ramp: true });
  // signatures and markers have no ramp
  assert.equal(K.rampLine({ kind: "signature", bar: 9, text: "7/8" }), null);
  assert.equal(K.rampLine({ kind: "marker", bar: 9, text: "Drop" }), null);
});
