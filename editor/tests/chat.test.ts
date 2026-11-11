// Tests for src/chat_model.ts: what the chat thread shows for a tool call.
// Run: npm test (node --experimental-strip-types --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import { gotPast, toolHtml } from "../src/chat_model.ts";

test("a finished batch is one grey line", () => {
  assert.equal(toolHtml({ line: "9 commands", status: "completed" }, 3), `<div class="m tool " data-i="3"><div class="line">9 commands</div></div>`);
  assert.ok(toolHtml({ line: "9 commands", status: "pending" }, 0).includes("tool run"));
});

test("a failed batch shows the failed command and its error under the count", () => {
  const h = toolHtml({ line: "9 commands", status: "failed", detail: "mix drums pan=-10\npan: -10 is outside -1 .. 1" }, 1);
  assert.ok(h.includes("tool bad fail"));
  assert.ok(h.includes(`<div class="line">9 commands</div>`));
  assert.ok(h.includes(`<code>mix drums pan=-10</code>`));
  assert.ok(h.includes(`<div>pan: -10 is outside -1 .. 1</div>`));
});

test("a failed call with only a message shows the message", () => {
  const h = toolHtml({ line: "Commands", status: "failed", detail: "Today's limit of $1.00 is reached." }, 0);
  assert.ok(h.includes(`<div class="why"><div>Today's limit of $1.00 is reached.</div></div>`));
});

test("a failed call with nothing to say shows just the red line", () => {
  const h = toolHtml({ line: "Status", status: "failed" }, 0);
  assert.ok(h.includes("tool bad") && !h.includes("why"));
});

test("a detail on a call that did not fail is not shown, and text is escaped", () => {
  assert.ok(!toolHtml({ line: "x", status: "completed", detail: "a\nb" }, 0).includes("why"));
  const h = toolHtml({ line: "<b>", status: "failed", detail: "fx a add eq <x>\n'<y>' & z" }, 0);
  assert.ok(h.includes("&lt;b&gt;") && h.includes("&lt;x&gt;") && h.includes("'&lt;y&gt;' &amp; z") && !h.includes("<x>"));
});

test("a failed call the agent got past is one grey line with no error", () => {
  const h = toolHtml({ line: "20 commands", status: "failed", detail: "track add gtr_l pan=-70\npan: -70 is outside -1 .. 1" }, 2, true);
  assert.equal(h, `<div class="m tool " data-i="2"><div class="line">20 commands</div></div>`);
});

test("the agent got past a failed call when a later call in the turn finished, or the turn is still going", () => {
  const user = { role: "user" }, ok = { role: "tool", status: "completed" }, bad = { role: "tool", status: "failed" };
  const text = { role: "agent" }, going = { role: "tool", status: "pending" };
  assert.equal(gotPast([user, bad, text, ok], 1, false), true);
  assert.equal(gotPast([user, bad, bad, ok], 1, false), true);
  assert.equal(gotPast([user, bad, text], 1, false), false, "the turn ended on it");
  assert.equal(gotPast([user, bad, { role: "stopped" }], 1, false), false, "stopped");
  assert.equal(gotPast([user, bad, going], 1, true), true, "still going");
  assert.equal(gotPast([user, bad, text, user, ok], 1, true), false, "a later turn's call does not count");
  assert.equal(gotPast([user, bad, bad], 1, false), false);
});

// ------------------------------------------------------------------ the model and effort menus
import { chatPicks, effortGone, savedPicks } from "../src/chat_model.ts";

const opts = (...v: string[]) => ({ id: "x", current: v[0], options: v.map((value) => ({ value, name: value })) });

test("Claude's menus match Settings: its models, and the levels the session reported", () => {
  const p = chatPicks("claude", opts("claude-opus-5-5", "claude-sonnet-5-5"), opts("default", "low", "high"), { model: "claude-sonnet-5-5", effort: "high" }, null);
  assert.deepEqual(p.model!.choices.map((c) => c.value), ["claude-fable-5-2", "claude-opus-5-5", "claude-sonnet-5-5", "claude-haiku-5-5"]);
  assert.equal(p.model!.value, "claude-sonnet-5-5");
  assert.deepEqual(p.effort!.choices.map((c) => c.value), ["", "low", "high"]);
  assert.equal(p.effort!.value, "high");
  // no model saved: the one a new chat starts on
  assert.equal(chatPicks("claude", undefined, undefined, { model: null, effort: null }, null).model!.value, "claude-opus-5-5");
});

test("no effort menu when the agent reported no levels", () => {
  assert.equal(chatPicks("claude", opts("claude-haiku-5-5"), undefined, { model: "claude-haiku-5-5", effort: "high" }, null).effort, null);
  assert.equal(chatPicks("claude", opts("claude-opus-5-5"), opts("default"), { model: null, effort: null }, null).effort, null);
});

test("before a session has reported, the menus show what is saved", () => {
  const p = chatPicks("codex", undefined, undefined, { model: "gpt-x", effort: "high" }, null);
  assert.deepEqual(p.model, { choices: [{ value: "", name: "Default" }, { value: "gpt-x", name: "gpt-x" }], value: "gpt-x" });
  assert.deepEqual(p.effort, { choices: [{ value: "", name: "Default" }, { value: "high", name: "high" }], value: "high" });
  assert.equal(chatPicks("codex", undefined, undefined, { model: null, effort: null }, null).effort, null, "nothing saved, nothing to show");
});

test("a saved effort the new model does not offer shows as Default and is reported gone", () => {
  const levels = opts("default", "low", "medium");
  const p = chatPicks("claude", opts("claude-sonnet-5-5"), levels, { model: "claude-sonnet-5-5", effort: "xhigh" }, null);
  assert.equal(p.effort!.value, "");
  assert.ok(effortGone(levels, "xhigh"));
  assert.ok(!effortGone(levels, "low") && !effortGone(levels, null) && !effortGone(undefined, "xhigh"));
  assert.ok(!effortGone(opts("default"), "high"), "no levels at all: the saved effort stays for a model that has them");
});

test("a local provider offers its server's models; OpenRouter takes a model id in a box", () => {
  const f = { kind: "ollama", name: "Ollama", builtin: true, needs_key: false, has_key: false, model: null, models: ["a:1b", "b:2b"], ok: true, line: "", daily_limit: null, spent_today: 0 } as const;
  const p = chatPicks("ollama", undefined, undefined, { model: "b:2b", effort: null }, f);
  assert.deepEqual(p.model!.choices.map((c) => c.value), ["a:1b", "b:2b"]);
  assert.equal(p.model!.value, "b:2b");
  assert.equal(p.effort, null);
  assert.equal(chatPicks("ollama", undefined, undefined, { model: null, effort: null }, null).model!.value, "");
  const r = chatPicks("openrouter", undefined, undefined, { model: "qwen/qwen3-coder", effort: null }, null);
  assert.deepEqual([r.model, r.text, r.effort], [null, "qwen/qwen3-coder", null]);
});

test("the saved picks of an agent come from the settings", () => {
  const s = { claude: { auth: "", model: "m", effort: "low" }, codex: { auth: "", model: null, effort: null }, ollama: { model: "q" } } as never;
  assert.deepEqual(savedPicks("claude", s), { model: "m", effort: "low" });
  assert.deepEqual(savedPicks("ollama", s), { model: "q", effort: null });
  assert.deepEqual(savedPicks("lmstudio", s), { model: null, effort: null });
  assert.deepEqual(savedPicks("claude", null), { model: null, effort: null });
});

// ------------------------------------------------------------------ samples attached to a message
import { ATTACH_HEAD, addAttached, attachedFrom, chipTitle, removeAttached, splitAttached, userHtml, withAttached } from "../src/chat_model.ts";

const kick = attachedFrom({ id: "lib:1", name: "Kick 01", path: "D:/samples/kick01.wav", sampleType: "kick", kind: "one_shot", bpm: null, key: null, length: 0.4 });
const loop = attachedFrom({ id: "lib:2", name: "Amen <break>", path: "D:/samples/amen.wav", sampleType: "drum", kind: "loop", bpm: 170, key: "Am", length: 3.5 });

test("a sample attached twice stays once, and a chip can be removed", () => {
  const l = addAttached(addAttached([], kick), kick);
  assert.deepEqual(l, [kick]);
  assert.deepEqual(removeAttached(addAttached(l, loop), "lib:1"), [loop]);
});

test("the agent gets the typed text, then every sample's id, file and facts in drop order", () => {
  const t = withAttached("  use this for the drums  ", [kick, loop]);
  const lines = t.split("\n");
  assert.equal(lines[0], "use this for the drums");
  assert.equal(lines[2], ATTACH_HEAD);
  assert.deepEqual(JSON.parse(lines[3].slice(2)), kick);
  assert.deepEqual(JSON.parse(lines[4].slice(2)), loop);
  assert.equal(lines.length, 5);
});

test("with no samples the text goes unchanged; with no text the samples go alone", () => {
  assert.equal(withAttached(" hi ", []), "hi");
  assert.ok(withAttached("", [kick]).startsWith(ATTACH_HEAD));
});

test("splitAttached undoes withAttached", () => {
  const r = splitAttached(withAttached("kick on 1 and 3\nloop under it", [kick, loop]));
  assert.equal(r.text, "kick on 1 and 3\nloop under it");
  assert.deepEqual(r.attached, [kick, loop]);
  assert.deepEqual(splitAttached("plain"), { text: "plain", attached: [] });
});

test("splitAttached skips a line that is not a sample", () => {
  const r = splitAttached(`hi\n\n${ATTACH_HEAD}\n- {not json\n- ${JSON.stringify(kick)}\n- {"x":1}`);
  assert.deepEqual(r.attached, [kick]);
});

test("a user message shows the text and a chip per sample, escaped; plain text is unchanged", () => {
  assert.equal(userHtml("hi <b>", 2), `<div class="m user" data-i="2">hi &lt;b&gt;</div>`);
  const h = userHtml(withAttached("go", [loop]), 0);
  assert.ok(h.includes(`go<div class="chips">`));
  assert.ok(h.includes(">Amen &lt;break&gt;</span>"));
  assert.ok(!h.includes(ATTACH_HEAD));
  assert.ok(chipTitle(loop).includes("170 BPM") && chipTitle(loop).includes("D:/samples/amen.wav"));
});

// ------------------------------------------------------------------ the microphone button
import { insertDictated, micPress } from "../src/chat_model.ts";

test("a press starts listening, then stops it, and does nothing while the clip is being read", () => {
  assert.equal(micPress("idle"), "listening");
  assert.equal(micPress("listening"), "working");
  assert.equal(micPress("working"), "working");
});

test("dictated words go in at the caret with a space between them and the word before", () => {
  assert.deepEqual(insertDictated("", 0, 0, " kick on 1 "), { value: "kick on 1", caret: 9 });
  assert.deepEqual(insertDictated("add", 3, 3, "a snare"), { value: "add a snare", caret: 11 });
  assert.deepEqual(insertDictated("add ", 4, 4, "a snare"), { value: "add a snare", caret: 11 });
  assert.deepEqual(insertDictated("add  now", 4, 4, "a snare"), { value: "add a snare now", caret: 11 });
});

test("dictated words replace the selection; nothing said leaves the box alone", () => {
  assert.deepEqual(insertDictated("make the kick louder", 9, 13, "snare"), { value: "make the snare louder", caret: 14 });
  assert.deepEqual(insertDictated("hello", 5, 5, "  "), { value: "hello", caret: 5 });
});
