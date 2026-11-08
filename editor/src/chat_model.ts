// What the chat thread shows for a tool call (docs/app_shell.md part 5). No page in here, so the
// tests (tests/chat.test.ts) can run it.

export const esc = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");

/**
 * A tool call: its line, and when it failed what failed. `detail` is the failed command, a new
 * line, then its error (acp.rs `failure_detail`); a detail with no second line is just the error.
 */
export function toolHtml(it: { line: string; status: string; detail?: string }, i: number): string {
  const cls = it.status === "failed" ? "bad" : it.status === "completed" ? "" : "run";
  let why = "";
  if (it.status === "failed" && it.detail) {
    const [first, ...rest] = it.detail.split("\n");
    const error = rest.join(" ").trim();
    why = error
      ? `<div class="why"><code>${esc(first)}</code><div>${esc(error)}</div></div>`
      : `<div class="why"><div>${esc(first)}</div></div>`;
  }
  return `<div class="m tool ${cls}${why ? " fail" : ""}" data-i="${i}"><div class="line">${esc(it.line)}</div>${why}</div>`;
}
