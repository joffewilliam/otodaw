// Tests for audio and MIDI files dropped from Explorer on the playlist (src/playlist/model.ts,
// "files dropped from Explorer"): what a drop is, each clip's length, which track each file lands
// on, and the whole drop through the Rust model (daw-rs) as one batch and one undo step.
// Run: npm test (needs `cargo build --release -p music-songrender --bin daw-rs-rust`).
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import * as M from "../src/playlist/model.ts";
import type { Song } from "../src/playlist/model.ts";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, "../..");
const exe = path.join(repo, "editor/target/release", process.platform === "win32" ? "daw-rs-rust.exe" : "daw-rs-rust");

const tr = (name: string) => ({ name, kind: "track", group: "", volume_db: 0, pan: 0, mute: false });
const song = (bpm = 120): Song => ({ song: { name: "t", bpm, key: "C minor", bars: 16, sections: [] }, tracks: [tr("kick"), tr("bass")], clips: [] });

test("a drop is audio, one MIDI file, or something else", () => {
  assert.equal(M.dropKind(["C:\\a\\x.wav", "C:\\a\\Y.MP3", "d/z.flac", "w.ogg", "v.aiff", "u.aif"]), "audio");
  assert.equal(M.dropKind(["C:\\a\\song.mid"]), "midi");
  assert.equal(M.dropKind(["C:\\a\\song.MIDI"]), "midi");
  assert.equal(M.dropKind(["a.mid", "b.mid"]), "other");
  assert.equal(M.dropKind(["a.wav", "b.mid"]), "other");
  assert.equal(M.dropKind(["C:\\songs\\x.song.toml"]), "other");
  assert.equal(M.dropKind([]), "other");
});

test("a dropped clip lasts the sample, rounded up to the snap step", () => {
  // 1.1 s at 120 BPM is 2.2 beats: 2.25 on quarter beats, 3 on beats, 4 on bars
  assert.equal(M.dropLen(song(), 1.1, 0, "1/4"), 2.25);
  assert.equal(M.dropLen(song(), 1.1, 0, "beat"), 3);
  assert.equal(M.dropLen(song(), 1.1, 0, "bar"), 4);
  // the tempo where it lands: 150 BPM from bar 5
  const s = { ...song(), tempo: [{ bar: 5, bpm: 150 }] };
  assert.equal(M.dropLen(s, 1.2, 16, "beat"), 3);
  assert.equal(M.dropLen(song(), null, 0, "beat"), 4);
});

test("files go on the track under the drop and the ones below, then on new tracks", () => {
  const files: M.Imported[] = [
    { name: "loop_a", line: 'sample loop_a "samples/Loop A.wav"', seconds: 2 },
    { name: "kick", line: "sample kick samples/kick.wav", seconds: 0.5 },
    { name: "kick_2", line: "sample kick_2 samples/kick_2.wav", seconds: 0.5 },
  ];
  // dropped on bass at bar 3 beat 2: the first on bass, the others on new tracks (a name that
  // is taken gets a number)
  assert.deepEqual(M.fileDropLines(song(), files, ["bass"], 9, "beat"), [
    'sample loop_a "samples/Loop A.wav"',
    "sample kick samples/kick.wav",
    "sample kick_2 samples/kick_2.wav",
    "clip bass 3:2 loop_a beats=4",
    "track add kick_2",
    "clip kick_2 3:2 kick beats=1",
    "track add kick_2_2",
    "clip kick_2_2 3:2 kick_2 beats=1",
  ]);
  // dropped on kick with bass below: one file each
  const two = M.fileDropLines(song(), files.slice(0, 2), ["kick", "bass"], 0, "beat");
  assert.deepEqual(two.slice(2), ["clip kick 1 loop_a beats=4", "clip bass 1 kick beats=1"]);
  // below the last track: every file gets a new track
  const below = M.fileDropLines(song(), files.slice(0, 1), [], 0, "bar");
  assert.deepEqual(below, ['sample loop_a "samples/Loop A.wav"', "track add loop_a", "clip loop_a 1 loop_a beats=4"]);
});

// ------------------------------------------------------------------ through daw-rs
/// A mono 16-bit WAV of a sine at -20 dBFS.
function wav(file: string, seconds: number) {
  const sr = 48000, n = Math.round(seconds * sr);
  const b = Buffer.alloc(44 + n * 2);
  b.write("RIFF", 0); b.writeUInt32LE(36 + n * 2, 4); b.write("WAVE", 8); b.write("fmt ", 12);
  b.writeUInt32LE(16, 16); b.writeUInt16LE(1, 20); b.writeUInt16LE(1, 22); b.writeUInt32LE(sr, 24);
  b.writeUInt32LE(sr * 2, 28); b.writeUInt16LE(2, 32); b.writeUInt16LE(16, 34); b.write("data", 36); b.writeUInt32LE(n * 2, 40);
  for (let i = 0; i < n; i++) b.writeInt16LE(Math.round(0.1 * 32767 * Math.sin((2 * Math.PI * 220 * i) / sr)), 44 + i * 2);
  fs.writeFileSync(file, b);
}

test("a drop of two files is one batch through daw-rs and one undo step", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "filedrop-"));
  try {
    const proj = path.join(dir, "t");
    fs.mkdirSync(path.join(proj, "samples"), { recursive: true });
    const file = path.join(proj, "t.song.toml");
    const settings = path.join(dir, "settings.toml");
    fs.writeFileSync(settings, `tools = ${JSON.stringify(path.join(dir, "tools").replace(/\\/g, "/"))}\nreports = ${JSON.stringify(path.join(dir, "reports").replace(/\\/g, "/"))}\n`);
    const run = (lines: string[]) => {
      const r = spawnSync(exe, ["--who", "user", file, "-"], { input: lines.join("\n") + "\n", encoding: "utf8", env: { ...process.env, MUSIC_SETTINGS: settings, MUSIC_CODE: repo } });
      assert.equal(r.status, 0, `the lines failed:\n${lines.join("\n")}\n---\n${r.stdout}${r.stderr}`);
      return r.stdout;
    };
    run(['new key="C minor" bpm=120 bars=16 genre=riddim', "track add kick"]);
    // what project_import_lines gives for the two files it copied into samples/
    wav(path.join(proj, "samples", "Tone A.wav"), 1.1);
    wav(path.join(proj, "samples", "tone_b.wav"), 0.5);
    const files: M.Imported[] = [
      { name: "tone_a", line: 'sample tone_a "samples/Tone A.wav"', seconds: 1.1 },
      { name: "tone_b", line: "sample tone_b samples/tone_b.wav", seconds: 0.5 },
    ];
    const before = fs.readFileSync(file, "utf8");
    const s: Song = { song: { name: "t", bpm: 120, key: "C minor", bars: 16, sections: [] }, tracks: [tr("kick")], clips: [] };
    run(M.fileDropLines(s, files, ["kick"], 8, "beat"));
    const text = fs.readFileSync(file, "utf8");
    assert.match(text, /\[samples\.tone_a\]/);
    assert.match(text, /\[samples\.tone_b\]/);
    assert.match(text, /\[\[tracks\]\]\nname = "tone_b"/);
    assert.match(text, /\[\[clips\]\]\ntrack = "kick"\nbars = \[3, 3\]\nsample = "tone_a"\n(.*\n)*?beats = 3/);
    assert.match(text, /\[\[clips\]\]\ntrack = "tone_b"\nbars = \[3, 3\]\nsample = "tone_b"\n(.*\n)*?beats = 1/);
    // daw-rs runs each line as its own step; the window sends them in one `edit` call, which the
    // session makes one undo step (core/src/session/tests.rs, a_user_batch_is_one_undo_step...)
    const lines = M.fileDropLines(s, files, ["kick"], 8, "beat");
    run([`undo ${lines.length}`]);
    assert.equal(fs.readFileSync(file, "utf8"), before);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
