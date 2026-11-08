// The Shortcuts page of the settings window: every command that has a key, by area. Click a key,
// press the new one. The table and its rules are in ../shortcuts_model.ts.
import { keymap, saveKeys, setCapturing } from "../shortcuts";
import { AREAS, COMMANDS, comboOf, type Command } from "../shortcuts_model";
import { errText, esc, type Mounted } from "./ui";

export function mountShortcuts(host: HTMLElement): Mounted {
  let waiting: string | null = null;
  /** A refused key: the command, the key and the one that has it. */
  let refused: { id: string; combo: string; text: string; with?: Command } | null = null;
  let failed = "";

  const row = (c: Command) => {
    const key = keymap.keyOf(c.id);
    const on = waiting === c.id;
    const own = c.key;
    return `<div class="krow" data-id="${c.id}"><span class="kname">${esc(c.label)}</span>`
      + `<button class="kkey${on ? " on" : ""}" data-act="pick">${on ? "Press a key" : key ? esc(key) : "None"}</button>`
      + `<button data-act="none"${key ? "" : " disabled"}>None</button>`
      + `<button data-act="reset"${keymap.isChanged(c.id) ? "" : " disabled"} title="${own ? `Back to ${esc(own)}` : "Back to none"}">Reset</button></div>`
      + (refused?.id === c.id
        ? `<div class="kmsg" data-id="${c.id}">${esc(refused.text)}${refused.with ? ` <button data-act="swap">Swap</button>` : ""} <button data-act="dismiss">Cancel</button></div>`
        : "");
  };

  function draw() {
    const areas = AREAS.map((a) => `<h3>${a}</h3>${COMMANDS.filter((c) => c.area === a).map(row).join("")}`).join("");
    host.innerHTML = `<div class="srow bare"><button data-act="all"${Object.keys(keymap.changed()).length ? "" : " disabled"}>Reset all</button><span class="serr inline">${esc(failed)}</span></div><div class="klist">${areas}</div>`;
  }

  async function save() {
    failed = "";
    try {
      await saveKeys();
    } catch (e) {
      failed = errText(e);
    }
  }

  function stop() {
    waiting = null;
    setCapturing(false);
    window.removeEventListener("keydown", capture, true);
  }

  // while a key is awaited, this takes every key: nothing else answers it
  function capture(e: KeyboardEvent) {
    e.preventDefault();
    e.stopPropagation();
    if (e.repeat) return;
    const combo = comboOf(e);
    if (!combo || !waiting) return; // a modifier alone: wait for the key
    const id = waiting;
    stop();
    const r = keymap.rebind(id, combo);
    refused = r.ok ? null : { id, combo, text: r.text, with: r.with };
    draw();
    if (r.ok) void save().then(draw);
  }

  async function act(id: string, what: string) {
    if (what === "pick") {
      refused = null;
      stop();
      waiting = id;
      setCapturing(true);
      window.addEventListener("keydown", capture, true);
      draw();
      return;
    }
    stop();
    if (what === "none") keymap.clear(id);
    else if (what === "reset") {
      const r = keymap.reset(id);
      refused = r.ok ? null : { id, combo: keymap.keyOf(id), text: r.text };
    } else if (what === "swap" && refused) {
      const r = keymap.rebind(id, refused.combo, true);
      refused = r.ok ? null : { id, combo: refused.combo, text: r.text };
    } else if (what === "dismiss") refused = null;
    draw();
    await save();
    draw();
  }

  host.addEventListener("click", (e) => {
    const b = (e.target as HTMLElement).closest<HTMLButtonElement>("[data-act]");
    if (!b || b.disabled) return;
    if (b.dataset.act === "all") {
      stop();
      refused = null;
      keymap.resetAll();
      draw();
      void save().then(draw);
      return;
    }
    const id = b.closest<HTMLElement>("[data-id]")?.dataset.id;
    if (id) void act(id, b.dataset.act!);
  });
  draw();
  return {
    dispose() {
      stop();
      host.innerHTML = "";
    },
  };
}
