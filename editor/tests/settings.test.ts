// Tests for src/settings/model.ts: folder lists, the audio pickers, numbers, the agent checks and
// the plugin list of the settings window. Run: npm test (node --experimental-strip-types --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  AGENTS, SECTIONS, actionLabel, addFolder, audioPatch, bufferChoices, bufferText, checks, defaultDeviceLabel, deviceChoices,
  firstFailing, folderName, hasSurge, installText, normalizeFolder, pluginRows, pluginSummary, rateLine, rateText, removeFolder,
  rowStatus, sameFolder, scanLine, updateOffer, wholeNumber,
  type AgentFacts, type Device, type PluginsInfo,
} from "../src/settings/model.ts";

test("sections follow the spec's table, minus the two that are not built", () => {
  assert.deepEqual(SECTIONS.map((s) => s.id), ["general", "audio", "midi", "sounds", "plugins", "agent", "versions"]);
  assert.deepEqual(AGENTS.map((a) => a.id), ["codex", "claude"]);
});

test("folders are kept with forward slashes and no trailing slash", () => {
  assert.equal(normalizeFolder("C:\\Samples\\Drums\\"), "C:/Samples/Drums");
  assert.equal(normalizeFolder("  D:/a/b//  "), "D:/a/b");
  assert.equal(normalizeFolder("C:\\"), "C:/");
  assert.equal(folderName("C:/Samples/Drums"), "Drums");
  assert.ok(sameFolder("C:\\Samples\\", "c:/samples"));
});

test("adding a folder twice, or an empty one, changes nothing", () => {
  const a = addFolder([], "D:\\Loops\\");
  assert.deepEqual(a, ["D:/Loops"]);
  assert.equal(addFolder(a, "d:/loops"), a);
  assert.equal(addFolder(a, "   "), a);
  assert.deepEqual(addFolder(a, "E:/More"), ["D:/Loops", "E:/More"]);
  assert.deepEqual(removeFolder(["D:/Loops", "E:/More"], "d:\\loops"), ["E:/More"]);
});

test("buffer sizes come from what the device takes", () => {
  const d: Device = { name: "A", default: true, buffer_min: 128, buffer_max: 1024 };
  assert.deepEqual(bufferChoices(d), [128, 256, 512, 1024]);
  assert.deepEqual(bufferChoices({ ...d, buffer_min: null, buffer_max: null }), [64, 128, 256, 512, 1024, 2048]);
  assert.deepEqual(bufferChoices(undefined), [64, 128, 256, 512, 1024, 2048]);
  assert.equal(bufferText(256, 48000), "256 samples, 5.3 ms");
  assert.equal(bufferText(2048, 48000), "2048 samples, 43 ms");
  assert.equal(rateText(48000), "48 kHz");
  assert.equal(rateText(44100), "44.1 kHz");
});

test("the audio patch clears a setting with null", () => {
  assert.deepEqual(audioPatch("Speakers", 256), { audio: { output: "Speakers", buffer: 256 } });
  assert.deepEqual(audioPatch(null, null), { audio: { output: null, buffer: null } });
});

test("a saved device that is unplugged stays in the list, marked", () => {
  const devs: Device[] = [{ name: "Speakers", default: true, buffer_min: null, buffer_max: null }, { name: "USB DAC", default: false, buffer_min: null, buffer_max: null }];
  assert.deepEqual(deviceChoices(devs, "USB DAC").map((r) => r.label), ["Speakers", "USB DAC"]);
  const rows = deviceChoices(devs, "Old interface");
  assert.deepEqual(rows[2], { value: "Old interface", label: "Old interface (not connected)", missing: true });
  assert.equal(deviceChoices(devs, null).length, 2);
});

test("the output picker's first line names the Windows default, and the rate line says when it converts", () => {
  const devs: Device[] = [{ name: "Speakers", default: true, buffer_min: null, buffer_max: null }];
  assert.equal(defaultDeviceLabel(devs), "Windows default (Speakers)");
  assert.equal(defaultDeviceLabel([]), "Windows default");
  const open = { device: "Speakers", rate: 48000, channels: 2, buffer: null };
  assert.equal(rateLine(open, 48000), "48 kHz");
  assert.equal(rateLine({ ...open, rate: 44100 }, 48000), "44.1 kHz, converted from 48 kHz");
  assert.equal(rateLine(null, 48000), "No sound output");
});

test("whole numbers are checked against their range", () => {
  assert.deepEqual(wholeNumber(" 2 ", 1, 1440), { value: 2 });
  assert.deepEqual(wholeNumber("0", 1, 1440), { error: "Use a number from 1 to 1440." });
  assert.deepEqual(wholeNumber("70000", 1024, 65535), { error: "Use a number from 1024 to 65535." });
  assert.deepEqual(wholeNumber("2.5", 1, 10), { error: "Type a whole number." });
  assert.deepEqual(wholeNumber("", 1, 10), { error: "Type a whole number." });
});

const facts = (over: Partial<AgentFacts> = {}): AgentFacts => ({
  kind: "claude",
  name: "Claude",
  node: { version: "v22.11.0", ok: true, need: 22 },
  npm: true,
  cli: { path: "C:/Users/me/.local/bin/claude.exe", version: "2.1.3" },
  adapter: { package: "@agentclientprotocol/claude-agent-acp", version: "0.101.0", range: "^0.101.0", folder: "D:/tools/agents/claude" },
  auth: "subscription",
  has_key: false,
  signed_in: true,
  ...over,
});

test("a ready agent passes every check and shows what is billed", () => {
  const c = checks(facts());
  assert.deepEqual(c.map((x) => x.id), ["node", "cli", "adapter", "signin"]);
  assert.ok(c.every((x) => x.ok));
  assert.deepEqual(c.map((x) => x.pass), ["Node.js 22.11.0", "Claude 2.1.3", "Adapter 0.101.0", "Signed in with your Claude plan"]);
  assert.equal(firstFailing(facts()), null);
});

test("each failing state shows the spec's line and one button", () => {
  const f = (over: Partial<AgentFacts>) => firstFailing(facts(over))!;
  assert.deepEqual([f({ cli: { path: null, version: null } }).fail, f({ cli: { path: null, version: null } }).action], ["Claude is not installed.", "get-cli"]);
  assert.deepEqual([f({ adapter: { package: "p", version: null, range: "^1", folder: "x" } }).fail, f({ adapter: { package: "p", version: null, range: "^1", folder: "x" } }).action], ["The Claude adapter is not installed.", "install"]);
  assert.deepEqual([f({ signed_in: false }).fail, f({ signed_in: false }).action], ["Sign in to Claude.", "sign-in"]);
  assert.equal(f({ node: { version: null, ok: false, need: 22 } }).fail, "Node.js is not installed.");
  assert.equal(f({ node: { version: "v20.1.0", ok: false, need: 22 } }).fail, "Node.js 22 or later is needed.");
  // the first failing check wins: Node.js before the sign-in
  assert.equal(f({ node: { version: null, ok: false, need: 22 }, signed_in: false }).id, "node");
  // a sign-in check that could not run is not a pass
  assert.equal(f({ signed_in: null }).id, "signin");
});

test("with an API key the last check is the key, not the sign-in", () => {
  const none = firstFailing(facts({ auth: "key", has_key: false, signed_in: false }))!;
  assert.deepEqual([none.id, none.fail, none.action], ["signin", "Add an API key.", "add-key"]);
  assert.equal(firstFailing(facts({ auth: "key", has_key: true, signed_in: false })), null);
  assert.equal(checks(facts({ auth: "key", has_key: true }))[3].pass, "API key saved");
});

test("button labels", () => {
  assert.equal(actionLabel("get-cli", "Codex"), "Get Codex");
  assert.equal(actionLabel("install", "Codex"), "Install");
  assert.equal(actionLabel("sign-in", "Claude"), "Sign in");
});

test("an update is offered only for an installed adapter with a newer version in range", () => {
  assert.equal(updateOffer(facts(), { latest: "0.101.3", update: true, error: null }), "Update to 0.101.3");
  assert.equal(updateOffer(facts(), { latest: "0.101.0", update: false, error: null }), null);
  assert.equal(updateOffer(facts(), { latest: null, update: false, error: "offline" }), null);
  assert.equal(updateOffer(facts(), null), null);
  assert.equal(updateOffer(facts({ adapter: { package: "p", version: null, range: "^1", folder: "x" } }), { latest: "1.0.1", update: true, error: null }), null);
});

test("the list line says what the agent needs", () => {
  assert.deepEqual(rowStatus(null, false, false), { text: "Checking", tone: "dim" });
  assert.deepEqual(rowStatus(facts(), false, false), { text: "Ready", tone: "ok" });
  assert.deepEqual(rowStatus(facts(), true, true), { text: "In use", tone: "ok" });
  assert.equal(rowStatus(facts({ signed_in: false }), true, false).text, "Not signed in");
  assert.equal(rowStatus(facts({ auth: "key", has_key: true }), false, false).text, "Ready");
  assert.equal(rowStatus(facts({ auth: "key", has_key: false }), false, false).text, "Needs a key");
  assert.equal(rowStatus(facts({ cli: { path: null, version: null } }), false, false).text, "Not installed");
});

test("npm's lines become short plain ones", () => {
  assert.equal(installText("npm http fetch GET 200 https://registry.npmjs.org/x 12ms"), "Downloading");
  assert.equal(installText("http fetch GET 200 https://registry.npmjs.org/x 12ms"), "Downloading");
  assert.equal(installText("added 14 packages in 3s"), "added 14 packages in 3s");
  assert.equal(installText("up to date in 1s"), "Already up to date");
  assert.equal(installText("x".repeat(200)).length, 90);
  assert.equal(scanLine("  indexed 120 files  "), "indexed 120 files");
});

const info = (): PluginsInfo => ({
  plugins: [
    { id: "b", name: "Vital", vendor: "Matt Tytel", version: "1", kind: "instrument", format: "vst3" },
    { id: "a", name: "Surge XT", vendor: "Surge Synth Team", version: "1", kind: "instrument", format: "vst3" },
    { id: "c", name: "Surge XT Effects", vendor: "Surge Synth Team", version: "1", kind: "effect", format: "clap" },
  ],
  failed: 1,
  failed_list: [{ name: "Broken.vst3", path: "C:/x/Broken.vst3", format: "vst3", error: "did not load" }],
  scanning: false,
});

test("the plugin list sorts by name and puts failed files last", () => {
  const rows = pluginRows(info());
  assert.deepEqual(rows.map((r) => `${r.name}|${r.state}`), ["Surge XT|works", "Surge XT Effects|works", "Vital|works", "Broken.vst3|failed"]);
  assert.equal(rows[0].format, "VST3");
  assert.equal(rows[1].detail, "Effect");
  assert.equal(rows[3].detail, "did not load");
  assert.equal(pluginSummary(info()), "3 plugins, 1 failed");
  assert.equal(pluginSummary({ ...info(), plugins: info().plugins.slice(0, 1), failed: 0, failed_list: [] }), "1 plugin");
});

test("Surge XT is found by its name, not by Surge XT Effects", () => {
  assert.ok(hasSurge(info()));
  assert.ok(!hasSurge({ ...info(), plugins: info().plugins.filter((p) => p.name !== "Surge XT") }));
});
