// The undo history panel's rules (docs/editor.md, "Undo history"). No DOM and no imports, so
// `npm test` runs it in plain Node (tests/history.test.ts). panel.ts draws it.

/** One state of the song. Step 0 is the oldest state still kept, with no change before it. */
export type Step = { what: string; who: string; time: string; agent: boolean };
/** `current` is the step the song is at. Steps after it can be redone. */
export type History = { current: number; steps: Step[] };

export type Row = {
  /** The step to go to when the row is clicked. */
  index: number;
  /** The change's command line, or "Start" for the first state. */
  name: string;
  /** "You", "Agent claude", or "" when it isn't known. */
  by: string;
  /** "14:05", or "". */
  at: string;
  agent: boolean;
  /** The song is at this step. */
  current: boolean;
  /** After the current step: redo reaches it. */
  ahead: boolean;
};

const LONGEST = 90;

/** "agent:claude" is "Agent claude"; "user" is "You". */
export function byText(who: string): string {
  if (who === "user") return "You";
  if (who.startsWith("agent:")) return `Agent ${who.slice(6)}`;
  return who === "agent" ? "Agent" : who;
}

/** The time of day in "2026-11-08 14:05:09". */
export function atText(time: string): string {
  return /^\d{4}-\d\d-\d\d \d\d:\d\d/.test(time) ? time.slice(11, 16) : "";
}

const shorten = (s: string) => (s.length > LONGEST ? s.slice(0, LONGEST - 1) + "…" : s);

/** The rows of the panel, oldest first. */
export function rows(h: History): Row[] {
  return h.steps.map((s, i) => ({
    index: i,
    name: i === 0 ? "Start" : shorten(s.what || "A change"),
    by: i === 0 ? "" : byText(s.who),
    at: i === 0 ? "" : atText(s.time),
    agent: i > 0 && s.agent,
    current: i === h.current,
    ahead: i > h.current,
  }));
}

/** Whether two histories show the same rows, so the panel draws only when something changed. */
export function sameHistory(a: History | null, b: History | null): boolean {
  return !!a && !!b && a.current === b.current && a.steps.length === b.steps.length
    && a.steps.every((s, i) => s.what === b.steps[i].what && s.who === b.steps[i].who && s.time === b.steps[i].time);
}

/** The step that Up (-1) or Down (1) moves to from `index`, kept inside the list. */
export function stepFrom(h: History, index: number, dir: 1 | -1): number {
  return Math.max(0, Math.min(h.steps.length - 1, index + dir));
}
