// The playlist's command lines (src/playlist/model.ts) run through the Rust model (daw-rs) on a
// scratch copy of riddim_01: each gesture's lines must work and change exactly what the gesture
// shows. Needs daw-rs: `cargo build --release -p music-songrender --bin daw-rs-rust` in editor/ (the test fails without it).
// Run: npm run test:model.
import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import * as M from "../src/playlist/model.ts";
import * as A from "../src/playlist/automation.ts";
import type { Clip, Song } from "../src/playlist/model.ts";
import { NO_LIBRARY, TOOLS } from "./tools_folder.ts";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, "../..");
const exe = path.join(repo, "editor/target/release", process.platform === "win32" ? "daw-rs-rust.exe" : "daw-rs-rust");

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
  fs.writeFileSync(settings, `tools = ${JSON.stringify(TOOLS)}\nreports = ${JSON.stringify(path.join(dir, "reports").replace(/\\/g, "/"))}\n`);
  const run = (lines: string[]) => {
    const r = spawnSync(exe, ["--who", "user", file, "-"], { input: lines.join("\n") + "\n", encoding: "utf8", env: { ...process.env, MUSIC_SETTINGS: settings, MUSIC_CODE: repo } });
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
  assert.ok(fs.existsSync(exe), `no ${exe}: run cargo build --release -p music-songrender --bin daw-rs-rust in editor/`);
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

/// Each Edit menu action, as the timeline sends it: the lines do what the menu item says, and
/// `undo <lines>` brings the song back (the app joins a gesture's steps into one; the command
/// line tool keeps one step per line).
test("Edit menu actions: copy and paste, duplicate, cut, delete, split, each undone", { skip: NO_LIBRARY }, () => {
  const s = scratch();
  const a = s.song();
  const plain = a.tracks.filter((t) => t.kind === "track").map((t) => t.name);
  const count = (t: string) => a.clips.filter((c) => c.track === t).length;
  const from = plain.find((t) => count(t) >= 2)!;
  const ids = a.clips.map((c, i) => (c.track === from ? i : -1)).filter((i) => i >= 0).slice(0, 2);
  const onto = plain.find((t) => t !== from)!;
  const back = (lines: string[]) => {
    s.run([`undo ${lines.length}`]);
    assert.deepEqual(s.song().clips.map(strip), a.clips.map(strip), "undo brings the song back");
  };

  // copy, then paste at a place on another selected track
  const cp = M.copyOf(a, ids)!;
  const at = M.snapDown(8 * 4 + 1, "beat");
  const paste = M.pasteLines(a, cp, at, onto);
  assert.equal(paste.length, 2);
  s.run(paste);
  let b = s.song();
  assert.equal(b.clips.length, a.clips.length + 2);
  const added = b.clips.slice(a.clips.length);
  ids.forEach((i, k) => {
    assert.equal(added[k].track, onto);
    assert.ok(Math.abs(M.clipStart(added[k]) - (at + M.clipStart(a.clips[i]) - M.clipStart(a.clips[ids[0]]))) < 1e-6);
    assert.equal(added[k].sample, a.clips[i].sample);
    assert.ok(Math.abs(M.clipLen(added[k]) - M.clipLen(a.clips[i])) < 1e-6);
  });
  back(paste);

  // duplicate: copies right after the clips, on the same track
  const dup = M.duplicateLines(a, ids, "beat");
  s.run(dup);
  b = s.song();
  assert.equal(b.clips.length, a.clips.length + 2);
  const span = Math.max(...ids.map((i) => M.clipEnd(a.clips[i]))) - Math.min(...ids.map((i) => M.clipStart(a.clips[i])));
  for (const c of b.clips.slice(a.clips.length)) {
    assert.equal(c.track, from);
    assert.ok(a.clips.some((o, i) => ids.includes(i) && o.sample === c.sample && M.clipStart(c) - M.clipStart(o) >= span - 1e-6 && M.clipStart(c) - M.clipStart(o) < span + 1.01));
  }
  back(dup);

  // cut: the clips go and the clipboard still pastes them
  const cut = M.removeLines(a, ids);
  s.run(cut);
  b = s.song();
  assert.equal(b.clips.length, a.clips.length - 2);
  const pasteBack = M.pasteLines(b, cp, M.clipStart(a.clips[ids[0]]), null);
  s.run(pasteBack);
  b = s.song();
  assert.equal(b.clips.length, a.clips.length);
  const key = (c: Clip) => `${c.track}|${M.clipStart(c)}|${M.clipLen(c)}|${c.sample}`;
  assert.deepEqual(b.clips.map(key).sort(), a.clips.map(key).sort(), "cut then paste in place gives the same clips");
  s.run([`undo ${cut.length + pasteBack.length}`]);
  assert.deepEqual(s.song().clips.map(strip), a.clips.map(strip));

  // delete one clip alone (the Delete key)
  const del = M.removeLines(a, [ids[0]]);
  s.run(del);
  assert.equal(s.song().clips.length, a.clips.length - 1);
  back(del);

  // split at the playhead: the clip becomes two that meet at it
  const si = a.clips.findIndex((c) => c.notes == null && M.clipLen(c) >= 2 && M.clipStart(c) >= 1);
  const p = M.clipStart(a.clips[si]) + 1;
  const split = M.splitLines(a, [si], p);
  assert.equal(split.length, 1);
  s.run(split);
  b = s.song();
  assert.equal(b.clips.length, a.clips.length + 1);
  assert.ok(Math.abs(M.clipEnd(b.clips[si]) - p) < 1e-6, "the first part ends at the playhead");
  assert.ok(Math.abs(M.clipStart(b.clips[si + 1]) - p) < 1e-6, "the second part starts at it");
  assert.ok(Math.abs(M.clipEnd(b.clips[si + 1]) - M.clipEnd(a.clips[si])) < 1e-6, "and ends where the clip did");
  back(split);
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

/// The song file's automation lanes: track, param, fx and points.
function lanes(file: string): { track: string; param: string; fx: string | null; points: number[][]; lfo?: string }[] {
  const out: { track: string; param: string; fx: string | null; points: number[][]; lfo?: string }[] = [];
  for (const block of fs.readFileSync(file, "utf8").split("[[automation]]").slice(1)) {
    const get = (k: string) => block.match(new RegExp(`^${k} = (.*)$`, "m"))?.[1] ?? null;
    const lfo = get("lfo");
    out.push({ track: JSON.parse(get("track")!), param: JSON.parse(get("param")!), fx: get("fx"), points: lfo ? [] : JSON.parse(get("points")!), ...(lfo ? { lfo } : {}) });
  }
  return out;
}

test("LFO lanes: switch points to an LFO and back, change its settings, through automate, each one undo step", () => {
  const s = scratch();
  const a = s.song();
  const before = lanes(s.file);
  const track = a.tracks.find((t) => t.kind === "track" && !before.some((l) => l.track === t.name))!.name;
  const vol = A.targets(a, track, [])[0];
  const find = () => lanes(s.file).find((l) => l.track === track);
  s.run([A.automateLine(vol, [[1, -3], [9, -10]])]);
  // to an LFO around the first value
  let l = A.lfoFrom(vol, find()!.points as A.Point[]);
  s.run([A.lfoLine(vol, l)]);
  assert.equal(find()!.lfo, '{ shape = "sine", rate = "1", depth = 6.0, center = -3.0 }');
  // each setting from the panel
  const steps: [A.LfoKey, string, string][] = [
    ["shape", "smooth", '{ shape = "smooth", rate = "1", depth = 6.0, center = -3.0 }'],
    ["rate", "1/4", '{ shape = "smooth", rate = "1/4", depth = 6.0, center = -3.0 }'],
    ["rate", "Hz", '{ shape = "smooth", hz = 1.0, depth = 6.0, center = -3.0 }'],
    ["hz", "2.5", '{ shape = "smooth", hz = 2.5, depth = 6.0, center = -3.0 }'],
    ["depth", "3", '{ shape = "smooth", hz = 2.5, depth = 3.0, center = -3.0 }'],
    ["center", "-9", '{ shape = "smooth", hz = 2.5, depth = 3.0, center = -9.0 }'],
    ["phase", "90", '{ shape = "smooth", hz = 2.5, depth = 3.0, center = -9.0, phase = 90.0 }'],
  ];
  for (const [k, v, want] of steps) {
    l = A.lfoWith(l, k, v);
    s.run([A.lfoLine(vol, l)]);
    assert.equal(find()!.lfo, want, `${k} ${v}`);
  }
  // one undo takes back one change
  s.run(["undo"]);
  assert.equal(find()!.lfo, steps[steps.length - 2][2]);
  s.run(["redo"]);
  assert.equal(find()!.lfo, steps[steps.length - 1][2]);
  // back to points: flat at the center
  s.run([A.automateLine(vol, A.pointsFrom(l))]);
  assert.deepEqual(find(), { track, param: "volume_db", fx: null, points: [[1, -9]] });
  s.run(["undo"]);
  assert.equal(find()!.lfo, steps[steps.length - 1][2]);
  // Delete lane on an LFO lane
  s.run([A.automateLine(vol, [])]);
  assert.equal(find(), undefined);
});

test("automation lanes: draw, move and delete points, through automate, with undo", () => {
  const s = scratch();
  const a = s.song();
  const effects: A.EffectInfo[] = [{ name: "filter", params: [{ name: "cutoff", lo: 20, hi: 20000, unit: "Hz" }] }];
  const before = lanes(s.file);
  // a new volume lane on a track with none: two points
  const track = a.tracks.find((t) => t.kind === "track" && !before.some((l) => l.track === t.name))!.name;
  const vol = A.targets(a, track, effects)[0];
  let pts = A.addPoint([], 9, 0).points;
  pts = A.addPoint(pts, 13, A.fromPos(vol, 0.5)).points;
  s.run([A.automateLine(vol, pts)]);
  assert.deepEqual(lanes(s.file).find((l) => l.track === track), { track, param: "volume_db", fx: null, points: [[9, 0], [13, A.fromPos(vol, 0.5)]] });
  // move the second point to bar 12.5 at -6 dB, then delete the first
  pts = A.movePoint(pts, 1, 12.5, -6);
  s.run([A.automateLine(vol, pts)]);
  assert.deepEqual(lanes(s.file).find((l) => l.track === track)!.points, [[9, 0], [12.5, -6]]);
  pts = A.removePoint(pts, 0);
  s.run([A.automateLine(vol, pts)]);
  assert.deepEqual(lanes(s.file).find((l) => l.track === track)!.points, [[12.5, -6]]);
  // the last point goes: the lane goes
  s.run([A.automateLine(vol, [])]);
  assert.equal(lanes(s.file).find((l) => l.track === track), undefined);
  // undo brings the one point back, redo takes it away again
  s.run(["undo"]);
  assert.deepEqual(lanes(s.file).find((l) => l.track === track)!.points, [[12.5, -6]]);
  s.run(["redo"]);
  assert.equal(lanes(s.file).find((l) => l.track === track), undefined);
  // an effect lane already in the song: move a point; the lane keeps its place and its fx
  const fxLane = before.find((l) => l.fx === "1" && l.param === "cutoff")!;
  const cut = A.targetOf(a, { track: fxLane.track, param: "cutoff", fx: 1, points: fxLane.points as [number, number][] }, effects);
  assert.equal(cut.editable, false, "readSong leaves out the chain, so the lane is shown-only here");
  const target: A.Target = { ...cut, kind: "fx", fx: 1, lo: 20, hi: 20000, unit: "Hz", editable: true };
  const moved = A.movePoint(fxLane.points as A.Point[], 1, fxLane.points[1][0], 1200);
  s.run([A.automateLine(target, moved)]);
  const after = lanes(s.file);
  assert.equal(after.length, before.length, "no lane added or lost");
  const got = after.find((l) => l.track === fxLane.track && l.param === "cutoff")!;
  assert.equal(got.fx, "1");
  assert.deepEqual(got.points[1], [fxLane.points[1][0], 1200]);
});

test("groups: make one from picked tracks, rename it, ungroup it, through daw-rs, each one undo step", () => {
  const s = scratch();
  const a = s.song();
  const group = (n: string) => s.song().tracks.find((t) => t.name === n)?.group;
  const has = (n: string) => s.song().tracks.some((t) => t.name === n);
  // two tracks on the master
  const top = a.tracks.filter((t) => t.kind === "track" && !t.group).map((t) => t.name).slice(0, 2);
  assert.equal(top.length, 2);
  const g1 = M.groupLines(a, top);
  assert.equal(g1.length, 1);
  s.run(g1);
  assert.equal(s.song().tracks.find((t) => t.name === "group")!.kind, "group");
  assert.deepEqual(top.map(group), ["group", "group"]);
  assert.equal(group("group"), "");
  s.run([`undo ${g1.length}`]);
  assert.ok(!has("group") && top.every((t) => group(t) === ""), "undo takes the group back");
  // two tracks in drums: the new group feeds drums
  const inDrums = a.tracks.filter((t) => t.group === "drums" && t.kind === "track").map((t) => t.name).slice(0, 2);
  const g2 = M.groupLines(a, inDrums);
  assert.equal(g2.length, 2);
  s.run(g2);
  assert.deepEqual(inDrums.map(group), ["group", "group"]);
  assert.equal(group("group"), "drums");
  // rename: the tracks follow
  s.run(["track rename group hits"]);
  assert.deepEqual(inDrums.map(group), ["hits", "hits"]);
  // ungroup: back in drums, the group gone; undo brings it back
  s.run([M.ungroupLine("hits")]);
  assert.ok(!has("hits"));
  assert.deepEqual(inDrums.map(group), ["drums", "drums"]);
  s.run(["undo"]);
  assert.deepEqual(inDrums.map(group), ["hits", "hits"]);
  assert.equal(group("hits"), "drums");
  s.run(["undo", `undo ${g2.length}`]);
  assert.deepEqual(s.song().tracks.map((t) => [t.name, t.group]), a.tracks.map((t) => [t.name, t.group]), "the song is as it was");
});

test("pasting a note clip keeps its bend and bend range, through daw-rs", () => {
  const s = scratch();
  const a = s.song();
  const i = a.clips.findIndex((c) => c.notes != null && c.beats == null);
  const c = a.clips[i];
  const where = M.pointText(M.clipStart(c));
  s.run([`roll ${c.track} ${where} clip=${i} bend points 0,0 1,1.5,hold 2,-2,-0.5 range=12`]);
  const text = () => fs.readFileSync(s.file, "utf8");
  assert.equal(text().match(/bend_range = 12/g)?.length, 1);
  // what the page holds after the song is read back: the clip with its bend
  const bent = { ...c, bend: [[0, 0], [1, 1.5, "hold"], [2, -2, -0.5]] as [number, number, (number | "hold")?][], bend_range: 12 };
  const song = { ...s.song(), clips: s.song().clips.map((x, k) => (k === i ? bent : x)) };
  const lines = M.pasteLines(song, M.copyOf(song, [i])!, 200);
  assert.equal(lines.length, 2);
  s.run(lines);
  const t = text();
  assert.equal(t.match(/bend_range = 12/g)?.length, 2, "the pasted clip has the range");
  const bends = t.match(/^bend = .*$/gm) ?? [];
  assert.equal(bends.length, 2);
  assert.equal(bends[0], bends[1], "and the same curve");
  // undoing the lines takes the clip and its bend away
  s.run([`undo ${lines.length}`]);
  assert.equal(text().match(/bend_range = 12/g)?.length, 1);
  assert.equal(s.song().clips.length, a.clips.length);
});

test("the piano roll's bend range and curved segment lines, through daw-rs, one undo step each", async () => {
  const R = await import("../src/pianoroll/model.ts");
  const s = scratch();
  const a = s.song();
  const i = a.clips.findIndex((c) => c.notes != null && c.beats == null);
  const c = a.clips[i];
  const at = { track: c.track, where: M.pointText(M.clipStart(c)), index: i };
  const text = () => fs.readFileSync(s.file, "utf8");
  const base = [{ beat: 0, semis: 0, shape: "line" as const }, { beat: 2, semis: 2, shape: "line" as const }];
  s.run([R.gestureLine(at, { kind: "bend", points: base })!]);
  // the range: one line
  s.run([R.gestureLine(at, { kind: "bendrange", range: 12 })!]);
  assert.equal(text().match(/bend_range = 12/g)?.length, 1);
  // a curved segment: a drag of the middle to 0.5 semitones
  const curved = R.bendSetShape(base, 0, R.bendShapeFor(base, 0, 0.5));
  const line = R.gestureLine(at, { kind: "bend", points: curved })!;
  s.run([line]);
  assert.deepEqual(text().match(/^bend = .*$/gm), ["bend = [[0.0, 0.0, 0.33], [2.0, 2.0]]"]);
  s.run(["undo"]);
  assert.deepEqual(text().match(/^bend = .*$/gm), ["bend = [[0.0, 0.0], [2.0, 2.0]]"]);
  s.run(["undo"]);
  assert.doesNotMatch(text(), /bend_range = 12/);
  // a range too small for the points that are there is refused, with the reason, and nothing changes
  assert.throws(() => s.run([R.gestureLine(at, { kind: "bendrange", range: 1 })!]), /range=1 is too small/);
  assert.doesNotMatch(text(), /bend_range = 1\b/);
});

test("move to group: the menu's choices and the one line, through daw-rs, one undo step", () => {
  const s = scratch();
  const a = s.song();
  const group = (n: string) => s.song().tracks.find((t) => t.name === n)?.group;
  const groups = a.tracks.filter((t) => t.kind === "group").map((t) => t.name);
  assert.ok(groups.includes("drums"));
  // a track on the master can go into any group
  const top = a.tracks.find((t) => t.kind === "track" && !t.group)!.name;
  assert.deepEqual(M.groupTargets(a, top), groups);
  const line = M.moveToGroupLine(top, "drums");
  assert.equal(line, `track set ${top} group=drums`);
  s.run([line]);
  assert.equal(group(top), "drums");
  assert.ok(!M.groupTargets(s.song(), top).includes("drums"), "not the group it is in");
  s.run(["undo"]);
  assert.equal(group(top), "", "one undo step");
  // out of a group
  const kid = a.tracks.find((t) => t.kind === "track" && t.group === "drums")!.name;
  s.run([M.moveToGroupLine(kid, "")]);
  assert.equal(group(kid), "");
  s.run(["undo"]);
  assert.equal(group(kid), "drums");
  // a group can't go into itself or a group under it
  s.run([`group inner ${kid}`]);
  s.run(["track set inner group=drums"]);
  const b = s.song();
  assert.ok(!M.groupTargets(b, "drums").includes("inner") && !M.groupTargets(b, "drums").includes("drums"));
  assert.ok(M.groupTargets(b, "inner").every((g) => g !== "inner" && g !== "drums"));
  // a return can't be grouped
  const ret = b.tracks.find((t) => t.kind === "return");
  if (ret) assert.deepEqual(M.groupTargets(b, ret.name), []);
});
