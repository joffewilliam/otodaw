// Small helpers the settings and wizard pages share.

export const esc = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

/// What a mounted section gives back.
export type Mounted = { dispose(): void };

export const none: Mounted = { dispose() {} };

/// An error from Rust as a line: Tauri rejects with the string the command returned.
export const errText = (e: unknown) => String(e).replace(/^Error:\s*/, "");

/// Run `fn` and show its error in `out` (an element); the text clears on success.
export async function guarded(out: HTMLElement, fn: () => Promise<unknown>): Promise<boolean> {
  out.textContent = "";
  try {
    await fn();
    return true;
  } catch (e) {
    out.textContent = errText(e);
    return false;
  }
}

/// A list of folders with a remove button on each row and an Add button below.
/// `locked` rows have no button (the standard plugin folders).
export function folderListHtml(id: string, folders: string[], locked: string[] = []): string {
  const rows = [
    ...locked.map((f) => `<div class="frow locked"><span class="p" title="${esc(f)}">${esc(f)}</span></div>`),
    ...folders.map((f) => `<div class="frow"><span class="p" title="${esc(f)}">${esc(f)}</span><button class="rm" data-rm="${esc(f)}" title="Remove">&times;</button></div>`),
  ];
  return `<div class="flist" id="${id}">${rows.join("") || `<div class="frow empty">None</div>`}</div>`;
}
