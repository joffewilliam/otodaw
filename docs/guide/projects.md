# Project, version and library tools

These are tools like `run`, not commands. They do what the File menu, the Versions list, Open backup,
the plugin presets list and the sample folders do. They change things in your turn only, never
while the user records, and the user's playback stays theirs.

| Tool | Use it when |
|---|---|
| `save_as` (`name`, `folder` optional) | You want a copy to try something risky on, or a loose song needs to become a project. It copies the project into the projects folder (or a folder inside it) and opens the copy. The old project stays as it was. A name that exists is refused. |
| `save_file` (`path`, `text`) | You need a text file, such as a new genre file (topic `genres`). It works only inside the projects, song and sample folders, makes missing folders and replaces a file that is there. To change the song, use `run`. |
| `rename_project` (`name`) | The user asks to rename the project. Only a project folder in the projects folder; a loose song needs `save_as` first. A name that exists is refused. |
| `import_audio` (`files`) | The user says audio is in their project folder or a sample folder and it is not in the song yet. It copies the files into the project's `samples` folder and adds each as a sample; place them with `clip`. Other folders are refused: ask the user to add the folder to the sample folders in Settings. |
| `import_midi` (`track`, `path`, `at_bar`) | The user has a MIDI file to use. The track needs an instrument. One note clip from `at_bar` (default 1), one undo step. Same folders as `import_audio`. |
| `rescan_samples` | Files were added to a sample folder and `find` does not see them. It waits for the scan. |
| `plugin_presets` (`track`, `fx` optional) | Before you pick a preset for a plugin: lists its presets and the ones the user starred. `fx` is the effect's place in the chain, or `instrument` (the default). A user's star is a hint of taste. |
| `plugin_favourite` (`track`, `name`, `on`) | The user asks to star or unstar a preset. Don't star on your own. |
| `backups`, `open_backup` (`name`) | The song was damaged or the user wants an earlier copy. `open_backup` first saves the song as it is now as a version, then makes the backup the song, as one undo step. |
| `versions` (`limit`), `restore_version` (`hash`) | The user wants an earlier state back. `restore_version` first saves the song as it is now as a version, so nothing is lost, and is one undo step. Both tools say the version they saved: `restore_version` with that hash goes back. |

Prefer `undo` for your last few steps. Use `restore_version` or `open_backup` when the state you want
is older than the undo steps. A song with no versions (a plain folder) can't be restored; use
`save_as` to make a project.
