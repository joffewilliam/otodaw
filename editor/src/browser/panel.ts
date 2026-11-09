// The browser panel (docs/app_shell.md, "Browser"): a tree of packs, sample types, tags, plugins and
// projects, a search box, a result list that plays a sample on click, and a drag source for the
// timeline, the channel rack and the mixer. The rules are in model.ts; the index, the search and
// the sound are in Rust (src-tauri/src/browser.rs).
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import "./browser.css";
import {
  DRAG_EVENTS, DRAG_START, extraNodes, filterPlugins, filterProjects, findNode, ghostLabel, moveIndex, pluginPayload,
  cleanTag, pressAction, sampleCells, samplePayload, searchText, songFit, visibleLines,
  type DragDetail, type DragPayload, type Plugin, type Project, type SampleRow, type TreeNode,
} from "./model";
import { commandFor } from "../shortcuts";

export type BrowserOptions = {
  /** The song's tempo (the top bar's text) and key ("F minor"), read at each click. */
  song: () => { bpm: string; key: string };
};

export type Timing = { id: string; jsMs: number; prepMs: number; queueMs: number; deviceMs: number; totalMs: number; cached: boolean };
/** The time from each click to the sound, newest last (the browser's own measurement). */
export const timings: Timing[] = [];

const ROW = 22;
const MAX_ROWS = 1000;
const SPLIT_KEY = "browser.split";
const FOLLOW_KEY = "browser.follow";

type Col = { label: string; w: string };
type Item = SampleRow | Plugin | Project;
type Mode = "samples" | "plugins" | "projects";

const esc = (s: string) => s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]!);

const COLS: Record<Mode, Col[]> = {
  samples: [{ label: "", w: "14px" }, { label: "Name", w: "1fr" }, { label: "Type", w: "86px" }, { label: "Key", w: "44px" }, { label: "BPM", w: "38px" }, { label: "Length", w: "46px" }],
  plugins: [{ label: "Name", w: "1fr" }, { label: "Maker", w: "96px" }, { label: "Type", w: "70px" }, { label: "Format", w: "46px" }],
  projects: [{ label: "Name", w: "1fr" }, { label: "Key", w: "64px" }, { label: "BPM", w: "38px" }, { label: "Bars", w: "40px" }],
};

function cells(mode: Mode, it: Item): string[] {
  if (mode === "samples") {
    const c = sampleCells(it as SampleRow);
    return ["", c.name, c.type, c.key, c.bpm, c.length];
  }
  if (mode === "plugins") {
    const p = it as Plugin;
    return [p.name, p.vendor, p.kind === "instrument" ? "Instrument" : "Effect", p.format.toUpperCase()];
  }
  const p = it as Project;
  return [p.name, p.key, p.bpm ? String(Math.round(p.bpm * 10) / 10) : "", p.bars ? String(p.bars) : ""];
}

const itemKey = (mode: Mode, it: Item) => (mode === "projects" ? (it as Project).path : (it as SampleRow | Plugin).id);

export type Mounted = { stop: () => void; focusSearch: () => void; destroy: () => void };

export function mountBrowser(host: HTMLElement, opts: BrowserOptions): Mounted {
  host.classList.add("bw");
  host.innerHTML = `
    <div class="bw-bar"><input class="bw-search" placeholder="Search" spellcheck="false" autocomplete="off"><button class="bw-follow" aria-pressed="true">Follow song</button></div>
    <div class="bw-tree" tabindex="0"></div>
    <div class="bw-split"></div>
    <div class="bw-head"></div>
    <div class="bw-list" tabindex="0"><div class="bw-space"></div></div>
    <div class="bw-tags" hidden></div>
    <div class="bw-foot"></div>`;
  const q = <T extends HTMLElement>(s: string) => host.querySelector(s) as T;
  const searchEl = q<HTMLInputElement>(".bw-search"), followEl = q<HTMLButtonElement>(".bw-follow");
  const treeEl = q(".bw-tree"), splitEl = q(".bw-split"), headEl = q(".bw-head"), listEl = q(".bw-list"), spaceEl = q(".bw-space"), footEl = q(".bw-foot"), tagsEl = q(".bw-tags");

  let tree: TreeNode[] = [];
  let samplesTree: TreeNode[] = [];
  let plugins: Plugin[] = [];
  let pluginError = "";
  let projects = { recent: [] as Project[], others: [] as Project[] };
  const open = new Set<string>(["types"]);
  let selected = "types";
  let typed = "";
  let mode: Mode = "samples";
  let items: Item[] = [];
  let total = 0;
  let error = "";
  let sel = -1;
  let seq = 0;
  let loaded = false;
  // the sample being played: asked for, then confirmed by the player
  let playing: { id: string; started: boolean; fit: string; name: string } | null = null;
  let clickAt = 0;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let poll: ReturnType<typeof setInterval> | null = null;

  followEl.setAttribute("aria-pressed", localStorage.getItem(FOLLOW_KEY) === "off" ? "false" : "true");
  const follow = () => followEl.getAttribute("aria-pressed") === "true";
  const split = Number(localStorage.getItem(SPLIT_KEY));
  treeEl.style.height = `${split >= 60 ? split : 190}px`;

  // ---------------------------------------------------------------- tree
  function drawTree() {
    const lines = visibleLines(tree, open);
    treeEl.innerHTML = lines
      .map(({ node, depth, open: o, hasKids }) =>
        `<div class="bw-node${node.id === selected ? " sel" : ""}" data-id="${esc(node.id)}" style="padding-left:${6 + depth * 14}px">`
        + `<span class="bw-chev">${hasKids ? (o ? "&#9662;" : "&#9656;") : ""}</span><span class="bw-label">${esc(node.label)}</span>`
        + `${node.count ? `<span class="bw-count">${node.count.toLocaleString()}</span>` : ""}</div>`)
      .join("");
  }

  function setTree() {
    tree = [...samplesTree, ...extraNodes(plugins, projects)];
    // a tag or the stars may be gone from the tree after a change: go back to the types
    if (!findNode(tree, selected)) selected = "types";
    drawTree();
  }

  function select(id: string, toggle = false) {
    const node = findNode(tree, id);
    if (!node) return;
    if (toggle && node.children.length) open.has(id) ? open.delete(id) : open.add(id);
    const changed = selected !== id;
    selected = id;
    drawTree();
    if (changed) {
      listEl.scrollTop = 0;
      refresh();
    }
  }

  treeEl.addEventListener("click", (e) => {
    const n = (e.target as HTMLElement).closest<HTMLElement>(".bw-node");
    if (n) select(n.dataset.id!, true);
  });
  treeEl.addEventListener("keydown", (e) => {
    const lines = visibleLines(tree, open);
    const i = lines.findIndex((l) => l.node.id === selected);
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      const j = moveIndex(i, e.key === "ArrowDown" ? 1 : -1, lines.length);
      if (j >= 0) select(lines[j].node.id);
    } else if (e.key === "ArrowRight" && i >= 0 && lines[i].hasKids && !lines[i].open) {
      open.add(selected);
      drawTree();
    } else if (e.key === "ArrowLeft" && i >= 0 && lines[i].open) {
      open.delete(selected);
      drawTree();
    } else if (e.key === "Tab" || e.key === "Escape") {
      return;
    } else if (e.key !== "ArrowRight" && e.key !== "ArrowLeft") {
      return;
    }
    e.preventDefault();
  });

  // ---------------------------------------------------------------- the list
  function drawHead() {
    const cols = COLS[mode];
    const t = cols.map((c) => c.w).join(" ");
    host.style.setProperty("--cols", t);
    host.dataset.mode = mode;
    headEl.innerHTML = cols.map((c) => `<span>${c.label}</span>`).join("");
  }

  function drawList() {
    const top = listEl.scrollTop, h = listEl.clientHeight;
    const a = Math.max(0, Math.floor(top / ROW) - 4), b = Math.min(items.length, Math.ceil((top + h) / ROW) + 4);
    spaceEl.style.height = `${items.length * ROW}px`;
    let html = "";
    for (let i = a; i < b; i++) {
      const it = items[i];
      const on = playing && mode === "samples" && (it as SampleRow).id === playing.id;
      const cs = cells(mode, it);
      const tip = mode === "samples" ? ((it as SampleRow).note || (it as SampleRow).pack) : mode === "projects" ? (it as Project).folder : "";
      html += `<div class="bw-row${i === sel ? " sel" : ""}${on ? " playing" : ""}${mode === "samples" && (it as SampleRow).kind === "instrument" ? " dim" : ""}" data-i="${i}" style="top:${i * ROW}px" title="${esc(tip)}">`
        + cs.map((c, k) => (mode === "samples" && k === 0 ? `<span class="c0 bw-star${(it as SampleRow).fav ? " on" : ""}" title="Favourite">${(it as SampleRow).fav ? "★" : "☆"}</span>` : `<span class="c${k}">${esc(c)}</span>`)).join("")
        + `${on ? '<i class="bw-prog"></i>' : ""}</div>`;
    }
    // keep the spacer; replace the rows after it
    while (spaceEl.nextSibling) spaceEl.nextSibling.remove();
    spaceEl.insertAdjacentHTML("afterend", html);
  }

  function drawFoot() {
    if (error) {
      footEl.textContent = error;
      footEl.className = "bw-foot bad";
      return;
    }
    footEl.className = "bw-foot";
    if (playing) {
      footEl.textContent = playing.fit ? `${playing.name}  -  ${playing.fit}` : playing.name;
      return;
    }
    if (mode === "plugins" && pluginError && !items.length) {
      footEl.textContent = pluginError;
      footEl.className = "bw-foot bad";
      return;
    }
    if (!loaded) {
      footEl.textContent = "Loading";
      return;
    }
    const n = items.length;
    footEl.textContent = total > n ? `${n.toLocaleString()} of ${total.toLocaleString()}` : `${n.toLocaleString()}`;
  }

  async function refresh() {
    if (!loaded) return;
    const node = findNode(tree, selected);
    const my = ++seq;
    error = "";
    const source = node?.source ?? "samples";
    mode = source;
    if (source === "plugins") {
      items = filterPlugins(plugins, node?.plugins ?? "all", typed);
      total = items.length;
    } else if (source === "projects") {
      items = filterProjects(projects, node?.projects ?? "all", typed);
      total = items.length;
    } else {
      try {
        const r = await invoke<{ total: number; rows: SampleRow[] }>("browser_search", {
          text: searchText(node, typed), scope: node?.scope ?? null, key: null, limit: MAX_ROWS, starred: !!node?.starred,
        });
        if (my !== seq) return;
        items = r.rows;
        total = r.total;
      } catch (e) {
        if (my !== seq) return;
        items = [];
        total = 0;
        error = String(e);
      }
    }
    sel = items.length ? Math.min(Math.max(sel, -1), items.length - 1) : -1;
    if (my !== seq) return;
    drawHead();
    drawList();
    drawFoot();
    drawTags();
  }

  // ---------------------------------------------------------------- the user's stars and tags
  const chosen = (): SampleRow | null => {
    const it = sel >= 0 ? items[sel] : undefined;
    return mode === "samples" && it && (it as SampleRow).kind !== "instrument" ? (it as SampleRow) : null;
  };

  /** The chosen sample's own tags, and a box to add one. */
  function drawTags() {
    const r = chosen();
    tagsEl.hidden = !r;
    if (!r) return;
    const typedNow = tagsEl.querySelector<HTMLInputElement>("input")?.value ?? "";
    const had = document.activeElement === tagsEl.querySelector("input");
    tagsEl.innerHTML = r.tags.map((t) => `<span class="bw-chip" data-t="${esc(t)}">${esc(t)}<b title="Remove">×</b></span>`).join("")
      + `<input class="bw-tag-in" placeholder="Add tag" spellcheck="false" autocomplete="off" value="${esc(typedNow)}">`;
    if (had) tagsEl.querySelector<HTMLInputElement>("input")!.focus();
  }

  async function marked(call: Promise<{ tree: TreeNode[] }>) {
    try {
      samplesTree = (await call).tree;
      setTree();
      await refresh();
    } catch (e) {
      error = String(e);
      drawFoot();
    }
  }

  function setFav(r: SampleRow, on: boolean) {
    return marked(invoke("browser_favourite", { id: r.id, on }));
  }

  tagsEl.addEventListener("click", (e) => {
    const chip = (e.target as HTMLElement).closest<HTMLElement>(".bw-chip");
    const r = chosen();
    if (chip && r && (e.target as HTMLElement).tagName === "B") marked(invoke("browser_tag", { id: r.id, tag: chip.dataset.t, on: false }));
  });
  tagsEl.addEventListener("keydown", (e) => {
    const input = e.target as HTMLInputElement;
    if (input.tagName !== "INPUT") return;
    e.stopPropagation();
    if (e.key === "Escape") {
      input.value = "";
      listEl.focus();
    } else if (e.key === "Enter") {
      const r = chosen(), tag = cleanTag(input.value);
      if (!r || !tag) return;
      input.value = "";
      marked(invoke("browser_tag", { id: r.id, tag, on: true }));
    }
  });

  function later() {
    if (timer) clearTimeout(timer);
    timer = setTimeout(() => {
      listEl.scrollTop = 0;
      sel = -1;
      refresh();
    }, 90);
  }

  searchEl.addEventListener("input", () => {
    typed = searchEl.value;
    later();
  });
  searchEl.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown") {
      e.preventDefault();
      listEl.focus();
      moveSel(1, true);
    } else if (e.key === "Enter") {
      e.preventDefault();
      listEl.focus();
    } else if (e.key === "Escape" && searchEl.value) {
      e.stopPropagation();
      searchEl.value = typed = "";
      later();
    }
  });
  followEl.addEventListener("click", () => {
    const on = !follow();
    followEl.setAttribute("aria-pressed", String(on));
    localStorage.setItem(FOLLOW_KEY, on ? "on" : "off");
  });
  listEl.addEventListener("scroll", drawList);
  new ResizeObserver(drawList).observe(listEl);

  // ---------------------------------------------------------------- sound
  async function play(r: SampleRow) {
    const song = songFit(opts.song().bpm, opts.song().key, follow());
    playing = { id: r.id, started: false, fit: "", name: r.name };
    clickAt = performance.now();
    drawList();
    drawFoot();
    try {
      const out = await invoke<{ fit: string }>("browser_preview", { id: r.id, bpm: song?.bpm ?? 0, key: song?.key ?? "", follow: !!song && song.follow });
      if (playing && playing.id === r.id) {
        playing.fit = out.fit;
        drawFoot();
      }
    } catch (e) {
      playing = null;
      error = String(e);
      drawList();
      drawFoot();
    }
  }

  function stop() {
    if (!playing) return;
    playing = null;
    invoke("browser_stop").catch(() => {});
    drawList();
    drawFoot();
  }

  /** What a click on line i does: select it, then play it or stop it. */
  function press(i: number) {
    sel = i;
    const it = items[i];
    if (mode === "samples") {
      const r = it as SampleRow;
      if (r.kind === "instrument") {
        stop();
      } else if (pressAction(playing, r.id) === "stop") {
        stop();
      } else {
        play(r);
      }
    }
    drawList();
    drawTags();
  }

  function moveSel(by: number, playIt: boolean) {
    const j = moveIndex(sel, by, items.length);
    if (j < 0) return;
    sel = j;
    const top = j * ROW;
    if (top < listEl.scrollTop) listEl.scrollTop = top;
    else if (top + ROW > listEl.scrollTop + listEl.clientHeight) listEl.scrollTop = top + ROW - listEl.clientHeight;
    drawList();
    drawTags();
    const it = items[j];
    if (playIt && mode === "samples" && (it as SampleRow).kind !== "instrument") play(it as SampleRow);
  }

  listEl.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown") moveSel(1, true);
    else if (e.key === "ArrowUp") moveSel(-1, true);
    else if (e.key === "Home") moveSel(-1e9, true);
    else if (e.key === "End") moveSel(1e9, true);
    else if (e.key === "PageDown") moveSel(Math.floor(listEl.clientHeight / ROW), true);
    else if (e.key === "PageUp") moveSel(-Math.floor(listEl.clientHeight / ROW), true);
    else if (e.key === "Enter" && sel >= 0) press(sel);
    else return;
    e.preventDefault();
  });

  const onKey = (e: KeyboardEvent) => {
    if (playing && !e.defaultPrevented && commandFor(e, "browser") === "browser.stop") stop();
  };
  document.addEventListener("keydown", onKey);

  const unlisten: Array<Promise<() => void>> = [
    listen<{ type: string; id: string; error?: string } & Partial<Timing>>("browser-preview", (ev) => {
      const p = ev.payload;
      if (p.type === "started" && playing && playing.id === p.id) {
        playing.started = true;
        const t: Timing = { id: p.id, jsMs: performance.now() - clickAt, prepMs: p.prepMs!, queueMs: p.queueMs!, deviceMs: p.deviceMs!, totalMs: p.totalMs!, cached: !!p.cached };
        timings.push(t);
        (window as unknown as { __browserTimings?: Timing[] }).__browserTimings = timings;
      } else if (p.type === "failed" && playing && playing.id === p.id) {
        playing = null;
        error = p.error || "It can't play.";
        drawList();
        drawFoot();
      }
    }),
    listen<{ plugins: Plugin[]; error?: string | null }>("browser-plugins", (ev) => {
      plugins = ev.payload.plugins;
      pluginError = ev.payload.error || "";
      setTree();
      if (mode === "plugins") refresh();
    }),
  ];

  // the playing line's bar, and the end of a sound that stops itself
  poll = setInterval(async () => {
    if (!playing || !playing.started) return;
    const s = await invoke<{ playing: boolean; pos: number; len: number }>("browser_preview_state").catch(() => null);
    if (!s || !playing) return;
    if (!s.playing) {
      playing = null;
      drawList();
      drawFoot();
      return;
    }
    const bar = listEl.querySelector<HTMLElement>(".bw-row.playing .bw-prog");
    if (bar && s.len > 0) bar.style.width = `${Math.min(100, (100 * s.pos) / s.len)}%`;
  }, 100);

  // ---------------------------------------------------------------- drag out
  const ghost = document.createElement("div");
  ghost.className = "bw-ghost";
  document.body.append(ghost);

  function payloadOf(i: number): DragPayload | null {
    const it = items[i];
    if (mode === "samples") return samplePayload(it as SampleRow);
    if (mode === "plugins") return pluginPayload(it as Plugin);
    return null;
  }

  listEl.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    const row = (e.target as HTMLElement).closest<HTMLElement>(".bw-row");
    if (!row) return;
    const i = Number(row.dataset.i);
    if (mode === "samples" && (e.target as HTMLElement).closest(".bw-star")) {
      const r = items[i] as SampleRow;
      sel = i;
      e.preventDefault();
      setFav(r, !r.fav);
      return;
    }
    const sx = e.clientX, sy = e.clientY;
    const payload = payloadOf(i);
    let on = false;
    let over: Element | null = null;
    let accepted = false;
    const fire = (el: Element, name: string, cancelable: boolean, x: number, y: number) => {
      const ev = new CustomEvent<DragDetail>(name, { bubbles: true, cancelable, detail: { payload: payload!, x, y } });
      el.dispatchEvent(ev);
      return ev.defaultPrevented;
    };
    const move = (ev: PointerEvent) => {
      if (!payload) return;
      if (!on) {
        if (Math.hypot(ev.clientX - sx, ev.clientY - sy) < DRAG_START) return;
        on = true;
        document.body.classList.add("bw-dragging");
        ghost.textContent = ghostLabel(payload);
        ghost.style.display = "block";
        if (playing) stop();
      }
      ghost.style.left = `${ev.clientX + 12}px`;
      ghost.style.top = `${ev.clientY + 10}px`;
      const at = document.elementFromPoint(ev.clientX, ev.clientY);
      if (at !== over) {
        if (over) fire(over, DRAG_EVENTS.leave, false, ev.clientX, ev.clientY);
        over = at;
      }
      accepted = !!at && fire(at, DRAG_EVENTS.over, true, ev.clientX, ev.clientY);
      ghost.classList.toggle("ok", accepted);
    };
    const up = (ev: PointerEvent) => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", cancel);
      document.body.classList.remove("bw-dragging");
      ghost.style.display = "none";
      ghost.classList.remove("ok");
      if (!on) {
        press(i);
        return;
      }
      if (over && accepted) fire(over, DRAG_EVENTS.drop, false, ev.clientX, ev.clientY);
      else if (over) fire(over, DRAG_EVENTS.leave, false, ev.clientX, ev.clientY);
    };
    const cancel = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", cancel);
      document.body.classList.remove("bw-dragging");
      ghost.style.display = "none";
      if (over) fire(over, DRAG_EVENTS.leave, false, sx, sy);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", cancel);
    listEl.focus();
    e.preventDefault();
  });

  listEl.addEventListener("dblclick", (e) => {
    const row = (e.target as HTMLElement).closest<HTMLElement>(".bw-row");
    if (row && mode === "projects") {
      const p = items[Number(row.dataset.i)] as Project;
      invoke("project_open", { path: p.path }).catch((err) => {
        error = String(err);
        drawFoot();
      });
    }
  });

  // ---------------------------------------------------------------- the split between tree and list
  splitEl.addEventListener("pointerdown", (e) => {
    e.preventDefault();
    splitEl.setPointerCapture(e.pointerId);
    const sy = e.clientY, h0 = treeEl.getBoundingClientRect().height;
    const move = (ev: PointerEvent) => {
      const room = host.clientHeight - 150;
      treeEl.style.height = `${Math.max(60, Math.min(room, h0 + ev.clientY - sy))}px`;
    };
    const up = () => {
      splitEl.removeEventListener("pointermove", move);
      splitEl.removeEventListener("pointerup", up);
      localStorage.setItem(SPLIT_KEY, String(Math.round(treeEl.getBoundingClientRect().height)));
    };
    splitEl.addEventListener("pointermove", move);
    splitEl.addEventListener("pointerup", up);
  });

  // a finished rescan: the panel shows the new library
  const unScan = listen<{ done?: boolean; ok?: boolean }>("samples-scan", (e) => {
    if (!e.payload.done || !e.payload.ok) return;
    error = "";
    void marked(invoke<{ tree: TreeNode[] }>("browser_load"));
  });

  // ---------------------------------------------------------------- start
  drawHead();
  drawFoot();
  (async () => {
    const [lib, pl, pr] = await Promise.allSettled([
      invoke<{ tree: TreeNode[] }>("browser_load"),
      invoke<{ plugins: Plugin[] }>("browser_plugins", { rescan: true }),
      invoke<{ recent: Project[]; others: Project[] }>("project_list"),
    ]);
    if (pl.status === "fulfilled") plugins = pl.value.plugins;
    if (pr.status === "fulfilled") projects = pr.value;
    if (lib.status === "fulfilled") samplesTree = lib.value.tree;
    else error = String(lib.reason);
    loaded = true;
    setTree();
    refresh();
  })();

  return {
    stop,
    focusSearch: () => {
      searchEl.focus();
      searchEl.select();
    },
    destroy: () => {
      unScan.then((f) => f());
      stop();
      if (poll) clearInterval(poll);
      if (timer) clearTimeout(timer);
      document.removeEventListener("keydown", onKey);
      ghost.remove();
      for (const u of unlisten) u.then((f) => f());
      host.innerHTML = "";
    },
  };
}
