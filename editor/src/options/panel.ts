// The sound options panel (docs/editor.md part 6). It lists the open offers and their options.
// Play loops the offer's bars with that option in the song, in the live engine; Play on another
// option switches at a bar line; Stop goes back to the song as it is. Pick and None run the
// `pick` command as the user (undo takes a pick back and opens the offer again). The logic is in
// model.ts.
import { invoke } from "@tauri-apps/api/core";
import { mountPanel, onPanelShown } from "../layout";
import { showError } from "../shell";
import "./options.css";
import { buildFailure, cantPlay, cantStale, follow, key, openOffers, pickError, rowState, viewKey, type OfferView, type OptionsState } from "./model";

const POLL_MS = 400;

const root = document.createElement("div");
root.className = "sopts";
mountPanel("options", root);

let st: OptionsState | null = null;
let drawn = "";
let cant = new Set<string>();
let last: { stamp: string; song_version: number } | null = null;
let busy = false;
let timer = 0;

function h<K extends keyof HTMLElementTagNameMap>(tag: K, cls = "", text = ""): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text) e.textContent = text;
  return e;
}

function button(label: string, run: () => void, cls = ""): HTMLButtonElement {
  const b = h("button", cls, label);
  b.addEventListener("click", (ev) => {
    ev.stopPropagation();
    run();
  });
  return b;
}

async function play(offer: string, n: number, again = false) {
  try {
    await invoke("options_play", { offer, n });
    cant.delete(key(offer, n));
  } catch (e) {
    const err = String(e);
    if (cantPlay(err)) cant.add(key(offer, n));
    else showError(err);
    // made again on a changed song and failed: what played is not that option on this song
    if (again) await invoke("options_stop").catch(() => {});
  }
  await poll();
}

async function stop() {
  await invoke("options_stop").catch((e) => showError(String(e)));
  await poll();
}

async function pick(o: OfferView, n: number | null) {
  if (busy) return;
  busy = true;
  try {
    const r = await invoke<{ ok: boolean; output: string[] }>("options_pick", { offer: o.name, n });
    if (!r.ok) showError(pickError(r.output));
  } catch (e) {
    showError(String(e));
  } finally {
    busy = false;
  }
  await poll();
}

function render() {
  if (!st) return;
  const k = viewKey(st, cant);
  if (k === drawn) return;
  drawn = k;
  root.replaceChildren();
  if (st.error) root.append(h("div", "so-error", st.error));
  for (const o of openOffers(st)) {
    const box = h("section", "so-offer");
    box.dataset.offer = o.name;
    const head = h("div", "so-head");
    head.append(h("span", "so-title", o.title), h("span", "so-place", o.place), h("span", "so-grow"), button("None", () => void pick(o, null), "so-none"));
    box.append(head);
    for (const x of o.options) {
      const state = rowState(st, o.name, x.n, cant);
      const row = h("div", `so-row ${state}`);
      row.dataset.n = String(x.n);
      const on = state === "playing" || state === "waiting";
      const pb = button(on ? "Stop" : "Play", () => void (on ? stop() : play(o.name, x.n)), `so-play${on ? " on" : ""}`);
      pb.disabled = state === "cant";
      row.append(pb, h("span", "so-n", String(x.n)), h("span", "so-label", x.label));
      if (state === "cant") row.append(h("span", "so-cant", "Can't play"));
      else if (buildFailure(st, o.name, x.n)) row.append(h("span", "so-cant", buildFailure(st, o.name, x.n)));
      row.append(h("span", "so-grow"), button("Pick", () => void pick(o, x.n), "so-pick"));
      box.append(row);
    }
    root.append(box);
  }
}

let polling = false;

async function poll() {
  if (polling) return;
  polling = true;
  try {
    const next = await invoke<OptionsState>("options_state");
    if (cantStale(last, next)) cant = new Set();
    last = { stamp: next.stamp, song_version: next.song_version };
    st = next;
    const what = follow(next);
    if (what === "stop") {
      await invoke("options_stop");
      st = await invoke<OptionsState>("options_state");
    } else if (what === "replay" && next.playing) {
      // the song changed under the option: make it again on the new song
      polling = false;
      await play(next.playing.offer, next.playing.n, true);
      return;
    }
    render();
  } catch (e) {
    console.error(e);
  } finally {
    polling = false;
  }
}

onPanelShown("options", (on) => {
  window.clearInterval(timer);
  if (on) {
    void poll();
    timer = window.setInterval(() => void poll(), POLL_MS);
  }
});
