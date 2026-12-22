// Tests for the take list and comping on the playlist (src/playlist/model.ts, "takeGroups",
// "takeLine" and "compLine"): the groups and takes read from the song, the lines a pick and a
// comp send, and the same lines through the Rust model (daw-rs).
// Run: npm test (needs `cargo build --release -p music-songrender --bin daw-rs-rust`).
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import * as M from "../src/playlist/model.ts";
import type { Clip, Song } from "../src/playlist/model.ts";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, "../..");
const exe = path.join(repo, "editor/target/release", process.platform === "win32" ? "daw-rs-rust.exe" : "daw-rs-rust");

const tr = (name: string) => ({ name, kind: "track", group: "", volume_db: 0, pan: 0, mute: false });
const clip = (o: Partial<Clip>): Clip => ({
  track: "vox", bars: [2, 3], sample: "take", beat: 1, beats: 8, notes: null, start: 0, loop: false, reverse: false, gain_db: 0, fade_in_ms: 0, fade_out_ms: 0, ...o,
});
const song = (clips: Clip[]): Song => ({
  song: { name: "t", bpm: 120, key: "C minor", bars: 16, sections: [] }, tracks: [tr("vox"), tr("kick")], clips,
});
// three passes over bars 2-3; the last one plays, as a recording leaves them
const passes = () => [
  clip({ take_group: "vox_rec1", take: 1, mute: true }),
  clip({ take_group: "vox_rec1", take: 2, mute: true }),
  clip({ take_group: "vox_rec1", take: 3 }),
];

test("takes are read from the clips of a group, with the places each plays", () => {
  const g = M.takeGroups(song([...passes(), clip({ bars: [6, 6], beats: 2 })]), "vox");
  assert.equal(g.length, 1);
  assert.equal(g[0].group, "vox_rec1");
  assert.deepEqual(g[0].takes.map((t) => [t.take, t.plays]), [[1, []], [2, []], [3, [[4, 12]]]]);
  assert.deepEqual(M.takeGroups(song(passes()), "kick"), []);
});

test("the pieces of a comp join where they touch, and a whole pick is known", () => {
  const s = song([
    clip({ take_group: "g", take: 1, beats: 4 }),
    clip({ take_group: "g", take: 2, bars: [3, 3], beats: 4 }),
    clip({ take_group: "g", take: 1, bars: [3, 3], beats: 4, mute: true }),
    clip({ take_group: "g", take: 2, beats: 4, mute: true }),
  ]);
  const [g] = M.takeGroups(s, "vox");
  assert.deepEqual(g.takes.map((t) => t.plays), [[[4, 8]], [[8, 12]]]);
  assert.deepEqual(M.takeRange(s, g), [4, 12]);
  assert.equal(M.takeIsPicked(s, g, 1), false);
  const [p] = M.takeGroups(song(passes()), "vox");
  assert.equal(M.takeIsPicked(song(passes()), p, 3), true);
  assert.equal(M.takeIsPicked(song(passes()), p, 1), false);
});

test("a pick and a comp are one clip take line each", () => {
  const [g] = M.takeGroups(song(passes()), "vox");
  assert.equal(M.takeLine(g, 2), "clip take vox vox_rec1 2");
  assert.equal(M.compLine(g, 1, 4, 8), "clip take vox vox_rec1 1 2 to 3");
  assert.equal(M.compLine(g, 1, 5.5, 8), "clip take vox vox_rec1 1 2:2.5 to 3");
  assert.equal(M.takeLine({ ...g, track: "lead vox", group: "a b" }, 1), 'clip take "lead vox" "a b" 1');
});

test("the lines pick and comp through the Rust model, each one undo step", { skip: !fs.existsSync(exe) && "daw-rs is not built" }, () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "takes-"));
  try {
    const file = path.join(dir, "t.song.toml");
    const settings = path.join(dir, "settings.toml");
    fs.writeFileSync(settings, `tools = ${JSON.stringify(path.join(dir, "tools").replace(/\\/g, "/"))}\nreports = ${JSON.stringify(path.join(dir, "reports").replace(/\\/g, "/"))}\n`);
    const run = (lines: string[]) => {
      const r = spawnSync(exe, ["--who", "user", file, "-"], { input: lines.join("\n") + "\n", encoding: "utf8", env: { ...process.env, MUSIC_SETTINGS: settings, MUSIC_CODE: repo } });
      assert.equal(r.status, 0, `the lines failed:\n${lines.join("\n")}\n---\n${r.stdout}${r.stderr}`);
      return r.stdout;
    };
    const wav = path.join(dir, "tone.wav").replace(/\\/g, "/");
    const sr = 48000, n = sr, b = Buffer.alloc(44 + n * 2);
    b.write("RIFF", 0); b.writeUInt32LE(36 + n * 2, 4); b.write("WAVE", 8); b.write("fmt ", 12);
    b.writeUInt32LE(16, 16); b.writeUInt16LE(1, 20); b.writeUInt16LE(1, 22); b.writeUInt32LE(sr, 24);
    b.writeUInt32LE(sr * 2, 28); b.writeUInt16LE(2, 32); b.writeUInt16LE(16, 34); b.write("data", 36); b.writeUInt32LE(n * 2, 40);
    for (let i = 0; i < n; i++) b.writeInt16LE(Math.round(0.1 * 32767 * Math.sin((2 * Math.PI * 220 * i) / sr)), 44 + i * 2);
    fs.writeFileSync(wav, b);
    run([
      'new key="C minor" bpm=120 bars=16 genre=riddim', `sample take "${wav}"`, "track add vox",
      "clip vox 2 take beats=8 take=vox_rec1:1 mute", "clip vox 2 take beats=8 take=vox_rec1:2 mute", "clip vox 2 take beats=8 take=vox_rec1:3",
    ]);
    const [g] = M.takeGroups(song(passes()), "vox");
    const start = fs.readFileSync(file, "utf8");
    run([M.takeLine(g, 2)]);
    const picked = fs.readFileSync(file, "utf8");
    assert.notEqual(picked, start);
    const out = run([M.compLine(g, 1, 4, 8, M.PLAIN), "clip take vox vox_rec1"]);
    assert.match(out, /take 1: plays 2 to 3/);
    assert.match(out, /take 2: plays 3 to 4/);
    run(["undo"]);
    assert.equal(fs.readFileSync(file, "utf8"), picked);
    run(["undo"]);
    assert.equal(fs.readFileSync(file, "utf8"), start);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
