// Help > Check for updates: what the dialog says for each answer, with no page or Tauri in it so
// the tests run in Node (tests/updates.test.ts). The check and the install are in
// src-tauri/src/updates.rs; the address is the `update_url` setting (Settings > General).

/// What `update_check` returns: this app's version, and the newer one (null when none).
export type UpdateCheck = { current: string; version: string | null; notes: string | null };

/// The dialog for a check: its text, and whether it offers Install.
export function updateDialog(r: UpdateCheck): { title: string; text: string; install: boolean } {
  if (r.version) return { title: "Update", text: `Music editor ${r.version} is ready. You have ${r.current}.`, install: true };
  return { title: "Check for updates", text: `Music editor ${r.current} is the newest version.`, install: false };
}

/// The check failed because no address is set: the dialog offers the settings instead.
export const noAddress = (err: string) => /No update address/.test(err);

/// An address the setting takes: https://, or http:// to this PC (a local test server). Empty
/// turns checking off. The same rule as `update_url_ok` in editor/core/src/settings.rs.
export function addressOk(s: string): boolean {
  const t = s.trim();
  if (!t) return true;
  if (/\s/.test(t)) return false;
  if (/^https:\/\/[^/?#@]+([/?#].*)?$/.test(t)) return true;
  const http = /^http:\/\/(127\.0\.0\.1|localhost|\[::1\])(:(\d{1,5}))?([/?#].*)?$/.exec(t);
  return !!http && (http[3] === undefined || Number(http[3]) <= 65535);
}
