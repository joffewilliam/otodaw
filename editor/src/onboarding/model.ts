// The first-run wizard's rules (docs/app_shell.md, part 7), apart from the page so `npm test` can
// check them (tests/onboarding.test.ts). The page is wizard.ts.

export type Step = "agent" | "sounds" | "device" | "projects" | "song";

/** The steps in order. The agent step is first: the app is agent first. */
export const STEPS: Step[] = ["agent", "sounds", "device", "projects", "song"];

export const STEP_TITLE: Record<Step, string> = {
  agent: "Agent",
  sounds: "Sounds",
  device: "Sound device",
  projects: "Projects",
  song: "First song",
};

/** What the page knows that decides whether a step can end. */
export type Facts = {
  /** The agent is connected: running and signed in (or holding a key). */
  agentConnected: boolean;
  /** The projects step: the repository exists, or Plain folder was chosen. */
  projectsReady: boolean;
};

export type State = { step: Step; done: boolean };

export const initial = (): State => ({ step: "agent", done: false });

/** Steps that have a **Skip**. The agent step has none, and neither has Projects: **Plain folder** is its way out. */
export function canSkip(step: Step): boolean {
  return step === "sounds" || step === "device";
}

/** Can **Next** be used on this step? */
export function canNext(step: Step, f: Facts): boolean {
  switch (step) {
    case "agent": return f.agentConnected;
    case "projects": return f.projectsReady;
    default: return true;
  }
}

const at = (s: Step) => STEPS.indexOf(s);

/** **Next**: the following step, and done after the last. Stays put when the step can't end yet. */
export function next(s: State, f: Facts): State {
  if (s.done || !canNext(s.step, f)) return s;
  const i = at(s.step);
  return i === STEPS.length - 1 ? { step: s.step, done: true } : { step: STEPS[i + 1], done: false };
}

/** **Skip**: the same move as Next, only where a step has a Skip. */
export function skip(s: State): State {
  if (s.done || !canSkip(s.step)) return s;
  return { step: STEPS[at(s.step) + 1], done: false };
}

/** **Back**: the step before; nothing before the first. */
export function back(s: State): State {
  if (s.done || at(s.step) === 0) return s;
  return { step: STEPS[at(s.step) - 1], done: false };
}

/** Does the wizard open at start? Once, unless it was asked for again. */
export function shouldOpen(done: boolean, asked: boolean): boolean {
  return asked || !done;
}

/** A failed status read must not bypass first-run setup. */
export async function readDone(read: () => Promise<boolean>): Promise<boolean> {
  try { return await read(); } catch { return false; }
}

// ------------------------------------------------------------------ the Projects step

export type Choice = "git" | "plain" | null;
export type RepoStatus = { inside: boolean; own: boolean; top: string | null; remote: string | null };

export type RepoPlan =
  /** Nothing chosen yet. */
  | { kind: "choose" }
  /** Plain folder. */
  | { kind: "plain" }
  /** Git, and a repository is there. */
  | { kind: "ready"; remote: string | null }
  /** Git, nothing there, GitHub is connected: the app makes it. */
  | { kind: "make-github" }
  /** Git, nothing there, GitHub is not connected: the agent or the command line makes it. */
  | { kind: "by-hand" };

/** What the Projects step does for the choice, the folder's state and whether GitHub is connected. */
export function repoPlan(choice: Choice, status: RepoStatus | null, github: boolean | null): RepoPlan {
  if (choice === null) return { kind: "choose" };
  if (choice === "plain") return { kind: "plain" };
  if (status?.inside) return { kind: "ready", remote: status.remote };
  if (github === null || status === null) return { kind: "choose" };
  return github ? { kind: "make-github" } : { kind: "by-hand" };
}

export const planReady = (p: RepoPlan) => p.kind === "plain" || p.kind === "ready";

/** The choice the settings file already holds: `[versions] git`. */
export function choiceOf(git: boolean | null): Choice {
  return git === true ? "git" : git === false ? "plain" : null;
}
