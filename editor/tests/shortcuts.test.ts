// The shortcut table: the keys as shipped, changing a key, a key that another command has, putting
// keys back, and the rule that typing in a text box never runs a command. Plain Node, no DOM.
import assert from "node:assert/strict";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { COMMANDS, Keymap, comboOf, commandById, defaultClashes, isTextBox, isTyping, keyProblem } from "../src/shortcuts_model.ts";

const press = (key: string, o: Partial<{ code: string; ctrlKey: boolean; shiftKey: boolean; altKey: boolean }> = {}) =>
  comboOf({ key, code: o.code ?? "", ctrlKey: !!o.ctrlKey, shiftKey: !!o.shiftKey, altKey: !!o.altKey });

test("every command has a unique name, an area and a label", () => {
  const ids = COMMANDS.map((c) => c.id);
  assert.equal(new Set(ids).size, ids.length);
  for (const c of COMMANDS) {
    assert.ok(/^[a-z0-9._-]+$/.test(c.id), c.id);
    assert.ok(c.label.length > 0 && c.area, c.id);
  }
});

test("the keys as shipped share no key where both would work", () => {
  assert.deepEqual(defaultClashes().map(([a, b]) => `${a.id} ${b.id}`), []);
});

test("key presses are named as the menus show them", () => {
  assert.equal(press("s", { ctrlKey: true }), "Ctrl+S");
  assert.equal(press("S", { ctrlKey: true, shiftKey: true }), "Ctrl+Shift+S");
  assert.equal(press("p"), "P");
  assert.equal(press("P", { shiftKey: true }), "P");
  assert.equal(press("ArrowUp", { shiftKey: true }), "Shift+Up");
  assert.equal(press("Escape"), "Esc");
  assert.equal(press(" "), "Space");
  assert.equal(press("Delete"), "Del");
  assert.equal(press("=", { ctrlKey: true, code: "Equal" }), "Ctrl+=");
  assert.equal(press("0", { ctrlKey: true, shiftKey: true, code: "Digit0" }), "Ctrl+Shift+0");
  assert.equal(press("Shift", { shiftKey: true }), "", "a modifier alone is no key");
  assert.equal(press("Control", { ctrlKey: true }), "");
});

test("a key finds its command: the panel's own first, then the app's", () => {
  const k = new Keymap();
  assert.equal(k.match("Ctrl+S", "app"), "file.save");
  assert.equal(k.match("Ctrl+S", "piano"), "file.save");
  assert.equal(k.match("P", "timeline"), "timeline.draw");
  assert.equal(k.match("P", "piano"), "piano.draw");
  assert.equal(k.match("P", "app"), null, "a panel's key does nothing outside it");
  assert.equal(k.match("Del", "piano"), "edit.delete");
  assert.equal(k.match("Ctrl+A", "piano"), "edit.selectall");
  assert.equal(k.match("Nope", "app"), null);
});

test("rebind: the new key works and the old one is free", () => {
  const k = new Keymap();
  let saved: Record<string, string> | null = null;
  k.onChange = (c) => (saved = c);
  assert.deepEqual(k.rebind("timeline.draw", "B"), { ok: true });
  assert.equal(k.keyOf("timeline.draw"), "B");
  assert.equal(k.match("B", "timeline"), "timeline.draw");
  assert.equal(k.match("P", "timeline"), null);
  assert.deepEqual(saved, { "timeline.draw": "B" });
  assert.ok(k.isChanged("timeline.draw"));
  // the freed key can go to another command in that panel
  assert.deepEqual(k.rebind("timeline.mute", "P"), { ok: true });
  assert.equal(k.match("P", "timeline"), "timeline.mute");
});

test("rebind: the same key in two panels is fine, in one panel it is not", () => {
  const k = new Keymap();
  assert.equal(k.rebind("piano.draw", "Z").ok, true);
  assert.equal(k.rebind("timeline.draw", "Z").ok, true, "another panel");
  const r = k.rebind("piano.select", "Z");
  assert.equal(r.ok, false);
});

test("a key an app command has is refused in every panel", () => {
  const k = new Keymap();
  const r = k.rebind("timeline.draw", "Ctrl+S");
  assert.equal(r.ok, false);
  if (!r.ok) {
    assert.equal(r.with?.id, "file.save");
    assert.equal(r.text, "Ctrl+S is Save version.");
  }
  assert.equal(k.keyOf("timeline.draw"), "P", "refused: nothing changed");
  assert.deepEqual(k.changed(), {});
});

test("conflict: refused, or the two swap keys when asked", () => {
  const k = new Keymap();
  const r = k.rebind("edit.copy", "Ctrl+V");
  assert.equal(r.ok, false);
  assert.equal(k.keyOf("edit.copy"), "Ctrl+C");
  assert.equal(k.keyOf("edit.paste"), "Ctrl+V");
  const s = k.rebind("edit.copy", "Ctrl+V", true);
  assert.equal(s.ok, true);
  assert.equal(k.keyOf("edit.copy"), "Ctrl+V");
  assert.equal(k.keyOf("edit.paste"), "Ctrl+C");
  assert.equal(k.match("Ctrl+V", "app"), "edit.copy");
  assert.equal(k.match("Ctrl+C", "app"), "edit.paste");
});

test("a swap that would clash somewhere else is refused whole", () => {
  const k = new Keymap();
  // piano.draw (P) swapping with the channel rack (F6) would give the rack P, which the timeline has
  const r = k.rebind("piano.draw", "F6", true);
  assert.equal(r.ok, false);
  if (!r.ok) assert.equal(r.with?.id, "timeline.draw");
  assert.deepEqual(k.changed(), {}, "nothing changed");
  assert.equal(k.keyOf("view.rack"), "F6");
  assert.equal(k.keyOf("piano.draw"), "P");
});

test("keys the window keeps, and keys that are only a modifier, can't be used", () => {
  const k = new Keymap();
  assert.equal(k.rebind("timeline.draw", "F5").ok, false);
  assert.equal(k.rebind("timeline.draw", "Ctrl+P").ok, false);
  assert.equal(k.rebind("timeline.draw", "").ok, false);
  assert.equal(keyProblem("Alt"), "Alt opens the menus.");
  // keys the app uses itself stay allowed
  assert.equal(keyProblem("F7"), null);
  assert.equal(keyProblem("Ctrl+R"), null);
});

test("None takes the key off, and a command can have no key", () => {
  const k = new Keymap();
  k.clear("file.new");
  assert.equal(k.keyOf("file.new"), "");
  assert.equal(k.match("Ctrl+N", "app"), null);
  assert.deepEqual(k.changed(), { "file.new": "" });
  // a command that has none by default, such as a window item, can be given one
  assert.equal(commandById("view.popmixer")?.key, "");
  assert.equal(k.rebind("view.popmixer", "Ctrl+N").ok, true);
  assert.equal(k.match("Ctrl+N", "app"), "view.popmixer");
});

test("reset puts one key back; reset all puts all back", () => {
  const k = new Keymap();
  k.rebind("timeline.draw", "B");
  k.rebind("file.new", "Ctrl+M");
  assert.deepEqual(k.reset("timeline.draw"), { ok: true });
  assert.equal(k.keyOf("timeline.draw"), "P");
  assert.deepEqual(k.changed(), { "file.new": "Ctrl+M" });
  k.resetAll();
  assert.deepEqual(k.changed(), {});
  assert.equal(k.keyOf("file.new"), "Ctrl+N");
});

test("reset is refused while another command has the key", () => {
  const k = new Keymap();
  k.rebind("timeline.draw", "B");
  k.rebind("timeline.mute", "P");
  const r = k.reset("timeline.draw");
  assert.equal(r.ok, false);
  assert.equal(k.keyOf("timeline.draw"), "B");
});

test("a key set back to its own is not kept as a change", () => {
  const k = new Keymap();
  k.rebind("timeline.draw", "B");
  k.rebind("timeline.draw", "P");
  assert.deepEqual(k.changed(), {});
});

test("saved keys load; names that don't exist are dropped", () => {
  const k = new Keymap({ "timeline.draw": "B", "gone.command": "X" });
  assert.equal(k.keyOf("timeline.draw"), "B");
  assert.deepEqual(k.changed(), { "timeline.draw": "B" });
  k.load(null);
  assert.deepEqual(k.changed(), {});
});

test("typing in a text box never runs a command", () => {
  const k = new Keymap();
  const box = { tagName: "INPUT", type: "text" };
  assert.ok(isTextBox(box));
  assert.ok(isTextBox({ tagName: "TEXTAREA" }));
  assert.ok(isTextBox({ tagName: "SELECT" }));
  assert.ok(isTextBox({ tagName: "DIV", isContentEditable: true }));
  assert.ok(!isTextBox({ tagName: "INPUT", type: "checkbox" }));
  assert.ok(!isTextBox({ tagName: "CANVAS" }));
  assert.ok(!isTextBox(null));
  // every key that has a plain letter, digit, space or editing key is typing, however it was bound
  const bound = COMMANDS.map((c) => k.keyOf(c.id)).filter(Boolean);
  for (const key of bound) {
    const plain = !key.includes("Ctrl+") && !key.includes("Alt+") && !/^(F\d+|Esc)$/.test(key);
    if (plain) assert.ok(isTyping(key), `${key} must be typing`);
  }
  for (const key of ["R", "P", "Space", "Home", "Del", "Backspace", "Left", "Shift+Up", "Q", "Ctrl+A", "Ctrl+Z", "Ctrl+V"]) assert.ok(isTyping(key), key);
  // a key with Ctrl or Alt that the box doesn't use, and function keys, still reach the commands
  for (const key of ["Ctrl+S", "Ctrl+N", "Ctrl+Shift+S", "F6", "F9", "Esc", "Alt+F4"]) assert.ok(!isTyping(key), key);
  // a rebound key is typing too
  k.rebind("play.record", "G");
  assert.ok(isTyping(k.keyOf("play.record")));
});

test("no key is written into the page's code outside the table", () => {
  // every key handler asks shortcuts.ts; a comparison with a key name in a handler is a key left behind
  const dir = join(import.meta.dirname, "..", "src");
  const files: string[] = [];
  const walk = (d: string) => {
    for (const n of readdirSync(d)) {
      const p = join(d, n);
      if (statSync(p).isDirectory()) walk(p);
      else if (p.endsWith(".ts")) files.push(p);
    }
  };
  walk(dir);
  const owners = new Set(["shortcuts_model.ts", "shortcuts.ts"]);
  const bad: string[] = [];
  for (const f of files) {
    const name = f.split(/[\\/]/).pop()!;
    if (owners.has(name)) continue;
    readFileSync(f, "utf8").split("\n").forEach((line, i) => {
      // a key comparison of a command key: a letter or a Ctrl combination (Escape, Enter, arrows and Tab of dialogs and lists are not commands)
      if (/\be\.key(?:\.toLowerCase\(\))? === "[a-z.,\/=-]"|\bk === "[a-z]"|combo === "|e\.ctrlKey && (?:e\.key|k) ===/.test(line)) bad.push(`${name}:${i + 1}: ${line.trim()}`);
    });
  }
  assert.deepEqual(bad, []);
});

test("hiding or showing the synth windows is one View command on F12, like the other window keys", () => {
  const c = commandById("view.synths");
  assert.ok(c);
  assert.equal(c.area, "View");
  assert.equal(c.scope, "app");
  assert.equal(c.key, "F12");
  assert.ok(COMMANDS.includes(c), "the Shortcuts page lists it");
  assert.equal(keyProblem("F12"), null, "the window doesn't keep F12");
  const k = new Keymap();
  assert.equal(k.match("F12", "app"), "view.synths");
  for (const scope of ["timeline", "piano", "slices", "browser", "recording", "sample"] as const) assert.equal(k.match("F12", scope), "view.synths", scope);
  assert.equal(k.clash("view.synths", "F12"), null, "no other command has F12");
  assert.ok(!isTyping("F12"), "it works from a text box");
});
