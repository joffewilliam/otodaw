// The agent setup screen (docs/app_shell.md, Agent setup screen): one list, the details on the
// right. Settings > Agent and the first step of the wizard both mount it. The checks and their
// lines are in model.ts; installing is src-tauri/src/agents.rs; signing in is the agent's own login
// in the terminal (chat.ts), so this page never sees a code or a token.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { lend, refreshChat, signIn, watchChat, type ChatState } from "../chat";
import { AGENTS, actionLabel, checks, firstFailing, installText, rowStatus, updateOffer, type AgentFacts, type AgentId, type Check, type Latest } from "./model";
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
  const latest: Partial<Record<AgentId, Latest>> = {};
  let sel: AgentId = (settings().agent.use === "codex" ? "codex" : "claude");
  let install: Install | null = null;
  let chat: ChatState | null = null;
  let msg = "";
  let keyText = "";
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
      const st = rowStatus(facts[a.id] ?? null, inUse(a.id), inUse(a.id) && connected());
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
    const typing = document.activeElement?.id === "akey" ? (document.activeElement as HTMLInputElement) : null;
    const at = typing ? [typing.selectionStart, typing.selectionEnd] as const : null;
    drawBodyHtml();
    if (at) {
      const again = bodyEl.querySelector<HTMLInputElement>("#akey");
      again?.focus();
      again?.setSelectionRange(at[0], at[1]);
    }
  }

  function drawBodyHtml() {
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
    if (signing) buttons.push(`<button data-do="cancel">Cancel</button>`);
    buttons.push(`<button data-do="check">Check again</button>`);
    let progress = "";
    if (install && install.kind === sel) {
      const last = install.lines.length ? installText(install.lines[install.lines.length - 1]) : "Starting npm";
      progress = install.running
        ? `<div class="prog"><div class="bar"><i></i></div><div class="pl">${esc(last)}</div></div>`
        : install.error ? `<div class="aerr">${esc(install.error)}</div>` : "";
    }
    bodyEl.innerHTML = `<div class="ahead"><h3>${esc(f.name)}</h3>${seg}</div><div class="achecks">${rows}</div>${keyRow}${progress}`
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
      facts[id] = await invoke<AgentFacts>("agent_check", { kind: id });
    } catch (e) {
      msg = errText(e);
    }
    draw();
  }

  async function checkLatest(id: AgentId) {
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
    const f = facts[sel];
    if (!f) return;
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
        case "use":
          await saveSettings({ agent: { use: id } });
          await invoke("chat_use", { agent: id });
          break;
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
  });
  bodyEl.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && (e.target as HTMLElement).id === "akey") {
      e.preventDefault();
      act("save-key");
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
