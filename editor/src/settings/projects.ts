// The projects folder and how it is kept: Settings > General, Settings > Versions and the wizard's
// Projects step. The Git work is in editor/core/src/repo.rs; GitHub counts as connected when the
// GitHub CLI (`gh`) on this PC is signed in to github.com.
import { invoke } from "@tauri-apps/api/core";
import { lend, setupPrompt } from "../chat";
import { choiceOf, planReady, repoPlan, type Choice, type RepoPlan, type RepoStatus } from "../onboarding/model";
import { addressOk } from "../updates/model";
import { wholeNumber } from "./model";
import { pickFolder, saveSettings, settings } from "./store";
import { errText, esc, guarded, type Mounted } from "./ui";

/// Settings > General: where projects go, and the tools folder.
export function mountGeneral(host: HTMLElement): Mounted {
  host.innerHTML = `<div class="srow"><label>Projects</label><div class="pair"><span class="val path" id="gproj"></span><button id="gprojc">Change</button></div></div>`
    + `<div class="srow"><label>Tools</label><div class="pair"><span class="val path" id="gtools"></span><button id="gtoolsc">Change</button></div></div>`
    + `<div class="srow"><label for="gupd">Update address</label><input class="text" id="gupd" spellcheck="false" autocomplete="off"></div>`
    + `<div class="serr" id="gerr"></div>`;
  const err = host.querySelector<HTMLElement>("#gerr")!;
  const upd = host.querySelector<HTMLInputElement>("#gupd")!;
  const draw = () => {
    host.querySelector("#gproj")!.textContent = settings().projects;
    host.querySelector("#gtools")!.textContent = settings().tools;
    upd.value = settings().update_url ?? "";
  };
  upd.addEventListener("change", async () => {
    err.textContent = "";
    if (!addressOk(upd.value)) {
      err.textContent = "That is not an https:// address.";
      return;
    }
    try {
      await saveSettings({ update_url: upd.value.trim() || null });
      draw();
    } catch (e) {
      err.textContent = errText(e);
    }
  });
  const change = (key: "projects" | "tools") => async () => {
    const picked = await pickFolder(settings()[key]);
    if (!picked) return;
    err.textContent = "";
    try {
      const r = await saveSettings({ [key]: picked });
      draw();
      if (r.restart.includes(key)) err.textContent = "Restart the app to use it.";
    } catch (e) {
      err.textContent = errText(e);
    }
  };
  host.querySelector("#gprojc")!.addEventListener("click", change("projects"));
  host.querySelector("#gtoolsc")!.addEventListener("click", change("tools"));
  draw();
  return { dispose() { host.innerHTML = ""; } };
}

/// The projects folder with **Change**, for the wizard (Settings has it in General).
export function mountProjectFolder(host: HTMLElement, onChange: () => void): Mounted {
  host.innerHTML = `<div class="srow"><label>Folder</label><div class="pair"><span class="val path" id="pf"></span><button id="pfc">Change</button></div></div><div class="serr" id="pferr"></div>`;
  const err = host.querySelector<HTMLElement>("#pferr")!;
  const draw = () => (host.querySelector("#pf")!.textContent = settings().projects);
  host.querySelector("#pfc")!.addEventListener("click", async () => {
    const picked = await pickFolder(settings().projects);
    if (!picked) return;
    if (await guarded(err, () => saveSettings({ projects: picked }))) {
      draw();
      onChange();
    }
  });
  draw();
  return { dispose() { host.innerHTML = ""; } };
}

type RepoInfo = RepoStatus & { folder: string; command: string; git: boolean | null };

/// Git repository or plain folder, and what each needs. `idle` adds the idle minutes (Settings).
/// `onState` hears whether the choice is complete: a repository exists, or Plain folder.
export function mountGit(host: HTMLElement, opts: { idle: boolean; onState?: (ready: boolean) => void }): Mounted {
  host.innerHTML = `<div class="choices"><button data-c="git">Git repository</button><button data-c="plain">Plain folder, no version control</button></div>`
    + `<div class="gitbody"></div><div class="serr" id="giterr"></div>`
    + (opts.idle ? `<div class="srow"><label for="gidle">Idle minutes</label><input class="text num" id="gidle" inputmode="numeric"></div>`
      + `<div class="srow"><label for="gback">Backups kept</label><input class="text num" id="gback" inputmode="numeric"></div>` : "")
    + `<div class="gitchat" hidden></div>`;
  const body = host.querySelector<HTMLElement>(".gitbody")!;
  const err = host.querySelector<HTMLElement>("#giterr")!;
  const chatHost = host.querySelector<HTMLElement>(".gitchat")!;
  const idle = host.querySelector<HTMLInputElement>("#gidle");
  const backups = host.querySelector<HTMLInputElement>("#gback");
  lend(chatHost);

  let status: (RepoInfo) | null = null;
  let github: boolean | null = null;
  let choice: Choice = choiceOf(settings().versions.git);
  let making = false;
  let asked = false;
  let ready: boolean | null = null;
  let dead = false;
  let poll: number | undefined;

  const plan = (): RepoPlan => repoPlan(choice, status, github);

  function draw() {
    if (dead) return;
    host.querySelectorAll<HTMLElement>("[data-c]").forEach((b) => b.classList.toggle("on", b.dataset.c === choice));
    const p = plan();
    let html = "";
    if (p.kind === "ready") {
      html = `<div class="chk ok"><i>&#10003;</i><span>Repository ready${p.remote ? `: ${esc(p.remote)}` : ""}</span></div>`;
    } else if (p.kind === "make-github") {
      html = making ? `<div class="dim">Making the repository</div>` : `<div class="btnrow"><button class="main" id="gmake">Make the repository</button></div>`;
    } else if (p.kind === "by-hand") {
      html = `<div class="btnrow"><button class="main" id="gagent">Have the agent set it up</button><button id="gcopy">Copy command</button></div>`
        + `<code class="cmd">${esc(status?.command ?? "")}</code><div class="dim">Waiting for the repository</div>`;
    } else if (choice === "git") {
      html = `<div class="dim">Checking GitHub</div>`;
    }
    body.innerHTML = html;
    const r = planReady(p);
    if (r !== ready) {
      ready = r;
      opts.onState?.(r);
    }
    chatHost.hidden = !asked;
  }

  async function refresh() {
    try {
      status = await invoke<RepoInfo>("repo_status");
    } catch (e) {
      err.textContent = errText(e);
    }
    draw();
  }

  /// `now`: the user just chose Git, so a GitHub copy is made at once. Otherwise the button waits.
  async function afterChoice(now: boolean) {
    if (choice === "git" && github === null) {
      github = await invoke<boolean>("github_connected").catch(() => false);
    }
    draw();
    if (now && plan().kind === "make-github") await makeRepo();
    watch();
  }

  async function makeRepo() {
    if (making) return;
    making = true;
    draw();
    await guarded(err, () => invoke("repo_setup", { github: true }));
    making = false;
    await refresh();
  }

  /// While the repository isn't there, look for it now and then: the user or the agent may make it.
  function watch() {
    window.clearInterval(poll);
    if (choice === "git" && plan().kind === "by-hand") poll = window.setInterval(refresh, 2000);
  }

  async function choose(c: Choice) {
    if (c === choice) return;
    err.textContent = "";
    choice = c;
    if (!(await guarded(err, () => saveSettings({ versions: { git: c === "git" } })))) {
      choice = choiceOf(settings().versions.git);
    }
    draw();
    await afterChoice(true);
  }

  host.addEventListener("click", async (e) => {
    const t = e.target as HTMLElement;
    const c = t.closest<HTMLElement>("[data-c]");
    if (c) return void choose(c.dataset.c as Choice);
    if (t.closest("#gmake")) return void makeRepo();
    if (t.closest("#gcopy")) {
      const cmd = status?.command ?? "";
      await navigator.clipboard.writeText(cmd).catch(() => {});
      const b = t.closest("#gcopy")!;
      b.textContent = "Copied";
      setTimeout(() => (b.textContent = "Copy command"), 1500);
    }
    if (t.closest("#gagent")) {
      asked = true;
      draw();
      err.textContent = "";
      try {
        await setupPrompt(await invoke<string>("repo_prompt"));
      } catch (e2) {
        err.textContent = errText(e2);
      }
    }
  });

  if (idle) {
    idle.value = String(settings().versions.idle_minutes);
    idle.addEventListener("change", async () => {
      const n = wholeNumber(idle.value, 1, 1440);
      if ("error" in n) {
        err.textContent = n.error;
        idle.value = String(settings().versions.idle_minutes);
        return;
      }
      await guarded(err, () => saveSettings({ versions: { idle_minutes: n.value } }));
      idle.value = String(settings().versions.idle_minutes);
    });
  }

  if (backups) {
    backups.value = String(settings().versions.backups);
    backups.addEventListener("change", async () => {
      const n = wholeNumber(backups.value, 0, 200);
      if ("error" in n) {
        err.textContent = n.error;
        backups.value = String(settings().versions.backups);
        return;
      }
      await guarded(err, () => saveSettings({ versions: { backups: n.value } }));
      backups.value = String(settings().versions.backups);
    });
  }

  draw();
  refresh().then(() => afterChoice(false));
  return {
    dispose() {
      dead = true;
      window.clearInterval(poll);
      lend(null);
      host.innerHTML = "";
    },
  };
}
