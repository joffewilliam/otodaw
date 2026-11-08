// Tests for src/browser/model.ts: the tree, the lists, the keys, the click rules and the drag
// payload of the browser panel. Run: npm test (node --experimental-strip-types --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  DRAG_EVENTS, cleanTag, extraNodes, filterPlugins, filterProjects, findNode, fmtBpm, fmtLength, moveIndex, pluginPayload, pressAction,
  sampleCells, samplePayload, searchText, songFit, visibleLines,
  type Plugin, type Project, type SampleRow, type TreeNode,
} from "../src/browser/model.ts";

const node = (id: string, children: TreeNode[] = [], extra: Partial<TreeNode> = {}): TreeNode => ({ id, label: id.toUpperCase(), count: 1, query: "", children, ...extra });

const tree = [
  node("packs", [node("pack:a", [node("dir:a/x"), node("dir:a/y")]), node("pack:b")]),
  node("types", [node("all", [], { query: "" }), node("kick", [], { query: "kick" })]),
];

const row = (o: Partial<SampleRow> = {}): SampleRow => ({
  id: "a/kick_01", name: "kick_01", pack: "a", kind: "one_shot", type: "kick", key: "", bpm: null, length: 0.4, tune: null, note: "", path: "C:\\s\\kick_01.wav", ...o,
});

const plugins: Plugin[] = [
  { id: "v:serum", name: "Serum", vendor: "Xfer", version: "1", kind: "instrument", format: "VST3", category: "Synth" },
  { id: "v:pro-q", name: "Pro-Q 3", vendor: "FabFilter", version: "1", kind: "effect", format: "VST3", category: "EQ" },
  { id: "c:reverb", name: "Reverb", vendor: "CLAP", version: "1", kind: "effect", format: "CLAP", category: "Reverb" },
];

const proj = (name: string, path: string, folder = "D:\\songs"): Project => ({ name, path, folder, bpm: 120, key: "F minor", bars: 32, missing: false });

test("a group's lines show only when it is open", () => {
  const ids = (open: string[]) => visibleLines(tree, new Set(open)).map((l) => l.node.id);
  assert.deepEqual(ids([]), ["packs", "types"]);
  assert.deepEqual(ids(["packs"]), ["packs", "pack:a", "pack:b", "types"]);
  assert.deepEqual(ids(["packs", "pack:a"]), ["packs", "pack:a", "dir:a/x", "dir:a/y", "pack:b", "types"]);
  // a group inside a closed group stays hidden
  assert.deepEqual(ids(["pack:a"]), ["packs", "types"]);
});

test("lines know their depth, whether they open and whether they have children", () => {
  const lines = visibleLines(tree, new Set(["packs"]));
  const a = lines.find((l) => l.node.id === "pack:a")!;
  assert.deepEqual([a.depth, a.open, a.hasKids], [1, false, true]);
  const b = lines.find((l) => l.node.id === "pack:b")!;
  assert.deepEqual([b.depth, b.open, b.hasKids], [1, false, false]);
  assert.equal(lines[0].open, true);
});

test("findNode finds a node at any depth", () => {
  assert.equal(findNode(tree, "dir:a/y")?.id, "dir:a/y");
  assert.equal(findNode(tree, "nope"), null);
});

test("the plugin and project nodes count what they list", () => {
  const [pl, pr] = extraNodes(plugins, { recent: [proj("a", "1")], others: [proj("b", "2"), proj("c", "3")] });
  assert.equal(pl.count, 3);
  assert.deepEqual(pl.children.map((c) => [c.label, c.count, c.plugins]), [["Instruments", 1, "instrument"], ["Effects", 2, "effect"]]);
  assert.equal(pr.count, 3);
  assert.deepEqual(pr.children.map((c) => [c.label, c.count, c.projects]), [["Recent", 1, "recent"], ["All", 3, "all"]]);
  assert.ok([pl, ...pl.children, pr, ...pr.children].every((n) => n.source));
});

test("the search text joins the node's query and the typed words", () => {
  assert.equal(searchText(findNode(tree, "kick"), "  punchy  "), "kick punchy");
  assert.equal(searchText(findNode(tree, "all"), "bpm=90"), "bpm=90");
  assert.equal(searchText(findNode(tree, "kick"), ""), "kick");
  assert.equal(searchText(null, ""), "");
});

test("plugins are filtered by kind and by every typed word", () => {
  assert.deepEqual(filterPlugins(plugins, "all", "").map((p) => p.id), ["v:serum", "v:pro-q", "c:reverb"]);
  assert.deepEqual(filterPlugins(plugins, "effect", "").map((p) => p.id), ["v:pro-q", "c:reverb"]);
  assert.deepEqual(filterPlugins(plugins, "all", "fab eq").map((p) => p.id), ["v:pro-q"]);
  assert.deepEqual(filterPlugins(plugins, "instrument", "reverb"), []);
  assert.deepEqual(filterPlugins(plugins, "all", "SYNTH").map((p) => p.id), ["v:serum"]);
});

test("projects: recent first, then the others, none twice", () => {
  const p = { recent: [proj("one", "D:\\songs\\one")], others: [proj("one", "D:\\songs\\one"), proj("two", "D:\\songs\\two", "D:\\other")] };
  assert.deepEqual(filterProjects(p, "recent", "").map((x) => x.name), ["one"]);
  assert.deepEqual(filterProjects(p, "all", "").map((x) => x.path), ["D:\\songs\\one", "D:\\songs\\two"]);
  assert.deepEqual(filterProjects(p, "all", "other").map((x) => x.name), ["two"]);
  assert.deepEqual(filterProjects(p, "all", "two zzz"), []);
});

test("length and BPM read short", () => {
  assert.equal(fmtLength(null), "");
  assert.equal(fmtLength(0.4), "0.40");
  assert.equal(fmtLength(12.34), "12.3");
  assert.equal(fmtLength(125), "2:05");
  assert.equal(fmtBpm(null), "");
  assert.equal(fmtBpm(0), "");
  assert.equal(fmtBpm(120), "120");
  assert.equal(fmtBpm(119.98), "120");
  assert.equal(fmtBpm(92.5), "92.5");
});

test("a result line has name, type, key, BPM and length", () => {
  assert.deepEqual(sampleCells(row()), { name: "kick_01", type: "kick", key: "", bpm: "", length: "0.40" });
  const loop = sampleCells(row({ kind: "loop", type: "drums", bpm: 92, key: "Am", length: 10.43 }));
  assert.deepEqual(loop, { name: "kick_01", type: "drums loop", key: "Am", bpm: "92", length: "10.4" });
  // a type that already says loop is not doubled; underscores read as spaces
  assert.equal(sampleCells(row({ kind: "loop", type: "bass_loop" })).type, "bass loop");
  assert.equal(sampleCells(row({ type: "open_hat" })).type, "open hat");
  assert.equal(sampleCells(row({ kind: "instrument", type: "" })).type, "instr");
});

test("arrow keys stay inside the list", () => {
  assert.equal(moveIndex(-1, 1, 5), 0);
  assert.equal(moveIndex(-1, -1, 5), 4);
  assert.equal(moveIndex(2, 1, 5), 3);
  assert.equal(moveIndex(4, 1, 5), 4);
  assert.equal(moveIndex(0, -1, 5), 0);
  assert.equal(moveIndex(1, 1e9, 5), 4);
  assert.equal(moveIndex(3, -1e9, 5), 0);
  assert.equal(moveIndex(0, 1, 0), -1);
});

test("a click plays a sample, a click on the one playing stops it", () => {
  assert.equal(pressAction(null, "a"), "play");
  assert.equal(pressAction({ id: "b" }, "a"), "play");
  assert.equal(pressAction({ id: "a" }, "a"), "stop");
});

test("the preview follows the top bar only when it holds a tempo", () => {
  assert.deepEqual(songFit("120", "F minor", true), { bpm: 120, key: "F minor", follow: true });
  assert.deepEqual(songFit("92.5", "", false), { bpm: 92.5, key: "", follow: false });
  assert.equal(songFit("", "F minor", true), null);
  assert.equal(songFit("0", "F minor", true), null);
  assert.equal(songFit("abc", "", true), null);
});

test("a dragged sample carries its id, file and what fits to it", () => {
  const p = samplePayload(row({ kind: "loop", type: "drums", bpm: 92, key: "Am", length: 10.4 }))!;
  assert.deepEqual(p, {
    type: "sample", id: "a/kick_01", name: "kick_01", path: "C:\\s\\kick_01.wav", sampleType: "drums", kind: "loop", bpm: 92, key: "Am", length: 10.4,
  });
  assert.equal(samplePayload(row({ key: "" }))!.key, null);
  // a catalogue instrument has no file, so it can't be dropped
  assert.equal(samplePayload(row({ kind: "instrument", path: "" })), null);
  assert.equal(samplePayload(row({ path: "" })), null);
});

test("a dragged plugin carries its id and kind", () => {
  assert.deepEqual(pluginPayload(plugins[1]), { type: "plugin", id: "v:pro-q", name: "Pro-Q 3", vendor: "FabFilter", kind: "effect", format: "VST3" });
});

test("the drag events are named once", () => {
  assert.deepEqual(DRAG_EVENTS, { over: "browser-dragover", leave: "browser-dragleave", drop: "browser-drop" });
});

test("a tag is kept as one lower-case word", () => {
  assert.equal(cleanTag("  Punchy Kick "), "punchy-kick");
  assert.equal(cleanTag("dark"), "dark");
  assert.equal(cleanTag("   "), null);
  assert.equal(cleanTag("a=b"), null);
  assert.equal(cleanTag("x".repeat(33)), null);
});

test("the result line leaves room for the star and keeps the user's marks on the row", () => {
  const r = row({ fav: true, tags: ["mine"] });
  assert.equal(r.fav, true);
  assert.deepEqual(r.tags, ["mine"]);
  assert.equal(sampleCells(r).name, "kick_01");
});
