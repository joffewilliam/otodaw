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
