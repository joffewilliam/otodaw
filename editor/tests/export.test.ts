// Tests for src/export/model.ts and controller.ts: the Export audio dialog's choices, text and
// behaviour with a fake backend. Run: npm test (node --experimental-strip-types --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import { Export, forgetChoices, POLL_MS, type Deps } from "../src/export/controller.ts";
import { BITRATES, DITHERS, FORMATS, RATES, STEMS, initial, optionsFor, rateFor, ratesFor, leaf, loopBars, percent, problem, progressText, rangeChoices, resultLines, view, type ExportInfo, type Result } from "../src/export/model.ts";

const info: ExportInfo = {
  bars: 86,
  sections: [{ name: "intro", first: 1, last: 8 }, { name: "drop", first: 33, last: 48 }],
  loop: null,
};
const FOLDER = "D:/Music/riddim_01/renders/export";

test("the formats and stems are the spec's", () => {
  assert.deepEqual(FORMATS.map((f) => f.label), ["WAV 16-bit", "WAV 24-bit", "WAV 32-bit float", "MP3", "FLAC 24-bit", "Ogg Vorbis", "MIDI file"]);
  assert.deepEqual(FORMATS.map((f) => f.id), ["wav16", "wav24", "wav32f", "mp3", "flac", "ogg", "midi"]);
  assert.deepEqual(STEMS.map((s) => s.label), ["None", "Per output", "Per track"]);
  assert.deepEqual(STEMS.map((s) => s.id), ["none", "outputs", "tracks"]);
});

test("a loop covers the whole bars it touches", () => {
  assert.deepEqual(loopBars([9, 17], 86), { first: 9, last: 16 });
  assert.deepEqual(loopBars([9.5, 12.25], 86), { first: 9, last: 12 });
  assert.deepEqual(loopBars([1, 87], 86), { first: 1, last: 86 });
  assert.deepEqual(loopBars([85, 95], 86), { first: 85, last: 86 });
  assert.equal(loopBars([90, 95], 86), null);
});

test("the range list is the whole song, the loop only when part of the song loops, then each section", () => {
  assert.deepEqual(rangeChoices(info).map((r) => [r.id, r.label, r.first, r.last]), [
    ["song", "Whole song", 1, 86],
    ["section:0", "intro", 1, 8],
    ["section:1", "drop", 33, 48],
  ]);
  const looped = rangeChoices({ ...info, loop: [17, 25] });
  assert.deepEqual(looped.map((r) => r.label), ["Whole song", "Loop", "intro", "drop"]);
  assert.deepEqual([looped[1].first, looped[1].last], [17, 24]);
  assert.deepEqual(rangeChoices({ bars: 4, sections: [], loop: null }).map((r) => r.label), ["Whole song"]);
});

test("the form has these labels and no helper text", () => {
  const html = view(initial(info, FOLDER));
  const labels = [...html.matchAll(/<label[^>]*>([^<]*)<\/label>/g)].map((m) => m[1]);
  assert.deepEqual(labels, ["Format", "Sample rate", "Range", "Stems", "Folder"]);
  assert.ok(html.includes(`value="${FOLDER}"`));
  assert.deepEqual([...html.matchAll(/<button[^>]*>([^<]*)<\/button>/g)].map((m) => m[1]), ["Change", "Cancel", "Export"]);
  assert.ok(!html.includes("<p"), "nothing but the fields and the buttons");
  assert.ok(html.includes('<option value="wav24" selected>WAV 24-bit</option>'));
  assert.ok(html.includes('<option value="none" selected>None</option>'));
});

test("the form shows an error in its error line, with the text escaped", () => {
  const s = initial(info, FOLDER);
  s.error = "Can't write to <D:/x>";
  assert.ok(view(s).includes("<div class=\"err\">Can't write to &lt;D:/x&gt;</div>"));
});

test("choices from an earlier opening come back, unless the section is gone", () => {
  const s = initial(info, FOLDER, { format: "mp3", range: "section:1", stems: "tracks" });
  assert.deepEqual(s.choices, { format: "mp3", range: "section:1", stems: "tracks", folder: FOLDER, rate: 48000, dither: "tpdf", kbps: 320 });
  assert.equal(initial({ ...info, sections: [] }, FOLDER, { range: "section:1" }).choices.range, "song");
});

test("an empty folder is a problem", () => {
  const s = initial(info, "  ");
  assert.equal(problem(s), "Choose a folder.");
  assert.equal(problem(initial(info, FOLDER)), "");
});

test("progress text names the stage and the percent", () => {
  const s = initial(info, FOLDER);
  s.progress = { stage: "Rendering", done: 0.424 };
  assert.equal(progressText(s), "Rendering 42%");
  assert.equal(percent({ stage: "x", done: 2 }), 100);
  assert.equal(percent({ stage: "x", done: -1 }), 0);
  s.progress = { stage: "Waiting", done: 0 };
  assert.equal(progressText(s), "Waiting");
  s.cancelling = true;
  assert.equal(progressText(s), "Cancelling");
});

test("the result says how many files, the problems and the plugin notes", () => {
  assert.deepEqual(resultLines({ cancelled: false, files: ["a"] }), ["Exported 1 file."]);
  assert.deepEqual(resultLines({ cancelled: false, files: ["a", "b", "c"], problems: 2, notes: ["plugin x is missing"] }), [
    "Exported 3 files.",
    "The report lists 2 problems.",
    "plugin x is missing",
  ]);
  assert.deepEqual(resultLines({ cancelled: false, files: ["a"], problems: 1, measureError: "no genre file" }), [
    "Exported 1 file.",
    "The report lists 1 problem.",
    "The report could not be made: no genre file",
  ]);
  assert.equal(leaf("D:\\Music\\riddim_01\\"), "riddim_01");
});

// ---------------------------------------------------------------- the controller

type Call = { cmd: string; args?: Record<string, unknown> };

/// A backend whose export ends when the test says so.
function rig() {
  const calls: Call[] = [];
  const changes: string[] = [];
  let tick: () => void = () => {};
  let stopped = 0;
  let finish: (r: Result) => void = () => {};
  let fail: (e: string) => void = () => {};
  let progress: unknown = null;
  const deps: Deps = {
    call: (cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === "export_audio") return new Promise((ok, no) => { finish = (r) => ok(r); fail = (e) => no(e); });
      if (cmd === "export_progress") return Promise.resolve(progress);
      return Promise.resolve(null);
    },
    every: (f, ms) => {
      assert.equal(ms, POLL_MS);
      tick = f;
      return () => { stopped++; };
    },
    changed: (what) => { changes.push(what); },
  };
  return {
    deps, calls, changes,
    tick: async () => { tick(); await new Promise((r) => setImmediate(r)); },
    stopped: () => stopped,
    finish: (r: Result) => finish(r),
    fail: (e: string) => fail(e),
    setProgress: (p: unknown) => { progress = p; },
  };
}

test("start sends the choices and the bars of the range to the export command", async () => {
  forgetChoices();
  const t = rig();
  const x = new Export(t.deps, info, FOLDER);
  x.set({ format: "wav32f", range: "section:1", stems: "outputs" });
  const done = x.start();
  assert.equal(x.state.phase, "running");
  assert.deepEqual(t.calls[0], { cmd: "export_audio", args: { format: "wav32f", first: 33, last: 48, stems: "outputs", folder: FOLDER, rate: 48000 } });
  t.finish({ cancelled: false, folder: FOLDER, files: ["a", "b"], problems: 0 });
  await done;
  assert.equal(x.state.phase, "done");
  assert.deepEqual(resultLines(x.state.result!), ["Exported 2 files."]);
  assert.equal(t.stopped(), 1, "the progress poll stopped");
  assert.deepEqual(t.changes, ["phase", "phase"]);
  assert.ok(view(x.state).includes('data-b="show"') && view(x.state).includes("Exported 2 files."));
});

test("the progress poll moves the bar while the export runs", async () => {
  forgetChoices();
  const t = rig();
  const x = new Export(t.deps, info, FOLDER);
  const done = x.start();
  assert.equal(progressText(x.state), "Waiting");
  t.setProgress({ stage: "Rendering", done: 0.5 });
  await t.tick();
  assert.equal(progressText(x.state), "Rendering 50%");
  assert.equal(t.changes.at(-1), "progress");
  t.setProgress({ stage: "Writing", done: 0.8 });
  await t.tick();
  assert.equal(progressText(x.state), "Writing 80%");
  assert.ok(view(x.state).includes('style="width:80%"'));
  t.finish({ cancelled: false, files: [] });
  await done;
  // a poll after the end changes nothing
  t.setProgress({ stage: "Rendering", done: 0.1 });
  await t.tick();
  assert.equal(x.state.progress.stage, "Writing");
});

test("cancel asks the backend to stop and the dialog goes back to the form when it has", async () => {
  forgetChoices();
  const t = rig();
  const x = new Export(t.deps, info, FOLDER);
  const done = x.start();
  await x.cancel();
  assert.deepEqual(t.calls.at(-1), { cmd: "export_cancel", args: undefined });
  assert.equal(x.state.cancelling, true);
  assert.equal(progressText(x.state), "Cancelling");
  assert.ok(view(x.state).includes("disabled"), "Cancel can't be pressed twice");
  assert.equal(x.state.phase, "running", "it waits for the export to stop");
  t.finish({ cancelled: true });
  await done;
  assert.equal(x.state.phase, "form");
  assert.equal(x.state.error, "");
  assert.equal(x.state.result, null);
  assert.equal(t.calls.filter((c) => c.cmd === "export_cancel").length, 1);
  await x.cancel();
  assert.equal(t.calls.filter((c) => c.cmd === "export_cancel").length, 1, "nothing to cancel any more");
});

test("a MIDI file asks for no stems and the form has no Stems row", async () => {
  forgetChoices();
  const t = rig();
  const x = new Export(t.deps, info, FOLDER);
  x.set({ format: "midi", range: "section:1", stems: "tracks" });
  assert.ok(!view(x.state).includes("xstems") && view(x.state).includes("MIDI file"));
  const done = x.start();
  assert.deepEqual(t.calls[0], { cmd: "export_audio", args: { format: "midi", first: 33, last: 48, stems: "none", folder: FOLDER } });
  t.finish({ cancelled: false, folder: FOLDER, files: ["a.mid"], problems: 0 });
  await done;
  assert.ok(view(x.state).includes("Exported 1 file."));
  // another format brings the row back, with the stems kept
  x.state.phase = "form";
  x.set({ format: "wav24" });
  assert.ok(view(x.state).includes("xstems"));
});

test("an error from the export shows in the form and the choices stay", async () => {
  forgetChoices();
  const t = rig();
  const x = new Export(t.deps, info, FOLDER);
  x.set({ format: "mp3", stems: "tracks" });
  const done = x.start();
  t.fail("Can't write to D:/locked: Access is denied. (os error 5)");
  await done;
  assert.equal(x.state.phase, "form");
  assert.equal(x.state.error, "Can't write to D:/locked: Access is denied. (os error 5)");
  assert.deepEqual([x.state.choices.format, x.state.choices.stems], ["mp3", "tracks"]);
  assert.ok(view(x.state).includes("Access is denied"));
  assert.equal(t.stopped(), 1);
  // changing a choice clears the error, and a second try runs
  x.set({ folder: "D:/other" });
  assert.equal(x.state.error, "");
  const again = x.start();
  assert.equal(t.calls.filter((c) => c.cmd === "export_audio").length, 2);
  t.finish({ cancelled: false, files: ["a"] });
  await again;
  assert.equal(x.state.phase, "done");
});

test("an empty folder is refused without calling the backend", async () => {
  forgetChoices();
  const t = rig();
  const x = new Export(t.deps, info, "");
  await x.start();
  assert.equal(x.state.phase, "form");
  assert.equal(x.state.error, "Choose a folder.");
  assert.deepEqual(t.calls, []);
});

test("start while running does nothing", async () => {
  forgetChoices();
  const t = rig();
  const x = new Export(t.deps, info, FOLDER);
  const done = x.start();
  await x.start();
  assert.equal(t.calls.filter((c) => c.cmd === "export_audio").length, 1);
  t.finish({ cancelled: false, files: [] });
  await done;
});

test("the choices are kept for the next opening, the folder is not", async () => {
  forgetChoices();
  const t = rig();
  const a = new Export(t.deps, info, FOLDER);
  a.set({ format: "mp3", range: "section:0", stems: "outputs", folder: "D:/elsewhere" });
  const b = new Export(t.deps, info, FOLDER);
  assert.deepEqual(b.state.choices, { format: "mp3", range: "section:0", stems: "outputs", folder: FOLDER, rate: 48000, dither: "tpdf", kbps: 320 });
});

// ---------------------------------------------------------------- the options

const rowsOf = (html: string) => [...html.matchAll(/<label[^>]*>([^<]*)<\/label>/g)].map((m) => m[1]);

test("each format shows only the options that apply to it", () => {
  const rows = (format: never) => rowsOf(view(initial(info, FOLDER, { format })));
  assert.deepEqual(rows("wav16"), ["Format", "Sample rate", "Dither", "Range", "Stems", "Folder"]);
  assert.deepEqual(rows("wav24"), ["Format", "Sample rate", "Range", "Stems", "Folder"]);
  assert.deepEqual(rows("wav32f"), ["Format", "Sample rate", "Range", "Stems", "Folder"]);
  assert.deepEqual(rows("mp3"), ["Format", "Sample rate", "Bit rate", "Range", "Stems", "Folder"]);
  assert.deepEqual(rows("flac"), ["Format", "Sample rate", "Range", "Stems", "Folder"]);
  assert.deepEqual(rows("ogg"), ["Format", "Sample rate", "Range", "Stems", "Folder"]);
  assert.deepEqual(rows("midi"), ["Format", "Range", "Folder"]);
});

test("the lists are the spec's and the defaults are the old export", () => {
  assert.deepEqual(RATES.map((r) => r.id), [44100, 48000, 88200, 96000]);
  assert.deepEqual(RATES.map((r) => r.label), ["44.1 kHz", "48 kHz", "88.2 kHz", "96 kHz"]);
  assert.deepEqual(BITRATES.map((b) => b.id), [128, 192, 256, 320]);
  assert.deepEqual(DITHERS.map((d) => d.id), ["tpdf", "off"]);
  const html = view(initial(info, FOLDER, { format: "wav16" }));
  assert.ok(html.includes('<option value="48000" selected>48 kHz</option>'));
  assert.ok(html.includes('<option value="tpdf" selected>TPDF</option>'), "dither is on by default");
  assert.ok(view(initial(info, FOLDER, { format: "mp3" })).includes('<option value="320" selected>320 kbps</option>'));
});

test("an MP3 offers 44.1 and 48 kHz only, and a rate it can't hold falls back to 48 kHz", () => {
  assert.deepEqual(ratesFor("mp3").map((r) => r.id), [44100, 48000]);
  assert.deepEqual(ratesFor("midi"), []);
  const s = initial(info, FOLDER, { format: "mp3", rate: 96000 });
  assert.equal(rateFor(s.choices), 48000);
  assert.ok(view(s).includes('<option value="48000" selected>'));
  assert.equal(rateFor({ ...s.choices, format: "flac" }), 96000, "the choice comes back with a format that has it");
});

test("the export command gets only the options that apply", async () => {
  forgetChoices();
  const t = rig();
  const x = new Export(t.deps, info, FOLDER);
  x.set({ format: "wav16", rate: 44100, dither: "off", kbps: 128 });
  assert.deepEqual(optionsFor(x.state.choices), { rate: 44100, dither: "off" });
  void x.start();
  assert.deepEqual(t.calls[0].args, { format: "wav16", first: 1, last: 86, stems: "none", folder: FOLDER, rate: 44100, dither: "off" });
  t.finish({ cancelled: false, files: [] });
  await new Promise((r) => setImmediate(r));
  x.state.phase = "form";
  x.set({ format: "mp3" });
  assert.deepEqual(optionsFor(x.state.choices), { rate: 44100, kbps: 128 });
  x.set({ format: "midi" });
  assert.deepEqual(optionsFor(x.state.choices), {});
  x.set({ format: "ogg" });
  assert.deepEqual(optionsFor(x.state.choices), { rate: 44100 });
});
