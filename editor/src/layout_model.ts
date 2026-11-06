// The panel layout (docs/app_shell.md part 6): which panel sits in which slot, and how big the
// bottom row and the right column are. No DOM and no imports, so the tests run in plain Node
// (tests/layout.test.ts). src/layout.ts puts it on screen.

export const PANELS = ["timeline", "piano", "changes", "chat", "options"] as const;
export type PanelId = (typeof PANELS)[number];

/** Smallest panel, smallest main area, and the width of a divider, in CSS pixels. */
export const MIN_W = 200, MIN_H = 110, MAIN_MIN_W = 320, MAIN_MIN_H = 150, DIV = 4;
/** The layout file's version. A file with another version falls back to the default. */
export const VERSION = 1;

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
  rects: Record<PanelId, Rect>;
  dividers: Divider[];
};

export function defaultLayout(): Layout {
  return {
    main: "timeline",
    bottom: ["piano", "changes", "chat"],
    right: ["options"],
    bottomWidths: [0.26, 0.3, 0.44],
    rightHeights: [1],
    bottomHeight: 290,
    rightWidth: 330,
  };
}

const clamp = (v: number, lo: number, hi: number) => Math.max(lo, Math.min(hi, v));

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
  const leftMin = Math.max(MAIN_MIN_W, nb * MIN_W + (nb - 1) * DIV);
  const rightMin = MIN_W;
  const rightMax = Math.max(rightMin, W - DIV - leftMin);
  const bottomMin = MIN_H;
  const bottomMax = Math.max(bottomMin, H - DIV - MAIN_MIN_H);
  return { rightMin, rightMax, bottomMin, bottomMax };
}

/** Where every panel and divider goes in a workspace of W x H. */
export function geometry(L: Layout, W: number, H: number): Geometry {
  const lim = limits(L, W, H);
  const rightW = Math.round(clamp(L.rightWidth, lim.rightMin, lim.rightMax));
  const bottomH = Math.round(clamp(L.bottomHeight, lim.bottomMin, lim.bottomMax));
  const leftW = Math.max(0, W - rightW - DIV);
  const mainH = Math.max(0, H - bottomH - DIV);
  const nb = L.bottom.length, nr = L.right.length;
  const rects = {} as Record<PanelId, Rect>;
  const dividers: Divider[] = [];
  rects[L.main] = { x: 0, y: 0, w: leftW, h: mainH };
  const bottomSizes = split(Math.max(0, leftW - (nb - 1) * DIV), L.bottomWidths, MIN_W);
  let x = 0;
  L.bottom.forEach((id, i) => {
    rects[id] = { x, y: mainH + DIV, w: bottomSizes[i], h: bottomH };
    x += bottomSizes[i];
    if (i < nb - 1) dividers.push({ kind: "bottom", i, dir: "v", rect: { x, y: mainH + DIV, w: DIV, h: bottomH } });
    x += DIV;
  });
  const rightSizes = split(Math.max(0, H - (nr - 1) * DIV), L.rightHeights, MIN_H);
  let y = 0;
  L.right.forEach((id, i) => {
    rects[id] = { x: leftW + DIV, y, w: rightW, h: rightSizes[i] };
    y += rightSizes[i];
    if (i < nr - 1) dividers.push({ kind: "right", i, dir: "h", rect: { x: leftW + DIV, y, w: rightW, h: DIV } });
    y += DIV;
  });
  dividers.push({ kind: "rightWidth", i: 0, dir: "v", rect: { x: leftW, y: 0, w: DIV, h: H } });
  dividers.push({ kind: "bottomHeight", i: 0, dir: "h", rect: { x: 0, y: mainH, w: leftW, h: DIV } });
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

/** Panels a and b trade places. Sizes stay with the places. */
export function swap(L: Layout, a: PanelId, b: PanelId): Layout {
  const out = { ...L, bottom: [...L.bottom], right: [...L.right] };
  const sa = slotOf(out, a), sb = slotOf(out, b);
  if (!sa || !sb || a === b) return out;
  put(out, sa, b);
  put(out, sb, a);
  return out;
}

/** What layout.toml holds (the Rust side reads and writes it as TOML). */
export type LayoutFile = {
  version: number;
  main: string;
  bottom: string[];
  right: string[];
  bottom_widths: number[];
  right_heights: number[];
  bottom_height: number;
  right_width: number;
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
  };
}

const isPanel = (v: unknown): v is PanelId => typeof v === "string" && (PANELS as readonly string[]).includes(v);
const goodShares = (v: unknown, n: number): v is number[] =>
  Array.isArray(v) && v.length === n && v.every((x) => typeof x === "number" && Number.isFinite(x) && x > 0);
const goodSize = (v: unknown): v is number => typeof v === "number" && Number.isFinite(v) && v > 0 && v < 100000;

/** A layout from the file, or null when the file is from another version or doesn't hold every
 * panel once in the default's places. */
export function fromFile(f: unknown): Layout | null {
  if (!f || typeof f !== "object") return null;
  const o = f as Record<string, unknown>;
  const d = defaultLayout();
  if (o.version !== VERSION) return null;
  const { main, bottom, right } = o;
  if (!isPanel(main) || !Array.isArray(bottom) || !Array.isArray(right)) return null;
  if (bottom.length !== d.bottom.length || right.length !== d.right.length) return null;
  if (!bottom.every(isPanel) || !right.every(isPanel)) return null;
  const all = [main, ...bottom, ...right];
  if (new Set(all).size !== PANELS.length || all.length !== PANELS.length) return null;
  if (!goodShares(o.bottom_widths, bottom.length) || !goodShares(o.right_heights, right.length)) return null;
  if (!goodSize(o.bottom_height) || !goodSize(o.right_width)) return null;
  const norm = (s: number[]) => {
    const t = s.reduce((a, b) => a + b, 0);
    return s.map((v) => v / t);
  };
  return {
    main,
    bottom: [...bottom],
    right: [...right],
    bottomWidths: norm(o.bottom_widths),
    rightHeights: norm(o.right_heights),
    bottomHeight: o.bottom_height,
    rightWidth: o.right_width,
  };
}
