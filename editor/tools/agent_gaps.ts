// Lists what the user can do in the page that the agent cannot. The page's actions are the commands
// registered in src-tauri/src/main.rs; tools/agent_gaps.json says for each how the agent does it,
// why it is left to the user, or that it is a gap. A command in main.rs that the table does not
// know, or a table entry for a command that is gone, is an error, so the list stays whole.
//
// Run from editor/: node --experimental-strip-types --no-warnings tools/agent_gaps.ts
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

export type Kind = "agent" | "user" | "gap";
export type Table = Record<string, [Kind, string]>;

/** The command names in `tauri::generate_handler![ ... ]`, without module paths and comments. */
export function handlers(mainRs: string): string[] {
  const at = mainRs.indexOf("generate_handler![");
  if (at < 0) throw new Error("no generate_handler! in main.rs");
  const end = mainRs.indexOf("])", at);
  const body = mainRs
    .slice(at + "generate_handler![".length, end)
    .split("\n")
    .map((l) => l.replace(/\/\/.*$/, ""))
    .join(" ");
  return body
    .split(",")
    .map((s) => s.trim().split("::").pop()!)
    .filter((s) => /^[a-z_0-9]+$/.test(s));
}

export type Report = { agent: string[]; user: string[]; gaps: [string, string][]; unknown: string[]; stale: string[] };

export function report(names: string[], table: Table): Report {
  const known = Object.keys(table).filter((k) => !k.startsWith("_"));
  const r: Report = { agent: [], user: [], gaps: [], unknown: names.filter((n) => !table[n]), stale: known.filter((k) => !names.includes(k)) };
  for (const n of names) {
    const e = table[n];
    if (!e) continue;
    if (e[0] === "agent") r.agent.push(n);
    else if (e[0] === "user") r.user.push(n);
    else r.gaps.push([n, e[1]]);
  }
  return r;
}

export function load(root: string): { names: string[]; table: Table } {
  const names = handlers(readFileSync(`${root}/src-tauri/src/main.rs`, "utf8"));
  const table = JSON.parse(readFileSync(`${root}/tools/agent_gaps.json`, "utf8")) as Table;
  return { names, table };
}

export function text(r: Report): string {
  const out = [`Page actions: ${r.agent.length + r.user.length + r.gaps.length}. The agent does ${r.agent.length}; ${r.user.length} are left to the user on purpose.`];
  out.push(`Gaps (the user can, the agent can not): ${r.gaps.length}`);
  for (const [n, why] of r.gaps) out.push(`  ${n}: ${why}`);
  if (r.unknown.length) out.push(`Not in the table: ${r.unknown.join(", ")}`);
  if (r.stale.length) out.push(`In the table, not in main.rs: ${r.stale.join(", ")}`);
  return out.join("\n");
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  const root = fileURLToPath(new URL("..", import.meta.url));
  const { names, table } = load(root);
  const r = report(names, table);
  console.log(text(r));
  if (r.unknown.length || r.stale.length) process.exit(1);
}
