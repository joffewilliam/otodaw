// tools/agent_gaps.ts: every command the page can call is in the table, and the table has no
// command that is gone. Run: npm test (node --experimental-strip-types --test).
import { test } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { handlers, load, report, text, type Table } from "../tools/agent_gaps.ts";

test("the handler list is read without paths and comments", () => {
  const src = "tauri::generate_handler![\n  a::b::one, two,\n  // a comment, with a comma\n  three,\n])";
  assert.deepEqual(handlers(src), ["one", "two", "three"]);
});

test("the report sorts commands, and finds ones the table does not know or no longer needs", () => {
  const t: Table = { a: ["agent", "run"], b: ["user", "why"], c: ["gap", "what"], gone: ["agent", "x"] };
  const r = report(["a", "b", "c", "new"], t);
  assert.deepEqual([r.agent, r.user, r.gaps, r.unknown, r.stale], [["a"], ["b"], [["c", "what"]], ["new"], ["gone"]]);
  assert.match(text(r), /Gaps \(the user can, the agent can not\): 1\n {2}c: what/);
});

test("every command the page can call is in tools/agent_gaps.json, and none is left over", () => {
  const { names, table } = load(fileURLToPath(new URL("..", import.meta.url)));
  assert.ok(names.length > 100, `read ${names.length} commands`);
  const r = report(names, table);
  assert.deepEqual(r.unknown, [], "add these to tools/agent_gaps.json");
  assert.deepEqual(r.stale, [], "remove these from tools/agent_gaps.json");
  for (const [n, e] of Object.entries(table)) if (!n.startsWith("_")) assert.ok(e[1].length > 0, `${n} has no text`);
});
