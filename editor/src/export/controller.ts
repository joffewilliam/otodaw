// The Export audio dialog's behaviour without a page: it keeps the state, starts the export,
// polls the progress and cancels. The page (dialog.ts) draws the state; the tests give it a fake
// `call` and timers (tests/export.test.ts).
import { chosenRange, initial, optionsFor, problem, stemsFor, type Choices, type ExportInfo, type Progress, type Result, type State } from "./model.ts";

export type Deps = {
  /// Calls a Rust command (Tauri's invoke).
  call: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
  /// Runs `f` again and again every `ms` until the returned function is called.
  every: (f: () => void, ms: number) => () => void;
  /// Tells the page: "phase" when the whole dialog must be drawn again, "progress" when only the bar moved.
  changed: (what: "phase" | "progress") => void;
};

/// The choices kept from one opening of the dialog to the next, until the app closes.
let kept: Partial<Choices> = {};
export const forgetChoices = () => (kept = {});

export const POLL_MS = 150;

export class Export {
  state: State;
  private stop: (() => void) | null = null;
  private deps: Deps;

  constructor(deps: Deps, info: ExportInfo, folder: string) {
    this.deps = deps;
    this.state = initial(info, folder, kept);
  }

  /// Change a choice. The page already shows it, so nothing is drawn again.
  set(patch: Partial<Choices>) {
    this.state.choices = { ...this.state.choices, ...patch };
    this.state.error = "";
    const { format, range, stems, rate, dither, kbps } = this.state.choices;
    kept = { format, range, stems, rate, dither, kbps };
  }

  /// Run the export with the choices. Resolves when it ended: finished, cancelled or failed.
  async start(): Promise<void> {
    const s = this.state;
    if (s.phase !== "form") return;
    const why = problem(s);
    if (why) {
      s.error = why;
      this.deps.changed("phase");
      return;
    }
    const r = chosenRange(s);
    s.phase = "running";
    s.error = "";
    s.cancelling = false;
    s.progress = { stage: "Waiting", done: 0 };
    this.deps.changed("phase");
    this.stop = this.deps.every(() => void this.poll(), POLL_MS);
    try {
      const out = (await this.deps.call("export_audio", {
        format: s.choices.format,
        first: r.first,
        last: r.last,
        stems: stemsFor(s.choices),
        folder: s.choices.folder.trim(),
        ...optionsFor(s.choices),
      })) as Result;
      this.end();
      if (out.cancelled) {
        s.phase = "form";
        s.error = "";
      } else {
        s.phase = "done";
        s.result = out;
      }
    } catch (e) {
      this.end();
      s.phase = "form";
      s.error = String(e);
    }
    this.deps.changed("phase");
  }

  /// Stop the running export. The dialog goes back to the form when it has stopped.
  async cancel() {
    if (this.state.phase !== "running" || this.state.cancelling) return;
    this.state.cancelling = true;
    this.deps.changed("progress");
    await this.deps.call("export_cancel").catch(() => {});
  }

  private end() {
    this.stop?.();
    this.stop = null;
  }

  private async poll() {
    try {
      const p = (await this.deps.call("export_progress")) as Progress | null;
      if (p && this.state.phase === "running") {
        this.state.progress = p;
        this.deps.changed("progress");
      }
    } catch {
      // the next poll tries again
    }
  }
}

export type { ExportInfo };
