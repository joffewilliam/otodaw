// The panel layout (docs/app_shell.md part 6): which panel sits in which slot, which panels are
// hidden, and how big the bottom row and the right column are. No DOM and no imports, so the
// tests run in plain Node (tests/layout.test.ts). src/layout.ts puts it on screen.

export const PANELS = ["timeline", "piano", "changes", "chat", "options", "mixer", "rack", "browser", "history"] as const;
export type PanelId = (typeof PANELS)[number];

/** Smallest panel, smallest main area, and the width of a divider, in CSS pixels. */
export const MIN_W = 200, MIN_H = 110, MAIN_MIN_W = 320, MAIN_MIN_H = 150, DIV = 4;
/** The layout file's version. A file with another version falls back to the default. Files
 * written before panels could be hidden have this version too and still load. */
export const VERSION = 1;

/** Where a hidden panel goes back to: the row, the place in it, and its share of the row. */
export type Home = { row: "bottom" | "right"; i: number; share: number };

export type Layout = {
  main: PanelId;
  bottom: PanelId[];
  right: PanelId[];
  /** Each bottom-row panel's share of the row's width, and each right-column panel's share of its height. */
  bottomWidths: number[];
  rightHeights: number[];
  /** Wanted sizes in px. A small window shows them smaller; the wanted size stays. */
  bottomHeight: number;
  rightWidth: number;
  /** A panel in none of main, bottom and right is hidden. Where each hidden panel was last. */
  home: Partial<Record<PanelId, Home>>;
};

export type Rect = { x: number; y: number; w: number; h: number };
/** `rightWidth` and `bottomHeight` size the right column and the bottom row; `bottom` and `right`
 * sit between panels `i` and `i + 1` of that row or column. */
export type DividerKind = "rightWidth" | "bottomHeight" | "bottom" | "right";
export type Divider = { kind: DividerKind; i: number; dir: "v" | "h"; rect: Rect };
export type Geometry = {
  leftW: number;
  mainH: number;
  bottomH: number;
  rightW: number;
  bottomSizes: number[];
  rightSizes: number[];
  /** The panels that are shown; a hidden panel has no rect. */
  rects: Partial<Record<PanelId, Rect>>;
  dividers: Divider[];
};

/** Where a panel goes the first time it is shown (or when the layout file has no place for it). */
export const DEFAULT_HOME: Record<PanelId, Home> = {
  timeline: { row: "bottom", i: 0, share: 0.4 },
  piano: { row: "bottom", i: 0, share: 0.26 },
  changes: { row: "bottom", i: 1, share: 0.3 },
  chat: { row: "bottom", i: 2, share: 0.44 },
  mixer: { row: "bottom", i: 0, share: 0.5 },
  rack: { row: "bottom", i: 0, share: 0.35 },
  options: { row: "right", i: 1, share: 0.4 },
  browser: { row: "right", i: 0, share: 0.6 },
  history: { row: "right", i: 2, share: 0.3 },
};

/** The bottom row height a panel needs to be usable when it is first shown in its default slot. */
export const WANTS_HEIGHT: Partial<Record<PanelId, number>> = { mixer: 400, rack: 300 };

/** The panels a layout file from before hiding existed always held. */
const ORIGINAL: readonly PanelId[] = ["timeline", "piano", "changes", "chat", "options"];

export function defaultLayout(): Layout {
  return {
    main: "timeline",
    bottom: ["piano", "chat"],
    right: ["browser", "options"],
    bottomWidths: [0.26 / 0.7, 0.44 / 0.7],
    rightHeights: [0.6, 0.4],
    bottomHeight: 290,
    rightWidth: 330,
    home: { changes: DEFAULT_HOME.changes },
  };
}

const clamp = (v: number, lo: number, hi: number) => Math.max(lo, Math.min(hi, v));

/** Whether the panel is on screen. */
export function shown(L: Layout, id: PanelId): boolean {
  return L.main === id || L.bottom.includes(id) || L.right.includes(id);
}

/** Sizes that add up to `total`, follow the shares, and keep each at least `min` where there is room. */
export function split(total: number, shares: number[], min: number): number[] {
  const n = shares.length;
  if (!n) return [];
  const sum = shares.reduce((a, b) => a + b, 0) || 1;
  let s = shares.map((f) => (f / sum) * total);
  if (min * n <= total) {
    for (let k = 0; k < n; k++) {
      const low = s.map((v) => v < min);
      if (!low.some(Boolean)) break;
      const fixed = low.reduce((a, l) => a + (l ? min : 0), 0);
      const free = s.reduce((a, v, i) => a + (low[i] ? 0 : v), 0);
      s = s.map((v, i) => (low[i] ? min : (v / free) * (total - fixed)));
    }
  } else {
    s = s.map(() => total / n);
  }
  const r = s.map(Math.floor);
  r[n - 1] += total - r.reduce((a, b) => a + b, 0);
  return r;
}

/** The limits each outer divider stops at, for a workspace of W x H. */
function limits(L: Layout, W: number, H: number) {
  // the left side holds the main area above and the bottom row's panels side by side
  const nb = L.bottom.length;
  const leftMin = Math.max(MAIN_MIN_W, nb ? nb * MIN_W + (nb - 1) * DIV : 0);
  const rightMin = MIN_W;
  const rightMax = Math.max(rightMin, W - DIV - leftMin);
  const bottomMin = MIN_H;
  const bottomMax = Math.max(bottomMin, H - DIV - MAIN_MIN_H);
  return { rightMin, rightMax, bottomMin, bottomMax };
}

/** Where every shown panel and divider goes in a workspace of W x H. A row or column with no
 * panel takes no room and has no divider. */
export function geometry(L: Layout, W: number, H: number): Geometry {
  const lim = limits(L, W, H);
  const nb = L.bottom.length, nr = L.right.length;
  const rightW = nr ? Math.round(clamp(L.rightWidth, lim.rightMin, lim.rightMax)) : 0;
  const bottomH = nb ? Math.round(clamp(L.bottomHeight, lim.bottomMin, lim.bottomMax)) : 0;
  const leftW = Math.max(0, W - rightW - (nr ? DIV : 0));
  const mainH = Math.max(0, H - bottomH - (nb ? DIV : 0));
  const rects: Partial<Record<PanelId, Rect>> = {};
  const dividers: Divider[] = [];
  rects[L.main] = { x: 0, y: 0, w: leftW, h: mainH };
  const bottomSizes = split(Math.max(0, leftW - Math.max(0, nb - 1) * DIV), L.bottomWidths, MIN_W);
  let x = 0;
  L.bottom.forEach((id, i) => {
    rects[id] = { x, y: mainH + DIV, w: bottomSizes[i], h: bottomH };
    x += bottomSizes[i];
    if (i < nb - 1) dividers.push({ kind: "bottom", i, dir: "v", rect: { x, y: mainH + DIV, w: DIV, h: bottomH } });
    x += DIV;
  });
  const rightSizes = split(Math.max(0, H - Math.max(0, nr - 1) * DIV), L.rightHeights, MIN_H);
  let y = 0;
  L.right.forEach((id, i) => {
    rects[id] = { x: leftW + DIV, y, w: rightW, h: rightSizes[i] };
    y += rightSizes[i];
    if (i < nr - 1) dividers.push({ kind: "right", i, dir: "h", rect: { x: leftW + DIV, y, w: rightW, h: DIV } });
    y += DIV;
  });
  if (nr) dividers.push({ kind: "rightWidth", i: 0, dir: "v", rect: { x: leftW, y: 0, w: DIV, h: H } });
  if (nb) dividers.push({ kind: "bottomHeight", i: 0, dir: "h", rect: { x: 0, y: mainH, w: leftW, h: DIV } });
  return { leftW, mainH, bottomH, rightW, bottomSizes, rightSizes, rects, dividers };
}

/** The layout after dragging a divider by (dx, dy) px from where it was in `g`. The divider stops
 * at the limits; a divider between two panels moves only those two. */
export function dragDivider(L: Layout, g: Geometry, W: number, H: number, kind: DividerKind, i: number, dx: number, dy: number): Layout {
  const lim = limits(L, W, H);
  const out = { ...L, bottomWidths: [...L.bottomWidths], rightHeights: [...L.rightHeights] };
  if (kind === "rightWidth") {
    out.rightWidth = Math.round(clamp(g.rightW - dx, lim.rightMin, lim.rightMax));
  } else if (kind === "bottomHeight") {
    out.bottomHeight = Math.round(clamp(g.bottomH - dy, lim.bottomMin, lim.bottomMax));
  } else {
    const s = [...(kind === "bottom" ? g.bottomSizes : g.rightSizes)];
    const min = kind === "bottom" ? MIN_W : MIN_H;
    const pair = s[i] + s[i + 1];
    const a = Math.round(clamp(s[i] + (kind === "bottom" ? dx : dy), min, Math.max(min, pair - min)));
    s[i] = a;
    s[i + 1] = pair - a;
    const total = s.reduce((p, q) => p + q, 0) || 1;
    const shares = s.map((v) => v / total);
    if (kind === "bottom") out.bottomWidths = shares;
    else out.rightHeights = shares;
  }
  return out;
}

type Slot = { row: "main" } | { row: "bottom" | "right"; i: number };

function slotOf(L: Layout, id: PanelId): Slot | null {
  if (L.main === id) return { row: "main" };
  const b = L.bottom.indexOf(id);
  if (b >= 0) return { row: "bottom", i: b };
  const r = L.right.indexOf(id);
  return r >= 0 ? { row: "right", i: r } : null;
}

function put(L: Layout, s: Slot, id: PanelId) {
  if (s.row === "main") L.main = id;
  else L[s.row][s.i] = id;
}

/** Panels a and b trade places. Sizes stay with the places. A hidden panel can't trade. */
export function swap(L: Layout, a: PanelId, b: PanelId): Layout {
  const out = { ...L, bottom: [...L.bottom], right: [...L.right] };
  const sa = slotOf(out, a), sb = slotOf(out, b);
  if (!sa || !sb || a === b) return out;
  put(out, sa, b);
  put(out, sb, a);
  return out;
}

/** The shares of a row after place `i` leaves, adding up to 1. */
function without(shares: number[], i: number): number[] {
  const rest = shares.filter((_, k) => k !== i);
  const t = rest.reduce((a, b) => a + b, 0);
  return t > 0 ? rest.map((v) => v / t) : rest.map(() => 1 / rest.length);
}

/** Hide a panel. The panel in the main area stays (swap another panel in first). The place and
 * share it leaves are kept for `show`. */
export function hide(L: Layout, id: PanelId): Layout {
  if (L.main === id) return L;
  const row = L.bottom.includes(id) ? "bottom" : L.right.includes(id) ? "right" : null;
  if (!row) return L;
  const i = L[row].indexOf(id);
  const shares = row === "bottom" ? L.bottomWidths : L.rightHeights;
  const out: Layout = {
    ...L,
    bottom: [...L.bottom],
    right: [...L.right],
    home: { ...L.home, [id]: { row, i, share: shares[i] } },
  };
  out[row].splice(i, 1);
  if (row === "bottom") out.bottomWidths = without(L.bottomWidths, i);
  else out.rightHeights = without(L.rightHeights, i);
  return out;
}

/** Show a hidden panel where it was last, or in its default slot. The others in the row give up
 * room in proportion. A panel that needs more height than the bottom row has (the mixer) raises
 * it the first time the panel is shown in its default slot. */
export function show(L: Layout, id: PanelId): Layout {
  if (shown(L, id)) return L;
  const remembered = L.home[id];
  const h = remembered ?? DEFAULT_HOME[id];
  const home = { ...L.home };
  delete home[id];
  const out: Layout = { ...L, bottom: [...L.bottom], right: [...L.right], home };
  const list = out[h.row];
  const i = clamp(Math.round(h.i), 0, list.length);
  const share = list.length ? clamp(h.share, 0.1, 0.8) : 1;
  const shares = (h.row === "bottom" ? L.bottomWidths : L.rightHeights).map((v) => v * (1 - share));
  list.splice(i, 0, id);
  shares.splice(i, 0, share);
  if (h.row === "bottom") out.bottomWidths = shares;
  else out.rightHeights = shares;
  const want = WANTS_HEIGHT[id];
  if (h.row === "bottom" && !remembered && want && out.bottomHeight < want) out.bottomHeight = want;
  return out;
}

/** Show a hidden panel; hide a shown one. */
export function toggle(L: Layout, id: PanelId): Layout {
  return shown(L, id) ? hide(L, id) : show(L, id);
}

/** What layout.toml holds (the Rust side reads and writes it as TOML). */
export type HomeFile = { panel: string; row: string; i: number; share: number };
export type LayoutFile = {
  version: number;
  main: string;
  bottom: string[];
  right: string[];
  bottom_widths: number[];
  right_heights: number[];
  bottom_height: number;
  right_width: number;
  /** The hidden panels and where each goes back to. Files from before panels could hide have none. */
  hidden?: HomeFile[];
};

export function toFile(L: Layout): LayoutFile {
  return {
    version: VERSION,
    main: L.main,
    bottom: [...L.bottom],
    right: [...L.right],
    bottom_widths: [...L.bottomWidths],
    right_heights: [...L.rightHeights],
    bottom_height: L.bottomHeight,
    right_width: L.rightWidth,
    // a panel never shown has no place yet and is not listed: it is hidden by default
    hidden: PANELS.filter((id) => !shown(L, id) && L.home[id]).map((id) => {
      const h = L.home[id]!;
      return { panel: id, row: h.row, i: h.i, share: h.share };
    }),
  };
}

const isPanel = (v: unknown): v is PanelId => typeof v === "string" && (PANELS as readonly string[]).includes(v);
const goodShares = (v: unknown, n: number): v is number[] =>
  Array.isArray(v) && v.length === n && v.every((x) => typeof x === "number" && Number.isFinite(x) && x > 0);
const goodSize = (v: unknown): v is number => typeof v === "number" && Number.isFinite(v) && v > 0 && v < 100000;

/** A layout from the file, or null when the file is from another version or doesn't place every
 * original panel (shown or listed hidden) once. A panel the file doesn't know (written before the
 * panel existed) gets its default: the browser is shown, the mixer and the channel rack are
 * hidden. Hidden entries that don't read are ignored; the panel goes back to its default slot. */
export function fromFile(f: unknown): Layout | null {
  if (!f || typeof f !== "object") return null;
  const o = f as Record<string, unknown>;
  if (o.version !== VERSION) return null;
  const { main, bottom, right } = o;
  if (!isPanel(main) || !Array.isArray(bottom) || !Array.isArray(right)) return null;
  if (!bottom.every(isPanel) || !right.every(isPanel)) return null;
  const placed = [main, ...bottom, ...right];
  if (new Set(placed).size !== placed.length) return null;
  if (!goodShares(o.bottom_widths, bottom.length) || !goodShares(o.right_heights, right.length)) return null;
  if (!goodSize(o.bottom_height) || !goodSize(o.right_width)) return null;
  const norm = (s: number[]) => {
    const t = s.reduce((a, b) => a + b, 0);
    return s.map((v) => v / t);
  };
  let L: Layout = {
    main,
    bottom: [...bottom],
    right: [...right],
    bottomWidths: norm(o.bottom_widths),
    rightHeights: norm(o.right_heights),
    bottomHeight: o.bottom_height,
    rightWidth: o.right_width,
    home: {},
  };
  // the hidden panels the file lists; an entry that doesn't read gives the panel's default place
  const listed = new Map<PanelId, Home>();
  if (Array.isArray(o.hidden)) {
    for (const e of o.hidden as unknown[]) {
      if (!e || typeof e !== "object") continue;
      const h = e as Record<string, unknown>;
      if (!isPanel(h.panel) || placed.includes(h.panel)) continue;
      const ok =
        (h.row === "bottom" || h.row === "right") &&
        typeof h.i === "number" && Number.isInteger(h.i) && h.i >= 0 && h.i <= PANELS.length &&
        typeof h.share === "number" && Number.isFinite(h.share) && h.share > 0 && h.share <= 1;
      listed.set(h.panel, ok ? { row: h.row as Home["row"], i: h.i as number, share: h.share as number } : DEFAULT_HOME[h.panel]);
    }
  }
  for (const id of PANELS) {
    if (placed.includes(id)) continue;
    if (listed.has(id)) L.home[id] = listed.get(id)!;
    else if (ORIGINAL.includes(id)) return null;
    else if (id === "browser") L = show(L, id);
    // the mixer and the channel rack: hidden until first shown
  }
  return L;
}
