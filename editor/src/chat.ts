// The agent chat in the bottom row (docs/app_shell.md part 5). Rust (src-tauri/src/acp_chat.rs)
// owns the thread and the agent; this file draws them and sends what you type.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import "@xterm/xterm/css/xterm.css";
import "./chat.css";
import type { ModelOption } from "./settings/model";

type Opt = { id: string; name: string; kind: string };
type Item =
  | { role: "user"; text: string }
  | { role: "agent"; text: string }
  | { role: "tool"; id: string; line: string; status: string }
  | { role: "permission"; id: number; title: string; options: Opt[]; answer: string | null }
  | { role: "error"; text: string }
  | { role: "stopped" };
type Thread = { id: string; song: string; agent: string; items: Item[] };
export type ChatState = {
  agent: string; name: string; working: boolean; term: boolean;
  status: { state: string; line: string }; thread: Thread | null;
  /** The model option each agent's last session reported, by agent id. */
  models?: Record<string, ModelOption>;
};

const el = (id: string) => document.getElementById(id)!;
const threadEl = el("thread"), box = el("chatbox") as HTMLTextAreaElement;
const agentSel = el("chatagent") as HTMLSelectElement;
const statusEl = el("chatstatus"), signinBtn = el("chatsignin"), restartBtn = el("chatrestart");
const stopBtn = el("chatstop"), termWrap = el("term"), topState = el("agentstate");

let cs: ChatState | null = null;
let song = "";
let term: Terminal | null = null;
let fit: FitAddon | null = null;

const esc = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");

const inline = (s: string) => s.replace(/`([^`\n]+)`/g, "<code>$1</code>").replace(/\*\*([^*\n]+)\*\*/g, "<b>$1</b>");

/// Markdown table lines (`| a | b |`) into a table; the `|---|` line is dropped.
function table(rows: string[]): string {
  const cells = (r: string) => r.trim().replace(/^\||\|$/g, "").split("|").map((c) => inline(c.trim()));
  const body = rows.filter((r) => !/^\s*\|[\s:|-]+\|\s*$/.test(r));
  const [head, ...rest] = body;
  return `<table><tr>${cells(head).map((c) => `<th>${c}</th>`).join("")}</tr>`
    + rest.map((r) => `<tr>${cells(r).map((c) => `<td>${c}</td>`).join("")}</tr>`).join("") + `</table>`;
}

/// Agent text: escaped, with `code`, **bold**, code blocks and tables kept readable.
function rich(s: string): string {
  const out: string[] = [];
  const parts = esc(s).split(/```[^\n]*\n([\s\S]*?)```/);
  parts.forEach((p, k) => {
    if (k % 2) return out.push(`<pre>${p}</pre>`);
    const lines = p.split("\n");
    for (let i = 0; i < lines.length; ) {
      if (lines[i].trim().startsWith("|")) {
        const t: string[] = [];
        while (i < lines.length && lines[i].trim().startsWith("|")) t.push(lines[i++]);
        out.push(table(t));
      } else {
        const t: string[] = [];
        while (i < lines.length && !lines[i].trim().startsWith("|")) t.push(lines[i++]);
        out.push(inline(t.join("\n")));
      }
    }
  });
  return out.join("");
}

function itemHtml(it: Item, i: number): string {
  switch (it.role) {
    case "user": return `<div class="m user" data-i="${i}">${esc(it.text)}</div>`;
    case "agent": return `<div class="m agent" data-i="${i}">${rich(it.text)}</div>`;
    case "tool": {
      const cls = it.status === "failed" ? "bad" : it.status === "completed" ? "" : "run";
      return `<div class="m tool ${cls}" data-i="${i}">${esc(it.line)}</div>`;
    }
    case "permission": {
      const chosen = it.answer != null ? it.options.find((o) => o.id === it.answer) : null;
      const body = it.answer != null
        ? `<span class="ans">${esc(chosen ? chosen.name : "Cancelled")}</span>`
        : it.options.map((o) => `<button data-p="${it.id}" data-o="${esc(o.id)}" class="${o.kind.startsWith("allow") ? "ok" : ""}">${esc(o.name)}</button>`).join("");
      return `<div class="m perm" data-i="${i}"><div>${esc(it.title)}</div><div class="opts">${body}</div></div>`;
    }
    case "error": return `<div class="m err" data-i="${i}">${esc(it.text)}</div>`;
    case "stopped": return `<div class="m tool" data-i="${i}">Stopped</div>`;
  }
}

const atBottom = () => threadEl.scrollTop + threadEl.clientHeight >= threadEl.scrollHeight - 8;

function drawThread() {
  const items = cs?.thread?.items || [];
  threadEl.innerHTML = items.map(itemHtml).join("");
  threadEl.scrollTop = threadEl.scrollHeight;
}

function drawItem(i: number, it: Item) {
  if (!cs?.thread) return;
  const end = atBottom();
  cs.thread.items[i] = it;
  const old = threadEl.querySelector(`[data-i="${i}"]`);
  if (old) old.outerHTML = itemHtml(it, i);
  else threadEl.insertAdjacentHTML("beforeend", itemHtml(it, i));
  if (end) threadEl.scrollTop = threadEl.scrollHeight;
}

function drawState(s: ChatState) {
  const threadChanged = cs?.thread?.id !== s.thread?.id || !cs;
  cs = s;
  agentSel.value = s.agent;
  const st = s.status.state;
  statusEl.textContent = st === "connected" ? "Connected" : st === "connecting" ? "Starting" : s.status.line;
  statusEl.className = st === "connected" ? "" : st === "connecting" ? "dim" : "bad";
  signinBtn.hidden = st !== "signin" || s.term;
  restartBtn.hidden = st !== "stopped";
  stopBtn.hidden = !s.working;
  topState.textContent = s.working ? `${s.name}: working` : "";
  if (threadChanged) drawThread();
  showTerm(s.term || pendingTerm);
  for (const w of watchers) w(s);
}

// a setup screen's Sign in is starting: keep the terminal up until the login's own state arrives
let pendingTerm = false;

function showTerm(on: boolean) {
  termWrap.hidden = !on;
  threadEl.hidden = on;
  if (!on) return;
  if (!term) {
    term = new Terminal({ fontFamily: "Consolas, monospace", fontSize: 12, theme: { background: "#17191d", foreground: "#d6d9de" }, cursorBlink: true });
    fit = new FitAddon();
    term.loadAddon(fit);
    term.open(el("termbox"));
    // keys and pasted codes go to the agent's own login program, nowhere else
    term.onData((d) => invoke("term_write", { data: d }));
    term.onResize(({ cols, rows }) => invoke("term_resize", { cols, rows }));
  }
  requestAnimationFrame(() => { fit?.fit(); term?.focus(); });
}

listen<any>("chat", (e) => {
  const p = e.payload;
  if (p.kind === "state") drawState(p.state);
  else if (p.kind === "item" && cs?.thread && p.thread === cs.thread.id) drawItem(p.i, p.item);
  else if (p.kind === "thread" && cs?.thread && p.thread.id === cs.thread.id) {
    cs.thread = p.thread;
    drawThread();
  } else if (p.kind === "unread" && cs?.thread && p.thread === cs.thread.id) backInBox(p.texts);
});

/// After Stop: the messages the agent never read go back in the box, before what is typed there.
function backInBox(texts: string[]) {
  const typed = box.value.trim() ? [box.value] : [];
  box.value = [...texts, ...typed].join("\n\n");
  box.setSelectionRange(box.value.length, box.value.length);
}
listen<any>("term", (e) => {
  if (e.payload.data != null) term?.write(e.payload.data);
  if (e.payload.exit != null) term?.write(`\r\n`);
});

box.addEventListener("keydown", (e) => {
  if (e.key === "Enter" && !e.shiftKey) {
    e.preventDefault();
    const text = box.value;
    if (!text.trim()) return;
    box.value = "";
    invoke("chat_send", { text }).catch((err) => drawItem(cs?.thread?.items.length ?? 0, { role: "error", text: String(err) }));
  }
});
threadEl.addEventListener("click", (e) => {
  const b = (e.target as HTMLElement).closest("button[data-p]") as HTMLElement | null;
  if (b) invoke("chat_permission", { id: Number(b.dataset.p), option: b.dataset.o });
});
agentSel.addEventListener("change", () => {
  invoke("chat_use", { agent: agentSel.value }).catch(() => cs && (agentSel.value = cs.agent));
  agentSel.blur();
});
stopBtn.addEventListener("click", () => invoke("chat_stop"));
el("chatnew").addEventListener("click", () => invoke("chat_new"));
restartBtn.addEventListener("click", () => invoke("chat_restart"));
signinBtn.addEventListener("click", () => {
  showTerm(true);
  term!.reset();
  requestAnimationFrame(() => {
    fit?.fit();
    invoke("chat_signin", { cols: term!.cols, rows: term!.rows }).catch((err) => term!.write(String(err)));
  });
});
el("termclose").addEventListener("click", () => invoke("term_close"));
// the thread stays at its end, and the sign-in terminal fits its panel, on every resize and swap
let threadAtEnd = true;
threadEl.addEventListener("scroll", () => (threadAtEnd = atBottom()));
new ResizeObserver(() => threadAtEnd && (threadEl.scrollTop = threadEl.scrollHeight)).observe(threadEl);
new ResizeObserver(() => !termWrap.hidden && fit?.fit()).observe(el("termbox"));
window.addEventListener("keydown", (e) => {
  if (e.ctrlKey && e.key === ".") invoke("chat_stop");
});

/// The agent's name, for the start screen.
export function agentName(): string {
  return cs?.name || agentSel.selectedOptions[0]?.text || "";
}

/// The Agent menu's first line: the agent's name and state, for example `Claude: waiting`.
export function agentLine(): string {
  if (!cs) return `${agentName()}: not started`;
  const st = cs.status.state;
  const what = cs.working ? "working" : st === "connected" ? "waiting" : st === "connecting" ? "starting" : st === "signin" ? "needs sign-in" : "stopped";
  return `${agentName()}: ${what}`;
}

/// An empty project opens with the chat box focused (docs/app_shell.md part 4).
export function focusChat() {
  box.focus();
}

/// The open song changed (main.ts): show that song's chat.
export async function chatSong(name: string) {
  if (name === song) return;
  song = name;
  cs = null;
  drawState(await invoke<ChatState>("chat_state", { song: name }));
}

// ------------------------------------------------------------------ for the setup screens

const watchers = new Set<(s: ChatState) => void>();

/// Call `cb` with the chat state each time it changes (and now, when there is one). Returns the
/// function that stops it.
export function watchChat(cb: (s: ChatState) => void): () => void {
  watchers.add(cb);
  if (cs) cb(cs);
  return () => watchers.delete(cb);
}

/// The thread and the sign-in terminal are one set of elements. A setup screen (Settings > Agent,
/// the first-run wizard) borrows them: they move into `host`, and `lend(null)` puts them back in
/// the chat panel. The agent's answers, its permission buttons and its sign-in all keep working.
export function lend(host: HTMLElement | null) {
  const panel = el("chat");
  if (host) host.append(threadEl, termWrap);
  else {
    panel.insertBefore(threadEl, box);
    panel.insertBefore(termWrap, box);
  }
  requestAnimationFrame(() => !termWrap.hidden && fit?.fit());
}

/// **Sign in** from a setup screen: starts `agent` if it isn't running, and runs its own login in
/// the terminal. Returns the error to show, or null.
export async function signIn(agent: string): Promise<string | null> {
  pendingTerm = true;
  showTerm(true);
  term!.reset();
  await new Promise((r) => requestAnimationFrame(r));
  fit?.fit();
  try {
    await invoke("agent_signin", { agent, cols: term!.cols, rows: term!.rows });
    pendingTerm = false;
    return null;
  } catch (err) {
    pendingTerm = false;
    showTerm(cs?.term ?? false);
    return String(err);
  }
}

/// Ask for the chat state now (a setup screen opens before any song has): this also starts the
/// agent when it isn't running.
export async function refreshChat() {
  drawState(await invoke<ChatState>("chat_state", { song }));
}

/// Send the agent a message from a setup screen, with no song open.
export function setupPrompt(text: string): Promise<void> {
  return invoke("agent_prompt", { text });
}
