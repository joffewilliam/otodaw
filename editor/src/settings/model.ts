// The rules of the settings window and the agent setup screen, kept apart from the page so
// `npm test` can check them (tests/settings.test.ts). The page is window.ts, agents.ts and the
// other files next to this one; the file the settings are kept in is editor/core/src/settings.rs.

export type SectionId = "general" | "audio" | "midi" | "sounds" | "plugins" | "agent" | "versions" | "shortcuts" | "theme";

export const SECTIONS: { id: SectionId; label: string }[] = [
  { id: "general", label: "General" },
  { id: "audio", label: "Audio" },
  { id: "midi", label: "MIDI" },
  { id: "sounds", label: "Sounds" },
  { id: "plugins", label: "Plugins" },
  { id: "agent", label: "Agent" },
  { id: "versions", label: "Versions" },
  { id: "shortcuts", label: "Shortcuts" },
  { id: "theme", label: "Theme" },
];

/** What `settings_get` returns: every setting in settings.toml, paths with forward slashes. */
export type Settings = {
  file: string;
  tools: string;
  projects: string;
  reports: string;
  song_folders: string[];
  sample_folders: string[];
  instrument_folders: string[];
  plugin_folders: string[];
  blocked_plugins: string[];
  mcp_port: number;
  audio: { output: string | null; buffer: number | null };
  agent: { use: string; daily_limit: number | null; play: boolean; record: boolean; claude: { auth: string; model: string | null; effort: string | null }; codex: { auth: string; model: string | null; effort: string | null };
    openrouter?: { model: string | null }; ollama?: { model: string | null }; lmstudio?: { model: string | null } };
  versions: { git: boolean | null; idle_minutes: number; backups: number };
  /** Where Help > Check for updates looks; null: the app never checks. */
  update_url: string | null;
  /** The keys the user changed, command name = key. */
  shortcuts: Record<string, string>;
  theme: { mode: "dark" | "light"; accent: string | null };
  windows: Record<string, { x: number; y: number; w: number; h: number }>;
};

// ------------------------------------------------------------------ folders

/** A folder as settings.toml keeps it: forward slashes, no trailing slash (but `C:/` stays). */
export function normalizeFolder(p: string): string {
  let s = p.trim().replace(/\\/g, "/");
  while (s.length > 1 && s.endsWith("/") && !/^[A-Za-z]:\/$/.test(s)) s = s.slice(0, -1);
  return s;
}

export const sameFolder = (a: string, b: string) => normalizeFolder(a).toLowerCase() === normalizeFolder(b).toLowerCase();

/** The list with `p` added at the end; unchanged when it is empty or already there. */
export function addFolder(list: string[], p: string): string[] {
  const n = normalizeFolder(p);
  if (!n || list.some((x) => sameFolder(x, n))) return list;
  return [...list, n];
}

export function removeFolder(list: string[], p: string): string[] {
  return list.filter((x) => !sameFolder(x, p));
}

/** The last part of a path, for a list row. */
export function folderName(p: string): string {
  const s = normalizeFolder(p);
  return s.slice(s.lastIndexOf("/") + 1) || s;
}

// ------------------------------------------------------------------ audio

export type Device = { name: string; default: boolean; buffer_min: number | null; buffer_max: number | null };
export type OpenOutput = { device: string; rate: number; channels: number; buffer: number | null };
export type AudioState = { devices: Device[]; open: OpenOutput | null; engine_rate: number; problem: string };

/** The buffer sizes (in samples) the picker offers for a device: powers of two the device takes. */
export function bufferChoices(d: Device | undefined): number[] {
  const all = [32, 64, 128, 256, 512, 1024, 2048, 4096];
  if (!d || d.buffer_min == null || d.buffer_max == null) return all.filter((n) => n >= 64 && n <= 2048);
  const lo = d.buffer_min, hi = d.buffer_max;
  return all.filter((n) => n >= lo && n <= hi);
}

/** `256 samples, 5.3 ms` */
export function bufferText(frames: number, rate: number): string {
  const ms = (frames / rate) * 1000;
  return `${frames} samples, ${ms < 10 ? ms.toFixed(1) : Math.round(ms)} ms`;
}

/** `48 kHz`, `44.1 kHz` */
export function rateText(hz: number): string {
  const k = hz / 1000;
  return `${Number.isInteger(k) ? k : k.toFixed(1)} kHz`;
}

/** The settings change for the output: null removes the setting (the Windows default / automatic). */
export function audioPatch(output: string | null, buffer: number | null) {
  return { audio: { output, buffer } };
}

/** The name the output picker shows for the saved device: it may be unplugged. */
export function deviceChoices(devices: Device[], saved: string | null): { value: string; label: string; missing: boolean }[] {
  const rows = devices.map((d) => ({ value: d.name, label: d.name, missing: false }));
  if (saved && !devices.some((d) => d.name === saved)) rows.push({ value: saved, label: `${saved} (not connected)`, missing: true });
  return rows;
}

/** The first option of the output picker: follows whatever Windows has as its default output. */
export function defaultDeviceLabel(devices: Device[]): string {
  const d = devices.find((x) => x.default);
  return d ? `Windows default (${d.name})` : "Windows default";
}

/** What the sample rate line says: the device's rate, and that the player's own rate is converted. */
export function rateLine(open: OpenOutput | null, engineRate: number): string {
  if (!open) return "No sound output";
  return open.rate === engineRate ? rateText(open.rate) : `${rateText(open.rate)}, converted from ${rateText(engineRate)}`;
}

// ------------------------------------------------------------------ numbers

/** A whole number from a text box, between `min` and `max`. */
export function wholeNumber(text: string, min: number, max: number): { value: number } | { error: string } {
  const t = text.trim();
  if (!/^\d+$/.test(t)) return { error: "Type a whole number." };
  const n = Number(t);
  if (n < min || n > max) return { error: `Use a number from ${min} to ${max}.` };
  return { value: n };
}

// ------------------------------------------------------------------ agents

/** The built-in agent's providers (docs/app_shell.md, Built-in agent): the app runs the agent itself. */
export const BUILTIN_IDS = ["openrouter", "ollama", "lmstudio"] as const;
export type BuiltinId = (typeof BUILTIN_IDS)[number];
export type AgentId = "claude" | "codex" | BuiltinId;
export const isBuiltin = (id: string): id is BuiltinId => (BUILTIN_IDS as readonly string[]).includes(id);
/** The order of the list on the setup screen (docs/app_shell.md, Agent setup screen). */
export const AGENTS: { id: AgentId; name: string }[] = [
  { id: "codex", name: "Codex" },
  { id: "claude", name: "Claude" },
  { id: "openrouter", name: "OpenRouter" },
  { id: "ollama", name: "Ollama" },
  { id: "lmstudio", name: "LM Studio" },
];

/** The agent the setup screen opens on: the one in use, else Claude. */
export function startAgent(use: string | undefined): AgentId {
  return AGENTS.find((a) => a.id === use)?.id ?? "claude";
}

export type AgentFacts = {
  kind: AgentId;
  name: string;
  node: { version: string | null; ok: boolean; need: number };
  npm: boolean;
  cli: { path: string | null; version: string | null };
  adapter: { package: string; version: string | null; range: string; folder: string };
  auth: "subscription" | "key";
  has_key: boolean;
  signed_in: boolean | null;
  /** The model the next chat uses; null: the agent's own default. */
  model: string | null;
  /** The effort the next chat uses; null: the adapter's own default. */
  effort: string | null;
  daily_limit: number | null;
  spent_today: number;
};
export type Latest = { latest: string | null; update: boolean; error: string | null };

export type Action = "get-node" | "get-cli" | "install" | "sign-in" | "add-key";

export type Check = {
  id: "node" | "cli" | "adapter" | "signin";
  ok: boolean;
  /** What a passed check shows: `Signed in with your Claude plan` */
  pass: string;
  /** What a failing check shows: `Sign in to Claude.` */
  fail: string;
  /** The one button of a failing check. */
  action: Action;
};

const ACTION_LABEL: Record<Action, string> = {
  "get-node": "Get Node.js",
  "get-cli": "Get {name}",
  install: "Install",
  "sign-in": "Sign in",
  "add-key": "Save key",
};

export const actionLabel = (a: Action, name: string) => ACTION_LABEL[a].replace("{name}", name);

/** The checks, in the order they have to pass. */
export function checks(f: AgentFacts): Check[] {
  const node: Check = {
    id: "node",
    ok: f.node.ok,
    pass: `Node.js ${f.node.version?.replace(/^v/, "") ?? ""}`.trim(),
    fail: f.node.version ? `Node.js ${f.node.need} or later is needed.` : "Node.js is not installed.",
    action: "get-node",
  };
  const cli: Check = {
    id: "cli",
    ok: !!f.cli.path,
    pass: f.cli.version ? `${f.name} ${f.cli.version}` : `${f.name} is installed`,
    fail: `${f.name} is not installed.`,
    action: "get-cli",
  };
  const adapter: Check = {
    id: "adapter",
    ok: !!f.adapter.version,
    pass: `Adapter ${f.adapter.version ?? ""}`.trim(),
    fail: `The ${f.name} adapter is not installed.`,
    action: "install",
  };
  const signin: Check =
    f.auth === "key"
      ? { id: "signin", ok: f.has_key, pass: "API key saved", fail: "Add an API key.", action: "add-key" }
      : {
          id: "signin",
          ok: f.signed_in === true,
          pass: `Signed in with your ${f.name} plan`,
          fail: `Sign in to ${f.name}.`,
          action: "sign-in",
        };
  return [node, cli, adapter, signin];
}

/** The first check that fails, or null when the agent can run. */
export function firstFailing(f: AgentFacts): Check | null {
  return checks(f).find((c) => !c.ok) ?? null;
}

/** `Update to 0.101.3` when the adapter has a newer version inside its range. */
export function updateOffer(f: AgentFacts, latest: Latest | null): string | null {
  if (!f.adapter.version || !latest?.update || !latest.latest) return null;
  return `Update to ${latest.latest}`;
}

export type Tone = "ok" | "warn" | "bad" | "dim";

/** The line under an agent's name in the list. */
export function rowStatus(f: AgentFacts | null, inUse: boolean, connected: boolean): { text: string; tone: Tone } {
  if (!f) return { text: "Checking", tone: "dim" };
  const bad = firstFailing(f);
  if (bad) {
    const text = { node: "Needs Node.js", cli: "Not installed", adapter: "Needs install", signin: f.auth === "key" ? "Needs a key" : "Not signed in" }[bad.id];
    return { text, tone: "warn" };
  }
  if (inUse && connected) return { text: "In use", tone: "ok" };
  return { text: "Ready", tone: "ok" };
}

// ------------------------------------------------------------------ the built-in agent

/** What src-tauri/src/agents.rs `builtin_check` reports for a provider. */
export type BuiltinFacts = {
  kind: BuiltinId;
  name: string;
  builtin: true;
  needs_key: boolean;
  has_key: boolean;
  /** The saved model; null: none picked. */
  model: string | null;
  /** A local server's models (`/v1/models`); empty for OpenRouter. */
  models: string[];
  /** The provider answered (and took the key). */
  ok: boolean;
  /** Why not: `Ollama is not running.`, `No models. Pull one in Ollama.`, `Key refused.` */
  line: string;
  daily_limit: number | null;
  spent_today: number;
};

export type BuiltinAction = "check" | "remove-key";

/**
 * The provider's one check line and its one button. Passed: `ok` with what passed. A missing key
 * has no button: the key box below it has **Save key**.
 */
export function builtinCheck(f: BuiltinFacts): { ok: boolean; line: string; action: BuiltinAction | null } {
  if (f.needs_key && !f.has_key) return { ok: false, line: "Add an API key.", action: null };
  if (!f.ok) return { ok: false, line: f.line, action: f.line === "Key refused." ? "remove-key" : "check" };
  if (!f.model) return { ok: false, line: "Pick a model.", action: null };
  return { ok: true, line: f.needs_key ? "API key saved" : `${f.name} is running`, action: null };
}

/** The line under a provider's name in the list. */
export function builtinRow(f: BuiltinFacts | null, inUse: boolean, connected: boolean): { text: string; tone: Tone } {
  if (!f) return { text: "Checking", tone: "dim" };
  if (f.needs_key && !f.has_key) return { text: "Needs a key", tone: "warn" };
  if (!f.ok) {
    const text = f.line === "Key refused." ? "Key refused" : f.line.startsWith("No models") ? "No models" : "Not running";
    return { text, tone: "warn" };
  }
  if (!f.model) return { text: "Pick a model", tone: "warn" };
  if (inUse && connected) return { text: "In use", tone: "ok" };
  return { text: "Ready", tone: "ok" };
}

/**
 * A local provider's model list: what the server has, and the saved model even when the server
 * no longer lists it. With none saved, the list starts with an empty `Pick a model` row.
 */
export function builtinModelChoices(f: BuiltinFacts): ModelChoice[] {
  const rows: ModelChoice[] = f.models.map((m) => ({ value: m, name: m }));
  if (f.model && !f.models.includes(f.model)) rows.unshift({ value: f.model, name: f.model });
  if (!f.model) rows.unshift({ value: "", name: "Pick a model" });
  return rows;
}

/** OpenRouter's model box: a model id such as `qwen/qwen3-coder`, or empty. */
export function builtinModelValue(text: string): { value: string | null } | { error: string } {
  const t = text.trim();
  if (!t) return { value: null };
  if (t.length > 100 || !/^[A-Za-z0-9\-._:/\[\]@]+$/.test(t)) return { error: "That is not a model name." };
  return { value: t };
}

// ------------------------------------------------------------------ model and spending limit

/** A session's model option as the adapter reports it (acp.rs `model_option`). */
export type ModelOption = { id: string; current: string | null; options: { value: string; name: string }[] };
export type ModelChoice = { value: string; name: string };

/** Claude's models, best first. */
export const CLAUDE_MODELS: ModelChoice[] = [
  { value: "claude-fable-5-2", name: "Fable 5.2" },
  { value: "claude-opus-5-5", name: "Opus 5.5" },
  { value: "claude-sonnet-5-5", name: "Sonnet 5.5" },
  { value: "claude-haiku-5-5", name: "Haiku 5.5" },
];
/** The model a Claude chat starts on when none is picked (settings.rs `default_model`). */
export const CLAUDE_DEFAULT_MODEL = "claude-opus-5-5";

/**
 * The model list of an agent. Claude: its models, then any other the adapter reported.
 * Codex: `Default` (the adapter's own pick, the empty value), then what the adapter reported. A
 * saved model that is in neither list stays in it, so the picker shows what the next chat uses.
 */
export function modelChoices(id: AgentId, reported: ModelOption | null | undefined, saved: string | null): ModelChoice[] {
  const rows: ModelChoice[] = id === "claude" ? [...CLAUDE_MODELS] : [{ value: "", name: "Default" }];
  const has = (v: string) => rows.some((r) => r.value === v);
  for (const o of reported?.options ?? []) {
    // Claude's adapter offers `default` too; here the default is a named model
    if (!o.value || has(o.value) || (id === "claude" && o.value === "default")) continue;
    rows.push({ value: o.value, name: o.name || o.value });
  }
  if (saved && !has(saved)) rows.push({ value: saved, name: saved });
  return rows;
}

/** The settings change for a picked model: the empty value takes the setting out. */
export function modelPatch(id: AgentId, value: string) {
  return { agent: { [id]: { model: value || null } } };
}

/** A session's effort option as the adapter reports it (acp.rs `effort_option`). */
export type EffortOption = ModelOption;

/**
 * The effort list of an agent: `Default` (the adapter's own, the empty value), then the levels the
 * adapter reported. Empty when it reported none: the picker is not shown. A saved level that is
 * not in the list stays in it, so the picker shows what the next chat asks for.
 */
export function effortChoices(reported: EffortOption | null | undefined, saved: string | null): ModelChoice[] {
  const levels = (reported?.options ?? []).filter((o) => o.value && o.value !== "default");
  if (!levels.length) return [];
  const rows: ModelChoice[] = [{ value: "", name: "Default" }, ...levels.map((o) => ({ value: o.value, name: o.name || o.value }))];
  if (saved && !rows.some((r) => r.value === saved)) rows.push({ value: saved, name: saved });
  return rows;
}

/** The settings change for a picked effort: the empty value takes the setting out. */
export function effortPatch(id: AgentId, value: string) {
  return { agent: { [id]: { effort: value || null } } };
}

export const LIMIT_MAX = 10000;

/** The limit box: empty is no limit, else US dollars above 0. */
export function limitValue(text: string): { value: number | null } | { error: string } {
  const t = text.trim().replace(/^\$/, "");
  if (!t) return { value: null };
  if (!/^\d+(\.\d{1,2})?$|^\.\d{1,2}$/.test(t)) return { error: "Type an amount in dollars, like 5 or 2.50." };
  const n = Number(t);
  if (n <= 0 || n > LIMIT_MAX) return { error: `Use an amount from 0.01 to ${LIMIT_MAX}.` };
  return { value: n };
}

/** `$0.42` */
export const dollars = (n: number) => `$${Math.max(0, n).toFixed(2)}`;

/** The limit as the box shows it: `5.00`, or empty for no limit. */
/** The switches for what the agent may do with the transport: play (on by default) and record (off). */
export const TRANSPORT_SWITCHES = [
  { key: "play", id: "aplay", label: "Can play" },
  { key: "record", id: "arecord", label: "Can record" },
] as const;
export type TransportKey = (typeof TRANSPORT_SWITCHES)[number]["key"];

/** The settings change for one switch. */
export const transportPatch = (key: TransportKey, on: boolean) => ({ agent: { [key]: on } });

export const limitText = (n: number | null) => (n == null ? "" : n.toFixed(2));

/** `Today: $0.42 of $5.00`, or `Today: $0.42` with no limit. */
export function spentLine(spent: number, limit: number | null): string {
  return limit == null ? `Today: ${dollars(spent)}` : `Today: ${dollars(spent)} of ${dollars(limit)}`;
}

/** Today's spend has reached the limit. */
export const limitReached = (spent: number, limit: number | null) => limit != null && spent >= limit;

// ------------------------------------------------------------------ npm and scan lines

/** One plain line from what npm prints while it installs. */
export function installText(line: string): string {
  const t = line.trim();
  if (/^(npm )?http fetch/i.test(t)) return "Downloading";
  if (/^(npm )?(http )?(cache|reify|idealTree|timing|sill)/i.test(t)) return "Installing";
  if (/^added \d+/.test(t)) return t;
  if (/^up to date/.test(t)) return "Already up to date";
  return t.length > 90 ? t.slice(0, 89) + "…" : t;
}

/** The newest of the lines, as the progress line of the sample scan. */
export function scanLine(line: string): string {
  const t = line.trim();
  return t.length > 100 ? t.slice(0, 99) + "…" : t;
}

// ------------------------------------------------------------------ plugin list

export type PluginState = "works" | "failed" | "blocked";
export type PluginRow = { id: string; name: string; vendor: string; format: string; state: PluginState; detail: string };
export type PluginItem = { id: string; name: string; vendor: string; version: string; kind: string; format: string };
export type FailedFile = { name: string; path: string; format: string; error: string };
export type PluginsInfo = {
  /** The plugins to offer: a blocked plugin is not in this list. */
  plugins: PluginItem[];
  /** The installed plugins the user blocked. */
  blocked?: PluginItem[];
  failed: number;
  failed_list: FailedFile[];
  scanning: boolean;
  error?: string | null;
};
/** One step of a running scan (the `plugin-scan` event). */
export type ScanStep = { done: number; total: number; path: string | null; status: string | null; error: string | null };

const byName = (a: PluginRow, b: PluginRow) => a.name.localeCompare(b.name, undefined, { sensitivity: "base" }) || a.format.localeCompare(b.format);

/** The plugin list: working and blocked plugins by name, then the failed files. `search` keeps the
 * rows that have every word in the name, vendor, format, kind or reason (any case). */
export function pluginRows(info: PluginsInfo, search = ""): PluginRow[] {
  const row = (p: PluginItem, state: PluginState): PluginRow => ({
    id: p.id, name: p.name, vendor: p.vendor, format: p.format.toUpperCase(), state, detail: p.kind === "instrument" ? "Instrument" : "Effect",
  });
  const good = [...info.plugins.map((p) => row(p, "works")), ...(info.blocked ?? []).map((p) => row(p, "blocked"))].sort(byName);
  const bad: PluginRow[] = info.failed_list.map((f) => ({ id: "", name: f.name, vendor: "", format: f.format.toUpperCase(), state: "failed" as const, detail: f.error }));
  const words = search.toLowerCase().split(/\s+/).filter(Boolean);
  return [...good, ...bad].filter((r) => {
    const hay = `${r.name} ${r.vendor} ${r.format} ${r.detail}`.toLowerCase();
    return words.every((w) => hay.includes(w));
  });
}

export function pluginSummary(info: PluginsInfo): string {
  const n = info.plugins.length;
  const word = n === 1 ? "plugin" : "plugins";
  const parts = [`${n} ${word}`];
  if (info.failed > 0) parts.push(`${info.failed} failed`);
  if ((info.blocked?.length ?? 0) > 0) parts.push(`${info.blocked!.length} blocked`);
  return parts.join(", ");
}

/** The progress line of a scan: "Scanning 3 of 12". Before the first file it only says Scanning. */
export function scanProgressLine(s: ScanStep | null): string {
  if (!s || s.total === 0) return "Scanning plugins";
  return `Scanning ${Math.min(s.done + 1, s.total)} of ${s.total}`;
}

/** The share of the scan that is done, 0 to 1; null when the number of files isn't known yet. */
export function scanShare(s: ScanStep | null): number | null {
  return s && s.total > 0 ? Math.min(1, s.done / s.total) : null;
}

/** The files that failed, crashed or timed out in the scan so far, each once, newest last. */
export function scanFailures(list: { path: string; name: string; error: string }[], s: ScanStep): { path: string; name: string; error: string }[] {
  if (!s.path || !s.status || s.status === "ok") return list;
  const name = s.path.split(/[\/]/).pop() || s.path;
  return [...list.filter((f) => f.path !== s.path), { path: s.path, name, error: s.error || "It did not load." }];
}

/** Surge XT is the synth the app's own sounds use; the Plugins and wizard steps say when it is missing. */
export const hasSurge = (info: PluginsInfo) => info.plugins.some((p) => p.name.trim().toLowerCase() === "surge xt");
