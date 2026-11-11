// The app shell (docs/app_shell.md parts 1 to 4): the title bar with its menus and window
// buttons, the keyboard shortcuts, the start screen, and the project dialogs. Rust
// (src-tauri/src/projects.rs) does the work on disk; main.ts fills `editor` with the timeline's
// view and play actions.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { showOnTop } from "./popup";
import { newVocalFailures, vocalsShare, vocalsText, type VocalSource } from "./status_model";
import { getVersion } from "@tauri-apps/api/app";
import { agentLine, agentName, focusChat } from "./chat";
import { exportOpen, openExport } from "./export/dialog";
import type { ExportInfo } from "./export/model";
import { openWizard, wizardOpen } from "./onboarding/wizard";
import { openSettings, settingsOpen } from "./settings/window";
import { isActive, mountFreeInstruments, runningLine, wantsDownload, type FreeRow, type FreeState } from "./settings/instruments";
import { LICENCES_COMMAND } from "./licences/model";
import { noAddress, updateDialog, type UpdateCheck } from "./updates/model";
import { openBackups } from "./backups/dialog";
import { openVersions } from "./versions/dialog";
import { canHide, panelShown, resetLayout, togglePanel, type PanelId } from "./layout";
import { POP, popped, poppable, popToggle, type Poppable } from "./popout";
import { commandFor, keyOf } from "./shortcuts";
import { BROWSER_KEYS, COMMANDS, comboOf } from "./shortcuts_model";
import { dropKind } from "./playlist/model";
import { escapeLightsTitle, leavesMenu, synthWindowsItem } from "./shell_model";
import { synthWindows, synthWindowsShown, toggleSynthWindows } from "./mixer/synthwins";
import "./shell.css";

type Summary = {
  name: string; path: string; folder: string; bpm: number; key: string; bars: number;
  sections: [string, number, number][]; changed: number; missing: boolean;
};
type Open = { path: string; name: string; folder: string; project: boolean; versions: boolean };
type ProjectState = { open: Open | null; projects: string; untitled: string; problem: string };

/// What main.ts does for the View and Play menus.
export const editor = {
  closed: () => {},
  /// The open song's name, once main.ts has read it.
  songName: (): string | null => null,
  isEmpty: () => false,
  songInfo: (): { bpm: number; key: string; bars: number } | null => null,
  /// The song's length, sections and part loop, for Export audio.
  exportInfo: (): ExportInfo | null => null,
  zoom: (_f: number) => {},
  whole: () => {},
  zoomToSelection: () => {},
  goStart: () => {},
  section: (_dir: number) => {},
  loop: () => {},
  looping: () => false,
  following: () => true,
  setFollow: (_on: boolean) => {},
  /// Start or stop a take (src/recording/record.ts).
  record: () => {},
  /// Resolves when the BPM and key changes sent from the top bar have finished.
  settled: (): Promise<void> => Promise.resolve(),
  /// The timeline's clip edits for the Edit menu (playlist/timeline.ts).
  edits: {
    hasSelection: () => false,
    canDelete: () => false,
    canPaste: () => false,
    canSplit: () => false,
    canConsolidate: () => false,
    consolidate: () => {},
    hasClips: () => false,
    cut: () => {},
    copy: () => {},
    paste: () => {},
    duplicate: () => {},
    del: () => {},
    split: () => {},
    selectAll: () => {},
    hasClipSelection: () => false,
    hasTime: () => false,
    deleteTime: () => {},
    insertTime: () => {},
    splitTime: () => {},
    loopSelection: () => {},
    live: () => true,
  },
};

/// The keys the BPM and key fields offer (any key the song file has is added).
const ROOTS = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
export const KEYS = ROOTS.flatMap((r) => [`${r} minor`, `${r} major`]);

const el = (id: string) => document.getElementById(id)!;
const esc = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
const win = getCurrentWindow();

let proj: ProjectState = { open: null, projects: "", untitled: "untitled_1", problem: "" };
let list: { recent: Summary[]; others: Summary[] } = { recent: [], others: [] };

// ------------------------------------------------------------------ status notes

let noteText = "", noteBad = false, noteUntil = 0;
/// The top bar's status line shows this while it lasts (main.ts showState).
export function note(): { text: string; bad: boolean } | null {
  return noteText && performance.now() < noteUntil ? { text: noteText, bad: noteBad } : null;
}
function showNote(text: string, ms = 4000) {
  noteText = text;
  noteBad = false;
  noteUntil = performance.now() + ms;
}
/// An error from a menu command: in the status line, or in a dialog on the start screen.
export function showError(text: string) {
  if (proj.open) {
    noteText = text;
    noteBad = true;
    noteUntil = performance.now() + 8000;
  } else {
    alertDialog(text);
  }
}
async function run(cmd: string, args?: Record<string, unknown>): Promise<unknown> {
  try {
    return await invoke(cmd, args);
  } catch (err) {
    showError(String(err));
    throw err;
  }
}
const quiet = (p: Promise<unknown>) => p.catch(() => {});

// ------------------------------------------------------------------ the project

async function refreshList() {
  try {
    list = await invoke("project_list");
  } catch (err) {
    console.error(err);
  }
  drawStart();
}

function setProject(s: ProjectState) {
  const was = proj.open?.path;
  proj = s;
  const open = !!s.open;
  el("start").hidden = open;
  el("top").hidden = !open;
  el("workspace").hidden = !open;
  if (s.open?.path !== was) editor.closed();
  el("tbname").textContent = s.open?.name ?? "";
  el("versionsbtn").hidden = !s.open?.versions;
  if (!POP) quiet(win.setTitle(s.open ? `${s.open.name} - Music editor` : "Music editor"));
  el("startagentname").textContent = agentName();
  refreshList();
  if (!open) closeMenus();
}

/// A new or empty project opens with the chat box focused, once the song is read.
function focusChatWhenEmpty() {
  const t0 = performance.now();
  const wait = () => {
    const name = proj.open?.name;
    if (name && editor.songName() === name) {
      if (editor.isEmpty()) focusChat();
    } else if (performance.now() - t0 < 3000) setTimeout(wait, 50);
  };
  wait();
}

async function openProject(path: string) {
  try {
    await invoke("project_open", { path });
    focusChatWhenEmpty();
  } catch (err) {
    showError(String(err));
  }
}

async function pickProject() {
  try {
    if (await invoke<boolean>("project_pick")) focusChatWhenEmpty();
  } catch (err) {
    showError(String(err));
  }
}

async function saveVersion() {
  const r = (await run("project_save_version").catch(() => undefined)) as { version: string | null; backupError: string | null } | undefined;
  if (r === undefined) return;
  if (r.backupError) showError(r.backupError);
  else showNote(r.version ? "Version saved" : "No changes since the last version");
}

let rendering = false;
async function renderAndCheck() {
  if (rendering) return;
  rendering = true;
  noteText = "Rendering and checking";
  noteBad = false;
  noteUntil = Infinity;
  try {
    const out = await invoke<string>("project_render");
    // the measure report's `problems:` line sums it up
    const line = out.split("\n").map((l) => l.replace(/^\s*\d+:\s*/, "").trim()).find((l) => l.startsWith("problems:")) ?? "";
    showNote(line ? `Checked. Problems: ${line.slice(9).trim()}` : "Checked", 10000);
  } catch (err) {
    noteUntil = 0;
    showError(String(err));
  }
  rendering = false;
}

async function importAudio() {
  try {
    const names = await invoke<string[]>("project_import");
    if (names.length) showNote(`Imported ${names.join(", ")}`);
  } catch (err) {
    showError(String(err));
  }
}

// ---- vocals cut into words (only where the word bank's Python folder exists)

let wordsOn = false;
let vocalsTimer = 0;
let vocalsLine = "";
const vocalsFailed = new Set<string>();

async function pollVocals(quietFailures = false) {
  window.clearTimeout(vocalsTimer);
  const list = await invoke<VocalSource[]>("words_progress").catch(() => [] as VocalSource[]);
  const failures = newVocalFailures(list, vocalsFailed);
  if (failures.length && !quietFailures) showError(failures.join("; "));
  const line = vocalsText(list);
  if (!line && vocalsLine) showNote("Vocals ready", 3000);
  vocalsLine = line;
  const share = Math.round(vocalsShare(list) * 100);
  el("vocalrun").hidden = !line;
  el("vocaltext").textContent = line && `${line} ${share}%`;
  el("vocalbar").querySelector("i")!.style.width = `${share}%`;
  if (line) vocalsTimer = window.setTimeout(() => void pollVocals(), 2000);
}

async function importVocals() {
  try {
    const added = await invoke<string[]>("words_import");
    if (added.length) void pollVocals();
  } catch (err) {
    showError(String(err));
  }
}

function vocalsLinkDialog() {
  dialog("Vocals from link", field("vlink", "Link", ""), "Add", async (d) => {
    await invoke("words_add_link", { url: val(d, "vlink") });
    void pollVocals();
  });
}

/// Undo and Redo run as the `undo` and `redo` commands, through the same session as every hand edit.
async function undoRedo(cmd: "undo" | "redo") {
  try {
    const r = await invoke<{ ok: boolean; output: string[] }>("edit", { lines: [cmd] });
    if (!r.ok) {
      const err = r.output.find((l) => l.trim().startsWith("error:")) ?? r.output[r.output.length - 1] ?? "";
      showError(err.trim().replace(/^error:\s*/, ""));
    }
  } catch (err) {
    showError(String(err));
  }
}

async function toggleFullscreen() {
  await win.setFullscreen(!(await win.isFullscreen()));
  fullscreen = await win.isFullscreen();
}
let fullscreen = false;

// ------------------------------------------------------------------ menus

type Item = {
  label: string | (() => string);
  /// the command (shortcuts_model.ts) whose key the menu shows and answers
  cmd?: string;
  run?: () => void;
  /// disabled when this returns false
  can?: () => boolean;
  /// the shortcut (not the menu click) works only while this returns true
  kb?: () => boolean;
  /// a check mark when this returns true
  on?: () => boolean;
  /// left out when this returns false
  show?: () => boolean;
  sub?: () => Entry[];
  /// a line of text, not clickable
  text?: boolean;
};
type Entry = Item | "-";
type Menu = { title: string; items: () => Entry[] };

const NEVER = () => false;
const hasOpen = () => !!proj.open;
const isProject = () => !!proj.open?.project;
const hasVersions = () => !!proj.open?.versions;

function recentItems(): Entry[] {
  const names = list.recent.map((s) => s.name);
  const items: Entry[] = list.recent.map((s) => ({
    label: names.filter((n) => n === s.name).length > 1 ? `${s.name}  (${s.folder})` : s.name,
    run: () => openProject(s.path),
  }));
  if (!items.length) items.push({ label: "No recent projects", can: NEVER });
  items.push("-", { label: "&Clear list", run: () => quiet(run("recent_clear")), can: () => list.recent.length > 0 });
  return items;
}

/** A View item that shows or hides a panel. A check mark means the panel is on screen. */
function panelItem(label: string, cmd: string | undefined, id: PanelId): Item {
  // a panel in its own window comes back to this one
  return { label, cmd, run: () => (popped(id) ? quiet(popToggle(id as Poppable)) : togglePanel(id)), on: () => panelShown(id) || popped(id), can: () => hasOpen() && (popped(id) || canHide(id)) };
}

/** A View item that puts a panel in a window of its own, or back. */
function popItem(label: string, cmd: string, id: Poppable): Item {
  return { label, cmd, run: () => popToggle(id).catch((err) => showError(String(err))), on: () => popped(id), can: () => hasOpen() && poppable(id) };
}

/** Hides every synth window, or shows them again. A check mark means they are shown. */
function synthItem(): Item {
  const now = () => synthWindowsItem(synthWindows().length, synthWindowsShown());
  return { label: "S&ynth windows", cmd: "view.synths", run: () => void toggleSynthWindows().catch((err) => showError(String(err))), on: () => now().on, can: () => hasOpen() && now().can };
}

const MENUS: Menu[] = [
  {
    title: "&File",
    items: () => [
      { label: "&New project", cmd: "file.new", run: newDialog },
      { label: "&Open project...", cmd: "file.open", run: pickProject },
      { label: "Open &recent", sub: recentItems },
      "-",
      { label: "&Save version", cmd: "file.save", run: saveVersion, can: hasOpen, show: () => !proj.open || hasVersions() },
      { label: "Save &as...", cmd: "file.saveas", run: saveAsDialog, can: hasOpen },
      { label: "Save as template...", run: templateDialog, can: hasOpen },
      { label: "Rena&me...", run: renameDialog, can: isProject },
      { label: "Show in &Explorer", run: () => quiet(run("project_show")), can: hasOpen },
      "-",
      { label: "&Import audio...", cmd: "file.import", run: importAudio, can: isProject },
      { label: "Import vocals...", run: importVocals, show: () => wordsOn },
      { label: "Vocals from link...", run: vocalsLinkDialog, show: () => wordsOn },
      { label: "Ex&port audio...", cmd: "file.export", run: exportAudio, can: hasOpen },
      { label: "Render and &check", cmd: "file.check", run: renderAndCheck, can: () => hasOpen() && !rendering },
      "-",
      { label: "Project se&ttings...", run: settingsDialog, can: hasOpen },
      { label: "&Versions...", run: versionsDialog, can: hasVersions, show: () => !proj.open || hasVersions() },
      { label: "Open &backup...", run: backupsDialog, can: hasOpen },
      "-",
      { label: "C&lose project", cmd: "file.close", run: () => quiet(run("project_close")), can: hasOpen },
      { label: "E&xit", cmd: "file.exit", run: () => quiet(win.close()) },
    ],
  },
  {
    title: "&Edit",
    items: () => [
      { label: "&Undo", cmd: "edit.undo", run: () => undoRedo("undo"), can: hasOpen },
      { label: "&Redo", cmd: "edit.redo", run: () => undoRedo("redo"), can: hasOpen },
      "-",
      { label: "Cu&t", cmd: "edit.cut", run: () => editor.edits.cut(), can: () => hasOpen() && editor.edits.hasSelection(), kb: () => editor.edits.live() },
      { label: "&Copy", cmd: "edit.copy", run: () => editor.edits.copy(), can: () => hasOpen() && editor.edits.hasSelection(), kb: () => editor.edits.live() },
      { label: "&Paste", cmd: "edit.paste", run: () => editor.edits.paste(), can: () => hasOpen() && editor.edits.canPaste(), kb: () => editor.edits.live() },
      { label: "&Duplicate", cmd: "edit.duplicate", run: () => editor.edits.duplicate(), can: () => hasOpen() && editor.edits.hasSelection(), kb: () => editor.edits.live() },
      { label: "De&lete", cmd: "edit.delete", run: () => editor.edits.del(), can: () => hasOpen() && editor.edits.canDelete(), kb: () => editor.edits.live() },
      { label: "&Split at playhead", cmd: "edit.split", run: () => editor.edits.split(), can: () => hasOpen() && editor.edits.canSplit(), kb: () => editor.edits.live() },
      { label: "Conso&lidate", run: () => editor.edits.consolidate(), can: () => hasOpen() && editor.edits.canConsolidate() },
      { label: "Select &all", cmd: "edit.selectall", run: () => editor.edits.selectAll(), can: () => hasOpen() && editor.edits.hasClips(), kb: () => editor.edits.live() },
      "-",
      { label: "Delete ti&me", cmd: "edit.deletetime", run: () => editor.edits.deleteTime(), can: () => hasOpen() && editor.edits.hasTime(), kb: () => editor.edits.live() },
      { label: "&Insert time", cmd: "edit.inserttime", run: () => editor.edits.insertTime(), can: () => hasOpen() && editor.edits.hasTime(), kb: () => editor.edits.live() },
      { label: "Split at selectio&n", run: () => editor.edits.splitTime(), can: () => hasOpen() && editor.edits.hasTime() },
      "-",
      { label: "Se&ttings...", cmd: "edit.settings", run: () => openSettings() },
    ],
  },
  {
    title: "&View",
    items: () => [
      panelItem("&Browser", "view.browser", "browser"),
      panelItem("Channel rac&k", "view.rack", "rack"),
      panelItem("&Piano roll", "view.piano", "piano"),
      panelItem("&Mixer", "view.mixer", "mixer"),
      panelItem("&Changes", undefined, "changes"),
      panelItem("&Undo history", "view.history", "history"),
      panelItem("C&hat", undefined, "chat"),
      panelItem("&Sound options", undefined, "options"),
      "-",
      popItem("Mixer in own window", "view.popmixer", "mixer"),
      popItem("Channel rack in own window", "view.poprack", "rack"),
      popItem("Piano roll in own window", "view.poppiano", "piano"),
      "-",
      synthItem(),
      "-",
      { label: "&Reset layout", run: resetLayout, can: hasOpen },
      "-",
      { label: "Zoom &in", cmd: "view.zoomin", run: () => editor.zoom(1.25), can: hasOpen },
      { label: "Zoom &out", cmd: "view.zoomout", run: () => editor.zoom(0.8), can: hasOpen },
      { label: "&Whole song", cmd: "view.whole", run: () => editor.whole(), can: hasOpen },
      { label: "Zoom to &selection", cmd: "view.zoomsel", run: () => editor.zoomToSelection(), can: () => hasOpen() && editor.edits.hasSelection() },
      { label: "&Follow playhead", run: () => editor.setFollow(!editor.following()), on: () => editor.following(), can: hasOpen },
      "-",
      { label: "F&ull screen", cmd: "view.fullscreen", run: () => quiet(toggleFullscreen()), on: () => fullscreen },
    ],
  },
  {
    title: "&Play",
    items: () => [
      { label: "&Play or stop", cmd: "play.toggle", run: () => quiet(invoke("toggle")), can: hasOpen },
      { label: "&Go to start", cmd: "play.start", run: () => editor.goStart(), can: hasOpen },
      { label: "&Record", cmd: "play.record", run: () => editor.record(), can: hasOpen },
      "-",
      { label: "&Loop", cmd: "play.loop", run: () => editor.loop(), on: () => editor.looping(), can: hasOpen },
      { label: "Loop &selection", cmd: "play.loopsel", run: () => editor.edits.loopSelection(), can: () => hasOpen() && editor.edits.hasClipSelection() },
      "-",
      { label: "P&revious section", cmd: "play.prev", run: () => editor.section(-1), can: hasOpen },
      { label: "&Next section", cmd: "play.next", run: () => editor.section(1), can: hasOpen },
    ],
  },
  {
    title: "&Agent",
    items: () => [
      { label: () => agentLine(), text: true },
      "-",
      { label: "&New chat", run: () => quiet(run("chat_new")), can: hasOpen },
      { label: "&Stop turn", cmd: "agent.stop", run: () => quiet(run("chat_stop")), can: hasOpen },
      "-",
      { label: "&Connect agent...", run: () => openSettings("agent") },
      { label: "&Disconnect", can: NEVER },
    ],
  },
  {
    title: "&Help",
    items: () => [
      { label: "&Demo song", run: openDemo, can: () => demoName !== null },
      { label: "&Keyboard shortcuts", cmd: "help.shortcuts", run: shortcutsDialog },
      { label: "&Agent command guide", run: () => quiet(run("open_guide")) },
      { label: "Run &setup again...", run: () => openWizard(wizardActions, true) },
      { label: "Open &log folder", run: () => quiet(run("open_logs")) },
      "-",
      { label: "Check for &updates...", run: checkUpdates },
      { label: "L&icences", run: licencesDialog },
      { label: "A&bout", run: aboutDialog },
    ],
  },
];

const labelOf = (i: Item) => (typeof i.label === "function" ? i.label() : i.label);
const mnemonic = (label: string) => (label.match(/&(\w)/)?.[1] ?? "").toLowerCase();
const labelHtml = (label: string) => esc(label).replace(/&amp;(\w)/, "<u>$1</u>");
const enabled = (i: Item) => !i.text && !exportOpen() && (i.run != null || i.sub != null) && (i.can ? i.can() : true);
const visible = (e: Entry) => e === "-" || !e.show || e.show();

const menusEl = el("menus");
menusEl.innerHTML = MENUS.map((m, i) => `<div class="mtitle" data-m="${i}">${labelHtml(m.title)}</div>`).join("");
const titles = [...menusEl.querySelectorAll<HTMLElement>(".mtitle")];

/// The open menus: [0] the menu bar's drop-down, [1] a submenu.
type Open1 = { el: HTMLElement; entries: Entry[]; hot: number };
let openM = -1;
let stack: Open1[] = [];
/// The menu bar has the keyboard (Alt or F10) with no menu open: the title `kbTitle` is lit.
let kbTitle = -1;
let kbMode = false;

function buildMenu(entries: Entry[], x: number, y: number, kb: boolean): Open1 {
  const m = document.createElement("div");
  m.className = "menu" + (kb ? " kb" : "");
  m.innerHTML = entries
    .map((e, i) => {
      if (e === "-") return `<div class="msep"></div>`;
      const cls = ["mitem", enabled(e) ? "" : "off", e.on?.() ? "on" : "", e.sub ? "sub" : "", e.text ? "label" : ""].join(" ");
      return `<div class="${cls}" data-i="${i}"><span>${e.text ? esc(labelOf(e)) : labelHtml(labelOf(e))}</span>${keyText(e) ? `<span class="sc">${esc(keyText(e))}</span>` : ""}</div>`;
    })
    .join("");
  showOnTop(m);
  const r = m.getBoundingClientRect();
  m.style.left = `${Math.max(0, Math.min(x, innerWidth - r.width - 2))}px`;
  m.style.top = `${Math.max(0, Math.min(y, innerHeight - r.height - 2))}px`;
  const o: Open1 = { el: m, entries, hot: -1 };
  m.addEventListener("mousemove", (ev) => {
    const it = (ev.target as HTMLElement).closest(".mitem") as HTMLElement | null;
    if (!it) return;
    const i = Number(it.dataset.i);
    const level = stack.indexOf(o);
    if (o.hot !== i) {
      setHot(o, i);
      if (level === 0) {
        closeSub();
        const e = entries[i];
        if (e !== "-" && e.sub && enabled(e)) openSub(false);
      }
    }
  });
  m.addEventListener("mousedown", (ev) => ev.preventDefault());
  m.addEventListener("click", (ev) => {
    const it = (ev.target as HTMLElement).closest(".mitem") as HTMLElement | null;
    if (!it) return;
    activate(o, Number(it.dataset.i), false);
  });
  return o;
}

function setHot(o: Open1, i: number) {
  o.hot = i;
  o.el.querySelectorAll(".mitem.hot").forEach((x) => x.classList.remove("hot"));
  o.el.querySelector(`.mitem[data-i="${i}"]`)?.classList.add("hot");
}

function openMenu(i: number, kb: boolean) {
  closeMenus(false);
  openM = i;
  kbMode = kb;
  kbTitle = -1;
  titles.forEach((t) => t.classList.remove("kb"));
  titles[i].classList.add("open");
  const r = titles[i].getBoundingClientRect();
  if (i === 0) quiet(refreshList());
  const entries = MENUS[i].items().filter(visible);
  const o = buildMenu(entries, r.left, r.bottom, kb);
  stack = [o];
  if (kb) moveHot(o, 1);
}

function openSub(kb: boolean) {
  const o = stack[0];
  const e = o.entries[o.hot];
  if (!e || e === "-" || !e.sub) return;
  const r = o.el.querySelector(`.mitem[data-i="${o.hot}"]`)!.getBoundingClientRect();
  const s = buildMenu(e.sub(), r.right - 2, r.top - 5, kb);
  stack[1] = s;
  if (kb) moveHot(s, 1);
}

function closeSub() {
  stack[1]?.el.remove();
  stack.length = Math.min(stack.length, 1);
}

function closeMenus(all = true) {
  for (const o of stack) o.el.remove();
  stack = [];
  titles.forEach((t) => t.classList.remove("open"));
  openM = -1;
  if (all) {
    kbTitle = -1;
    kbMode = false;
    titles.forEach((t) => t.classList.remove("kb"));
    document.body.classList.remove("alt");
  }
}

function activate(o: Open1, i: number, kb: boolean) {
  const e = o.entries[i];
  if (!e || e === "-" || !enabled(e)) return;
  if (e.sub) {
    setHot(o, i);
    closeSub();
    openSub(kb);
    return;
  }
  closeMenus();
  runAfterFields(e);
}

/// Run a menu item after the top bar's BPM and key changes: a BPM typed but not yet sent goes
/// first (its change event fires on blur), so Save version or Rename right after it includes it.
function runAfterFields(item: Item) {
  const a = document.activeElement;
  if ((a instanceof HTMLInputElement || a instanceof HTMLSelectElement) && a.closest("#top")) a.blur();
  editor.settled().then(() => item.run?.());
}

/// The next item that takes the keyboard (separators and text lines are skipped).
function moveHot(o: Open1, dir: number) {
  const n = o.entries.length;
  for (let k = 1; k <= n; k++) {
    const i = (((o.hot < 0 && dir < 0 ? 0 : o.hot) + dir * k) % n + n) % n;
    const e = o.entries[i];
    if (e !== "-" && !e.text) {
      setHot(o, i);
      return;
    }
  }
}

function lightTitle(i: number) {
  kbTitle = i;
  titles.forEach((t, k) => t.classList.toggle("kb", k === i));
}

titles.forEach((t, i) => {
  t.addEventListener("mousedown", (e) => {
    e.preventDefault();
    if (openM === i) closeMenus();
    else openMenu(i, false);
  });
  t.addEventListener("mouseenter", () => {
    if (openM >= 0 && openM !== i) openMenu(i, kbMode);
  });
});
window.addEventListener("mousedown", (e) => {
  const t = e.target as HTMLElement;
  if ((openM >= 0 || kbTitle >= 0) && !t.closest(".menu") && !t.closest(".mtitle")) closeMenus();
});
window.addEventListener("blur", () => closeMenus());

/// Keys while the menus have the keyboard. True when the key was used.
function menuKey(e: KeyboardEvent): boolean {
  if (openM < 0 && kbTitle < 0) return false;
  // an app shortcut (Ctrl+Z, Ctrl+N): the menu closes and the shortcut runs
  if (leavesMenu(e)) {
    closeMenus();
    return false;
  }
  const k = e.key;
  if (openM < 0) {
    if (k === "ArrowLeft" || k === "ArrowRight") lightTitle((kbTitle + (k === "ArrowLeft" ? -1 : 1) + MENUS.length) % MENUS.length);
    else if (k === "Enter" || k === "ArrowDown" || k === "ArrowUp" || k === " ") openMenu(kbTitle, true);
    else if (k === "Escape") closeMenus();
    else if (k.length === 1) {
      const i = MENUS.findIndex((m) => mnemonic(m.title) === k.toLowerCase());
      if (i >= 0) openMenu(i, true);
    } else if (k !== "Alt" && k !== "Shift" && k !== "Control") closeMenus();
    return true;
  }
  const top = stack[stack.length - 1];
  if (!top) return false;
  stack.forEach((o) => o.el.classList.add("kb"));
  if (k === "ArrowDown" || k === "ArrowUp") moveHot(top, k === "ArrowDown" ? 1 : -1);
  else if (k === "ArrowRight") {
    const e = top.entries[top.hot];
    if (stack.length === 1 && e && e !== "-" && e.sub && enabled(e)) openSub(true);
    else openMenu((openM + 1) % MENUS.length, true);
  } else if (k === "ArrowLeft") {
    if (stack.length > 1) closeSub();
    else openMenu((openM - 1 + MENUS.length) % MENUS.length, true);
  } else if (k === "Enter" || k === " ") activate(top, top.hot, true);
  else if (k === "Escape") {
    if (stack.length > 1) closeSub();
    else {
      const i = openM;
      const bar = escapeLightsTitle(kbMode);
      closeMenus();
      if (bar) lightTitle(i);
    }
  } else if (k.length === 1) {
    const i = top.entries.findIndex((x) => x !== "-" && !x.text && mnemonic(labelOf(x)) === k.toLowerCase());
    if (i >= 0) activate(top, i, true);
  }
  return true;
}

// ------------------------------------------------------------------ keyboard

/// The key a menu item shows: its command's key now (shortcuts.ts).
const keyText = (i: Item) => (i.cmd ? keyOf(i.cmd) : "");

/// The menu item a command runs. Redo's second key runs Redo.
function itemFor(id: string): Item | null {
  const want = id === "edit.redo2" ? "edit.redo" : id;
  for (const menu of MENUS) for (const e of menu.items()) if (e !== "-" && e.cmd === want) return e;
  return null;
}

let altDown = false, altUsed = false;

/** A panel used Alt with the mouse (Alt+drag, Alt+wheel): letting go of Alt then doesn't light the menus. */
export function altUsedByMouse() {
  if (altDown) altUsed = true;
}

window.addEventListener("keydown", (e) => {
  if (e.key === "Alt") {
    if (!e.repeat) {
      altDown = true;
      altUsed = false;
      document.body.classList.add("alt");
    }
    e.preventDefault();
    return;
  }
  if (altDown) altUsed = true;
  if (!el("dialog").hidden || overlayOpen()) return; // the dialog has the keys (dialogKeys); the settings window and the wizard have theirs
  if (menuKey(e)) {
    e.preventDefault();
    return;
  }
  // Alt+letter opens that menu (a panel's own window has no menus)
  if (!POP && e.altKey && !e.ctrlKey && e.key.length === 1) {
    const i = MENUS.findIndex((m) => mnemonic(m.title) === e.key.toLowerCase());
    if (i >= 0) {
      e.preventDefault();
      openMenu(i, true);
      return;
    }
  }
  const t = e.target as HTMLElement;
  if (t.closest?.("#term")) return; // the sign-in terminal gets every key
  const id = commandFor(e, "app");
  if (id === "view.menus") {
    e.preventDefault();
    if (!POP) lightTitle(0);
    return;
  }
  const item = id ? itemFor(id) : null;
  if (item) {
    e.preventDefault();
    if (enabled(item) && visible(item) && (!item.kb || item.kb())) runAfterFields(item);
    return;
  }
  if (BROWSER_KEYS.has(comboOf(e))) e.preventDefault();
});

window.addEventListener("keyup", (e) => {
  if (e.key !== "Alt") return;
  e.preventDefault();
  document.body.classList.remove("alt");
  const tap = altDown && !altUsed;
  altDown = false;
  if (!tap || POP || !el("dialog").hidden || overlayOpen()) return;
  if (openM >= 0 || kbTitle >= 0) closeMenus();
  else lightTitle(0);
});
window.addEventListener("blur", () => {
  altDown = false;
  document.body.classList.remove("alt");
});

// the page's own right-click menu (Back, Reload, Print...) is a browser's, not the app's
window.addEventListener("contextmenu", (e) => {
  const t = e.target as HTMLElement;
  if (!(t instanceof HTMLInputElement || t instanceof HTMLTextAreaElement)) e.preventDefault();
});

// ------------------------------------------------------------------ window buttons

el("winmin").addEventListener("click", () => quiet(win.minimize()));
el("winmax").addEventListener("click", () => quiet(win.toggleMaximize()));
el("winclose").addEventListener("click", () => quiet(win.close()));
async function showMaximized() {
  const max = await win.isMaximized();
  el("winmax").classList.toggle("max", max);
  el("winmax").title = max ? "Restore" : "Maximize";
  fullscreen = await win.isFullscreen();
}
quiet(win.onResized(() => quiet(showMaximized())));
quiet(showMaximized());
// Windows 11's snap layouts: hovering maximize asks for them (projects.rs snap_layouts)
let snapTimer = 0;
el("winmax").addEventListener("mouseenter", () => {
  snapTimer = window.setTimeout(() => quiet(invoke("snap_layouts")), 600);
});
el("winmax").addEventListener("mouseleave", () => clearTimeout(snapTimer));
el("winmax").addEventListener("mousedown", () => clearTimeout(snapTimer));

// ------------------------------------------------------------------ drop a project or audio files

const AUDIO = ["wav", "flac", "aif", "aiff", "mp3", "ogg"];
/// The playlist's drop of files (main.ts puts it on window).
type FileDrops = {
  landAt: (x: number, y: number) => boolean;
  /// Show where files over (x, y) would land; null takes the marker away.
  over: (x: number | null, y?: number) => void;
  audio: (paths: string[], x: number, y: number) => Promise<boolean>;
  midi: (path: string, x: number, y: number) => Promise<boolean>;
};
/// What the files being dragged in are (from the drag's enter event; over events have no paths).
let dragKind: "audio" | "midi" | "other" = "other";
if (!POP) quiet(
  getCurrentWebview().onDragDropEvent(async (ev) => {
    const files = (window as unknown as { dropFiles?: FileDrops }).dropFiles;
    const p = ev.payload;
    if (p.type === "enter") dragKind = dropKind(p.paths);
    if (p.type === "enter" || p.type === "over") {
      // a line where audio or a MIDI file will land on the playlist
      const dpr = window.devicePixelRatio || 1;
      if (files && proj.open && dragKind !== "other") files.over(p.position.x / dpr, p.position.y / dpr);
      else files?.over(null);
      return;
    }
    files?.over(null);
    if (ev.payload.type !== "drop") return;
    const paths = ev.payload.paths;
    if (!paths.length) return;
    // on the playlist: audio becomes samples and clips there, a .mid file a note clip
    // (playlist/timeline.ts); the position is in physical pixels
    const kind = dropKind(paths);
    const dpr = window.devicePixelRatio || 1;
    const x = ev.payload.position.x / dpr, y = ev.payload.position.y / dpr;
    if (files && proj.open && kind !== "other" && files.landAt(x, y)) {
      if (kind === "audio" && !isProject()) return showError("Only a project folder takes imported audio. Save as makes one.");
      try {
        await (kind === "audio" ? files.audio(paths, x, y) : files.midi(paths[0], x, y));
      } catch (err) {
        showError(String(err));
      }
      return;
    }
    const audio = paths.filter((p) => AUDIO.includes(p.split(".").pop()!.toLowerCase()));
    if (audio.length === paths.length) {
      if (!proj.open) return showError("Open a project first.");
      try {
        const names = await invoke<string[]>("project_import_files", { files: audio });
        if (names.length) showNote(`Imported ${names.join(", ")}`);
      } catch (err) {
        showError(String(err));
      }
      return;
    }
    openProject(paths[0]);
  }),
);

// ------------------------------------------------------------------ start screen

const searchEl = el("startsearch") as HTMLInputElement;

function when(secs: number): string {
  if (!secs) return "";
  const d = new Date(secs * 1000), now = new Date();
  const mins = (now.getTime() - d.getTime()) / 60000;
  if (mins < 1) return "Just now";
  if (mins < 60) return `${Math.floor(mins)} min ago`;
  const day = (x: Date) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const days = Math.round((day(now) - day(d)) / 86400000);
  const hm = d.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
  if (days === 0) return `Today ${hm}`;
  if (days === 1) return `Yesterday ${hm}`;
  return d.toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });
}

function strip(s: Summary): string {
  if (!s.bars) return `<div class="strip"></div>`;
  const parts = s.sections.map(([n, a, b]) => {
    const left = ((a - 1) / s.bars) * 100, w = ((b - a + 1) / s.bars) * 100;
    return `<i style="left:${left}%;width:${w}%" title="${esc(n)}"></i>`;
  });
  return `<div class="strip">${parts.join("")}</div>`;
}

function drawStart() {
  const q = searchEl.value.trim().toLowerCase();
  const rows = [...list.recent, ...list.others].filter((s) => !q || s.name.toLowerCase().includes(q) || s.folder.toLowerCase().includes(q));
  el("startlist").innerHTML = rows
    .map((s) => `<div class="prow" data-path="${esc(s.path)}" title="${esc(s.path)}">`
      + `<span class="n">${esc(s.name)}</span>${strip(s)}`
      + `<span class="v">${s.bpm ? `${s.bpm} BPM` : ""}</span><span class="v">${esc(s.key)}</span>`
      + `<span class="d">${when(s.changed)}</span><span class="d">${esc(s.folder)}</span></div>`)
    .join("");
}

searchEl.addEventListener("input", drawStart);
searchEl.addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    searchEl.value = "";
    drawStart();
  }
  if (e.key === "Enter") {
    const first = el("startlist").querySelector<HTMLElement>(".prow");
    if (first) openProject(first.dataset.path!);
  }
});
el("startlist").addEventListener("click", (e) => {
  const row = (e.target as HTMLElement).closest(".prow") as HTMLElement | null;
  if (row) openProject(row.dataset.path!);
});
el("startnew").addEventListener("click", newDialog);
el("startopen").addEventListener("click", pickProject);
el("startdemo").addEventListener("click", () => openDemo());

/// The demo song the app ships (`<install>\demo`), or null: then Demo song stays greyed out.
let demoName: string | null = null;
invoke<string | null>("demo_name").then((n) => {
  demoName = n;
  (el("startdemo") as HTMLButtonElement).disabled = n === null;
}, (err) => console.error(err));

/// Open the demo song as a copy in the projects folder (the bundled one is never changed).
function openDemo() {
  invoke("demo_open").catch((err) => showError(String(err)));
}
el("startagentchange").addEventListener("click", () => openSettings("agent"));

// ------------------------------------------------------------------ settings and the first-run wizard

/// The settings window or the wizard is on screen: they take the keys, not the menus and shortcuts.
const overlayOpen = () => settingsOpen() || wizardOpen();
const wizardActions = { newProject: newDialog, openProject: pickProject, closed: () => void offerFreeInstruments().catch((err) => console.error(err)) };

// ------------------------------------------------------------------ dialogs

const dlgEl = el("dialog");
let dlgKeys: ((e: KeyboardEvent) => void) | null = null;

/// Show a dialog. `main` runs on Enter and on the main button; it returns an error to show, or
/// nothing to close.
function dialog(title: string, body: string, main: string | null, onMain: ((d: HTMLElement) => Promise<string | void>) | null) {
  const back = document.activeElement as HTMLElement | null;
  closeMenus();
  dlgEl.innerHTML = `<div class="dlg"><h3>${esc(title)}</h3>${body}<div class="err"></div><div class="btns">`
    + (main ? `<button data-b="cancel">Cancel</button><button class="main" data-b="main">${esc(main)}</button>` : `<button class="main" data-b="cancel">OK</button>`)
    + `</div></div>`;
  dlgEl.hidden = false;
  const d = dlgEl.firstElementChild as HTMLElement;
  const errEl = d.querySelector(".err") as HTMLElement;
  let busy = false;
  const close = () => {
    dlgEl.hidden = true;
    dlgEl.innerHTML = "";
    dlgKeys = null;
    back?.focus?.();
  };
  const go = async () => {
    if (busy || !onMain) return;
    busy = true;
    d.querySelectorAll("button").forEach((b) => (b.disabled = true));
    errEl.textContent = "";
    let err: string | void;
    try {
      err = await onMain(d);
    } catch (e) {
      err = String(e);
    }
    busy = false;
    d.querySelectorAll("button").forEach((b) => (b.disabled = false));
    if (err) errEl.textContent = err;
    else close();
  };
  d.querySelector('[data-b="cancel"]')!.addEventListener("click", () => !busy && close());
  d.querySelector('[data-b="main"]')?.addEventListener("click", go);
  dlgKeys = (e) => {
    if (e.key === "Escape" && !busy) {
      e.preventDefault();
      close();
    } else if (e.key === "Enter" && !(e.target instanceof HTMLButtonElement) && !(e.target instanceof HTMLSelectElement)) {
      e.preventDefault();
      if (onMain) go();
      else close();
    }
  };
  const first = d.querySelector<HTMLInputElement>("input:not([disabled])");
  if (first) {
    first.focus();
    first.select();
  } else (d.querySelector(".main") as HTMLElement).focus();
}
window.addEventListener("keydown", (e) => dlgKeys?.(e));

const field = (id: string, label: string, value: string, extra = "") =>
  `<div class="row"><label for="${id}">${esc(label)}</label><input class="text" id="${id}" value="${esc(value)}" spellcheck="false" autocomplete="off" ${extra}></div>`;
const val = (d: HTMLElement, id: string) => (d.querySelector(`#${id}`) as HTMLInputElement).value.trim();

function alertDialog(text: string) {
  dialog("Music editor", `<p>${esc(text)}</p>`, null, null);
}

interface TemplateInfo { name: string; factory: boolean }

async function newDialog() {
  const templates = await invoke<TemplateInfo[]>("template_list").catch(() => [] as TemplateInfo[]);
  const pick = templates.length
    ? `<div class="row"><label for="dtemplate">Template</label><select id="dtemplate"><option value="">Empty</option>${templates.map((t) => `<option value="${esc(t.name)}">${esc(t.name)}</option>`).join("")}</select></div>`
    : "";
  dialog("New project", field("dname", "Name", proj.untitled) + pick, "Create", async (d) => {
    const template = (d.querySelector("#dtemplate") as HTMLSelectElement | null)?.value || null;
    await invoke("project_new", { name: val(d, "dname"), template });
    focusChatWhenEmpty();
  });
}

function templateDialog() {
  const o = proj.open;
  if (!o) return;
  dialog("Save as template", field("dname", "Name", o.name), "Save", async (d) => {
    await invoke("template_save", { name: val(d, "dname") });
  });
}

function saveAsDialog() {
  const o = proj.open;
  if (!o) return;
  const parent = o.project ? o.folder.replace(/[\\/][^\\/]+$/, "") : proj.projects;
  const body = field("dname", "Name", `${o.name}_copy`)
    + `<div class="row"><label for="dfolder">Folder</label><div class="pair"><input class="text" id="dfolder" value="${esc(parent)}" spellcheck="false"><button id="dchange">Change</button></div></div>`;
  dialog("Save as", body, "Save", async (d) => {
    await invoke("project_save_as", { name: val(d, "dname"), folder: val(d, "dfolder") });
  });
  dlgEl.querySelector("#dchange")!.addEventListener("click", async () => {
    const f = dlgEl.querySelector("#dfolder") as HTMLInputElement;
    const picked = await invoke<string | null>("pick_folder", { start: f.value }).catch(() => null);
    if (picked) f.value = picked;
  });
}

function renameDialog() {
  const o = proj.open;
  if (!o?.project) return;
  dialog("Rename", field("dname", "Name", o.name), "Rename", async (d) => {
    const name = val(d, "dname");
    if (name !== o.name) await invoke("project_rename", { name });
  });
}

function exportAudio() {
  const info = editor.exportInfo();
  if (info) void openExport(info, showError);
}

function settingsDialog() {
  const o = proj.open;
  const s = editor.songInfo();
  if (!o || !s) return;
  const keys = ["", ...KEYS];
  if (s.key && !keys.includes(s.key)) keys.push(s.key);
  const body = field("dname", "Name", o.name, o.project ? "" : "disabled")
    + field("dbpm", "BPM", s.bpm ? String(s.bpm) : "")
    + `<div class="row"><label for="dkey">Key</label><select id="dkey">${keys.map((k) => `<option value="${esc(k)}"${k === s.key ? " selected" : ""}>${k ? esc(k) : "None"}</option>`).join("")}</select></div>`
    + field("dbars", "Length", String(s.bars));
  dialog("Project settings", body, "Save", async (d) => {
    const bpm = val(d, "dbpm"), key = (d.querySelector("#dkey") as HTMLSelectElement).value, bars = val(d, "dbars");
    const args: Record<string, string> = {};
    if (bpm !== (s.bpm ? String(s.bpm) : "")) args.bpm = bpm;
    if (key !== s.key) args.key = key;
    if (bars !== String(s.bars)) args.bars = bars;
    if (Object.keys(args).length) await invoke("song_set", args);
    const name = val(d, "dname");
    if (o.project && name !== o.name) await invoke("project_rename", { name });
  });
}

function shortcutsDialog() {
  const rows: string[] = [];
  for (const m of MENUS) {
    for (const e of m.items()) {
      if (e === "-" || !keyText(e) || !enabled(e)) continue;
      rows.push(`<tr><td class="k">${esc(keyText(e))}</td><td>${esc(labelOf(e).replace("&", "").replace(/\.\.\.$/, ""))}</td></tr>`);
    }
  }
  for (const c of COMMANDS) if (c.scope !== "app" && keyOf(c.id)) rows.push(`<tr><td class="k">${esc(keyOf(c.id))}</td><td>${esc(`${c.area}: ${c.label}`)}</td></tr>`);
  const second = keyOf("edit.redo2");
  if (second) rows.push(`<tr><td class="k">${esc(second)}</td><td>Redo</td></tr>`);
  rows.push(`<tr><td class="k">Alt, ${esc(keyOf("view.menus") || "F10")}</td><td>Menus</td></tr>`);
  dialog("Keyboard shortcuts", `<table>${rows.join("")}</table>`, null, null);
}

/// File > Versions... and the top bar's Versions button (src/versions/dialog.ts).
function versionsDialog() {
  if (!hasVersions()) return;
  openVersions({ dialog, showNote }).catch((err) => showError(String(err)));
}
el("versionsbtn").addEventListener("click", versionsDialog);

/// File > Open backup... (src/backups/dialog.ts).
function backupsDialog() {
  openBackups({ dialog, showNote }).catch((err) => showError(String(err)));
}

// the idle save's backup failed (src-tauri/src/versions.rs)
void listen<string>("backup-error", (e) => showError(e.payload));

async function licencesDialog() {
  try {
    const text = await invoke<string>(LICENCES_COMMAND);
    dialog("Licences", `<pre class="licences">${esc(text)}</pre>`, null, null);
  } catch (err) {
    showError(String(err));
  }
}

/// Help > Check for updates: the address is the `update_url` setting; Install closes the app and
/// the installer starts the new version (src-tauri/src/updates.rs).
async function checkUpdates() {
  let r: UpdateCheck;
  try {
    r = await invoke<UpdateCheck>("update_check");
  } catch (err) {
    const e = String(err).replace(/^Error:\s*/, "");
    if (noAddress(e)) dialog("Check for updates", `<p>No update address.</p>`, "Open settings", async () => { void openSettings("general"); });
    else showError(e);
    return;
  }
  const d = updateDialog(r);
  if (!d.install) return dialog(d.title, `<p>${esc(d.text)}</p>`, null, null);
  dialog(d.title, `<p>${esc(d.text)}</p>`, "Install", async () => {
    await invoke("update_install");
  });
}

async function aboutDialog() {
  const v = await getVersion().catch(() => "");
  dialog("About", `<p>Music editor ${esc(v)}</p>`, null, null);
}

// ------------------------------------------------------------------ start

/// After a run that ended without exiting (killed, crashed, power cut), offer its song once.
/// Every finished edit is already in the song file (src-tauri/src/recovery.rs).
async function offerRecovery() {
  const o = await invoke<{ path: string; name: string } | null>("recovery_offer");
  if (!o || proj.open || wizardOpen()) return;
  await invoke("recovery_clear");
  dialog("Music editor didn't close properly", `<p>Your finished edits to ${esc(o.name)} are saved.</p>`, `Reopen ${o.name}`, async () => {
    await invoke("project_open", { path: o.path });
  });
}

// The title bar shows a running download, so closing the dialog keeps it visible.
const fiRun = el("firun");
function showFreeProgress(rows: FreeRow[]) {
  const line = runningLine(rows);
  fiRun.hidden = line === null;
  fiRun.textContent = line ?? "";
}

/// The first-launch offer: the free instruments the installer can't ship (Settings > Plugins has
/// the same rows). Closing it leaves the downloads running.
async function offerFreeInstruments() {
  if (POP || wizardOpen() || !dlgEl.hidden) return;
  const s = await invoke<FreeState>("free_instruments_state");
  showFreeProgress(s.groups);
  if (!s.offer || wizardOpen() || !dlgEl.hidden) return;
  dlgEl.innerHTML = `<div class="dlg"><h3>Free instruments</h3><div class="fibody"></div><div class="err"></div>`
    + `<div class="btns"><button data-b="later">Not now</button><button class="main" data-b="go">Download</button></div></div>`;
  dlgEl.hidden = false;
  const d = dlgEl.firstElementChild as HTMLElement;
  const later = d.querySelector<HTMLButtonElement>('[data-b="later"]')!;
  const go = d.querySelector<HTMLButtonElement>('[data-b="go"]')!;
  const errEl = d.querySelector<HTMLElement>(".err")!;
  let started = false;
  const mount = mountFreeInstruments(d.querySelector<HTMLElement>(".fibody")!, {
    dialog: true,
    onChange(rows) {
      go.hidden = !rows.some(wantsDownload);
      if (started || rows.some(isActive)) later.textContent = "Close";
    },
  });
  const close = () => {
    mount.dispose();
    dlgEl.hidden = true;
    dlgEl.innerHTML = "";
    dlgKeys = null;
  };
  later.addEventListener("click", async () => {
    if (!started) await invoke("free_instruments_not_now").catch((e) => console.error(e));
    close();
  });
  go.addEventListener("click", async () => {
    const ids = mount.selected();
    if (!ids.length) return;
    errEl.textContent = "";
    started = true;
    later.textContent = "Close";
    try {
      await invoke("free_instruments_download", { ids });
    } catch (e) {
      errEl.textContent = String(e);
    }
  });
  dlgKeys = (e) => {
    if (e.key === "Escape") {
      e.preventDefault();
      later.click();
    }
  };
}

if (!POP) {
  listen<FreeState>("free-instruments", (e) => showFreeProgress(e.payload.groups));
}
listen<ProjectState>("project", (e) => setProject(e.payload));
if (!POP) {
  invoke<boolean>("words_available").then((on) => {
    wordsOn = on;
    if (on) void pollVocals(true);
  }, () => {});
}

const projectLoaded = invoke<ProjectState>("project_state").then((s) => {
  setProject(s);
  if (!POP) return offerRecovery().catch((err) => console.error(err));
}, (err) => console.error(err));
// the first launch opens the wizard over the start screen; the instruments offer waits for it
if (!POP) openWizard(wizardActions, false).catch((err) => console.error(err)).then(() => projectLoaded).then(() => offerFreeInstruments()).catch((err) => console.error(err));
