// The playlist's command lines (src/playlist/model.ts) run through the Rust model (daw-rs) on a
// scratch copy of riddim_01: each gesture's lines must work and change exactly what the gesture
// shows. Needs daw-rs: `cargo build --release -p music-model` in editor/ (the test fails without it).
// Run: npm run test:model.
import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import * as M from "../src/playlist/model.ts";
import type { Clip, Song } from "../src/playlist/model.ts";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, "../..");
const exe = path.join(repo, "editor/target/release", process.platform === "win32" ? "daw-rs.exe" : "daw-rs");

/// The clips, tracks and song line of a song file: enough TOML for these checks.
function readSong(file: string): Song {
  const text = fs.readFileSync(file, "utf8");
  const tables: { kind: string; kv: Record<string, unknown> }[] = [];
  let cur: { kind: string; kv: Record<string, unknown> } | null = null;
  for (const line of text.split(/\r?\n/)) {
    const h = line.match(/^\[\[?([a-z_.]+)\]\]?$/);
    if (h) {
      cur = { kind: h[1], kv: {} };
      tables.push(cur);
      continue;
    }
    const m = line.match(/^([A-Za-z_]+) = (.*)$/);
    if (!m || !cur) continue;
    const v = m[2];
    let val: unknown = v;
    if (v.startsWith('"')) val = JSON.parse(v);
    else if (v === "true" || v === "false") val = v === "true";
    else if (/^\[[\d, ]+\]$/.test(v)) val = JSON.parse(v);
    else if (/^-?[\d.]+$/.test(v)) val = Number(v);
    cur.kv[m[1]] = val;
  }
  const info = tables.find((t) => t.kind === "song")!.kv;
  const clips: Clip[] = tables.filter((t) => t.kind === "clips").map((t) => {
    const k = t.kv as Record<string, any>;
    return {
      track: k.track, bars: k.bars, sample: k.sample, beat: k.beat ?? 1, beats: k.beats ?? null, notes: k.notes ?? null, start: k.start ?? 0,
      loop: k.loop ?? false, reverse: k.reverse ?? false, gain_db: k.gain_db ?? 0, fade_in_ms: k.fade_in_ms ?? 2, fade_out_ms: k.fade_out_ms ?? 2,
      octave: k.octave ?? 1, glide_ms: k.glide_ms ?? 0, velocity: k.velocity ?? 127, release_ms: k.release_ms ?? 30,
    };
  });
  const tracks = tables.filter((t) => t.kind === "tracks").map((t) => {
    const k = t.kv as Record<string, any>;
    return { name: k.name, kind: k.kind ?? "track", group: k.group ?? "", volume_db: k.volume_db ?? 0, pan: k.pan ?? 0, mute: k.mute ?? false };
  });
  return { song: { name: String(info.name), bpm: Number(info.bpm), key: String(info.key ?? ""), bars: Number(info.bars), sections: [] }, tracks, clips };
}

/// A new scratch project with riddim_01 in it.
function scratch(): { file: string; run: (lines: string[]) => string; song: () => Song } {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "playlist-"));
  const proj = path.join(dir, "riddim_01");
  fs.mkdirSync(proj);
  const file = path.join(proj, "riddim_01.song.toml");
  fs.copyFileSync(path.join(repo, "tools/music/songs/riddim_01.song.toml"), file);
  const settings = path.join(dir, "settings.toml");
  fs.writeFileSync(settings, `tools = "D:/New folder/tools/music"\nreports = ${JSON.stringify(path.join(dir, "reports").replace(/\\/g, "/"))}\n`);
  const run = (lines: string[]) => {
    const r = spawnSync(exe, ["--who", "user", file, "-"], { input: lines.join("\n") + "\n", encoding: "utf8", env: { ...process.env, MUSIC_SETTINGS: settings } });
    assert.equal(r.status, 0, `the lines failed:\n${lines.join("\n")}\n---\n${r.stdout}${r.stderr}`);
    return r.stdout;
  };
  return { file, run, song: () => readSong(file) };
}

const strip = (c: Clip) => ({ ...c });
const others = (a: Song, b: Song, skip: number[]) => {
  const keep = a.clips.filter((_, i) => !skip.includes(i)).map(strip);
  return keep;
};

test("daw-rs is built", () => {
  assert.ok(fs.existsSync(exe), `no ${exe}: run cargo build --release -p music-model in editor/`);
  execFileSync(exe, ["help", "clip"], { encoding: "utf8" });
});

test("move one clip of several in a bar, and a beat later", () => {
  const s = scratch();
  const a = s.song();
  // a bar where a track has more than one clip
  const i = a.clips.findIndex((c, k) => a.clips.some((o, j) => j !== k && o.track === c.track && o.bars[0] === c.bars[0]) && M.clipStart(c) > 8);
  assert.ok(i >= 0);
  s.run(M.moveLines(a, [i], 1, (t) => t));
  const b = s.song();
  assert.equal(b.clips.length, a.clips.length);
  assert.ok(Math.abs(M.clipStart(b.clips[i]) - (M.clipStart(a.clips[i]) + 1)) < 1e-6);
  assert.equal(M.clipLen(b.clips[i]), M.clipLen(a.clips[i]));
  assert.deepEqual(others(b, a, [i]), others(a, b, [i]), "nothing else changed");
});

test("move clips on two tracks to the next row down, two bars later", () => {
  const s = scratch();
  const a = s.song();
  const plain = a.tracks.filter((t) => t.kind === "track").map((t) => t.name);
  // two tracks with clips, each with a plain track after it in the list
  const pick = plain.filter((t, k) => k + 1 < plain.length && a.clips.some((c) => c.track === t)).slice(0, 2);
  const ids = pick.map((t) => a.clips.findIndex((c) => c.track === t));
  const dest = (t: string) => plain[plain.indexOf(t) + 1];
  s.run(M.moveLines(a, ids, 8, dest));
  const b = s.song();
  for (const i of ids) {
    assert.equal(b.clips[i].track, dest(a.clips[i].track));
    assert.ok(Math.abs(M.clipStart(b.clips[i]) - M.clipStart(a.clips[i]) - 8) < 1e-6);
  }
  assert.deepEqual(others(b, a, ids), others(a, b, ids));
});

test("copy, duplicate and remove across tracks", () => {
  const s = scratch();
  const a = s.song();
  const ids = [5, 40, 41, 300].filter((i) => a.clips[i]);
  s.run(M.moveLines(a, ids, 4, (t) => t, true));
  let b = s.song();
  assert.equal(b.clips.length, a.clips.length + ids.length);
  const added = b.clips.slice(a.clips.length);
  for (const i of ids) assert.ok(added.some((c) => c.track === a.clips[i].track && Math.abs(M.clipStart(c) - M.clipStart(a.clips[i]) - 4) < 1e-6 && c.sample === a.clips[i].sample));
  // remove clips on several tracks in one batch: the index shifts between lines must be right
  const gone = [3, 7, 120, 121, 500, b.clips.length - 1];
  const before = b;
  s.run(M.removeLines(before, gone));
  b = s.song();
  assert.deepEqual(b.clips.map(strip), before.clips.filter((_, i) => !gone.includes(i)).map(strip));
});

test("trim both edges, split, fade, gain and slip", () => {
  const s = scratch();
  const a = s.song();
  const beat = 60 / a.song.bpm;
  // an audio clip that doesn't loop, longer than 4 beats, that starts in its sample
  const i = a.clips.findIndex((c) => c.notes == null && !c.loop && M.clipLen(c) >= 4 && c.start > 0.5 && M.clipStart(c) >= 2);
  assert.ok(i >= 0, "riddim_01 has such a clip");
  const c = a.clips[i];
  // right edge one beat in
  s.run([M.trimRightLine(a, i, M.clipEnd(c) - 1)!]);
  let b = s.song();
  assert.ok(Math.abs(M.clipLen(b.clips[i]) - (M.clipLen(c) - 1)) < 1e-6);
  // left edge half a beat out: starts earlier in the sample, plays the same after
  const d = -0.5;
  s.run(M.trimLeftLines(b, i, d));
  b = s.song();
  assert.ok(Math.abs(M.clipStart(b.clips[i]) - (M.clipStart(c) + d)) < 1e-6);
  assert.ok(Math.abs(b.clips[i].start - (c.start + d * beat)) < 1e-6);
  assert.equal(b.clips.length, a.clips.length);
  // left edge one beat in: split and drop the front, the rest plays from the same place
  const n0 = b.clips.length;
  const prev = b.clips[i];
  s.run(M.trimLeftLines(b, i, 1));
  b = s.song();
  assert.equal(b.clips.length, n0);
  assert.ok(Math.abs(M.clipStart(b.clips[i]) - (M.clipStart(prev) + 1)) < 1e-6);
  assert.ok(Math.abs(b.clips[i].start - (prev.start + beat)) < 1e-6);
  // split in the middle
  const mid = M.clipStart(b.clips[i]) + 1;
  s.run(M.splitLines(b, [i], mid));
  const sp = s.song();
  assert.equal(sp.clips.length, n0 + 1);
  assert.ok(Math.abs(M.clipEnd(sp.clips[i]) - mid) < 1e-6 && Math.abs(M.clipStart(sp.clips[i + 1]) - mid) < 1e-6);
  // fade, gain and slip on the second part
  s.run([M.fadeLine(sp, i + 1, "in", 120)!, M.gainLine(sp, i + 1, -4.5)!]);
  b = s.song();
  assert.equal(b.clips[i + 1].fade_in_ms, 120);
  assert.equal(b.clips[i + 1].gain_db, -4.5);
  s.run([M.slipLine(b, i + 1, 0.25)!]);
  const sl = s.song();
  assert.ok(Math.abs(sl.clips[i + 1].start - Math.max(0, b.clips[i + 1].start - 0.25 * beat)) < 1e-6);
  assert.equal(M.clipStart(sl.clips[i + 1]), M.clipStart(b.clips[i + 1]), "a slip keeps the clip in place");
});

test("left trim of a note clip keeps the notes in place", () => {
  const s = scratch();
  const a = s.song();
  const i = a.clips.findIndex((c) => c.notes != null && M.clipLen(c) >= 8);
  assert.ok(i >= 0);
  s.run(M.trimLeftLines(a, i, 4));
  const b = s.song();
  const rest = b.clips.filter((c) => c.track === a.clips[i].track && c.notes != null);
  // what is left starts a bar later and ends where the clip ended
  assert.ok(rest.some((c) => Math.abs(M.clipStart(c) - (M.clipStart(a.clips[i]) + 4)) < 1e-6));
  assert.ok(rest.some((c) => Math.abs(M.clipEnd(c) - M.clipEnd(a.clips[i])) < 1e-6));
  assert.ok(!rest.some((c) => Math.abs(M.clipStart(c) - M.clipStart(a.clips[i])) < 1e-6), "the front is gone");
});

test("track move, sections", () => {
  const s = scratch();
  const a = s.song();
  const kids = a.tracks.filter((t) => t.group === "bdesign");
  s.run([`track move ${kids[0].name} after ${kids[1].name}`]);
  const b = s.song();
  const order = b.tracks.filter((t) => t.group === "bdesign").map((t) => t.name);
  assert.deepEqual(order.slice(0, 2), [kids[1].name, kids[0].name]);
  // rename a section, then move it (the_end section, 83-86, to 82-85 would overlap the outro)
  s.run(M.renameSectionLines({ name: "end", bars: [83, 86] }, "the_end"));
  const text = fs.readFileSync(s.file, "utf8");
  assert.match(text, /\{ name = "the_end", bars = \[83, 86\] \}/);
  assert.doesNotMatch(text, /name = "end"/);
  s.run([M.sectionLine("the_end", 84, 86)]);
  assert.match(fs.readFileSync(s.file, "utf8"), /\{ name = "the_end", bars = \[84, 86\] \}/);
});
