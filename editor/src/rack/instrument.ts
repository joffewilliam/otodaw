// The instrument panel of a rack row (docs/editor.md, "Channel rack"): choose what the track plays
// (samples, the synth, the drum sampler, the sampler, an SFZ file or an instrument by name), its preset, sample
// or pads, and its values. Every change is one command batch through `edit`, so it is one undo step. The logic is in
// instrument_model.ts.
import { invoke } from "@tauri-apps/api/core";
import { showOnTop } from "../popup";
import { touch, type Touch } from "../mixer/autorec";
import { learnControl } from "../recording/midi";
import { fillKnobs, onWindowDone } from "../mixer/knobs";
import { openSynthWindow } from "../mixer/synthwins";
import { showError } from "../shell";
import { sliceEditor } from "./slices";
import type { SliceSetting } from "./slices_model";
import {
  ARP_MODES, ARP_RATES, KINDS, PADS, arpLine, arpOf, arpOffLine, instrumentLane, chooseLine, current, fromPos, groups, layerAddLine, layerChoices,
  layerOffLine, layerRemoveLine, layerSetLine, layerStartLines, links, infoKind, isCurrent, nameGroups, nameLine, padLine, panelKey, presetGroups, presetLine, sampleLine, sampleNames,
  sfzFolder, sfzLine, sfzPath, show, toPos, valueLine, valueOf, type Family, type Info, type InstSong, type Kind, type Named,
} from "./instrument_model";

type Edit = (lines: string[]) => Promise<boolean>;

const infoCache = new Map<string, Info>();

async function info(kind: string, preset: string): Promise<Info> {
  const k = `${kind}|${preset}`;
  let i = infoCache.get(k);
  if (!i) {
    i = await invoke<Info>("builtin_instrument", { kind, preset });
    infoCache.set(k, i);
  }
  return i;
}

function el<K extends keyof HTMLElementTagNameMap>(tag: K, cls = "", text = ""): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text) e.textContent = text;
  return e;
}

function select(options: string[], value: string, empty: string | null, change: (v: string) => void): HTMLSelectElement {
  const s = el("select", "in-select");
  const all = empty != null ? [["", empty], ...options.map((o) => [o, o])] : options.map((o) => [o, o]);
  for (const [v, label] of all) {
    const o = el("option", "", label);
    o.value = v;
    if (v === value) o.selected = true;
    s.append(o);
  }
  s.addEventListener("change", () => change(s.value));
  return s;
}

/** A list whose choices are in groups with a heading each; a group without a label has none. */
function groupedSelect(groups: { label: string; items: string[] }[], value: string, empty: string, change: (v: string) => void): HTMLSelectElement {
  const s = el("select", "in-select");
  const option = (v: string, label: string) => {
    const o = el("option", "", label);
    o.value = v;
    if (v === value) o.selected = true;
    return o;
  };
  s.append(option("", empty));
  for (const g of groups) {
    const to = g.label ? el("optgroup") : s;
    if (to instanceof HTMLOptGroupElement) {
      to.label = g.label;
      s.append(to);
    }
    for (const name of g.items) to.append(option(name, name));
  }
  s.addEventListener("change", () => change(s.value));
  return s;
}

let open: { box: HTMLElement; track: string; group: string; layer: boolean; close: () => void; edit: Edit } | null = null;

function number(value: number, min: number, max: number, step: number, change: (v: number) => void, title = ""): HTMLInputElement {
  const i = el("input", "in-number");
  if (title) {
    i.title = title;
    i.setAttribute("aria-label", title);
  }
  i.type = "number";
  i.min = String(min);
  i.max = String(max);
  i.step = String(step);
  i.value = String(value);
  i.addEventListener("change", () => {
    const v = Number(i.value);
    if (Number.isFinite(v) && i.value !== "") change(Math.min(max, Math.max(min, v)));
  });
  return i;
}

/** The arpeggiator of an instrument track: a mode (off by default), its rate, gate and range. */
function arpSection(song: InstSong | null, track: string, run: (lines: string[]) => Promise<void>): HTMLElement {
  const a = arpOf(song, track);
  const box = el("div", "in-arp");
  const head = el("div", "in-head");
  head.append(el("span", "in-label", "Arp"), select(ARP_MODES, a?.mode ?? "", "Off", (v) => void run([v ? arpLine(track, { mode: v }) : arpOffLine(track)])));
  if (a) head.append(select(ARP_RATES.includes(a.rate) ? ARP_RATES : [a.rate, ...ARP_RATES], a.rate, null, (v) => void run([arpLine(track, { rate: v })])));
  box.append(head);
  if (a) {
    const row = el("div", "in-head");
    row.append(el("span", "in-label", "Gate"), number(a.gate, 0.05, 1, 0.05, (v) => void run([arpLine(track, { gate: v })]), "Gate"));
    row.append(el("span", "in-label", "Octaves"), number(a.octaves, 1, 4, 1, (v) => void run([arpLine(track, { octaves: Math.round(v) })]), "Octaves"));
    if (a.mode === "random") row.append(el("span", "in-label", "Seed"), number(a.seed, 0, 4294967295, 1, (v) => void run([arpLine(track, { seed: Math.round(v) })]), "Seed"));
    box.append(row);
  }
  return box;
}

/** The children of a layer track: level, keys and velocities of each, and one more to add. */
function layerSection(song: InstSong | null, track: string, run: (lines: string[]) => Promise<void>): HTMLElement {
  const box = el("div", "in-layer");
  for (const l of links(song, track)) {
    const set = (c: Parameters<typeof layerSetLine>[2]) => void run([layerSetLine(track, l.track, c)]);
    const gone = el("button", "in-kind", "Remove");
    gone.addEventListener("click", () => void run([layerRemoveLine(track, l.track)]));
    const top = el("div", "in-head");
    top.append(el("span", "in-name", l.track), number(l.db, -60, 12, 0.5, (v) => set({ db: v }), "Level in dB"), gone);
    const keys = el("div", "in-head");
    keys.append(
      el("span", "in-label", "Keys"),
      number(l.low, 0, 127, 1, (v) => set({ keys: [Math.round(v), Math.max(l.high, Math.round(v))] }), "Lowest key"),
      number(l.high, 0, 127, 1, (v) => set({ keys: [Math.min(l.low, Math.round(v)), Math.round(v)] }), "Highest key"),
      el("span", "in-label", "Velocity"),
      number(l.velLow, 1, 127, 1, (v) => set({ vel: [Math.round(v), Math.max(l.velHigh, Math.round(v))] }), "Lowest velocity"),
      number(l.velHigh, 1, 127, 1, (v) => set({ vel: [Math.min(l.velLow, Math.round(v)), Math.round(v)] }), "Highest velocity"),
    );
    const item = el("div", "in-link");
    item.append(top, keys);
    box.append(item);
  }
  const more = layerChoices(song, track);
  if (more.length) {
    const head = el("div", "in-head");
    head.append(el("span", "in-label", "Add"), select(more, "", "Track", (v) => v && void run(links(song, track).length ? [layerAddLine(track, v)] : layerStartLines(song, track, v))));
    box.append(head);
  }
  return box;
}
/** The plugin instrument's value group shown. */
const knobGroup: { group: string | null } = { group: null };
// a plugin window's changes are in the song: show them
onWindowDone(() => {
  const o = open;
  const k = o?.box.querySelector<HTMLElement>(".in-knobs");
  if (o && k) void fillKnobs(k, o.track, "instrument", o.edit, knobGroup);
});

/** Open the panel for `track` under `anchor`. */
export async function openInstrument(anchor: HTMLElement, track: string, edit: Edit) {
  open?.close();
  const box = el("div", "rk-pop in-panel");
  const away = (e: Event) => {
    if (!box.contains(e.target as Node) && !(e.target as HTMLElement).closest?.("select")) close();
  };
  const key = (e: KeyboardEvent) => e.key === "Escape" && close();
  let slicer: { close: () => void } | null = null;
  // what the panel shows now, and the song version it was read at
  let shown = "";
  let shownVersion = -1;
  let pressed = false;
  let following = false;
  const down = () => (pressed = true);
  const up = () => (pressed = false);
  box.addEventListener("pointerdown", down);
  window.addEventListener("pointerup", up, true);
  // The panel follows the song: a change made elsewhere (undo, the agent, the rack) shows here.
  const follow = window.setInterval(() => void (async () => {
    if (!open || open.box !== box || pressed || following) return;
    following = true;
    try {
      const st = await invoke<{ song_version?: number }>("state");
      if (st.song_version == null || st.song_version === shownVersion) return;
      const r = await invoke<{ version: number; song: InstSong | null }>("song");
      shownVersion = r.version;
      if (open?.box === box && !pressed && panelKey(r.song, track) !== shown) await fill();
    } catch {
      // the status line shows the problem; the panel stays as it was
    } finally {
      following = false;
    }
  })(), 250);
  const close = () => {
    clearInterval(follow);
    window.removeEventListener("pointerup", up, true);
    slicer?.close();
    slicer = null;
    box.remove();
    window.removeEventListener("pointerdown", away, true);
    window.removeEventListener("keydown", key, true);
    open = null;
  };
  open = { box, track, group: "", layer: false, close, edit };
  showOnTop(box);
  const r = anchor.getBoundingClientRect();
  box.style.left = `${Math.max(4, Math.min(window.innerWidth - 380, r.left))}px`;
  box.style.top = `${Math.max(4, Math.min(window.innerHeight - 440, r.bottom + 2))}px`;
  window.addEventListener("pointerdown", away, true);
  window.addEventListener("keydown", key, true);
  // An edit, then wait until the engine's song has it (up to 2 s): the panel is built again from
  // the song, and a song read before the reload would show, and send on, the old values.
  const songVersion = async () => (await invoke<{ song_version?: number }>("state")).song_version ?? -1;
  const editAndWait: Edit = async (lines) => {
    const before = await songVersion().catch(() => -1);
    const ok = await edit(lines);
    if (ok && before >= 0) {
      const t0 = performance.now();
      while (performance.now() - t0 < 2000 && (await songVersion().catch(() => before)) === before) {
        await new Promise((r) => setTimeout(r, 40));
      }
    }
    return ok;
  };
  const run = async (lines: string[]) => {
    await editAndWait(lines);
    await fill();
  };
  const fill = async () => {
    if (!open || open.box !== box) return;
    const got = await invoke<{ version: number; song: InstSong | null }>("song");
    const song = got.song;
    shown = panelKey(song, track);
    shownVersion = got.version;
    const cur = current(song, track);
    slicer?.close();
    slicer = null;
    box.replaceChildren();
    // what the track plays
    const kinds = el("div", "in-kinds");
    const layered = cur.kind === "layer";
    const showLayer = layered || open.layer;
    const pick = (label: string, kind: Kind | "samples", on: boolean) => {
      const b = el("button", `in-kind${on ? " on" : ""}`, label);
      b.addEventListener("click", () => {
        if (on) return;
        if (open) open.layer = false;
        if (!layered && cur.kind === kind) return void fill();
        // a layer track gives its layer up before it plays anything of its own
        void run(layered ? [layerOffLine(track), ...(kind === "samples" ? [] : [chooseLine(track, kind)])] : [chooseLine(track, kind)]);
      });
      kinds.append(b);
    };
    pick("Samples", "samples", cur.kind === "samples" && !showLayer);
    for (const k of KINDS) pick(k.label, k.kind, cur.kind === k.kind && !showLayer);
    // an SFZ file: the file picker, again to pick another file
    const sfz = sfzPath(cur);
    const sb = el("button", `in-kind${sfz != null && !showLayer ? " on" : ""}`, "SFZ");
    sb.addEventListener("click", () => void (async () => {
      const picked = await invoke<string | null>("pick_sfz", { start: sfz ? sfzFolder(sfz) : "" }).catch((e) => {
        showError(String(e));
        return null;
      });
      if (!picked || !open || open.box !== box) return;
      open.layer = false;
      await run([...(layered ? [layerOffLine(track)] : []), sfzLine(track, picked)]);
    })());
    kinds.append(sb);
    const lb = el("button", `in-kind${showLayer ? " on" : ""}`, "Layer");
    lb.addEventListener("click", () => {
      if (open) open.layer = true;
      void fill();
    });
    kinds.append(lb);
    box.append(kinds);
    // the instruments that load by name, by family
    const families = await invoke<Family[]>("named_instruments").catch(() => [] as Family[]);
    if (!open || open.box !== box) return;
    const named = nameGroups(families, cur);
    if (named.length) {
      const here = (n: Named) => !showLayer && isCurrent(n, cur);
      const s = el("select", `in-select in-named${named.some((g) => g.items.some(here)) ? " on" : ""}`);
      const none = el("option", "", "Instrument");
      none.value = "";
      s.append(none);
      for (const g of named) {
        const og = el("optgroup");
        og.label = g.label;
        for (const n of g.items) {
          const o = el("option", "", n.name);
          o.value = n.name;
          if (here(n)) o.selected = true;
          og.append(o);
        }
        s.append(og);
      }
      s.addEventListener("change", () => {
        if (!s.value) return void fill();
        if (open) open.layer = false;
        void run([...(layered ? [layerOffLine(track)] : []), nameLine(track, s.value)]);
      });
      const row = el("div", "in-head");
      row.append(s);
      box.append(row);
    }
    if (showLayer) {
      box.append(layerSection(song, track, run));
      return;
    }
    if (cur.kind === "samples") return;
    if (cur.kind === "plugin") {
      box.append(arpSection(song, track, run));
      const knobs = el("div", "in-knobs");
      box.append(knobs);
      await fillKnobs(knobs, track, "instrument", edit, knobGroup);
      return;
    }
    box.append(arpSection(song, track, run));
    const i = await info(infoKind(cur), cur.preset);
    const names = sampleNames(song);
    const head = el("div", "in-head");
    if (sfz != null) {
      const file = el("span", "in-name", cur.kind === "instrument" ? cur.name : "");
      file.title = sfz;
      head.append(file);
    } else if (cur.kind === "synth") {
      head.append(el("span", "in-label", "Preset"), groupedSelect(presetGroups(i), cur.preset, "Default", (v) => void run([presetLine(track, v)])));
      // the synth's own window has every value; the sliders below stay as the short view
      const full = el("button", "in-kind in-open", "Open synth");
      full.addEventListener("click", () => {
        close();
        openSynthWindow(track).catch((err) => showError(String(err)));
      });
      head.append(full);
    } else if (cur.kind === "sampler") {
      head.append(el("span", "in-label", "Sample"), select(names, cur.samples[0] ?? "", "None", (v) => void run([sampleLine(track, v)])));
    }
    if (head.childElementCount) box.append(head);
    // the sampler's slices: a whole sample (not one slice of it)
    const smp = cur.kind === "sampler" ? cur.samples[0] ?? "" : "";
    if (smp && !smp.includes(".")) {
      const ed = sliceEditor(smp, editAndWait, fill, () => {
        const d = song?.samples;
        const e = d && !Array.isArray(d) ? (d[smp] as { slices?: SliceSetting[] } | undefined) : undefined;
        return e?.slices;
      });
      slicer = ed;
      box.append(ed.box);
    }
    if (cur.kind === "drums") {
      const pads = el("div", "in-pads");
      for (let p = 0; p < PADS; p++) {
        const cell = el("label", "in-pad");
        cell.append(el("span", "in-label", String(p + 1)), select(names, cur.samples[p] ?? "", "None", (v) => void run([padLine(track, p, v)])));
        pads.append(cell);
      }
      box.append(pads);
    }
    // the values of one group at a time
    const gs = groups(i);
    if (!open.group || !gs.includes(open.group)) open.group = gs[0];
    if (gs.length > 1) {
      const tabs = el("div", "in-groups");
      tabs.append(select(gs, open.group, null, (v) => {
        if (open) open.group = v;
        void fill();
      }));
      box.append(tabs);
    }
    const list = el("div", "in-params");
    for (const p of i.params.filter((q) => q.group === open!.group)) {
      const row = el("div", "in-row");
      const name = el("span", "in-name", p.name);
      const v = valueOf(cur, i, p);
      const text = el("span", `in-value${cur.set.has(p.id) ? " set" : ""}`, show(p, v));
      const slider = el("input", "in-slider");
      slider.type = "range";
      slider.min = "0";
      slider.max = "1000";
      slider.value = String(Math.round(toPos(p, v) * 1000));
      // While automation record is on and the song plays, a held slider writes its lane; letting
      // go puts the pass in the song as one change (the slider then shows the song's value).
      let rec: Touch | null = null;
      const finish = async (set: boolean) => {
        const r = rec;
        rec = null;
        if (!r) return;
        if (await r.release()) await fill();
        else if (set) await run([valueLine(track, p, fromPos(p, Number(slider.value) / 1000))]);
      };
      slider.addEventListener("pointerdown", (e) => {
        if (e.button !== 0) return;
        rec = touch(instrumentLane(track, p), fromPos(p, Number(slider.value) / 1000), p.min, p.max);
        window.addEventListener("pointerup", () => setTimeout(() => void finish(false), 0), { once: true });
      });
      slider.addEventListener("contextmenu", (e) => {
        e.preventDefault();
        void learnControl(track, p.name);
      });
      slider.addEventListener("input", () => {
        const v = fromPos(p, Number(slider.value) / 1000);
        text.textContent = show(p, v);
        rec?.move(v);
      });
      slider.addEventListener("change", () => {
        if (rec) void finish(true);
        else void run([valueLine(track, p, fromPos(p, Number(slider.value) / 1000))]);
      });
      slider.addEventListener("dblclick", () => void run([valueLine(track, p, null)]));
      row.append(name, slider, text);
      list.append(row);
    }
    box.append(list);
  };
  await fill();
}
