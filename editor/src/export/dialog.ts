// File > Export audio... : draws the dialog for the controller (controller.ts) in the page's
// dialog host (#dialog, the one shell.ts uses for its dialogs).
import { invoke } from "@tauri-apps/api/core";
import { Export } from "./controller";
import { percent, progressText, view, type ExportInfo } from "./model";
import "./export.css";

const host = () => document.getElementById("dialog")!;
let open: { x: Export; close: () => void } | null = null;

/// The export dialog is on screen: shell.ts leaves the keys to it.
export const exportOpen = () => open != null;

export async function openExport(info: ExportInfo, note: (text: string) => void): Promise<void> {
  if (open) return;
  const back = document.activeElement as HTMLElement | null;
  let folder = "";
  try {
    folder = await invoke<string>("export_folder");
  } catch (e) {
    note(String(e));
    return;
  }
  const el = host();
  const x: Export = new Export(
    {
      call: (cmd, args) => invoke(cmd, args),
      every: (f, ms) => {
        const t = window.setInterval(f, ms);
        return () => clearInterval(t);
      },
      changed: (what) => (what === "phase" ? draw() : bar()),
    },
    info,
    folder,
  );
  const close = () => {
    el.hidden = true;
    el.innerHTML = "";
    window.removeEventListener("keydown", keys, true);
    open = null;
    back?.focus?.();
  };
  open = { x, close };

  function draw() {
    el.innerHTML = `<div class="dlg xdlg">${view(x.state)}</div>`;
    el.hidden = false;
    const d = el.firstElementChild as HTMLElement;
    const sel = (id: string) => d.querySelector<HTMLSelectElement>(`#${id}`);
    sel("xformat")?.addEventListener("change", (e) => {
      x.set({ format: (e.target as HTMLSelectElement).value as never });
      // the rows of the options come and go with the format
      draw();
      el.querySelector<HTMLSelectElement>("#xformat")?.focus();
    });
    sel("xrate")?.addEventListener("change", (e) => x.set({ rate: Number((e.target as HTMLSelectElement).value) }));
    sel("xdither")?.addEventListener("change", (e) => x.set({ dither: (e.target as HTMLSelectElement).value as never }));
    sel("xkbps")?.addEventListener("change", (e) => x.set({ kbps: Number((e.target as HTMLSelectElement).value) }));
    sel("xrange")?.addEventListener("change", (e) => x.set({ range: (e.target as HTMLSelectElement).value }));
    sel("xstems")?.addEventListener("change", (e) => x.set({ stems: (e.target as HTMLSelectElement).value as never }));
    d.querySelector<HTMLInputElement>("#xfolder")?.addEventListener("input", (e) => x.set({ folder: (e.target as HTMLInputElement).value }));
    d.addEventListener("click", async (e) => {
      const b = (e.target as HTMLElement).closest<HTMLElement>("[data-b]")?.dataset.b;
      if (b === "start") void x.start();
      else if (b === "cancel") void x.cancel();
      else if (b === "close") close();
      else if (b === "show") void invoke("export_show", { folder: x.state.result?.folder ?? "" }).catch(() => {});
      else if (b === "change") {
        const f = d.querySelector<HTMLInputElement>("#xfolder")!;
        const picked = await invoke<string | null>("pick_folder", { start: f.value }).catch(() => null);
        if (picked) {
          f.value = picked;
          x.set({ folder: picked });
        }
      }
    });
    (d.querySelector<HTMLElement>(".main") ?? d.querySelector<HTMLElement>("button"))?.focus();
  }

  /// Only the bar and its text move; the buttons keep the focus.
  function bar() {
    const d = el.firstElementChild as HTMLElement | null;
    if (!d || x.state.phase !== "running") return;
    const t = d.querySelector<HTMLElement>(".xtext");
    const f = d.querySelector<HTMLElement>(".xfill");
    if (t) t.textContent = progressText(x.state);
    if (f) f.style.width = `${percent(x.state.progress)}%`;
    const c = d.querySelector<HTMLButtonElement>('[data-b="cancel"]');
    if (c) c.disabled = x.state.cancelling;
  }

  function keys(e: KeyboardEvent) {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      if (x.state.phase === "running") void x.cancel();
      else close();
    } else if (e.key === "Enter" && x.state.phase === "form" && !(e.target instanceof HTMLButtonElement) && !(e.target instanceof HTMLSelectElement)) {
      e.preventDefault();
      void x.start();
    }
  }
  window.addEventListener("keydown", keys, true);
  draw();
  (el.querySelector("#xformat") as HTMLElement | null)?.focus();
}
