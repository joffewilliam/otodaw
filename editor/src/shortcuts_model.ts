// Every keyboard shortcut of the app in one table, and the rules for changing it. No DOM and no
// imports, so `npm test` runs it in plain Node (tests/shortcuts.test.ts). The page side is
// shortcuts.ts; the changed keys are kept in settings.toml under [shortcuts]
// (editor/core/src/settings.rs).

/** Where a command's key works: `app` everywhere, the others while that panel has the keyboard. */
export type Scope = "app" | "timeline" | "piano" | "slices" | "browser" | "recording" | "sample";

/** The heading the Shortcuts page lists a command under. */
export type Area = "File" | "Edit" | "View" | "Play" | "Agent" | "Help" | "Timeline" | "Piano roll" | "Sound slices" | "Sample editor" | "Browser" | "Recording";

export type Command = { id: string; area: Area; scope: Scope; label: string; key: string };

const app = (area: Area, id: string, label: string, key: string): Command => ({ id, area, scope: "app", label, key });
const in_ = (area: Area, scope: Scope, id: string, label: string, key: string): Command => ({ id, area, scope, label, key });

export const COMMANDS: Command[] = [
  app("File", "file.new", "New project", "Ctrl+N"),
  app("File", "file.open", "Open project", "Ctrl+O"),
  app("File", "file.save", "Save version", "Ctrl+S"),
  app("File", "file.saveas", "Save as", "Ctrl+Shift+S"),
  app("File", "file.import", "Import audio", "Ctrl+I"),
  app("File", "file.export", "Export audio", "Ctrl+Shift+R"),
  app("File", "file.check", "Render and check", "Ctrl+R"),
  app("File", "file.close", "Close project", "Ctrl+W"),
  app("File", "file.exit", "Exit", "Alt+F4"),
  app("Edit", "edit.undo", "Undo", "Ctrl+Z"),
  app("Edit", "edit.redo", "Redo", "Ctrl+Y"),
  app("Edit", "edit.redo2", "Redo, second key", "Ctrl+Shift+Z"),
  app("Edit", "edit.cut", "Cut", "Ctrl+X"),
  app("Edit", "edit.copy", "Copy", "Ctrl+C"),
  app("Edit", "edit.paste", "Paste", "Ctrl+V"),
  app("Edit", "edit.duplicate", "Duplicate", "Ctrl+D"),
  app("Edit", "edit.delete", "Delete", "Del"),
  app("Edit", "edit.split", "Split at playhead", "Ctrl+E"),
  app("Edit", "edit.selectall", "Select all", "Ctrl+A"),
  app("Edit", "edit.deletetime", "Delete time", "Ctrl+Del"),
  app("Edit", "edit.inserttime", "Insert time", "Ctrl+Insert"),
  app("Edit", "edit.settings", "Settings", "Ctrl+,"),
  app("View", "view.browser", "Browser", "Alt+F8"),
  app("View", "view.rack", "Channel rack", "F6"),
  app("View", "view.piano", "Piano roll", "F7"),
  app("View", "view.mixer", "Mixer", "F9"),
  app("View", "view.history", "Undo history", "F8"),
  app("View", "view.zoomin", "Zoom in", "Ctrl+="),
  app("View", "view.zoomout", "Zoom out", "Ctrl+-"),
  app("View", "view.whole", "Whole song", "Ctrl+0"),
  app("View", "view.zoomsel", "Zoom to selection", "Ctrl+Shift+0"),
  app("View", "view.fullscreen", "Full screen", "F11"),
  app("View", "view.menus", "Menus", "F10"),
  app("View", "view.popmixer", "Mixer in its own window", ""),
  app("View", "view.poprack", "Channel rack in its own window", ""),
  app("View", "view.poppiano", "Piano roll in its own window", ""),
  app("View", "view.synths", "Hide or show synth windows", "F12"),
  app("Play", "play.toggle", "Play or stop", "Space"),
  app("Play", "play.start", "Go to start", "Home"),
  app("Play", "play.record", "Record", "R"),
  app("Play", "play.loop", "Loop", "Ctrl+L"),
  app("Play", "play.loopsel", "Loop selection", "Ctrl+Shift+L"),
  app("Play", "play.prev", "Previous section", "Ctrl+Left"),
  app("Play", "play.next", "Next section", "Ctrl+Right"),
  app("Agent", "agent.stop", "Stop turn", "Ctrl+."),
  app("Help", "help.shortcuts", "Keyboard shortcuts", "Ctrl+/"),
  in_("Timeline", "timeline", "timeline.select", "Select tool", "E"),
  in_("Timeline", "timeline", "timeline.draw", "Draw tool", "P"),
  in_("Timeline", "timeline", "timeline.slice", "Slice tool", "C"),
  in_("Timeline", "timeline", "timeline.delete", "Delete tool", "D"),
  in_("Timeline", "timeline", "timeline.mute", "Mute tool", "T"),
  in_("Timeline", "timeline", "timeline.clear", "Clear selection", "Esc"),
  in_("Piano roll", "piano", "piano.draw", "Draw tool", "P"),
  in_("Piano roll", "piano", "piano.select", "Select tool", "E"),
  in_("Piano roll", "piano", "piano.delete", "Delete tool", "D"),
  in_("Piano roll", "piano", "piano.slice", "Slice tool", "C"),
  in_("Piano roll", "piano", "piano.mute", "Mute tool", "T"),
  in_("Piano roll", "piano", "piano.slide", "Slide tool", "S"),
  in_("Piano roll", "piano", "piano.delete2", "Delete notes, second key", "Backspace"),
  in_("Piano roll", "piano", "piano.clear", "Clear selection", "Esc"),
  in_("Piano roll", "piano", "piano.up", "Notes up", "Up"),
  in_("Piano roll", "piano", "piano.down", "Notes down", "Down"),
  in_("Piano roll", "piano", "piano.octaveup", "Notes up an octave", "Shift+Up"),
  in_("Piano roll", "piano", "piano.octavedown", "Notes down an octave", "Shift+Down"),
  in_("Piano roll", "piano", "piano.left", "Notes earlier", "Left"),
  in_("Piano roll", "piano", "piano.right", "Notes later", "Right"),
  in_("Piano roll", "piano", "piano.barleft", "Notes a bar earlier", "Shift+Left"),
  in_("Piano roll", "piano", "piano.barright", "Notes a bar later", "Shift+Right"),
  in_("Piano roll", "piano", "piano.copy", "Copy notes after themselves", "Ctrl+B"),
  in_("Piano roll", "piano", "piano.quantize", "Quantize", "Q"),
  in_("Sound slices", "slices", "slices.delete", "Delete slice", "Backspace"),
  in_("Sample editor", "sample", "sample.close", "Close", "Esc"),
  in_("Sample editor", "sample", "sample.all", "Select all", "Ctrl+Shift+A"),
  in_("Sample editor", "sample", "sample.trim", "Trim", "T"),
  in_("Sample editor", "sample", "sample.silence", "Silence", "S"),
  in_("Sample editor", "sample", "sample.reverse", "Reverse", "Shift+R"),
  in_("Sample editor", "sample", "sample.normalize", "Normalize", "N"),
  in_("Sample editor", "sample", "sample.zoomsel", "Zoom to selection", "Z"),
  in_("Sample editor", "sample", "sample.zoomall", "Zoom out fully", "0"),
  in_("Browser", "browser", "browser.stop", "Stop preview", "Esc"),
  in_("Recording", "recording", "recording.cancel", "Cancel take", "Esc"),
];

export const AREAS: Area[] = ["File", "Edit", "View", "Play", "Agent", "Help", "Timeline", "Piano roll", "Sound slices", "Sample editor", "Browser", "Recording"];

const BY_ID = new Map(COMMANDS.map((c) => [c.id, c]));
export const commandById = (id: string): Command | undefined => BY_ID.get(id);

/** The keys the webview keeps for itself (reload, print, find, back...): an app must not have them. */
export const BROWSER_KEYS = new Set(["F5", "Ctrl+F5", "Ctrl+R", "Ctrl+Shift+R", "Ctrl+P", "Ctrl+F", "Ctrl+G", "Ctrl+Shift+G", "Ctrl+H", "Ctrl+J", "Ctrl+U", "F3", "F7", "Alt+Left", "Alt+Right", "BrowserBack", "BrowserForward", "Ctrl+Shift+Del"]);
/** Keys a text box keeps for itself. */
export const TEXT_KEYS = new Set(["Ctrl+Z", "Ctrl+Y", "Ctrl+Shift+Z", "Ctrl+X", "Ctrl+C", "Ctrl+V", "Ctrl+A", "Ctrl+Left", "Ctrl+Right", "Home", "Space", "Del", "Ctrl+Del", "Ctrl+Insert"]);
/** The keys that are only a modifier: pressed alone they choose nothing. */
const MODIFIERS = new Set(["Control", "Shift", "Alt", "Meta", "AltGraph", "CapsLock", "NumLock", "ScrollLock", "OS", "Dead", "Process", "Unidentified"]);

type KeyEv = { key: string; code: string; ctrlKey: boolean; shiftKey: boolean; altKey: boolean };

/** `Ctrl+Shift+S`-style name of a key press, as the menus show it. Empty for a modifier alone. */
export function comboOf(e: KeyEv): string {
  if (MODIFIERS.has(e.key)) return "";
  const names: Record<string, string> = { ArrowLeft: "Left", ArrowRight: "Right", ArrowUp: "Up", ArrowDown: "Down", " ": "Space", Delete: "Del", Escape: "Esc", "+": "=" };
  let k = names[e.key] ?? (e.key.length === 1 ? e.key.toUpperCase() : e.key);
  if (e.code === "NumpadAdd") k = "=";
  if (e.code === "NumpadSubtract") k = "-";
  if (e.code === "Equal") k = "=";
  if (e.code === "Minus") k = "-";
  if (/^Digit\d$/.test(e.code)) k = e.code.slice(5);
  // Shift counts with Ctrl or Alt, or on a named key; alone it only makes a capital letter
  const shift = e.shiftKey && (e.ctrlKey || e.altKey || k.length > 1);
  return `${e.ctrlKey ? "Ctrl+" : ""}${shift ? "Shift+" : ""}${e.altKey ? "Alt+" : ""}${k}`;
}

const EDITING = new Set(["Space", "Backspace", "Enter", "Tab", "Left", "Right", "Up", "Down", "Home", "End", "PageUp", "PageDown", "Del", "Insert"]);

/** Whether a key press is typing into a text box: a letter, digit or sign, an editing key, or one
 * of the keys a text box keeps for itself. */
export function isTyping(combo: string): boolean {
  if (TEXT_KEYS.has(combo)) return true;
  if (combo.includes("Ctrl+") || combo.includes("Alt+")) return false;
  const key = combo.replace(/^Shift\+/, "");
  return key.length === 1 || EDITING.has(key);
}

/** The element takes typed text. */
export function isTextBox(t: unknown): boolean {
  const e = t as { tagName?: string; type?: string; isContentEditable?: boolean } | null;
  if (!e || !e.tagName) return false;
  if (e.isContentEditable) return true;
  const tag = e.tagName.toLowerCase();
  if (tag === "textarea" || tag === "select") return true;
  if (tag !== "input") return false;
  return !["checkbox", "radio", "button", "submit", "range", "color", "file", "reset", "image"].includes((e.type ?? "text").toLowerCase());
}

/** Why a key can't be a shortcut, or null. */
export function keyProblem(combo: string): string | null {
  if (!combo) return "Press a key with it.";
  if (BROWSER_KEYS.has(combo) && !COMMANDS.some((c) => c.key === combo)) return `${combo} belongs to the window.`;
  if (combo === "Alt") return "Alt opens the menus.";
  return null;
}

const overlaps = (a: Scope, b: Scope) => a === b || a === "app" || b === "app";

export type Rebind = { ok: true; swapped?: Command } | { ok: false; text: string; with?: Command };

/** The commands and the keys the user changed. */
export class Keymap {
  private over: Record<string, string> = {};
  /** Called after every change with the whole set of changed keys. */
  onChange: (changed: Record<string, string>) => void = () => {};

  constructor(changed: Record<string, string> = {}) {
    this.load(changed);
  }

  /** Take the saved keys. Names of commands that no longer exist are dropped. */
  load(changed: Record<string, string> | null | undefined) {
    this.over = {};
    for (const [id, key] of Object.entries(changed ?? {})) {
      if (BY_ID.has(id) && typeof key === "string") this.over[id] = key;
    }
  }

  changed(): Record<string, string> {
    return { ...this.over };
  }

  keyOf(id: string): string {
    return id in this.over ? this.over[id] : BY_ID.get(id)?.key ?? "";
  }

  isChanged(id: string): boolean {
    return id in this.over;
  }

  /** The command whose key is `combo` where `scope` has the keyboard: the panel's own first, then the app's. */
  match(combo: string, scope: Scope | "app"): string | null {
    if (!combo) return null;
    if (scope !== "app") {
      for (const c of COMMANDS) if (c.scope === scope && this.keyOf(c.id) === combo) return c.id;
    }
    for (const c of COMMANDS) if (c.scope === "app" && this.keyOf(c.id) === combo) return c.id;
    return null;
  }

  /** The other command that has `combo` in a place where both would work. */
  clash(id: string, combo: string): Command | null {
    const me = BY_ID.get(id);
    if (!me || !combo) return null;
    for (const c of COMMANDS) {
      if (c.id !== id && overlaps(c.scope, me.scope) && this.keyOf(c.id) === combo) return c;
    }
    return null;
  }

  private store(id: string, combo: string) {
    // a key equal to the command's own is not a change
    if (combo === BY_ID.get(id)!.key) delete this.over[id];
    else this.over[id] = combo;
  }

  /** Give `id` the key `combo`. A key another command has is refused, or with `swap` the two exchange keys. */
  rebind(id: string, combo: string, swap = false): Rebind {
    const me = BY_ID.get(id);
    if (!me) return { ok: false, text: "No such command." };
    const bad = keyProblem(combo);
    if (bad) return { ok: false, text: bad };
    const other = this.clash(id, combo);
    if (!other) {
      this.store(id, combo);
      this.onChange(this.changed());
      return { ok: true };
    }
    if (!swap) return { ok: false, text: `${combo} is ${other.label}.`, with: other };
    const mine = this.keyOf(id);
    // the other command takes this one's key, if that doesn't clash in turn
    this.store(id, combo);
    this.store(other.id, mine);
    const again = mine ? this.clash(other.id, mine) : null;
    if (again) {
      this.store(id, mine);
      this.store(other.id, combo);
      return { ok: false, text: `${mine} is ${again.label}.`, with: again };
    }
    this.onChange(this.changed());
    return { ok: true, swapped: other };
  }

  /** Take the key off a command. */
  clear(id: string) {
    if (!BY_ID.has(id)) return;
    this.store(id, "");
    this.onChange(this.changed());
  }

  /** Put one command back to its own key; refused when another command has taken that key. */
  reset(id: string): Rebind {
    const me = BY_ID.get(id);
    if (!me) return { ok: false, text: "No such command." };
    const other = this.clash(id, me.key);
    if (other) return { ok: false, text: `${me.key} is ${other.label}.`, with: other };
    delete this.over[id];
    this.onChange(this.changed());
    return { ok: true };
  }

  resetAll() {
    this.over = {};
    this.onChange(this.changed());
  }
}

/** Commands that share a key where both would work (none, for the table as shipped). */
export function defaultClashes(): [Command, Command][] {
  const out: [Command, Command][] = [];
  COMMANDS.forEach((a, i) => {
    for (const b of COMMANDS.slice(i + 1)) if (a.key && a.key === b.key && overlaps(a.scope, b.scope)) out.push([a, b]);
  });
  return out;
}
