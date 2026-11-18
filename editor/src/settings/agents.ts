// The agent setup screen (docs/app_shell.md, Agent setup screen): one list, the details on the
// right. Settings > Agent and the first step of the wizard both mount it. The checks and their
// lines are in model.ts; installing is src-tauri/src/agents.rs; signing in is the agent's own login
// in the terminal (chat.ts), so this page never sees a code or a token.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { lend, refreshChat, signIn, watchChat, type ChatState } from "../chat";
import {
  AGENTS, actionLabel, builtinCheck, builtinModelChoices, builtinModelValue, builtinRow, canSignOut, checks, firstFailing, isBuiltin, startAgent, installText, effortChoices, effortPatch, limitReached, limitText, limitValue, modelChoices, modelPatch, rowStatus, spentLine, TRANSPORT_SWITCHES, transportPatch, updateOffer,
  type AgentFacts, type AgentId, type BuiltinFacts, type BuiltinId, type Check, type Latest,
} from "./model";
import { loadSettings, saveSettings, settings } from "./store";
import { errText, esc, type Mounted } from "./ui";
import "./settings.css";

type Install = { kind: AgentId; lines: string[]; running: boolean; error: string; dry: boolean };

export type AgentOptions = {
  /** Called when an agent becomes connected, or stops being. */
  onConnected?: (connected: boolean) => void;
};

export function mountAgents(host: HTMLElement, opts: AgentOptions = {}): Mounted {
  host.innerHTML = `<div class="agents"><div class="alist"></div><div class="adetail"><div class="abody"></div>`
    + `<div class="aterm" hidden></div></div></div>`;
  const listEl = host.querySelector<HTMLElement>(".alist")!;
  const bodyEl = host.querySelector<HTMLElement>(".abody")!;
  const termEl = host.querySelector<HTMLElement>(".aterm")!;
  lend(termEl);

  const facts: Partial<Record<AgentId, AgentFacts>> = {};
  /** The built-in agent's providers (builtin_check). */
  const bfacts: Partial<Record<BuiltinId, BuiltinFacts>> = {};
  /** What is typed in OpenRouter's model box and not saved yet; null shows the saved model. */
  let modelInput: string | null = null;
  const latest: Partial<Record<AgentId, Latest>> = {};
  let sel: AgentId = startAgent(settings().agent.use);
  let install: Install | null = null;
  let chat: ChatState | null = null;
  let msg = "";
  let keyText = "";
  /** What is typed in the limit box and not saved yet; null shows the saved limit. */
  let limitInput: string | null = null;
  let busy = false;
  let signing = false;
  let wasConnected: boolean | null = null;
  let dead = false;

  const nameOf = (id: AgentId) => AGENTS.find((a) => a.id === id)!.name;
  const connected = () => !!chat && chat.status.state === "connected";
  const inUse = (id: AgentId) => chat?.agent === id;

  // ---------------------------------------------------------------- drawing

  function drawList() {
    listEl.innerHTML = AGENTS.map((a) => {
      const st = isBuiltin(a.id)
        ? builtinRow(bfacts[a.id] ?? null, inUse(a.id), inUse(a.id) && connected())
        : rowStatus(facts[a.id] ?? null, inUse(a.id), inUse(a.id) && connected());
      return `<button class="arow${a.id === sel ? " sel" : ""}" data-a="${a.id}"><span class="an">${esc(a.name)}</span>`
        + `<span class="as ${st.tone}">${esc(st.text)}</span></button>`;
    }).join("");
  }

  function checkHtml(f: AgentFacts, c: Check): string {
    if (c.ok) {
      const up = c.id === "adapter" ? updateOffer(f, latest[f.kind] ?? null) : null;
      const button = up ? `<button data-do="update">${esc(up)}</button>` : "";
      return `<div class="chk ok"><i>&#10003;</i><span>${esc(c.pass)}</span>${button}</div>`;
    }
    const label = c.action === "add-key" ? "" : `<button class="main" data-do="${c.action}">${esc(actionLabel(c.action, f.name))}</button>`;
    return `<div class="chk bad"><i>&#10007;</i><span>${esc(c.fail)}</span>${label}</div>`;
  }

  function drawBody() {
    // the key box keeps the cursor when the page is drawn again
    const active = document.activeElement?.id;
    const typing = active === "akey" || active === "alimit" || active === "amodeltext" ? (document.activeElement as HTMLInputElement) : null;
    const at = typing ? [typing.selectionStart, typing.selectionEnd] as const : null;
    drawBodyHtml();
    if (at) {
      const again = bodyEl.querySelector<HTMLInputElement>(`#${active}`);
      again?.focus();
      again?.setSelectionRange(at[0], at[1]);
    }
  }

  function limitRow(spent: number, limit: number | null): string {
    const over = limitReached(spent, limit);
    return `<div class="aset"><label for="alimit">Limit per day</label>`
      + `<input class="text" id="alimit" inputmode="decimal" placeholder="No limit" spellcheck="false" autocomplete="off" value="${esc(limitInput ?? limitText(limit))}">`
      + `<span class="${over ? "bad" : "dim"}">${esc(spentLine(spent, limit))}</span></div>`;
  }

  /// What the agent may do with the transport: two switches, the same for every agent.
  function transportRows(): string {
    return TRANSPORT_SWITCHES.map((t) => {
      const on = settings().agent[t.key];
      return `<div class="aset"><label for="${t.id}">${esc(t.label)}</label><select class="text" id="${t.id}">`
        + `<option value="on"${on ? " selected" : ""}>On</option><option value="off"${on ? "" : " selected"}>Off</option></select></div>`;
    }).join("");
  }

  /// A built-in provider: the key (OpenRouter), the model, one check line with one button.
  function drawBuiltin(id: BuiltinId) {
    const f = bfacts[id];
    if (!f) {
      bodyEl.innerHTML = `<h3>${esc(nameOf(id))}</h3><div class="dim">Checking</div>`;
      return;
    }
    const c = builtinCheck(f);
    const label = c.action === "check" ? "Check again" : c.action === "remove-key" ? "Remove key" : "";
    const button = label ? `<button class="main" data-do="${c.action}">${esc(label)}</button>` : "";
    const row = c.ok
      ? `<div class="chk ok"><i>&#10003;</i><span>${esc(c.line)}</span></div>`
      : `<div class="chk bad"><i>&#10007;</i><span>${esc(c.line)}</span>${button}</div>`;
    let keyRow = "";
    if (f.needs_key && !f.has_key) {
      keyRow = `<div class="keyrow"><input class="text" id="akey" type="password" placeholder="API key" spellcheck="false" autocomplete="off" value="${esc(keyText)}">`
        + `<button class="main" data-do="save-key">Save key</button></div>`;
    }
    let setRows: string;
    if (f.needs_key) {
      setRows = `<div class="aset"><label for="amodeltext">Model</label><input class="text" id="amodeltext" placeholder="qwen/qwen3-coder" spellcheck="false" autocomplete="off" value="${esc(modelInput ?? f.model ?? "")}"></div>`;
      setRows += limitRow(f.spent_today, f.daily_limit);
    } else {
      const opts = builtinModelChoices(f).map((m) => `<option value="${esc(m.value)}"${m.value === (f.model ?? "") ? " selected" : ""}>${esc(m.name)}</option>`).join("");
      setRows = `<div class="aset"><label for="amodel">Model</label><select class="text" id="amodel">${opts}</select></div>`;
    }
    const buttons: string[] = [];
    let state = "";
    if (c.ok) {
      if (inUse(id) && connected()) state = `<span class="ok">In use</span>`;
      else if (inUse(id) && chat?.status.state === "connecting") state = `<span class="dim">Starting</span>`;
      else buttons.push(`<button class="main" data-do="use">Use ${esc(f.name)}</button>`);
    }
    if (f.needs_key && f.has_key && c.action !== "remove-key") buttons.push(`<button data-do="remove-key">Remove key</button>`);
    if (c.action !== "check") buttons.push(`<button data-do="check">Check again</button>`);
    bodyEl.innerHTML = `<div class="ahead"><h3>${esc(f.name)}</h3></div><div class="achecks">${row}</div>${keyRow}${setRows}`
      + `<div class="abtns">${state}${buttons.join("")}</div><div class="aerr" id="amsg">${esc(msg)}</div>`;
    bodyEl.querySelectorAll<HTMLButtonElement>("button").forEach((b) => (b.disabled = busy));
  }

  function drawBodyHtml() {
    if (isBuiltin(sel)) return drawBuiltin(sel);
    const f = facts[sel];
    if (!f) {
      bodyEl.innerHTML = `<h3>${esc(nameOf(sel))}</h3><div class="dim">Checking</div>`;
      return;
    }
    const failing = firstFailing(f);
    const key = f.auth === "key";
    const seg = `<div class="seg"><button data-auth="subscription" class="${key ? "" : "on"}">Subscription</button>`
      + `<button data-auth="key" class="${key ? "on" : ""}">API key</button></div>`;
    const rows = checks(f).map((c) => checkHtml(f, c)).join("");
    let keyRow = "";
    if (key && !f.has_key) {
      keyRow = `<div class="keyrow"><input class="text" id="akey" type="password" placeholder="API key" spellcheck="false" autocomplete="off" value="${esc(keyText)}">`
        + `<button class="main" data-do="save-key">Save key</button></div>`;
    }
    // the model the next chat uses, and on a key the spending limit per day
    const picked = f.model ?? "";
    const choices = modelChoices(sel, chat?.models?.[sel], f.model);
    const opts = choices.map((c) => `<option value="${esc(c.value)}"${c.value === picked ? " selected" : ""}>${esc(c.name)}</option>`).join("");
    let setRows = `<div class="aset"><label for="amodel">Model</label><select class="text" id="amodel">${opts}</select></div>`;
    // the effort, only when the adapter reported levels
    const efforts = effortChoices(chat?.efforts?.[sel], f.effort);
    if (efforts.length) {
      const eopts = efforts.map((c) => `<option value="${esc(c.value)}"${c.value === (f.effort ?? "") ? " selected" : ""}>${esc(c.name)}</option>`).join("");
      setRows += `<div class="aset"><label for="aeffort">Effort</label><select class="text" id="aeffort">${eopts}</select></div>`;
    }
    if (key) setRows += limitRow(f.spent_today, f.daily_limit);
    setRows += transportRows();
    const buttons: string[] = [];
    let state = "";
    if (!failing) {
      if (inUse(sel) && connected()) state = `<span class="ok">In use</span>`;
      else if (inUse(sel) && chat?.status.state === "connecting") state = `<span class="dim">Starting</span>`;
      else if (inUse(sel) && chat?.status.state === "stopped") {
        state = `<span class="bad">${esc(nameOf(sel))} stopped.</span>`;
        buttons.push(`<button class="main" data-do="restart">Restart</button>`);
      } else buttons.push(`<button class="main" data-do="use">Use ${esc(nameOf(sel))}</button>`);
    }
    if (key && f.has_key) buttons.push(`<button data-do="remove-key">Remove key</button>`);
    if (canSignOut(f) && !signing) buttons.push(`<button data-do="sign-out">Sign out</button>`);
    if (signing) buttons.push(`<button data-do="cancel">Cancel</button>`);
    buttons.push(`<button data-do="check">Check again</button>`);
    let progress = "";
    if (install && install.kind === sel) {
      const last = install.lines.length ? installText(install.lines[install.lines.length - 1]) : "Starting npm";
      progress = install.running
        ? `<div class="prog"><div class="bar"><i></i></div><div class="pl">${esc(last)}</div></div>`
        : install.error ? `<div class="aerr">${esc(install.error)}</div>` : "";
    }
    bodyEl.innerHTML = `<div class="ahead"><h3>${esc(f.name)}</h3>${seg}</div><div class="achecks">${rows}</div>${keyRow}${setRows}${progress}`
      + `<div class="abtns">${state}${buttons.join("")}</div><div class="aerr" id="amsg">${esc(msg)}</div>`;
    bodyEl.querySelectorAll<HTMLButtonElement>("button").forEach((b) => (b.disabled = busy || !!install?.running));
    bodyEl.querySelector<HTMLButtonElement>('[data-do="cancel"]')?.removeAttribute("disabled");
  }

  function draw() {
    if (dead) return;
    drawList();
    drawBody();
    termEl.hidden = !(signing || chat?.term);
  }

  // ---------------------------------------------------------------- facts

  async function check(id: AgentId) {
    try {
      if (isBuiltin(id)) bfacts[id] = await invoke<BuiltinFacts>("builtin_check", { kind: id });
      else facts[id] = await invoke<AgentFacts>("agent_check", { kind: id });
    } catch (e) {
      msg = errText(e);
    }
    draw();
  }

  async function checkLatest(id: AgentId) {
    if (isBuiltin(id)) return;
    try {
      latest[id] = await invoke<Latest>("agent_latest", { kind: id });
    } catch {
      /* offline: no update line */
    }
    draw();
  }

  async function checkAll() {
    msg = "";
    await Promise.all(AGENTS.map((a) => check(a.id)));
    AGENTS.forEach((a) => checkLatest(a.id));
  }

  // ---------------------------------------------------------------- actions

  async function act(what: string) {
    if (!(isBuiltin(sel) ? bfacts[sel] : facts[sel])) return;
    msg = "";
    const id = sel;
    try {
      switch (what) {
        case "get-node": await invoke("open_page", { which: "node" }); break;
        case "get-cli": await invoke("open_page", { which: id }); break;
        case "install":
        case "update": startInstall(id); break;
        case "sign-in": {
          signing = true;
          draw();
          const err = await signIn(id);
          if (err) {
            signing = false;
            msg = err;
          }
          break;
        }
        case "cancel":
          signing = false;
          await invoke("term_close");
          break;
        case "save-key": {
          const input = bodyEl.querySelector<HTMLInputElement>("#akey");
          const key = input?.value ?? keyText;
          busy = true;
          draw();
          await invoke("agent_key_set", { kind: id, key });
          keyText = "";
          await afterKeyChange(id);
          break;
        }
        case "remove-key":
          await invoke("agent_key_clear", { kind: id });
          await afterKeyChange(id);
          break;
        case "sign-out":
          if (chat?.agent === id && chat.working) {
            msg = "Stop the turn first.";
            break;
          }
          busy = true;
          draw();
          await invoke("agent_signout", { kind: id });
          await afterKeyChange(id);
          break;
        case "use":
          await saveSettings({ agent: { use: id } });
          await invoke("chat_use", { agent: id });
          break;
        case "model-text": {
          if (modelInput == null) break;
          const r = builtinModelValue(modelInput);
          if ("error" in r) {
            msg = r.error;
            break;
          }
          busy = true;
          draw();
          await saveSettings(modelPatch(id, r.value ?? ""));
          modelInput = null;
          await check(id);
          break;
        }
        case "model": {
          const v = bodyEl.querySelector<HTMLSelectElement>("#amodel")?.value ?? "";
          busy = true;
          draw();
          await saveSettings(modelPatch(id, v));
          await check(id);
          break;
        }
        case "effort": {
          const v = bodyEl.querySelector<HTMLSelectElement>("#aeffort")?.value ?? "";
          busy = true;
          draw();
          await saveSettings(effortPatch(id, v));
          await check(id);
          break;
        }
        case "limit": {
          if (limitInput == null) break;
          const r = limitValue(limitInput);
          if ("error" in r) {
            msg = r.error;
            break;
          }
          busy = true;
          draw();
          await saveSettings({ agent: { daily_limit: r.value } });
          limitInput = null;
          await check(id);
          break;
        }
        case "aplay":
        case "arecord": {
          const t = TRANSPORT_SWITCHES.find((x) => x.id === what)!;
          const on = bodyEl.querySelector<HTMLSelectElement>(`#${t.id}`)?.value === "on";
          busy = true;
          draw();
          await saveSettings(transportPatch(t.key, on));
          break;
        }
        case "restart": await invoke("chat_restart"); break;
        case "check": await checkAll(); break;
      }
    } catch (e) {
      msg = errText(e);
    }
    busy = false;
    draw();
  }

  /// A new or removed key: the agent starts again so it has it (or doesn't).
  async function afterKeyChange(id: AgentId) {
    await check(id);
    if (chat?.agent === id) await invoke("agent_reconnect").catch(() => {});
  }

  async function setAuth(auth: string) {
    const id = sel;
    if (facts[id]?.auth === auth) return;
    msg = "";
    busy = true;
    draw();
    try {
      await saveSettings({ agent: { [id]: { auth } } });
      await check(id);
      if (chat?.agent === id) await invoke("agent_reconnect").catch(() => {});
    } catch (e) {
      msg = errText(e);
    }
    busy = false;
    draw();
  }

  function startInstall(id: AgentId) {
    install = { kind: id, lines: [], running: true, error: "", dry: false };
    invoke("agent_install", { kind: id, dryRun: false }).catch((e) => {
      install = { kind: id, lines: [], running: false, error: errText(e), dry: false };
      draw();
    });
  }

  // ---------------------------------------------------------------- events

  const stops: (() => void)[] = [];
  listen<any>("agent-install", (e) => {
    const p = e.payload;
    if (!install || p.kind !== install.kind) return;
    if (p.line) install.lines.push(p.line);
    if (p.done) {
      install.running = false;
      install.error = p.ok ? "" : p.error || "The install failed.";
      if (p.ok) {
        check(install.kind);
        checkLatest(install.kind);
        if (chat?.agent === install.kind && !connected()) invoke("agent_reconnect").catch(() => {});
      }
    }
    draw();
  }).then((un) => (dead ? un() : stops.push(un)));

  stops.push(
    watchChat((s) => {
      const before = chat;
      chat = s;
      const now = connected();
      if (wasConnected !== now) {
        wasConnected = now;
        opts.onConnected?.(now);
      }
      // the login ended: look at the agent again
      if (before?.term && !s.term) {
        signing = false;
        check(s.agent as AgentId);
      }
      draw();
    }),
  );

  listEl.addEventListener("click", (e) => {
    const b = (e.target as HTMLElement).closest<HTMLElement>("[data-a]");
    if (!b) return;
    sel = b.dataset.a as AgentId;
    msg = "";
    limitInput = null;
    modelInput = null;
    draw();
  });
  bodyEl.addEventListener("click", (e) => {
    const t = e.target as HTMLElement;
    const auth = t.closest<HTMLElement>("[data-auth]");
    if (auth) return void setAuth(auth.dataset.auth!);
    const b = t.closest<HTMLElement>("[data-do]");
    if (b) act(b.dataset.do!);
  });
  bodyEl.addEventListener("input", (e) => {
    const t = e.target as HTMLInputElement;
    if (t.id === "akey") keyText = t.value;
    if (t.id === "alimit") limitInput = t.value;
    if (t.id === "amodeltext") modelInput = t.value;
  });
  bodyEl.addEventListener("change", (e) => {
    const id = (e.target as HTMLElement).id;
    if (id === "amodel") act("model");
    if (id === "aeffort") act("effort");
    if (id === "alimit") act("limit");
    if (id === "amodeltext") act("model-text");
    if (id === "aplay" || id === "arecord") act(id);
  });
  bodyEl.addEventListener("keydown", (e) => {
    const id = (e.target as HTMLElement).id;
    if (e.key === "Enter" && id === "akey") {
      e.preventDefault();
      act("save-key");
    }
    if (e.key === "Enter" && id === "alimit") {
      e.preventDefault();
      act("limit");
    }
    if (e.key === "Enter" && id === "amodeltext") {
      e.preventDefault();
      act("model-text");
    }
  });

  draw();
  loadSettings().catch(() => {});
  checkAll();
  refreshChat().catch(() => {});

  return {
    dispose() {
      dead = true;
      stops.forEach((s) => s());
      lend(null);
      host.innerHTML = "";
    },
  };
}
