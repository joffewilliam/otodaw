// The preset list of a hosted plugin, on an insert's knobs and in the instrument panel (docs/editor.md,
// "Plugin presets"). Choosing one is one command line, so one undo step. A star keeps a preset at
// the top of the plugin's list; stars are in the app's settings, not in the song. A plugin that
// reports no presets gets no list. The logic is in presets_model.ts.
import { invoke } from "@tauri-apps/api/core";
import { showError } from "../shell";
import { SHOWN, isLong, loadedName, loading, matches, noneLoaded, presetLine, step, type Loaded, type Presets } from "./presets_model";
import type { Place } from "./knobs_model";

type Run = (lines: string[]) => Promise<void>;

function el<K extends keyof HTMLElementTagNameMap>(tag: K, cls = "", text = ""): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text) e.textContent = text;
  return e;
}

/** What each plugin's list was left showing: the presets loaded, the search and whether it is open. */
const seen = new Map<string, { loaded: Loaded; query: string; open: boolean }>();

/** The preset bar for the plugin `key` at `place` on `track`; null when the plugin has no presets. */
export async function presetBar(track: string, place: Place, key: string, run: Run): Promise<HTMLElement | null> {
  let p: Presets;
  try {
    p = await invoke<Presets>("plugin_presets", { track, fx: String(place) });
  } catch {
    return null;
  }
  if (!p.names.length) return null;
  const st = seen.get(key) ?? { loaded: noneLoaded(), query: "", open: false };
  seen.set(key, st);
  const current = loadedName(st.loaded, p.state);
  const from = () => current ?? st.loaded.last;
  const long = isLong(p);
  const bar = el("div", "pr-bar");
  const head = el("div", "pr-head");
  const choose = (name: string | null) => {
    if (name == null) return;
    loading(st.loaded, p.state, name);
    st.open = false;
    void run([presetLine(track, place, name)]);
  };
  const shown = () => matches(p, long ? st.query : "");
  if (long) {
    const prev = el("button", "pr-step", "\u2039");
    prev.title = "Previous";
    prev.addEventListener("click", () => choose(step(shown(), from(), -1)));
    head.append(prev);
  }
  const name = el("button", "pr-name", current ?? "Presets");
  name.title = current ?? "Presets";
  head.append(name);
  if (long) {
    const next = el("button", "pr-step", "\u203a");
    next.title = "Next";
    next.addEventListener("click", () => choose(step(shown(), from(), 1)));
    head.append(next);
  }
  bar.append(head);
  const panel = el("div", "pr-list");
  const rows = el("div", "pr-rows");
  const draw = () => {
    const list = shown();
    rows.replaceChildren(
      ...list.slice(0, SHOWN).map((n) => {
        const on = p.favourites.includes(n);
        const row = el("div", `pr-row${n === current ? " cur" : ""}`);
        const star = el("button", `pr-star${on ? " on" : ""}`, on ? "\u2605" : "\u2606");
        star.title = on ? "Remove from favourites" : "Add to favourites";
        star.addEventListener("click", (e) => {
          e.stopPropagation();
          invoke<string[]>("plugin_favourite", { track, fx: String(place), name: n, on: !on })
            .then((f) => {
              p = { ...p, favourites: f };
              draw();
            })
            .catch((x) => showError(String(x)));
        });
        const label = el("button", "pr-label", n);
        label.title = n;
        label.addEventListener("click", () => choose(n));
        row.append(star, label);
        return row;
      }),
    );
  };
  if (long) {
    const search = el("input", "pr-search");
    search.type = "search";
    search.placeholder = "Search";
    search.value = st.query;
    search.addEventListener("input", () => {
      st.query = search.value;
      draw();
    });
    panel.append(search);
  }
  panel.append(rows);
  draw();
  panel.hidden = !st.open;
  bar.append(panel);
  name.addEventListener("click", () => {
    st.open = !st.open;
    panel.hidden = !st.open;
    if (st.open) panel.querySelector<HTMLInputElement>(".pr-search")?.focus();
  });
  return bar;
}
