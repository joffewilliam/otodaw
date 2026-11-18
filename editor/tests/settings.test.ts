// Tests for src/settings/model.ts: folder lists, the audio pickers, numbers, the agent checks and
// the plugin list of the settings window. Run: npm test (node --experimental-strip-types --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  AGENTS, SECTIONS, actionLabel, addFolder, audioPatch, bufferChoices, bufferText, checks, defaultDeviceLabel, deviceChoices,
  canSignOut, firstFailing, folderName, installText, normalizeFolder, pluginRows, pluginSummary, rateLine, rateText, removeFolder,
  rowStatus, sameFolder, scanLine, scanFailures, scanProgressLine, scanShare, updateOffer, wholeNumber, CLAUDE_MODELS, CLAUDE_DEFAULT_MODEL, modelChoices, modelPatch, effortChoices, effortPatch, limitValue, limitText, spentLine, TRANSPORT_SWITCHES, transportPatch, limitReached, dollars,
  type AgentFacts, type Device, type PluginsInfo, type ScanStep,
  builtinCheck, builtinModelChoices, builtinModelValue, builtinRow, isBuiltin, startAgent, type BuiltinFacts,
} from "../src/settings/model.ts";

test("sections follow the spec's table, minus the two that are not built", () => {
  assert.deepEqual(SECTIONS.map((s) => s.id), ["general", "audio", "midi", "sounds", "plugins", "agent", "versions", "shortcuts", "theme"]);
  assert.deepEqual(AGENTS.map((a) => a.id), ["codex", "claude", "openrouter", "ollama", "lmstudio"]);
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
  model: "claude-opus-5-5",
  effort: null,
  daily_limit: null,
  spent_today: 0,
  ...over,
});

test("a ready agent passes every check and shows what is billed", () => {
  const c = checks(facts());
  assert.deepEqual(c.map((x) => x.id), ["node", "cli", "adapter", "signin"]);
  assert.ok(c.every((x) => x.ok));
  assert.deepEqual(c.map((x) => x.pass), ["Node.js 22.11.0", "Claude 2.1.3", "Adapter 0.101.0", "Signed in with your Claude plan"]);
  assert.equal(firstFailing(facts()), null);
});

test("Sign out shows only when signed in with a plan", () => {
  assert.equal(canSignOut(facts({ signed_in: true })), true);
  assert.equal(canSignOut(facts({ signed_in: false })), false);
  assert.equal(canSignOut(facts({ signed_in: null })), false);
  assert.equal(canSignOut(facts({ auth: "key", has_key: true, signed_in: true })), false);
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

test("a blocked plugin stays in the list as blocked, and the summary counts it", () => {
  const withBlocked: PluginsInfo = { ...info(), plugins: info().plugins.slice(1), blocked: [info().plugins[0]] };
  const rows = pluginRows(withBlocked);
  assert.deepEqual(rows.map((r) => `${r.name}|${r.state}`), ["Surge XT|works", "Surge XT Effects|works", "Vital|blocked", "Broken.vst3|failed"]);
  assert.equal(rows[2].id, "b");
  assert.equal(pluginSummary(withBlocked), "2 plugins, 1 failed, 1 blocked");
  assert.equal(pluginSummary({ ...info(), failed: 0, failed_list: [], blocked: [info().plugins[0]] }), "3 plugins, 1 blocked");
});

test("the search keeps the rows that have every word in the name, vendor, format or reason", () => {
  const names = (q: string) => pluginRows(info(), q).map((r) => r.name);
  assert.deepEqual(names("surge"), ["Surge XT", "Surge XT Effects"]);
  assert.deepEqual(names("SURGE effects"), ["Surge XT Effects"]);
  assert.deepEqual(names("clap"), ["Surge XT Effects"]);
  assert.deepEqual(names("matt"), ["Vital"]);
  assert.deepEqual(names("did not"), ["Broken.vst3"]);
  assert.deepEqual(names("instrument"), ["Surge XT", "Vital"]);
  assert.deepEqual(names("nothing like this"), []);
  assert.equal(names("  ").length, 4);
});

test("a scan shows how many files are done and lists the ones that failed", () => {
  const step = (done: number, total: number, path: string | null, status: string | null, error: string | null = null): ScanStep => ({ done, total, path, status, error });
  assert.equal(scanProgressLine(null), "Scanning plugins");
  assert.equal(scanProgressLine(step(0, 0, null, null)), "Scanning plugins");
  assert.equal(scanProgressLine(step(0, 12, null, null)), "Scanning 1 of 12");
  assert.equal(scanProgressLine(step(12, 12, "C:/x/A.vst3", "ok")), "Scanning 12 of 12");
  assert.equal(scanShare(step(3, 12, null, null)), 0.25);
  assert.equal(scanShare(step(0, 0, null, null)), null);
  let f = scanFailures([], step(1, 3, "C:/x/Fine.vst3", "ok"));
  assert.deepEqual(f, []);
  f = scanFailures(f, step(2, 3, "C:/x/Bad.vst3", "crashed", "the scan process crashed (exit code 0xc0000005)"));
  f = scanFailures(f, step(3, 3, "C:/y/Slow.clap", "timed_out", "no answer within 60 s"));
  assert.deepEqual(f.map((x) => `${x.name}: ${x.error}`), ["Bad.vst3: the scan process crashed (exit code 0xc0000005)", "Slow.clap: no answer within 60 s"]);
  assert.equal(scanFailures(f, step(3, 3, "C:/x/Bad.vst3", "failed", null)).length, 2, "a file is listed once");
});

// ------------------------------------------------------------------ model and spending limit

test("Claude's model list starts on its best model and keeps what the adapter adds", () => {
  assert.deepEqual(CLAUDE_MODELS.map((m) => m.value), ["claude-fable-5-2", "claude-opus-5-5", "claude-sonnet-5-5", "claude-haiku-5-5"]);
  assert.ok(CLAUDE_MODELS.some((m) => m.value === CLAUDE_DEFAULT_MODEL));
  assert.deepEqual(modelChoices("claude", null, "claude-opus-5-5"), CLAUDE_MODELS);
  const reported = {
    id: "model",
    current: "default",
    options: [{ value: "default", name: "Default" }, { value: "claude-sonnet-5-5", name: "Sonnet" }, { value: "claude-opus-5-5[1m]", name: "Opus 1M" }],
  };
  assert.deepEqual(modelChoices("claude", reported, null).map((m) => m.value), ["claude-fable-5-2", "claude-opus-5-5", "claude-sonnet-5-5", "claude-haiku-5-5", "claude-opus-5-5[1m]"]);
  // a saved model no list has stays, so the picker shows what the next chat uses
  assert.equal(modelChoices("claude", null, "claude-old-1").at(-1)!.value, "claude-old-1");
});

test("Codex's list is its own default, then what the adapter reported", () => {
  assert.deepEqual(modelChoices("codex", null, null), [{ value: "", name: "Default" }]);
  const reported = { id: "model", current: "gpt-x", options: [{ value: "gpt-x", name: "GPT X" }, { value: "gpt-y", name: "" }] };
  assert.deepEqual(modelChoices("codex", reported, null), [{ value: "", name: "Default" }, { value: "gpt-x", name: "GPT X" }, { value: "gpt-y", name: "gpt-y" }]);
});

test("the transport switches write play and record under agent", () => {
  assert.deepEqual(TRANSPORT_SWITCHES.map((t) => t.key), ["play", "record"]);
  assert.deepEqual(transportPatch("record", true), { agent: { record: true } });
  assert.deepEqual(transportPatch("play", false), { agent: { play: false } });
});

test("picking a model writes it; Default takes it out", () => {
  assert.deepEqual(modelPatch("claude", "claude-haiku-5-5"), { agent: { claude: { model: "claude-haiku-5-5" } } });
  assert.deepEqual(modelPatch("codex", ""), { agent: { codex: { model: null } } });
});

test("the effort list shows only what the adapter reports, and nothing when it reports none", () => {
  assert.deepEqual(effortChoices(null, null), []);
  assert.deepEqual(effortChoices(undefined, "high"), [], "a saved level shows nothing without a reported list");
  assert.deepEqual(effortChoices({ id: "effort", current: "default", options: [{ value: "default", name: "Default" }] }, null), []);
  const reported = {
    id: "effort", current: "default",
    options: [{ value: "default", name: "Default" }, { value: "low", name: "Low" }, { value: "high", name: "" }],
  };
  // Default is the adapter's own, once; then the levels as reported
  assert.deepEqual(effortChoices(reported, null), [{ value: "", name: "Default" }, { value: "low", name: "Low" }, { value: "high", name: "high" }]);
  // a saved level the adapter doesn't offer now stays, so the picker shows what the next chat asks for
  assert.equal(effortChoices(reported, "xhigh").at(-1)!.value, "xhigh");
  assert.equal(effortChoices(reported, "low").length, 3);
});

test("picking an effort writes it under the agent; Default takes it out", () => {
  assert.deepEqual(effortPatch("claude", "high"), { agent: { claude: { effort: "high" } } });
  assert.deepEqual(effortPatch("codex", ""), { agent: { codex: { effort: null } } });
});

test("the limit box takes dollars, empty is no limit", () => {
  assert.deepEqual(limitValue(""), { value: null });
  assert.deepEqual(limitValue(" 5 "), { value: 5 });
  assert.deepEqual(limitValue("$2.50"), { value: 2.5 });
  assert.deepEqual(limitValue(".5"), { value: 0.5 });
  for (const bad of ["five", "1.234", "-1", "1e3"]) assert.ok("error" in limitValue(bad), bad);
  assert.deepEqual(limitValue("0"), { error: "Use an amount from 0.01 to 10000." });
  assert.deepEqual(limitValue("10001"), { error: "Use an amount from 0.01 to 10000." });
  assert.equal(limitText(null), "");
  assert.equal(limitText(5), "5.00");
});

test("today's spend line and when the limit is reached", () => {
  assert.equal(spentLine(0.4249, 5), "Today: $0.42 of $5.00");
  assert.equal(spentLine(1.5, null), "Today: $1.50");
  assert.equal(dollars(-1), "$0.00");
  assert.equal(limitReached(5, 5), true);
  assert.equal(limitReached(4.99, 5), false);
  assert.equal(limitReached(100, null), false);
});

// ------------------------------------------------------------------ the built-in agent

const ollama = (over: Partial<BuiltinFacts> = {}): BuiltinFacts => ({
  kind: "ollama", name: "Ollama", builtin: true, needs_key: false, has_key: false, model: "qwen2.5:7b",
  models: ["llama3.1:8b", "qwen2.5:7b"], ok: true, line: "", daily_limit: null, spent_today: 0, ...over,
});
const openrouter = (over: Partial<BuiltinFacts> = {}): BuiltinFacts => ({
  kind: "openrouter", name: "OpenRouter", builtin: true, needs_key: true, has_key: true, model: "qwen/qwen3-coder",
  models: [], ok: true, line: "", daily_limit: 5, spent_today: 0.42, ...over,
});

test("the built-in providers follow Codex and Claude in the list", () => {
  assert.deepEqual(AGENTS.map((a) => a.name), ["Codex", "Claude", "OpenRouter", "Ollama", "LM Studio"]);
  assert.deepEqual(AGENTS.filter((a) => isBuiltin(a.id)).map((a) => a.id), ["openrouter", "ollama", "lmstudio"]);
  assert.equal(startAgent("lmstudio"), "lmstudio");
  assert.equal(startAgent(undefined), "claude");
  assert.equal(startAgent("gemini"), "claude");
});

test("each failing provider shows one line and one button", () => {
  assert.deepEqual(builtinCheck(ollama({ ok: false, line: "Ollama is not running.", models: [] })), { ok: false, line: "Ollama is not running.", action: "check" });
  assert.deepEqual(builtinCheck(ollama({ ok: false, line: "No models. Pull one in Ollama.", models: [] })), { ok: false, line: "No models. Pull one in Ollama.", action: "check" });
  assert.deepEqual(builtinCheck(openrouter({ ok: false, line: "Key refused." })), { ok: false, line: "Key refused.", action: "remove-key" });
  // no key: the key box has the button
  assert.deepEqual(builtinCheck(openrouter({ has_key: false, ok: false, line: "Add an API key." })), { ok: false, line: "Add an API key.", action: null });
  assert.deepEqual(builtinCheck(ollama({ model: null })), { ok: false, line: "Pick a model.", action: null });
  assert.deepEqual(builtinCheck(ollama()), { ok: true, line: "Ollama is running", action: null });
  assert.deepEqual(builtinCheck(openrouter()), { ok: true, line: "API key saved", action: null });
});

test("the list line of a provider", () => {
  assert.deepEqual(builtinRow(null, false, false), { text: "Checking", tone: "dim" });
  assert.deepEqual(builtinRow(ollama({ ok: false, line: "Ollama is not running." }), false, false), { text: "Not running", tone: "warn" });
  assert.deepEqual(builtinRow(ollama({ ok: false, line: "No models. Pull one in Ollama." }), false, false), { text: "No models", tone: "warn" });
  assert.deepEqual(builtinRow(openrouter({ ok: false, line: "Key refused." }), false, false), { text: "Key refused", tone: "warn" });
  assert.deepEqual(builtinRow(openrouter({ has_key: false }), false, false), { text: "Needs a key", tone: "warn" });
  assert.deepEqual(builtinRow(ollama({ model: null }), false, false), { text: "Pick a model", tone: "warn" });
  assert.deepEqual(builtinRow(ollama(), true, true), { text: "In use", tone: "ok" });
  assert.deepEqual(builtinRow(ollama(), false, false), { text: "Ready", tone: "ok" });
});

test("a local provider's model list comes from its server and keeps the saved model", () => {
  assert.deepEqual(builtinModelChoices(ollama()).map((m) => m.value), ["llama3.1:8b", "qwen2.5:7b"]);
  assert.deepEqual(builtinModelChoices(ollama({ model: null })), [{ value: "", name: "Pick a model" }, { value: "llama3.1:8b", name: "llama3.1:8b" }, { value: "qwen2.5:7b", name: "qwen2.5:7b" }]);
  assert.deepEqual(builtinModelChoices(ollama({ model: "gone:1b" })).map((m) => m.value), ["gone:1b", "llama3.1:8b", "qwen2.5:7b"]);
  // saved under the provider's own table
  assert.deepEqual(modelPatch("ollama", "qwen2.5:7b"), { agent: { ollama: { model: "qwen2.5:7b" } } });
  assert.deepEqual(modelPatch("lmstudio", ""), { agent: { lmstudio: { model: null } } });
});

test("OpenRouter's model box takes a model id", () => {
  assert.deepEqual(builtinModelValue("  qwen/qwen3-coder "), { value: "qwen/qwen3-coder" });
  assert.deepEqual(builtinModelValue("qwen2.5-7b-instruct@q4_k_m"), { value: "qwen2.5-7b-instruct@q4_k_m" });
  assert.deepEqual(builtinModelValue(""), { value: null });
  assert.deepEqual(builtinModelValue("two words"), { error: "That is not a model name." });
});
