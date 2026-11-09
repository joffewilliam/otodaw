// What the chat thread shows for a tool call (docs/app_shell.md part 5). No page in here, so the
// tests (tests/chat.test.ts) can run it.

import {
  CLAUDE_MODELS, builtinModelChoices, effortChoices, isBuiltin, modelChoices,
  type AgentId, type BuiltinFacts, type EffortOption, type ModelChoice, type ModelOption, type Settings,
} from "./settings/model.ts";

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

// ------------------------------------------------------------------ the model and effort menus

/** One menu: its rows and the row that is picked. */
export type Menu = { choices: ModelChoice[]; value: string };

/** What the chat shows by the message box: a model menu (or, for OpenRouter, a text box), and the effort menu. */
export type ChatPicks = { model: Menu | null; text: string | null; effort: Menu | null };

/** The picks saved for `agent` in the settings: the model and effort the next message uses. */
export function savedPicks(agent: string, s: Settings["agent"] | null): { model: string | null; effort: string | null } {
  if (!s) return { model: null, effort: null };
  if (agent === "claude" || agent === "codex") return { model: s[agent].model, effort: s[agent].effort };
  return { model: (s as unknown as Record<string, { model?: string | null } | undefined>)[agent]?.model ?? null, effort: null };
}

/**
 * The menus for the agent the chat uses, from the settings and what its open session reported.
 * They are the same lists and picks as Settings > Agent. Before a session has reported (no model
 * list yet) the saved model and effort are shown, so a menu is never empty. The effort menu is
 * left out when the agent reported no levels, and a saved effort that the model's list does not
 * offer shows as Default. `builtin` is a local provider's check, for the models its server has.
 */
export function chatPicks(agent: string, models: ModelOption | undefined, efforts: EffortOption | undefined, saved: { model: string | null; effort: string | null }, builtin: BuiltinFacts | null): ChatPicks {
  if (isBuiltin(agent)) {
    // OpenRouter takes any model id: a text box. A local provider offers what its server has.
    if (agent === "openrouter") return { model: null, text: saved.model ?? "", effort: null };
    const f: BuiltinFacts = builtin ?? { kind: agent, name: "", builtin: true, needs_key: false, has_key: false, model: null, models: [], ok: false, line: "", daily_limit: null, spent_today: 0 };
    return { model: { choices: builtinModelChoices({ ...f, model: saved.model }), value: saved.model ?? "" }, text: null, effort: null };
  }
  const model: Menu = { choices: modelChoices(agent as AgentId, models, saved.model), value: saved.model ?? (agent === "claude" ? CLAUDE_MODELS[0].value : "") };
  let rows = effortChoices(efforts, null);
  let value = saved.effort ?? "";
  if (!models && !efforts) {
    // nothing reported yet: show what is saved
    rows = saved.effort ? [{ value: "", name: "Default" }, { value: saved.effort, name: saved.effort }] : [];
  } else if (rows.length && value && !rows.some((r) => r.value === value)) {
    value = "";
  }
  return { model, text: null, effort: rows.length ? { choices: rows, value } : null };
}

/** True when the saved effort is not one of the levels the open session offers now (the model changed). */
export function effortGone(efforts: EffortOption | undefined, saved: string | null): boolean {
  if (!saved) return false;
  const rows = effortChoices(efforts, null);
  return rows.length > 0 && !rows.some((r) => r.value === saved);
}
