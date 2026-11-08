// Decisions of the menu bar's keyboard handling with no page in it (so node can test them).
// The menus are in shell.ts (docs/app_shell.md, part 1).

/**
 * A key with Ctrl or Meta held while a menu is open (or lit) is an app shortcut (Ctrl+Z, Ctrl+N):
 * the menu closes and the shortcut runs. The menu keeps only plain keys, Alt and Shift.
 */
export function leavesMenu(e: { key: string; ctrlKey: boolean; metaKey: boolean }): boolean {
  if (e.key === "Control" || e.key === "Meta") return false;
  return e.ctrlKey || e.metaKey;
}

/**
 * Escape in the top drop-down: a menu opened with the mouse closes; one opened with the keyboard
 * (Alt, F10, a mnemonic) goes back to the lit menu bar title.
 */
export function escapeLightsTitle(openedByKeyboard: boolean): boolean {
  return openedByKeyboard;
}
