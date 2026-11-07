// Help > Licences: the file it shows and the backend command that reads it, with no page or Tauri
// in them so the tests run in Node. tools/licences.py writes the file (docs/licences.txt); the
// installer bundles it (src-tauri/tauri.installer.conf.json); `licences_text` in
// src-tauri/src/projects.rs reads it from the install folder.

/// Where the file sits under the install folder (and in the repository).
export const LICENCES_FILE = "docs/licences.txt";

/// The backend command that returns the file's text.
export const LICENCES_COMMAND = "licences_text";
