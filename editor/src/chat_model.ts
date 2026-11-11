// What the chat thread shows for a tool call (docs/app_shell.md part 5). No page in here, so the
// tests (tests/chat.test.ts) can run it.

import {
  CLAUDE_DEFAULT_MODEL, builtinModelChoices, effortChoices, isBuiltin, modelChoices,
  type AgentId, type BuiltinFacts, type EffortOption, type ModelChoice, type ModelOption, type Settings,
} from "./settings/model.ts";

export const esc = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");

/**
 * A tool call: its line, and when it failed what failed. `detail` is the failed command, a new
 * line, then its error (acp.rs `failure_detail`); a detail with no second line is just the error.
 * A failed call the agent got past (`past`) shows as a finished one.
 */
export function toolHtml(it: { line: string; status: string; detail?: string }, i: number, past = false): string {
  const failed = it.status === "failed" && !past;
  const cls = failed ? "bad" : it.status === "completed" || it.status === "failed" ? "" : "run";
  let why = "";
  if (failed && it.detail) {
    const [first, ...rest] = it.detail.split("\n");
    const error = rest.join(" ").trim();
    why = error
      ? `<div class="why"><code>${esc(first)}</code><div>${esc(error)}</div></div>`
      : `<div class="why"><div>${esc(first)}</div></div>`;
  }
  return `<div class="m tool ${cls}${why ? " fail" : ""}" data-i="${i}"><div class="line">${esc(it.line)}</div>${why}</div>`;
}

/**
 * Whether the agent got past the failed call at `i`: a later call in the same turn finished, or
 * the turn is still going (`working`). A turn runs to the next user message.
 */
export function gotPast(items: { role: string; status?: string }[], i: number, working: boolean): boolean {
  for (let k = i + 1; k < items.length; k++) {
    if (items[k].role === "user") return false;
    if (items[k].role === "tool" && items[k].status === "completed") return true;
  }
  return working;
}

// ------------------------------------------------------------------ samples attached to a message

/** A sample dragged from the browser onto the chat box. The agent gets all of it. */
export type Attached = {
  /** The library id: what `sample <name> <id>` takes. */
  id: string;
  name: string;
  /** The audio file. */
  file: string;
  type: string;
  kind: "loop" | "one_shot";
  bpm: number | null;
  key: string | null;
  /** Length in the browser's unit. */
  length: number | null;
};

/** The line above the attached samples. The thread cuts everything from here down and draws chips. */
export const ATTACH_HEAD = "Attached samples (id is the library id for `sample <name> <id>`; file is the audio file):";

export function attachedFrom(p: { id: string; name: string; path: string; sampleType: string; kind: "loop" | "one_shot"; bpm: number | null; key: string | null; length: number | null }): Attached {
  return { id: p.id, name: p.name, file: p.path, type: p.sampleType, kind: p.kind, bpm: p.bpm, key: p.key, length: p.length };
}

/** `list` with `a` added; a sample that is already attached stays once. */
export function addAttached(list: Attached[], a: Attached): Attached[] {
  return list.some((x) => x.id === a.id) ? list : [...list, a];
}

export function removeAttached(list: Attached[], id: string): Attached[] {
  return list.filter((x) => x.id !== id);
}

/** What goes to the agent: the typed text, then one JSON line per attached sample, in the order they were dropped. */
export function withAttached(text: string, list: Attached[]): string {
  const t = text.trim();
  if (!list.length) return t;
  return `${t}${t ? "\n\n" : ""}${ATTACH_HEAD}\n${list.map((a) => `- ${JSON.stringify(a)}`).join("\n")}`;
}

/** The reverse of `withAttached`: the typed text and the attached samples of a user message. */
export function splitAttached(text: string): { text: string; attached: Attached[] } {
  const at = text.indexOf(ATTACH_HEAD);
  if (at < 0) return { text, attached: [] };
  const attached: Attached[] = [];
  for (const line of text.slice(at + ATTACH_HEAD.length).split("\n")) {
    if (!line.startsWith("- ")) continue;
    try {
      const a = JSON.parse(line.slice(2));
      if (a && typeof a.id === "string" && typeof a.name === "string") attached.push(a);
    } catch { /* not one of ours: skip the line */ }
  }
  return { text: text.slice(0, at).trim(), attached };
}

/** The chip's text: the name. */
export const chipLabel = (a: Attached) => a.name;

/** The chip's hover text: what the agent is told about it. */
export function chipTitle(a: Attached): string {
  return [a.type, a.kind === "loop" ? "loop" : "one shot", a.bpm ? `${Math.round(a.bpm)} BPM` : "", a.key ?? "", a.file].filter(Boolean).join(" · ");
}

/** A user message in the thread: its text, then a chip for each attached sample. */
export function userHtml(text: string, i: number): string {
  const { text: t, attached } = splitAttached(text);
  const chips = attached.map((a) => `<span class="chip" title="${esc(chipTitle(a))}">${esc(chipLabel(a))}</span>`).join("");
  return `<div class="m user" data-i="${i}">${esc(t)}${chips ? `<div class="chips">${chips}</div>` : ""}</div>`;
}

// ------------------------------------------------------------------ the microphone button

/** What the button is doing: waiting, listening, or turning the clip into text. */
export type MicState = "idle" | "listening" | "working";

/** The state after a press: it starts listening from idle, stops from listening, and does nothing while working. */
export function micPress(s: MicState): MicState {
  return s === "idle" ? "listening" : s === "listening" ? "working" : s;
}

/** The message box with `said` put in at the caret (or over the selection), with a space between it and a word before it. */
export function insertDictated(value: string, start: number, end: number, said: string): { value: string; caret: number } {
  const text = said.trim();
  if (!text) return { value, caret: end };
  const before = value.slice(0, start), after = value.slice(end);
  const gap = before && !/\s$/.test(before) ? " " : "";
  const put = gap + text;
  return { value: before + put + after, caret: before.length + put.length };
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
  const model: Menu = { choices: modelChoices(agent as AgentId, models, saved.model), value: saved.model ?? (agent === "claude" ? CLAUDE_DEFAULT_MODEL : "") };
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
