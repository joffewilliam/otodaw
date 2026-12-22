// Pattern clips on the playlist: each gesture's command line runs through the Rust model (daw-rs) on
// a scratch song and changes what the gesture shows; the preview shows what the clip plays.
// Needs daw-rs: `cargo build --release -p music-songrender --bin daw-rs-rust` in editor/ (the test fails without it).
// Run: npm run test:model.
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import * as M from "../src/playlist/model.ts";
import * as R from "../src/rack/rack_model.ts";
import type { Clip, Song } from "../src/playlist/model.ts";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, "../..");
const exe = path.join(repo, "editor/target/release", process.platform === "win32" ? "daw-rs-rust.exe" : "daw-rs-rust");

const PATTERN: R.Pattern = {
  name: "p", bars: 1, step: "1/4", swing: 50, placed: [],
  rows: [{ track: "a", sample: "k", steps: "x - x -" }],
  notes: [{ track: "n", sample: "k", notes: "1 . - 5," }],
};

const SONG = `[song]
name = "pc"
bpm = 120.0
key = "C minor"
bars = 16

[samples.k]
from = "kick_56"

[[tracks]]
name = "a"

[[tracks]]
name = "n"

[[tracks]]
name = "lane"

[[patterns]]
name = "p"
bars = 1
step = "1/4"
rows = [
  { track = "a", sample = "k", steps = "x - x -" },
]
notes = [
  { track = "n", sample = "k", notes = "1 . - 5," },
]
`;

/// The clips of a song file, with the keys these checks read.
function readClips(text: string): Clip[] {
  const out: Clip[] = [];
  let cur: Record<string, any> | null = null;
  for (const line of text.split(/\r?\n/)) {
    if (/^\[/.test(line)) {
      cur = line === "[[clips]]" ? {} : null;
      if (cur) out.push(cur as Clip);
      continue;
    }
    const m = line.match(/^([a-z_]+) = (.*)$/);
    if (m && cur) cur[m[1]] = JSON.parse(m[2]);
  }
  return out.map((k: any) => ({
    track: k.track, bars: k.bars, sample: k.sample ?? "", beat: k.beat ?? 1, beats: k.beats ?? null, notes: k.notes ?? null, start: k.start ?? 0,
    loop: k.loop ?? false, reverse: false, gain_db: 0, fade_in_ms: 2, fade_out_ms: 2, pattern: k.pattern, pattern_start: k.pattern_start, mute: k.mute ?? false,
  }));
}

function scratch() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "patclips-"));
  const proj = path.join(dir, "pc");
  fs.mkdirSync(proj);
  const file = path.join(proj, "pc.song.toml");
  fs.writeFileSync(file, SONG);
  const settings = path.join(dir, "settings.toml");
  fs.writeFileSync(settings, `tools = ${JSON.stringify(path.join(dir, "tools").replace(/\\/g, "/"))}\nreports = ${JSON.stringify(path.join(dir, "reports").replace(/\\/g, "/"))}\n`);
  const run = (lines: (string | null)[]) => {
    const list = lines.filter((l): l is string => l != null);
    assert.ok(list.length, "the gesture wrote no line");
    const r = spawnSync(exe, ["--who", "user", file, "-"], { input: list.join("\n") + "\n", encoding: "utf8", env: { ...process.env, MUSIC_SETTINGS: settings, MUSIC_CODE: repo } });
    assert.equal(r.status, 0, `the lines failed:\n${list.join("\n")}\n---\n${r.stdout}${r.stderr}`);
    return r.stdout;
  };
  const song = (): Song => ({
    song: { name: "pc", bpm: 120, key: "C minor", bars: 16, sections: [] },
    tracks: ["a", "n", "lane"].map((name) => ({ name, kind: "track", group: "", volume_db: 0, pan: 0, mute: false })),
    clips: readClips(fs.readFileSync(file, "utf8")),
    patterns: [PATTERN],
  }) as Song;
  return { run, song, file };
}

test("paint, move, copy, trim and delete a pattern clip", () => {
  const s = scratch();
  // paint at bar 3 for two passes
  s.run([M.addLine(M.patternBrush(s.song(), "lane", "p"), "lane", 8, undefined, 8)]);
  let c = s.song().clips[0];
  assert.deepEqual([c.pattern, c.bars[0], c.beats, c.loop], ["p", 3, 8, true]);
  assert.equal(M.patternBeats(s.song(), "p"), 4);
  // move two bars later
  s.run(M.moveLines(s.song(), [0], 8, (t) => t));
  c = s.song().clips[0];
  assert.equal(M.clipStart(c), 16);
  assert.equal(c.pattern, "p");
  // right edge: 8 beats down to 6
  s.run([M.trimRightLine(s.song(), 0, 22)]);
  assert.equal(s.song().clips[0].beats, 6);
  // left edge one beat in: the clip starts on beat 1 of the pattern and is a beat shorter
  s.run(M.trimLeftLines(s.song(), 0, 1));
  c = s.song().clips[0];
  assert.deepEqual([M.clipStart(c), c.beats, c.pattern_start], [17, 5, 1]);
  // and back out
  s.run(M.trimLeftLines(s.song(), 0, -1));
  c = s.song().clips[0];
  assert.deepEqual([M.clipStart(c), c.beats, c.pattern_start ?? 0], [16, 6, 0]);
  // a copy, then remove the first
  s.run(M.moveLines(s.song(), [0], 16, (t) => t, true));
  assert.deepEqual(s.song().clips.map((x) => [M.clipStart(x), x.pattern]), [[16, "p"], [32, "p"]]);
  s.run(M.removeLines(s.song(), [0]));
  assert.deepEqual(s.song().clips.map((x) => M.clipStart(x)), [32]);
});

test("a time copy keeps the pattern of the clip", () => {
  const s = scratch();
  s.run(["pattern clip p lane 3-4 loop"]);
  const copied = M.copiedOfTime(s.run(["time clips 3 to 5"]));
  assert.ok(copied);
  assert.equal(copied.clips.length, 1);
  assert.equal(copied.clips[0].clip.pattern, "p");
  s.run([M.addLine(copied.clips[0].clip, "lane", 32, undefined, copied.clips[0].beats)]);
  assert.deepEqual(s.song().clips.map((x) => [M.clipStart(x), x.pattern, x.loop]), [[8, "p", true], [32, "p", true]]);
});

test("the gestures of audio clips write nothing for a pattern clip", () => {
  const s = scratch();
  s.run(["pattern clip p lane 1-2 loop", "pattern clip p lane 3-4"]);
  const song = s.song();
  assert.equal(M.stretchLine(song, 0, "right", 12), null);
  assert.equal(M.fadeLine(song, 0, "in", 50), null);
  assert.equal(M.gainLine(song, 0, -3), null);
  assert.deepEqual(M.crossfadeLines(song, [0], 2, (t) => t), []);
});

test("the pattern clip menu's items run through the model", async () => {
  const CM = await import("../src/playlist/clip_menu_model.ts");
  const s = scratch();
  s.run(["pattern clip p lane 3-4"]);
  // Loop on, then off
  s.run(CM.loopLines(s.song(), 0));
  assert.equal(s.song().clips[0].loop, true);
  s.run(CM.loopLines(s.song(), 0));
  assert.equal(s.song().clips[0].loop, false);
  s.run(CM.loopLines(s.song(), 0));
  assert.equal(s.song().clips[0].loop, true);
  // Split at the middle: two clips of the pattern
  s.run(CM.splitLines(s.song(), 0, 0));
  assert.equal(s.song().clips.length, 2);
  // Duplicate adds a clip, Delete takes one away
  s.run(CM.duplicateClipLines(s.song(), 1, "bar"));
  assert.equal(s.song().clips.length, 3);
  s.run(CM.deleteLines(s.song(), 2));
  assert.equal(s.song().clips.length, 2);
  // Make unique gives the clip a pattern of its own
  const before = s.song().clips.map((c) => c.pattern);
  s.run(CM.uniqueLines(s.song(), 1));
  const after = s.song().clips.map((c) => c.pattern);
  assert.equal(after[0], before[0]);
  assert.notEqual(after[1], before[1]);
});

/// The marks of the note lane (low) or the row lane, in time order; drawing order does not matter.
const marks = (m: M.PatternMark[], low: boolean) => m.filter((x) => (x.y < 0.6) === low).map((x) => [x.at, x.len]).sort((a, b) => a[0] - b[0]);

test("the preview shows the hits and notes the clip plays, through trim and repeat", () => {
  const s = scratch();
  const song = s.song();
  const clip = (extra: Partial<Clip>) => ({ ...M.patternBrush(song, "lane", "p"), loop: false, ...extra }) as Clip;
  // one pass
  let m = M.patternPreview(song, clip({}), 4);
  assert.deepEqual(marks(m, false).map((x) => x[0]), [0, 2]);
  assert.deepEqual(marks(m, true), [[0, 2], [3, 1]]);
  // no loop stops after the pass, whatever the length
  m = M.patternPreview(song, clip({}), 12);
  assert.deepEqual(marks(m, false).map((x) => x[0]), [0, 2]);
  // from the pattern's beat 1, looped for six beats: the note held over the left edge shows from
  // its edge; the hit before the edge does not show
  m = M.patternPreview(song, clip({ pattern_start: 1, loop: true }), 6);
  assert.deepEqual(marks(m, false).map((x) => x[0]), [1, 3, 5]);
  assert.deepEqual(marks(m, true), [[0, 1], [2, 1], [3, 2]]);
});

test("a track takes notes in a pattern, and gives them back", () => {
  const s = scratch();
  s.run([R.dropNotesLine("p", "n")]);
  assert.doesNotMatch(fs.readFileSync(s.file, "utf8"), /notes = \[/);
  s.run([R.notesLine("p", "n", "k")]);
  assert.match(fs.readFileSync(s.file, "utf8"), /\{ track = "n", sample = "k", notes = "[^"]*" \}/);
  const rack = { name: "pc", bpm: 120, bars: 16, tempo: [], signature: [], clips: [], patterns: [], samples: [] };
  const track = (name: string, more: object) => ({ name, kind: "track", group: "", volume_db: 0, pan: 0, mute: false, ...more });
  const tracks = [track("syn", { instrument: "x" }), track("n", { instrument: "x" }), track("plain", {})];
  assert.deepEqual(R.noteTracks({ ...rack, tracks }, PATTERN), ["syn"]);
});
