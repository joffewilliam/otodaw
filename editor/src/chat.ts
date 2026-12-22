// The agent chat in the bottom row (docs/app_shell.md part 5). Rust (src-tauri/src/acp_chat.rs)
// owns the thread and the agent; this file draws them and sends what you type.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import "@xterm/xterm/css/xterm.css";
import "./chat.css";
import { builtinModelValue, effortPatch, isBuiltin, modelPatch, type AgentId, type BuiltinFacts, type EffortOption, type ModelOption, type Settings } from "./settings/model";
import { loadSettings, onSettings, saveSettings } from "./settings/store";
import { addAttached, attachedFrom, chatPicks, chipLabel, chipTitle, effortGone, esc, gotPast, insertDictated, micPress, removeAttached, savedPicks, toolHtml, userHtml, withAttached, type Attached, type Menu, type MicState } from "./chat_model";
import { showError } from "./shell";
import { DRAG_EVENTS, type DragDetail } from "./browser/model";
import { C } from "./theme";

type Opt = { id: string; name: string; kind: string };
type Item =
  | { role: "user"; text: string }
  | { role: "agent"; text: string }
  | { role: "tool"; id: string; line: string; status: string; detail?: string }
  | { role: "permission"; id: number; title: string; options: Opt[]; answer: string | null }
  | { role: "error"; text: string }
  | { role: "stopped" };
type Thread = { id: string; song: string; agent: string; items: Item[] };
export type ChatState = {
  song: string; agent: string; name: string; working: boolean; term: boolean;
  status: { state: string; line: string }; thread: Thread | null;
  /** The model option each agent's last session reported, by agent id. */
  models?: Record<string, ModelOption>;
  /** The effort option each agent's last session reported, by agent id; none for an agent that reported none. */
  efforts?: Record<string, EffortOption>;
};

const el = (id: string) => document.getElementById(id)!;
const thinkingEl = el("thinking");
const threadEl = el("thread"), box = el("chatbox") as HTMLTextAreaElement;
const agentSel = el("chatagent") as HTMLSelectElement;
const statusEl = el("chatstatus"), signinBtn = el("chatsignin"), restartBtn = el("chatrestart");
const stopBtn = el("chatstop"), termWrap = el("term"), topState = el("agentstate");
/// Where the thread and the sign-in terminal stand in the chat panel: `lend` puts them back there.
const homes = [threadEl, termWrap].map((e) => ({ el: e, parent: e.parentElement!, next: e.nextElementSibling }));

let cs: ChatState | null = null;
let song = "";
let term: Terminal | null = null;
let fit: FitAddon | null = null;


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
    case "user": return userHtml(it.text, i);
    case "agent": return `<div class="m agent" data-i="${i}">${rich(it.text)}</div>`;
    case "tool": return toolHtml(it, i, it.status === "failed" && gotPast(cs?.thread?.items || [], i, !!cs?.working));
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

/// A failed call the agent did not get past turns red when its turn ends.
function redrawFailed() {
  const end = atBottom();
  (cs?.thread?.items || []).forEach((it, i) => {
    if (it.role !== "tool" || it.status !== "failed") return;
    const old = threadEl.querySelector(`[data-i="${i}"]`);
    if (old) old.outerHTML = itemHtml(it, i);
  });
  if (end) threadEl.scrollTop = threadEl.scrollHeight;
}

function drawState(s: ChatState) {
  if (s.song !== song && !(s.thread?.song === "Setup" && threadEl.parentElement !== homes[0].parent)) return;
  const threadChanged = cs?.thread?.id !== s.thread?.id || !cs;
  const turnEnded = !!cs?.working && !s.working;
  cs = s;
  (el("chatsend") as HTMLButtonElement).disabled = !song || s.song !== song;
  agentSel.value = s.agent;
  const st = s.status.state;
  statusEl.textContent = st === "connected" ? "Connected" : st === "connecting" ? "Starting" : s.status.line;
  statusEl.className = st === "connected" ? "" : st === "connecting" ? "dim" : "bad";
  signinBtn.hidden = st !== "signin" || s.term;
  restartBtn.hidden = st !== "stopped";
  stopBtn.hidden = !s.working;
  topState.textContent = s.working ? `${s.name}: working` : "";
  thinkingEl.hidden = !s.working;
  thinkingEl.textContent = `${s.name} is thinking`;
  if (threadChanged) drawThread();
  else if (turnEnded) redrawFailed();
  showTerm(s.term || pendingTerm);
  drawPicks();
  localModels();
  for (const w of watchers) w(s);
}

// ------------------------------------------------------------------ model and effort menus

// the same two settings as Settings > Agent: one pick, two places to change it
const picksEl = el("chatpicks");
let saved: Settings | null = null;
// a local provider's models (its server's list), for the agent named in `localFor`
let local: BuiltinFacts | null = null;
let localFor = "";
// a pick of the menus is being applied: the settings change it causes needs no second apply
let picking = false;
// the saved picks of the chat's agent as of the last settings change
let seen = "";

const picksKey = () => (cs && saved ? JSON.stringify(savedPicks(cs.agent, saved.agent)) : "");

function menuHtml(id: string, label: string, m: Menu, off: boolean): string {
  const rows = m.choices.map((c) => `<option value="${esc(c.value)}"${c.value === m.value ? " selected" : ""}>${esc(c.name)}</option>`).join("");
  return `<select id="${id}" aria-label="${label}" title="${label}"${off ? " disabled" : ""}>${rows}</select>`;
}

/// The model and effort menus by the message box. Not redrawn under a menu or box that has focus.
function drawPicks(force = false) {
  if (!force && picksEl.contains(document.activeElement)) return;
  if (!cs || !saved || cs.term) {
    picksEl.hidden = true;
    return;
  }
  const p = chatPicks(cs.agent, cs.models?.[cs.agent], cs.efforts?.[cs.agent], savedPicks(cs.agent, saved.agent), cs.agent === localFor ? local : null);
  // a turn in progress keeps the model it started on: the menus wait for it to end
  const off = cs.working;
  let h = "";
  if (p.model) h += menuHtml("chatmodel", "Model", p.model, off);
  if (p.text != null) h += `<input id="chatmodeltext" aria-label="Model" title="Model" placeholder="Model" spellcheck="false" autocomplete="off" value="${esc(p.text)}"${off ? " disabled" : ""}>`;
  if (p.effort) h += menuHtml("chateffort", "Effort", p.effort, off);
  picksEl.innerHTML = h;
  picksEl.hidden = !h;
}

/// A local provider's own model list, read when it becomes the chat's agent.
function localModels() {
  const id = cs?.agent ?? "";
  if (!isBuiltin(id) || id === "openrouter" || id === localFor) return;
  localFor = id;
  local = null;
  invoke<BuiltinFacts>("builtin_check", { kind: id })
    .then((f) => {
      if (localFor === id) {
        local = f;
        drawPicks();
      }
    })
    .catch(() => {});
}

picksEl.addEventListener("change", async (e) => {
  const t = e.target as HTMLSelectElement | HTMLInputElement;
  if (!cs || !saved) return;
  const agent = cs.agent as AgentId;
  picking = true;
  try {
    if (t.id === "chatmodel") await saveSettings(modelPatch(agent, t.value));
    else if (t.id === "chateffort") await saveSettings(effortPatch(agent, t.value));
    else if (t.id === "chatmodeltext") {
      const r = builtinModelValue(t.value);
      if ("error" in r) throw r.error;
      await saveSettings(modelPatch(agent, r.value ?? ""));
    }
    if (!isBuiltin(agent)) {
      // the open session goes on, on the new pick, from the next message
      await invoke("chat_apply");
      drawState(await invoke<ChatState>("chat_state", { song }));
      // the new model may not offer the effort that was picked: back to Default
      if (t.id === "chatmodel" && saved && effortGone(cs?.efforts?.[agent], savedPicks(agent, saved.agent).effort)) {
        await saveSettings(effortPatch(agent, ""));
        await invoke("chat_apply");
      }
    }
  } catch (err) {
    showError(String(err));
  } finally {
    picking = false;
  }
  (document.activeElement as HTMLElement | null)?.blur();
  drawPicks(true);
});
loadSettings().then((s) => { saved = s; seen = picksKey(); drawPicks(); }).catch(() => {});
onSettings((s) => {
  saved = s;
  const key = picksKey();
  // a pick changed in Settings reaches the open session now, so its effort levels follow the model
  if (!picking && seen && key !== seen && cs && !cs.working && !isBuiltin(cs.agent)) {
    invoke("chat_apply").catch(() => {});
  }
  seen = key;
  drawPicks();
});

// a setup screen's Sign in is starting: keep the terminal up until the login's own state arrives
let pendingTerm = false;

function showTerm(on: boolean) {
  termWrap.hidden = !on;
  threadEl.hidden = on;
  if (!on) return;
  if (!term) {
    term = new Terminal({ fontFamily: "Consolas, monospace", fontSize: 12, theme: { background: C.well, foreground: C.fg1 }, cursorBlink: true });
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

// ------------------------------------------------------------------ samples dragged in from the browser
const attachEl = el("chatattach");
let attached: Attached[] = [];

function drawAttached() {
  attachEl.hidden = attached.length === 0;
  attachEl.innerHTML = attached
    .map((a) => `<span class="chip" title="${esc(chipTitle(a))}"><span>${esc(chipLabel(a))}</span><button data-id="${esc(a.id)}" aria-label="Remove ${esc(a.name)}">×</button></span>`)
    .join("");
}
attachEl.addEventListener("click", (e) => {
  const id = (e.target as HTMLElement).closest("button")?.getAttribute("data-id");
  if (id == null) return;
  attached = removeAttached(attached, id);
  drawAttached();
});

const chatPanel = el("chat");
const sampleIn = (e: Event) => (e as CustomEvent<DragDetail>).detail.payload.type === "sample";
chatPanel.addEventListener(DRAG_EVENTS.over, (e) => {
  if (!sampleIn(e)) return;
  e.preventDefault();
  chatPanel.classList.add("drop-ok");
});
chatPanel.addEventListener(DRAG_EVENTS.leave, () => chatPanel.classList.remove("drop-ok"));
chatPanel.addEventListener(DRAG_EVENTS.drop, (e) => {
  chatPanel.classList.remove("drop-ok");
  const p = (e as CustomEvent<DragDetail>).detail.payload;
  if (p.type !== "sample") return;
  attached = addAttached(attached, attachedFrom(p));
  drawAttached();
  box.focus();
});

// ------------------------------------------------------------------ the microphone
const micBtn = el("chatmic");
let mic: MicState = "idle";
let micSong = "";

function drawMic() {
  micBtn.classList.toggle("rec", mic === "listening");
  micBtn.classList.toggle("busy", mic === "working");
  (micBtn as HTMLButtonElement).disabled = mic === "working";
  micBtn.title = mic === "listening" ? "Stop" : "Dictate";
  micBtn.setAttribute("aria-label", micBtn.title);
}

invoke<boolean>("dictate_available").then((ok) => (micBtn.hidden = !ok)).catch(() => {});

micBtn.addEventListener("click", async () => {
  if (mic === "working") return;
  const next = micPress(mic);
  if (next === "listening") {
    micSong = song;
    mic = next;
    drawMic();
    try {
      await invoke("dictate_start");
    } catch (err) {
      mic = "idle";
      drawMic();
      showError(String(err));
    }
    return;
  }
  mic = next;
  drawMic();
  try {
    const said = await invoke<string>("dictate_stop");
    if (micSong === song) {
      const r = insertDictated(box.value, box.selectionStart, box.selectionEnd, said);
      box.value = r.value;
      box.setSelectionRange(r.caret, r.caret);
    }
  } catch (err) {
    showError(String(err));
  }
  mic = "idle";
  drawMic();
  box.focus();
});
// a click that moves focus away from the box would put the caret at the end; keep it where it was
micBtn.addEventListener("mousedown", (e) => e.preventDefault());

async function sendChat() {
  if (!song || cs?.song !== song || (!box.value.trim() && !attached.length)) return;
  const target = song, draft = box.value, chips = attached;
  box.value = "";
  attached = [];
  drawAttached();
  try {
    await invoke("chat_send", { text: withAttached(draft, chips), song: target });
  } catch (err) {
    if (song !== target) return;
    box.value = [draft, box.value].filter(Boolean).join("\n");
    attached = [...chips, ...attached];
    drawAttached();
    drawItem(cs?.thread?.items.length ?? 0, { role: "error", text: String(err) });
  }
}
el("chatsend").addEventListener("click", () => void sendChat());
box.addEventListener("keydown", (e) => {
  if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
    e.preventDefault();
    void sendChat();
  }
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
  box.value = "";
  attached = [];
  drawAttached();
  drawThread();
  thinkingEl.hidden = true;
  (el("chatsend") as HTMLButtonElement).disabled = true;
  while (song === name) {
    const state = await invoke<ChatState>("chat_state", { song: name }).catch(() => null);
    if (!state || song !== name) return;
    if (state.song === name) {
      drawState(state);
      return;
    }
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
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
  if (host) host.append(threadEl, termWrap);
  else {
    // back where the page has them, whatever stands around them there
    for (const h of homes) h.parent.insertBefore(h.el, h.next);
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
