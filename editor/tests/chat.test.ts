// Tests for src/chat_model.ts: what the chat thread shows for a tool call.
// Run: npm test (node --experimental-strip-types --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import { toolHtml } from "../src/chat_model.ts";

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

// ------------------------------------------------------------------ the model and effort menus
import { chatPicks, effortGone, savedPicks } from "../src/chat_model.ts";

const opts = (...v: string[]) => ({ id: "x", current: v[0], options: v.map((value) => ({ value, name: value })) });

test("Claude's menus match Settings: its three models, and the levels the session reported", () => {
  const p = chatPicks("claude", opts("claude-opus-5-5", "claude-sonnet-5-5"), opts("default", "low", "high"), { model: "claude-sonnet-5-5", effort: "high" }, null);
  assert.deepEqual(p.model!.choices.map((c) => c.value), ["claude-opus-5-5", "claude-sonnet-5-5", "claude-haiku-5-5"]);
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
