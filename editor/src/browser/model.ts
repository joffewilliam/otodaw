// The browser panel's logic (docs/app_shell.md, "Browser"): the tree on screen, the result lines,
// what a click and the keys do, and the payload a drag carries. No DOM and no imports, so the
// tests run in plain Node (tests/browser.test.ts). src/browser/panel.ts puts it on screen.

/** A node of the tree. The sample nodes come from Rust (`editor/core/src/browser/tree.rs`). */
export type TreeNode = {
  id: string;
  label: string;
  count: number;
  /** The search text this node sets (the `find` syntax). */
  query: string;
  /** Only ids that start with this. */
  scope?: string;
  /** Only the samples the user starred. */
  starred?: boolean;
  children: TreeNode[];
  /** What the list shows for this node. Sample nodes have "samples". */
  source?: Source;
  /** Plugins: which kind this node lists. */
  plugins?: "instrument" | "effect" | "all";
  /** Projects: which list. */
  projects?: "recent" | "all";
};

export type Source = "samples" | "plugins" | "projects";

export type SampleRow = {
  id: string;
  name: string;
  pack: string;
  kind: "loop" | "one_shot" | "instrument";
  type: string;
  key: string;
  bpm: number | null;
  length: number | null;
  tune: number | null;
  note: string;
  /** The sound file; empty for a catalogue instrument. */
  path: string;
  /** The user starred it. */
  fav: boolean;
  /** The user's own tags. */
  tags: string[];
};

export type Plugin = { id: string; name: string; vendor: string; version: string; kind: "instrument" | "effect"; format: string; category: string };

export type Project = { name: string; path: string; folder: string; bpm: number; key: string; bars: number; missing: boolean };

// ------------------------------------------------------------------ the tree

export type Line = { node: TreeNode; depth: number; open: boolean; hasKids: boolean };

/** The nodes that show, in order, with the groups in `open` expanded. */
export function visibleLines(nodes: TreeNode[], open: Set<string>, depth = 0): Line[] {
  const out: Line[] = [];
  for (const node of nodes) {
    const hasKids = node.children.length > 0;
    const isOpen = hasKids && open.has(node.id);
    out.push({ node, depth, open: isOpen, hasKids });
    if (isOpen) out.push(...visibleLines(node.children, open, depth + 1));
  }
  return out;
}

/** The plugin and project nodes the panel adds below the sample nodes. */
export function extraNodes(plugins: Plugin[], projects: { recent: Project[]; others: Project[] }): TreeNode[] {
  const leaf = (id: string, label: string, count: number, extra: Partial<TreeNode>): TreeNode => ({ id, label, count, query: "", children: [], ...extra });
  const ins = plugins.filter((p) => p.kind === "instrument").length;
  return [
    {
      id: "plugins", label: "Plugins", count: plugins.length, query: "", source: "plugins", plugins: "all",
      children: [leaf("plugins:instrument", "Instruments", ins, { source: "plugins", plugins: "instrument" }), leaf("plugins:effect", "Effects", plugins.length - ins, { source: "plugins", plugins: "effect" })],
    },
    {
      id: "projects", label: "Projects", count: projects.recent.length + projects.others.length, query: "", source: "projects", projects: "all",
      children: [leaf("projects:recent", "Recent", projects.recent.length, { source: "projects", projects: "recent" }), leaf("projects:all", "All", projects.recent.length + projects.others.length, { source: "projects", projects: "all" })],
    },
  ];
}

export function findNode(nodes: TreeNode[], id: string): TreeNode | null {
  for (const n of nodes) {
    if (n.id === id) return n;
    const k = findNode(n.children, id);
    if (k) return k;
  }
  return null;
}

/** The text for the search command: the node's query and what is typed in the box. */
export function searchText(node: TreeNode | null, typed: string): string {
  return [node?.query ?? "", typed.trim()].filter(Boolean).join(" ");
}

// ------------------------------------------------------------------ plugins and projects

const words = (t: string) => t.toLowerCase().split(/\s+/).filter(Boolean);

/** Plugins of a kind whose name, vendor or category holds every typed word. */
export function filterPlugins(list: Plugin[], kind: "instrument" | "effect" | "all", typed: string): Plugin[] {
  const w = words(typed);
  return list.filter((p) => (kind === "all" || p.kind === kind) && w.every((x) => `${p.name} ${p.vendor} ${p.category}`.toLowerCase().includes(x)));
}

export function filterProjects(p: { recent: Project[]; others: Project[] }, which: "recent" | "all", typed: string): Project[] {
  const w = words(typed);
  const all = which === "recent" ? p.recent : [...p.recent, ...p.others.filter((o) => !p.recent.some((r) => r.path === o.path))];
  return all.filter((x) => w.every((y) => `${x.name} ${x.folder}`.toLowerCase().includes(y)));
}

// ------------------------------------------------------------------ result lines

const KIND_LABEL: Record<string, string> = { loop: "loop", one_shot: "", instrument: "instr" };

export function fmtLength(s: number | null): string {
  if (s == null) return "";
  if (s < 10) return `${s.toFixed(2)}`;
  if (s < 100) return `${s.toFixed(1)}`;
  const m = Math.floor(s / 60);
  return `${m}:${String(Math.floor(s % 60)).padStart(2, "0")}`;
}

export function fmtBpm(b: number | null): string {
  if (b == null || !b) return "";
  return Math.abs(b - Math.round(b)) < 0.05 ? String(Math.round(b)) : b.toFixed(1);
}

/** The cells of a sample line: name, type, key, BPM, length. A loop shows "loop" with its type. */
export function sampleCells(r: SampleRow): { name: string; type: string; key: string; bpm: string; length: string } {
  const k = KIND_LABEL[r.kind] ?? "";
  const type = r.kind === "instrument" ? "instr" : r.type.replace(/_/g, " ");
  return { name: r.name, type: k && r.kind === "loop" && !r.type.endsWith("loop") ? `${type} loop` : type, key: r.key, bpm: fmtBpm(r.bpm), length: fmtLength(r.length) };
}

/** The tags the user typed as they are kept: lower case, one word. Null when there is nothing to add. */
export function cleanTag(text: string): string | null {
  const t = text.trim().split(/\s+/).filter(Boolean).join("-").toLowerCase();
  return t && t.length <= 32 && !/[=",]/.test(t) ? t : null;
}

/** The index after moving `by` lines in a list of `n`, kept inside it. -1 (nothing) enters at the
 * first line going down and the last going up. */
export function moveIndex(current: number, by: number, n: number): number {
  if (n <= 0) return -1;
  if (current < 0) return by >= 0 ? 0 : n - 1;
  return Math.max(0, Math.min(n - 1, current + by));
}

// ------------------------------------------------------------------ clicks

export type Playing = { id: string } | null;

/** What a press on a sample line does: start it, or stop it when it is the one playing. */
export function pressAction(playing: Playing, id: string): "play" | "stop" {
  return playing && playing.id === id ? "stop" : "play";
}

/** The song the preview follows: the top bar's BPM and key. Null when no song is open. */
export function songFit(bpmText: string, key: string, follow: boolean): { bpm: number; key: string; follow: boolean } | null {
  const bpm = parseFloat(bpmText);
  if (!Number.isFinite(bpm) || bpm <= 0) return null;
  return { bpm, key: key || "", follow };
}

// ------------------------------------------------------------------ drag and drop

/** What a drag from the browser carries. Targets get it as `detail.payload` of the events below. */
export type SamplePayload = {
  type: "sample";
  /** The library id: what `sample <name> <id>` takes. */
  id: string;
  name: string;
  /** The audio file. */
  path: string;
  sampleType: string;
  kind: "loop" | "one_shot";
  bpm: number | null;
  key: string | null;
  length: number | null;
};
export type PluginPayload = { type: "plugin"; id: string; name: string; vendor: string; kind: "instrument" | "effect"; format: string };
export type DragPayload = SamplePayload | PluginPayload;

/** The DOM events a drag fires on the element under the pointer. A target that wants the drop
 * calls `preventDefault()` on `browser-dragover`; then `browser-drop` follows on release. */
export const DRAG_EVENTS = { over: "browser-dragover", leave: "browser-dragleave", drop: "browser-drop" } as const;

export type DragDetail = { payload: DragPayload; x: number; y: number };

export function samplePayload(r: SampleRow): SamplePayload | null {
  if (r.kind === "instrument" || !r.path) return null;
  return { type: "sample", id: r.id, name: r.name, path: r.path, sampleType: r.type, kind: r.kind, bpm: r.bpm, key: r.key || null, length: r.length };
}

export function pluginPayload(p: Plugin): PluginPayload {
  return { type: "plugin", id: p.id, name: p.name, vendor: p.vendor, kind: p.kind, format: p.format };
}

/** The label that follows the pointer. */
export function ghostLabel(p: DragPayload): string {
  return p.name;
}

/** A drag starts after the pointer moves this far, in px. */
export const DRAG_START = 5;
