// The first-run wizard (docs/app_shell.md, part 7). The rules are in model.ts; each step mounts the
// same pieces as Settings: the agent setup screen, the folders, the sound device and the projects
// folder. The wizard shows once; Help > Run setup again opens it again.
import { invoke } from "@tauri-apps/api/core";
import { mountAgents } from "../settings/agents";
import { mountAudio } from "../settings/devices";
import { mountPluginFolders, mountSampleFolders } from "../settings/folders";
import { mountGit, mountProjectFolder } from "../settings/projects";
import { loadSettings } from "../settings/store";
import { errText, esc, none, type Mounted } from "../settings/ui";
import { STEPS, STEP_TITLE, back, canNext, canSkip, initial, next, readDone, shouldOpen, skip, type Facts, type State } from "./model";
import "../settings/settings.css";
import "./wizard.css";

const el = (id: string) => document.getElementById(id)!;

export type WizardActions = {
  /** **New project** on the last step. */
  newProject: () => void;
  /** **Open project** on the last step. */
  openProject: () => void;
  /** The wizard closed. */
  closed?: () => void;
};

let root: HTMLElement | null = null;
let state: State = initial();
let facts: Facts = { agentConnected: false, projectsReady: false };
let mounted: Mounted = none;
let actions: WizardActions;
let rerun = false;

export const wizardOpen = () => !!root && !root.hidden;

function draw() {
  const r = root!;
  r.querySelector(".wsteps")!.innerHTML = STEPS.map((s, i) => {
    const cls = s === state.step ? "on" : STEPS.indexOf(s) < STEPS.indexOf(state.step) ? "past" : "";
    return `<div class="wstep ${cls}"><b>${i + 1}</b><span>${esc(STEP_TITLE[s])}</span></div>`;
  }).join("");
  const last = state.step === STEPS[STEPS.length - 1];
  const first = state.step === STEPS[0];
  r.querySelector(".wfoot")!.innerHTML = `<button id="wback"${first ? " hidden" : ""}>Back</button><span class="grow"></span>`
    + (canSkip(state.step) ? `<button id="wskip">Skip</button>` : "")
    + `<button class="main" id="wnext"${canNext(state.step, facts) ? "" : " disabled"}>${last ? "Finish" : "Next"}</button>`;
  r.querySelector<HTMLElement>("#wclose")!.hidden = !rerun;
}

function mountStep() {
  mounted.dispose();
  const body = root!.querySelector<HTMLElement>(".wbody")!;
  body.innerHTML = "";
  const host = document.createElement("div");
  host.className = "sec";
  body.append(host);
  switch (state.step) {
    case "agent":
      mounted = mountAgents(host, { onConnected: (c) => { facts = { ...facts, agentConnected: c }; draw(); } });
      break;
    case "sounds": {
      host.innerHTML = `<h3>Samples</h3><div class="a"></div><h3>Plugins</h3><div class="b"></div>`;
      const a = mountSampleFolders(host.querySelector<HTMLElement>(".a")!);
      const b = mountPluginFolders(host.querySelector<HTMLElement>(".b")!, { list: false, scanNow: true, surgeLink: true });
      mounted = { dispose() { a.dispose(); b.dispose(); host.innerHTML = ""; } };
      break;
    }
    case "device":
      mounted = mountAudio(host, { detailed: false });
      break;
    case "projects": {
      host.innerHTML = `<div class="a"></div><div class="b"></div>`;
      facts = { ...facts, projectsReady: false };
      const a = mountProjectFolder(host.querySelector<HTMLElement>(".a")!, () => {});
      const b = mountGit(host.querySelector<HTMLElement>(".b")!, { idle: false, onState: (ok) => { facts = { ...facts, projectsReady: ok }; draw(); } });
      mounted = { dispose() { a.dispose(); b.dispose(); host.innerHTML = ""; } };
      break;
    }
    case "song":
      host.innerHTML = `<div class="songs"><button class="big" id="wnew">New project</button><button class="big" id="wopen">Open project</button></div><div class="serr" id="wsongerr"></div>`;
      mounted = { dispose() { host.innerHTML = ""; } };
      break;
  }
  draw();
}

async function finish() {
  try {
    await invoke("onboarding_set", { done: true });
  } catch (e) {
    root!.querySelector<HTMLElement>(".wfoot")!.insertAdjacentHTML("afterbegin", `<span class="serr">${esc(errText(e))}</span>`);
    return;
  }
  close();
}

function close() {
  mounted.dispose();
  mounted = none;
  if (root) root.hidden = true;
  actions.closed?.();
}

function build() {
  root = el("wizard");
  root.innerHTML = `<div class="wcard"><div class="whead"><h2>Set up</h2><button id="wclose" hidden>Close</button></div>`
    + `<div class="wsteps"></div><div class="wbody"></div><div class="wfoot"></div></div>`;
  root.addEventListener("click", async (e) => {
    const t = e.target as HTMLElement;
    if (t.closest("#wclose")) return close();
    if (t.closest("#wback")) {
      state = back(state);
      return mountStep();
    }
    if (t.closest("#wskip")) {
      state = skip(state);
      return mountStep();
    }
    if (t.closest("#wnext")) {
      state = next(state, facts);
      if (state.done) return void finish();
      return mountStep();
    }
    // the last step: starting a project ends the wizard
    if (t.closest("#wnew") || t.closest("#wopen")) {
      const open = !!t.closest("#wopen");
      await finish();
      if (!wizardOpen()) (open ? actions.openProject : actions.newProject)();
    }
  });
  root.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && rerun && !(e.target as HTMLElement).closest?.("#term")) close();
  });
}

/// Open the wizard. `asked` is true when the user asked for it (Help > Run setup again).
export async function openWizard(a: WizardActions, asked: boolean): Promise<void> {
  actions = a;
  const done = await readDone(() => invoke<boolean>("onboarding_done"));
  if (!shouldOpen(done, asked)) return;
  rerun = done;
  if (!root) build();
  await loadSettings().catch(() => {});
  state = initial();
  facts = { agentConnected: false, projectsReady: false };
  root!.hidden = false;
  mountStep();
}
