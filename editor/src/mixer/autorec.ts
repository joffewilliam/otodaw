// The automation record switch in the top bar, and touch recording for a control: while it is on
// and the song plays, a held control writes into its lane (core/src/autorec.rs); letting go puts
// the pass in the song as one change. docs/editor.md, "Recording knob moves".
import { invoke } from "@tauri-apps/api/core";
import { showError } from "../shell";
import { tolFor, type RecLane } from "./autorec_model";

let on = false;

export interface Touch {
  /** The control has this value now. */
  move(value: number): void;
  /** Let go: true when a pass went into the song (the control's own value then stays as it was). */
  release(): Promise<boolean>;
}

/** A control was pressed with `value`; `lo`..`hi` is its range. */
export function touch(lane: RecLane, value: number, lo: number, hi: number): Touch {
  const started: Promise<boolean> = on
    ? invoke<boolean>("autorec_touch", { lane, value, tol: tolFor(lo, hi) }).catch(() => false)
    : Promise.resolve(false);
  let chain: Promise<unknown> = started;
  return {
    move(v: number) {
      chain = chain.then(async () => {
        if (await started) await invoke("autorec_move", { lane, value: v }).catch(() => {});
      });
    },
    async release() {
      await chain;
      if (!(await started)) return false;
      try {
        return await invoke<boolean>("autorec_release", { lane });
      } catch (e) {
        showError(String(e));
        return false;
      }
    },
  };
}

const btn = document.getElementById("autorec");
if (btn) {
  const show = () => btn.classList.toggle("on", on);
  void invoke<boolean>("autorec_state").then((v) => {
    on = v;
    show();
  }).catch(() => {});
  btn.addEventListener("click", () => {
    on = !on;
    show();
    void invoke("autorec_set", { on }).catch(() => {});
  });
}
