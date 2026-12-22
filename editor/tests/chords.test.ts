// The piano roll's chord tools (src/pianoroll/chords.ts, CHORD_TYPES in model.ts): every chord
// type, inversions, riffs saved and stamped, and each action's lines run through the Rust model
// (daw-rs; `cargo build --release -p music-songrender --bin daw-rs-rust` in editor/) to check they are one undo step.
// Run: npm test.
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { CHORDS, CHORD_TYPES, chordNotes, gestureLine, noteName, parseKey, sortNotes, type ClipAt, type Note } from "../src/pianoroll/model.ts";
import { addLines, chordsOf, cleanRiffName, deleteRiff, invert, invertNotes, loadRiffs, makeRiff, RIFF_KEY, RIFF_MAX, saveRiff, stampRiff, type Store } from "../src/pianoroll/chords.ts";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, "../..");
const exe = path.join(repo, "editor/target/release", process.platform === "win32" ? "daw-rs-rust.exe" : "daw-rs-rust");

const CMIN = parseKey("C minor")!;
const note = (start: number, midi: number, len = 48, more: Partial<Note> = {}): Note => ({ start, len, midi, vel: 127, pan: 0, fine: 0, rel: 0, mute: false, slide: false, ...more });
const store = (): Store & { data: Map<string, string> } => {
  const data = new Map<string, string>();
  return { data, getItem: (k) => data.get(k) ?? null, setItem: (k, v) => void data.set(k, v) };
};

const TYPES: Record<string, number[]> = {
  major: [0, 4, 7], minor: [0, 3, 7], "7": [0, 4, 7, 10], maj7: [0, 4, 7, 11], m7: [0, 3, 7, 10], sus2: [0, 2, 7], sus4: [0, 5, 7],
  dim: [0, 3, 6], aug: [0, 4, 8], add9: [0, 4, 7, 14], "6": [0, 4, 7, 9], m6: [0, 3, 7, 9], "9": [0, 4, 7, 10, 14],
};

// ------------------------------------------------------------------ chord types
test("every chord type has its notes", () => {
  assert.deepEqual(CHORD_TYPES.map((c) => c.id), Object.keys(TYPES).sort((a, b) => CHORD_TYPES.findIndex((c) => c.id === a) - CHORD_TYPES.findIndex((c) => c.id === b)));
  assert.equal(CHORD_TYPES.length, 13);
  for (const c of CHORD_TYPES) {
    assert.deepEqual(c.steps, TYPES[c.id], c.id);
    const entry = CHORDS.find((x) => x.label === c.label)!;
    assert.ok(entry, `${c.label} is in the chord list`);
    for (const root of [0, 36, 60, 115]) assert.deepEqual(chordNotes(entry, root, CMIN), TYPES[c.id].map((s) => root + s), `${c.id} on ${root}`);
    assert.ok(c.label.length > 0);
  }
  // C4 spelled out
  assert.deepEqual(chordNotes(CHORDS.find((c) => c.label === "Add9")!, 60, null).map(noteName), ["C4", "E4", "G4", "D5"]);
  assert.deepEqual(chordNotes(CHORDS.find((c) => c.label === "9")!, 60, null).map(noteName), ["C4", "E4", "G4", "A#4", "D5"]);
  assert.deepEqual(chordNotes(CHORDS.find((c) => c.label === "Dim")!, 60, null).map(noteName), ["C4", "D#4", "F#4"]);
  assert.deepEqual(chordNotes(CHORDS.find((c) => c.label === "Aug")!, 60, null).map(noteName), ["C4", "E4", "G#4"]);
  assert.deepEqual(chordNotes(CHORDS.find((c) => c.label === "6")!, 60, null).map(noteName), ["C4", "E4", "G4", "A4"]);
  assert.deepEqual(chordNotes(CHORDS.find((c) => c.label === "Minor 6")!, 60, null).map(noteName), ["C4", "D#4", "G4", "A4"]);
  // the older entries are still there
  assert.equal(CHORDS[0].label, "No chord");
  assert.equal(CHORDS[CHORDS.length - 1].label, "In key");
});

// ------------------------------------------------------------------ inversions
test("an inversion lifts the lowest note over the top or drops the highest under the bottom", () => {
  assert.deepEqual(invert([60, 64, 67], 1), [64, 67, 72]);
  assert.deepEqual(invert([64, 67, 72], 1), [67, 72, 76]);
  assert.deepEqual(invert([60, 64, 67], -1), [55, 60, 64]);
  // a note it would double goes on to the next octave
  assert.deepEqual(invert([60, 64, 67, 72], 1), [64, 67, 72, 84]);
  assert.deepEqual(invert([55, 60, 64, 67], -1), [43, 55, 60, 64]);
  // a chord wider than an octave (add9): the root goes over the ninth
  assert.deepEqual(invert([48, 52, 55, 62], 1), [52, 55, 62, 72]);
  // not a chord
  assert.deepEqual(invert([60], 1), [60]);
});

test("every chord type: up then down is the start, and a full turn is whole octaves higher", () => {
  for (const c of CHORD_TYPES) {
    const start = c.steps.map((s) => 48 + s);
    assert.deepEqual(invert(invert(start, 1), -1), start, `${c.id} up, down`);
    assert.deepEqual(invert(invert(start, -1), 1), start, `${c.id} down, up`);
    // up, up, up ... and back down the same way, from every step of the turn
    let m = start;
    const seen = [start];
    for (let k = 0; k < start.length; k++) {
      m = invert(m, 1);
      seen.push(m);
    }
    for (let k = seen.length - 1; k > 0; k--) assert.deepEqual(invert(seen[k], -1), seen[k - 1], `${c.id} step ${k} down`);
    const shift = m[0] - start[0];
    assert.ok(shift >= 12 && shift % 12 === 0, `${c.id} a full turn moves the chord whole octaves (${shift})`);
    assert.deepEqual(m, start.map((x) => x + shift), `${c.id} a full turn`);
    // the notes' pitch classes never change
    assert.deepEqual([...new Set(invert(start, 1).map((x) => x % 12))].sort(), [...new Set(start.map((x) => x % 12))].sort(), c.id);
  }
});

test("inverting the selected notes", () => {
  const notes = sortNotes([
    note(0, 60), note(0, 64), note(0, 67), // a chord at 0
    note(96, 48), note(96, 55), // a fifth at 96
    note(192, 72), // a single note
  ]);
  // only the chord is selected
  const up = invertNotes(notes, [0, 1, 2], 1)!;
  assert.deepEqual(up.ids, [0]);
  assert.deepEqual(up.midis, [72]);
  assert.deepEqual(up.next.map((n) => n.midi), [72, 64, 67, 48, 55, 72]);
  assert.deepEqual(notes.map((n) => n.midi), [60, 64, 67, 48, 55, 72], "the notes given are not changed");
  const down = invertNotes(up.next, [0, 1, 2], -1)!;
  assert.deepEqual(down.next.map((n) => n.midi), [60, 64, 67, 48, 55, 72], "down undoes up");
  // two chords selected: both move, in one result
  const both = invertNotes(notes, [0, 1, 2, 3, 4], 1)!;
  assert.deepEqual(both.ids, [0, 3]);
  assert.deepEqual(both.midis, [72, 60]);
  // a single note, or notes at different places, are not a chord
  assert.equal(invertNotes(notes, [5], 1), null);
  assert.equal(invertNotes(notes, [0, 3], 1), null);
  assert.equal(invertNotes(notes, [], 1), null);
  // past the MIDI range: nothing moves
  const high = [note(0, 120), note(0, 124), note(0, 127)];
  assert.equal(invertNotes(high, [0, 1, 2], 1), null);
  const low = [note(0, 0), note(0, 4), note(0, 7)];
  assert.equal(invertNotes(low, [0, 1, 2], -1), null);
  assert.deepEqual(chordsOf(notes, [0, 1, 2, 3, 4, 5]), [[0, 1, 2], [3, 4]]);
});

test("an inversion is one roll command line", () => {
  const c: ClipAt = { track: "pad", where: "84", index: 934 };
  const notes = sortNotes([note(0, 60), note(0, 64), note(0, 67)]);
  const r = invertNotes(notes, [0, 1, 2], 1)!;
  assert.equal(gestureLine(c, { kind: "notes", ids: r.ids, midis: r.midis }), "roll pad 84 clip=934 set 1 note=C5");
  const two = invertNotes(sortNotes([...notes, note(48, 62), note(48, 65)]), [0, 1, 2, 3, 4], -1)!;
  assert.match(gestureLine(c, { kind: "notes", ids: two.ids, midis: two.midis })!, /^roll pad 84 clip=934 set \d+,\d+ note=[A-G]#?\d,[A-G]#?\d$/);
});

// ------------------------------------------------------------------ riffs
test("a riff keeps places, lengths and pitches relative to its first note", () => {
  const notes = sortNotes([note(24, 62, 12, { vel: 90 }), note(36, 65, 24), note(60, 60, 12), note(24, 69, 12, { vel: 100 })]);
  const r = makeRiff("  my   riff ", notes, [0, 1, 2, 3], null)!;
  assert.equal(r.name, "my riff");
  assert.equal(r.inKey, false);
  assert.equal(r.len, 48);
  const first = notes[0];
  assert.deepEqual(r.notes[0], { at: 0, len: 12, semis: 0, step: null, vel: first.vel });
  assert.deepEqual(r.notes.map((n) => n.at), [0, 0, 12, 36]);
  assert.deepEqual(r.notes.map((n) => n.semis), [0, 7, 3, -2]);
  assert.equal(makeRiff("", notes, [0], null), null, "no name");
  assert.equal(makeRiff("x", notes, [], null), null, "no notes");
  assert.equal(cleanRiffName("a".repeat(80)).length, 40);
});

test("stamping a riff: by semitones without a key, by scale steps in one", () => {
  // C4 Eb4 G4, one step of 12 ticks apart, in C minor
  const notes = [note(0, 60, 12), note(12, 63, 12), note(24, 67, 24)];
  const inKey = makeRiff("m", notes, [0, 1, 2], CMIN)!;
  assert.equal(inKey.inKey, true);
  assert.deepEqual(inKey.notes.map((n) => n.step), [0, 2, 4]);
  // no key: transposed by semitones from the clicked note
  const free = stampRiff(inKey, 96, 62, null, 768)!;
  assert.deepEqual(free.map((n) => n.midi), [62, 65, 69]);
  assert.deepEqual(free.map((n) => n.start), [96, 108, 120]);
  assert.deepEqual(free.map((n) => n.len), [12, 12, 24]);
  // a key: the same scale steps from the clicked note, so every note stays in the key
  const keyed = stampRiff(inKey, 96, 62, CMIN, 768)!;
  assert.deepEqual(keyed.map((n) => n.midi), [62, 65, 68]); // D F Ab
  assert.ok(keyed.every((n) => CMIN.steps.includes((((n.midi - CMIN.root) % 12) + 12) % 12)));
  // a click off the key snaps into it first
  assert.deepEqual(stampRiff(inKey, 0, 61, CMIN, 768)!.map((n) => n.midi), [60, 63, 67]);
  // a riff that had notes out of the key follows semitones, even in a key
  const chromatic = makeRiff("c", [note(0, 60), note(12, 61)], [0, 1], CMIN)!;
  assert.equal(chromatic.inKey, false);
  assert.deepEqual(stampRiff(chromatic, 0, 62, CMIN, 768)!.map((n) => n.midi), [62, 63]);
  // cut to the clip: later notes drop, a long one is cut
  const cut = stampRiff(inKey, 0, 60, null, 30)!;
  assert.deepEqual(cut.map((n) => [n.start, n.len]), [[0, 12], [12, 12], [24, 6]]);
  assert.deepEqual(stampRiff(inKey, 0, 60, null, 24)!.length, 2);
  // past the MIDI range, or past the clip: nothing
  assert.equal(stampRiff(inKey, 0, 126, null, 768), null);
  assert.equal(stampRiff(inKey, 800, 60, null, 768), null);
});

test("riffs are saved by name, listed, replaced by name and deleted", () => {
  const s = store();
  assert.deepEqual(loadRiffs(s), []);
  const a = makeRiff("Bass", [note(0, 36), note(24, 43)], [0, 1], null)!;
  const b = makeRiff("Lead", [note(0, 72)], [0], null)!;
  assert.deepEqual(saveRiff(s, a).map((r) => r.name), ["Bass"]);
  assert.deepEqual(saveRiff(s, b).map((r) => r.name), ["Bass", "Lead"]);
  // read back from the store as saved
  assert.deepEqual(loadRiffs(s), [a, b]);
  // same name in any case replaces
  const a2 = makeRiff("bass", [note(0, 40)], [0], null)!;
  assert.deepEqual(saveRiff(s, a2).map((r) => r.name), ["Lead", "bass"]);
  assert.deepEqual(deleteRiff(s, "LEAD").map((r) => r.name), ["bass"]);
  assert.deepEqual(loadRiffs(s).map((r) => r.name), ["bass"]);
  // a stamped riff after a save and load is the same as before
  assert.deepEqual(stampRiff(loadRiffs(s)[0], 0, 50, null, 192), stampRiff(a2, 0, 50, null, 192));
  // junk in the store is left out, not thrown
  s.data.set(RIFF_KEY, "not json");
  assert.deepEqual(loadRiffs(s), []);
  s.data.set(RIFF_KEY, JSON.stringify([{ name: "x" }, a, { ...b, notes: [] }]));
  assert.deepEqual(loadRiffs(s).map((r) => r.name), ["Bass"]);
  // the list is capped, oldest dropped
  const big = store();
  for (let i = 0; i < RIFF_MAX + 5; i++) saveRiff(big, makeRiff(`r${i}`, [note(0, 60)], [0], null)!);
  const all = loadRiffs(big);
  assert.equal(all.length, RIFF_MAX);
  assert.equal(all[0].name, "r5");
});

test("a stamp is a few roll add lines: notes that start together are one line", () => {
  const c: ClipAt = { track: "pad", where: "84", index: 934 };
  const lines = addLines(c, [note(0, 60, 24), note(0, 64, 24), note(0, 67, 24), note(48, 62, 12, { vel: 90 })]);
  assert.deepEqual(lines, ["roll pad 84 clip=934 add 1:1 C4,E4,G4 len=0.5", "roll pad 84 clip=934 add 1:2 D4 len=0.25 vel=90"]);
  // a chord stamp is one line
  const chord = chordNotes(CHORDS.find((x) => x.label === "9")!, 60, null);
  assert.equal(gestureLine(c, { kind: "add", at: 0, midis: chord, len: 12, vel: 127 }), "roll pad 84 clip=934 add 1:1 C4,E4,G4,A#4,D5 len=0.25");
});

// ------------------------------------------------------------------ through the model
function scratch() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "chords-"));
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
  return { run };
}
const NAMES = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
const midiOfName = (n: string) => {
  const m = /^([A-G]#?)(-?\d+)$/.exec(n)!;
  return NAMES.indexOf(m[1]) + 12 * (Number(m[2]) + 1);
};
/// The notes `roll <track> <bar>` lists, as the page reads them (time order, low to high).
function listing(out: string): Note[] {
  const notes: Note[] = [];
  for (const l of out.split("\n")) {
    const m = /^\d+: +\d+ (\d+):([\d.]+) +([\d.]+) beats? +\S+ +([A-G]#?-?\d+)/.exec(l);
    if (m) notes.push(note(Math.round(((Number(m[1]) - 1) * 4 + Number(m[2]) - 1) * 48), midiOfName(m[4]), Math.round(Number(m[3]) * 48)));
  }
  return sortNotes(notes);
}
const show = (out: string) => listing(out).map((n) => `${n.start}:${noteName(n.midi)}`);

test("chord stamps, inversions and riff stamps through the model, one undo step each", () => {
  assert.ok(fs.existsSync(exe), `no ${exe}: run cargo build --release -p music-songrender --bin daw-rs-rust in editor/`);
  const s = scratch();
  // a new note clip of 4 bars to work in
  s.run(['clip pad 84 pad notes "1" beats=8']);
  const at: ClipAt = { track: "pad", where: "84", index: 932 };
  const read = () => s.run([`roll pad 84 clip=932`]);
  const base = show(read());

  // every chord type: one line stamps all its notes, and one undo takes them away
  for (const t of CHORD_TYPES) {
    const midis = t.steps.map((x) => 60 + x);
    s.run([gestureLine(at, { kind: "add", at: 96, midis, len: 48, vel: 127 })!]);
    const got = listing(read()).filter((n) => n.start === 96).map((n) => n.midi);
    assert.deepEqual(got, midis, `${t.id} stamped`);
    s.run(["undo"]);
    assert.deepEqual(show(read()), base, `${t.id}: one undo`);
  }

  // inversions: one line each, and up then down is the start
  s.run([gestureLine(at, { kind: "add", at: 96, midis: [60, 64, 67], len: 48, vel: 127 })!]);
  const start = listing(read());
  const idx = (ns: Note[]) => ns.map((n, i) => (n.start === 96 ? i : -1)).filter((i) => i >= 0);
  const up = invertNotes(start, idx(start), 1)!;
  const upLine = gestureLine(at, { kind: "notes", ids: up.ids, midis: up.midis })!;
  s.run([upLine]);
  const afterUp = listing(read());
  assert.deepEqual(afterUp.filter((n) => n.start === 96).map((n) => n.midi), [64, 67, 72], "first inversion");
  const down = invertNotes(afterUp, idx(afterUp), -1)!;
  s.run([gestureLine(at, { kind: "notes", ids: down.ids, midis: down.midis })!]);
    assert.deepEqual(listing(read()).filter((n) => n.start === 96).map((n) => n.midi), [60, 64, 67], "down is the root position again");
  s.run(["undo"]);
  assert.deepEqual(listing(read()).filter((n) => n.start === 96).map((n) => n.midi), [64, 67, 72], "one undo takes back one inversion");
  s.run(["undo", "undo"]);
  assert.deepEqual(show(read()), base);

  // a riff: the selected notes are saved, then stamped elsewhere in the key; the app sends the
  // lines as one batch, which is one undo step (`undo <lines>` here)
  s.run([gestureLine(at, { kind: "add", at: 0, midis: [60], len: 24, vel: 127 })!, gestureLine(at, { kind: "add", at: 24, midis: [63, 67], len: 24, vel: 100 })!]);
  const made = listing(read());
  const riffIds = made.map((n, i) => (n.start < 48 && n.midi >= 60 ? i : -1)).filter((i) => i >= 0);
  const riff = makeRiff("test riff", made, riffIds, CMIN)!;
  assert.equal(riff.notes.length, 3);
  const stamped = stampRiff(riff, 96, 62, CMIN, 384)!;
  const lines = addLines(at, stamped);
  assert.equal(lines.length, 2);
  const before = show(read());
  s.run(lines);
  const placed = listing(read()).filter((n) => n.start >= 96 && n.midi >= 60);
  assert.deepEqual(placed.map((n) => n.midi), [62, 65, 68], "the riff is in the clip, D F Ab in C minor");
  assert.deepEqual(placed.map((n) => n.start), [96, 120, 120]);
  s.run([`undo ${lines.length}`]);
  assert.deepEqual(show(read()), before, "the whole stamp is taken back");
});
