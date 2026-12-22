# otodaw: app shell

Status: approved 2026-11-06. Built: the panels (part 6); projects on disk, the title bar and
menus, the start screen and the new project dialog (parts 1 to 4, branch `feat/projects-menus`).
Not built yet: the agent setup screen, onboarding and the settings window (parts 5, 7 and 8).

This proposal covers what sits around the editor (`docs/editor.md`): the window and menu bar,
projects on disk, the start screen, new projects, the agent and its chat, movable panels,
onboarding, and the settings window. Part 11 lists where this proposal differs from the approved
spec.

Pages:

- `docs/pages/app_shell/index.html`: the first round of options.
- `docs/pages/app_shell2/index.html`: the new pieces: the name-only dialog, a working layout you
  can drag and resize, the onboarding wizard, and the one open choice.

## Decisions

Your picks and decisions, 2026-11-06:

| Decision | Answer |
|---|---|
| Menu bar | A: menus in one dark title bar. |
| Start screen | A: the recent list. |
| New project | Name only. You tell the agent the genre, mood and sounds in chat (part 4). |
| Agent paths | Both: your own subscription through the agent's CLI, and an API key. The chat is the same for both (part 5). |
| Agent setup screen | A: one list (part 5). |
| How you talk to the agent | A chat thread. No CLI terminal window is shown (part 5). |
| Where the chat goes | The bottom row by default. Every panel can move (part 6). |
| Panels | Drag a panel onto another to swap them, the timeline included. Resize per row or column. The layout is saved per user (part 6). |
| Agent required | Onboarding can't skip the agent step (part 7). |
| Onboarding | A: the wizard, plus a step for Git repository or plain folder (part 7). |
| What a project is on disk | B: a folder per project, one Git repository for the projects folder, set up once (part 2). |
| Chat and the notes column | A: the chat replaces the notes column (part 5). |
| Context in the chat | Select notes, clips, tracks or bars with the select tool and drag them into the chat; the agent gets them as context with your message. Describing in words works too. |

Agents and subscriptions (decided 2026-11-06):

- The app talks to every agent through ACP (Agent Client Protocol): Claude through
  `claude-agent-acp`, Codex through `codex-acp`, and any other ACP agent the user has. One chat
  thread for all of them.
- Claude subscriptions are on. The app runs the user's own unmodified Claude Code, the user signs
  in through Anthropic's own flow, and the app never reads or stores credentials. OpenCode added
  the same on October 30, 2026 and other apps followed. Before launch: accept Anthropic's
  Commercial Terms, ask Anthropic sales in writing about the Agent SDK route, and keep a switch we
  can turn off remotely. Details: `docs/research/agent_subscriptions.md`.
- Sign-in: each agent signs in through its own flow, never through a field in our app. ACP lets an
  agent ask the app to run its login in a terminal (a "terminal" auth method); for Claude that is
  `claude /login`. The onboarding agent step opens that login in a small terminal inside the
  step: the browser opens Anthropic's or OpenAI's sign-in page, and if the page shows a code, the
  user pastes it into that terminal, where the agent's own program reads it. Our code never reads,
  stores or forwards the code or the tokens. Codex can also sign in with a device code
  (`codex login --device-auth`): the app shows the code and link that `codex` prints.

Decided here, for you to check: the details marked **Check** in parts 1, 5 and 7.

## 1. Window and menu bar

The window has no standard Windows title bar. The app draws one dark row with the app icon, the
menus, the project name in the middle, and the minimize, maximize and close buttons. Bitwig, Reaper
and VS Code do the same.

- In Tauri 2 this is `decorations: false` plus a drag region. Windows 11 shows its snap layouts
  when you hover the maximize button only if the app handles that itself.
  `tauri-plugin-decorum` (MIT) does it, but it isn't used: it brings the window to the front.
  Built: hovering the maximize button for 600 ms sends Win+Z (`snap_layouts` in
  `editor/src-tauri/src/projects.rs`), only while our window is in the front. Double-click on the
  title bar maximizes; drag moves the window.
- Alt opens the menus from the keyboard (Alt+F for **File**), as in any Windows app. Tapping Alt
  or F10 opens **File**; the arrow keys, Enter, Esc and each item's underlined letter work in an
  open menu.
- Every item's shortcut works with the menus closed. In text fields, the text keys (Ctrl+Z, Ctrl+C,
  Ctrl+A and so on) stay with the field. Browser keys (F5, Ctrl+R reload, Ctrl+P, Ctrl+F,
  Alt+Left) and the browser's right-click menu are blocked, except the menu in text fields.
- Items for later build steps show greyed out: **Disconnect** in **Agent**. **Demo song** in
  **Help** is greyed out while the app ships no demo song (part 9).
- Code: `editor/src/shell.ts` (title bar, menus, shortcuts, start screen, dialogs) and
  `editor/src/shell.css`.

### What Save means

Every change already saves. Each command, yours or the agent's, writes the song file through the
command layer and keeps an undo step (`docs/editor.md`, part 1). Nothing is ever unsaved, so the
title bar has no unsaved marker.

**Save version** (Ctrl+S) makes a version now: a Git commit of the song's files with the message
`Saved`. If nothing changed since the last version, it says `No changes since the last version`.
Versions also happen on their own (part 7 of the spec):

| When | Message |
|---|---|
| The agent ends a turn with `done "<summary>"` | The summary |
| You pick a sound option | `Picked option 2 "Rolling" for bass`, or `Picked none of the options for bass` |
| The idle time in `[versions]` passes (default 2 minutes) with no commands, and something changed | `Saved automatically` |

- The `done` and pick versions go through the same built-in Git library as **Save version**, so
  they need no Git installed and run no hooks.
- The idle timer looks at the song, notes and options files and `commands.log` once a second.
  Every command writes `commands.log`, so any command, yours or the agent's, starts the idle time
  again. A project just opened counts as changed, so edits left from a run that closed before its
  idle version get one. If nothing changed since the last version, no version is made.
- The idle timer skips while **Save version**, **Save as**, **Rename** or a restore runs. It reads
  the idle minutes again every 30 seconds, so a change in the settings window applies.

In a plain folder (part 2) there are no versions: **Save version**, **Versions...** and the top
bar's **Versions** button don't show, and the idle timer makes nothing. Undo still works.

### Backups

Every **Save version** and every automatic idle version also copies the song file to a `backups`
folder beside the song, as `<song>_YYYY-MM-DD_HH-MM-SS.toml` (a `_2` follows when two copies fall in
the same second). It keeps the newest `[versions] backups` copies (default 10, 0 to 200; 0 turns
backups off) and removes the older ones. It works in a plain folder too, where the idle timer makes
no versions but still makes backups. A copy identical to the newest one is not made.

- A backup that fails (folder not writable, a file in the way) never stops the save. The error shows
  in the status line (`Backup: can't make ...`).
- **File > Open backup...** lists the copies. **Open** replaces the song with the copy as one change
  (one Undo brings the song back) and backs the song up first, so opening a backup loses nothing.
- Code: `editor/core/src/backups.rs` (copy, prune, list, open), `editor/src-tauri/src/backups.rs`
  (`backups_list`, `backups_open`), `editor/src/backups/dialog.ts`.

### Templates

A template is a song kept as a starting point: `<name>.template.toml` in the `templates` folder
beside `settings.toml`. **File > Save as template...** makes one from the open song. The **New
project** dialog has a **Template** list (it shows when there are templates); **Empty** is the
blank song. The new project keeps its own name. Factory templates ship in `tools\music	emplates`
and use the built-in instruments only: **Empty beat** (a drum track and an empty pattern),
**Four-track band** (drums, bass, keys, lead) and **Chords and bass** (a four-bar chord progression
and a bass line). A template of yours with a factory name replaces it.

### After a crash

A command is on disk when it finishes. The song file, each undo step, the notes and options files,
plugin state files, chat threads, settings, the recent list and the panel layout are written whole:
the bytes go to a temp file beside the target, are flushed to the disk, and then replace the target
by a rename (`editor/model/src/durable.rs`). A forced kill or a power cut leaves the old file or
the new one, never a part of one. A temp file a kill leaves behind is overwritten by the next
write, and the undo list skips it.

- A command killed before its write leaves the song as it was; killed after its write, the change
  stays. A song lock left by a killed process is taken over at once (its process is gone), or after
  2 seconds when the kill came between making the lock and filling it.
- While the app runs it keeps `%APPDATA%\music-editor\running\<process id>.toml` with the open
  song. A clean exit removes it. At the next start, a file whose process is gone means that run
  didn't exit: the start screen shows **otodaw didn't close properly** with
  **Reopen riddim_01**, once. Another open window of the app doesn't count. Code:
  `editor/src-tauri/src/recovery.rs`, `offerRecovery` in `editor/src/shell.ts`.
- Kept, because it's on disk already: every finished edit, undo and redo, versions, notes, sound
  options, chat threads up to their last saved message, settings, recent projects and the panel
  layout (saved on each change).
- Lost: the playhead, zoom, scroll and selection; text typed in the chat box and not sent; an agent
  reply still arriving (the thread keeps what was saved); a render, export or **Render and check**
  that was running (start it again); a recording that was running (its take isn't added to the
  song, and the part-written WAV in the project's `samples` folder has no valid length).
- Test: `editor/model/tests/crash_kill.rs` runs the real `daw-rs` 200 times on one project song
  and kills most runs at a random moment. After each, the song must read, hold every command that
  finished, and every undo step must read. `CRASH_SEED=<n>` repeats a run.

### Versions

**Versions...** in **File** and the **Versions** button in the top bar open the same dialog.

- The left side lists the song's versions, newest first: the time (`Today 14:02`,
  `Yesterday 09:15`, or `5 Nov 2026 18:40`) and the message. A version is any commit that changed
  the song, notes or options file. The list shows the newest 500.
- The newest version is picked when the dialog opens. Click a version, or use the Up and Down keys,
  to pick another.
- The right side shows what the picked version changed against the version before it: the
  message, the time and who made it, then the song's changes in the words of the **Changes** panel
  (`track kick: vol -3 -> -6`). A change to only the notes or options file says
  `The notes changed.` or `The sound options changed.` This is a summary of changed parts, not a
  side-by-side view of the file.
- While the dialog is open, the list reads again every 5 seconds and after each idle version, so
  the agent's versions show up. The picked version stays picked.
- **Restore** (or Enter) makes the picked version the song:
  1. The song as it is now becomes a version first: `Saved before restoring the version from
     5 Nov 2026, 18:40`. So edits not in any version yet are never lost. If nothing changed since
     the last version, this step makes nothing.
  2. The picked version's song file goes into the open song through the song session, as one
     change by `user`. **Undo** (Ctrl+Z) takes it back and **Redo** brings it again. The
     `commands.log` row reads `restore version 1a2b3c4`, and the **Changes** panel and the agent's
     `changes` show what it changed. The player hears the change, as with any edit. The window
     doesn't reload.
  3. The restored song becomes a version: `Restored the version from 5 Nov 2026, 18:40`.
- Restore changes only the song file. The notes and options files stay as they are now; the
  version made in step 1 holds them.
- The status line then says `Restored the version from Today 14:02`. Restoring the version the
  song already is says `The song already is that version` and makes no version.
- Restore waits for the window's own song changes, as **Save version** does. An agent batch
  running at the time goes on: the restore runs between two of its lines.
- Versions are commits in the repository, so the list is the same after the app restarts.
- Clicking a version to hear it (the spec, part 7) isn't built yet.
- Code: `editor/core/src/versions.rs` (list, changes, restore, the idle timer, the `done` and pick
  commits), `editor/src-tauri/src/versions.rs` (the `versions_list`, `versions_changes` and
  `versions_restore` commands and the idle thread), `editor/src/versions/` (the dialog), and
  `Session::replace_text` in `editor/model/src/commands/mod.rs`. Tests:
  `editor/core/src/versions/tests.rs` and `editor/tests/versions.test.ts`.

### File

| Item | Shortcut | Does |
|---|---|---|
| **New project** | Ctrl+N | Opens the new project dialog (part 4). |
| **Open project...** | Ctrl+O | A Windows file picker for song files (`*.song.toml`). Dropping a project folder or song file on the window also opens it. |
| **Open recent** | | The last 10 projects. **Clear list** at the bottom. |
| **Save version** | Ctrl+S | Makes a version now. |
| **Save as...** | Ctrl+Shift+S | Copies the project to a new folder and name, then opens the copy. Rendered audio isn't copied. The copy's first version is `Copied from riddim_01`. This is also how you duplicate a project, and how a flat song file becomes a project folder. The name starts as `riddim_01_copy` and the folder as the project's parent folder. |
| **Rename...** | | Renames the project folder and its song, notes and options files. Waits for the song lock, so no command runs during the rename. The version is `Renamed from riddim_01`. Only for project folders: greyed out for a flat song file. Save version, Save as and Rename run after any BPM or key change asked for before them; Rename says `Wait for Render and check to finish.` while one runs. |
| **Show in Explorer** | | Opens the project folder. |
| **Import audio...** | Ctrl+I | Copies audio files into the project's `samples` folder and adds each as a song sample (`sample <name> samples/<file>`), so the song still plays if the original file moves. A name that's taken gets `_2`. Dropping only audio files on the window does the same. Only for project folders. |
| **Export audio...** | Ctrl+Shift+R | Opens the export dialog ([Export audio](#export-audio)). Writes to the project's `renders\export` folder unless you pick another. |
| **Render and check** | Ctrl+R | The **Render** button in the top bar: `render all` and `measure all`. The status line shows `Checked. Problems: ...` from the measure. |
| **Save as template...** | | Asks for a name and saves the song as a template: no audio is rendered, frozen tracks are thawed, and samples that are audio files of the project are left out with the clips that play them. See [Templates](#templates). |
| **Project settings...** | | Name, BPM, key and length. A new name renames the project. |
| **Versions...** | | The **Versions** dialog, also the **Versions** button in the top bar. Lists the song's versions, shows what each one changed, and restores one. |
| **Open backup...** | | Lists the song's backups, newest first, with the time and size. **Open** loads one into the song as one change you can undo; the song as it was is backed up first. See [Backups](#backups). |
| **Close project** | Ctrl+W | Goes back to the start screen. |
| **Exit** | Alt+F4 | Closes the app. |

### Export audio

**File > Export audio...** (Ctrl+Shift+R) opens a small dialog. It has four fields and no helper
text: **Format**, the options of the format, **Range**, **Stems** and **Folder**, then **Cancel** and **Export**.

| Field | Choices |
|---|---|
| **Format** | WAV 16-bit, WAV 24-bit (the default), WAV 32-bit float, MP3, FLAC 24-bit, Ogg Vorbis, MIDI file. The stems use the same format. **MIDI file** writes `<song>.mid` (the note clips and patterns, as `export midi`) for the range and has no Stems row. |
| **Sample rate** | 44.1, 48 (the default), 88.2 or 96 kHz; not for a MIDI file. An MP3 offers 44.1 and 48 kHz only. The renderer works at 48 kHz, so any other rate is the final mix (and each stem) resampled with the project's high-quality offline converter (`resample_hq`: Kaiser-windowed polyphase in f64, flat to 20 kHz, 120 dB down from the lower Nyquist); the length in seconds and the tempo stay the same. A choice an MP3 can't hold shows as 48 kHz. |
| **Dither** | WAV 16-bit only: TPDF (the default) or Off. Triangular noise of one bit either way is added after any resampling and just before the round to 16 bits. The mix and each stem get their own noise, set by the file's name, so the same export gives the same files again. Off rounds each sample to the nearest step. 24-bit, float, FLAC, MP3 and Ogg have no dither. |
| **Bit rate** | MP3 only: 128, 192, 256 or 320 kbps (the default), constant bit rate. |
| **Range** | Whole song; **Loop**, only while part of the song loops (the bars the loop touches); then one entry per section. |
| **Stems** | None; **Per output** (each track in no group, each group and each return); **Per track** (every track, group and return). Stems are the post-fader signal before the master, as `render ... stems`. |
| **Folder** | The project's `renders\export` folder, or a flat song file's reports folder. **Change** opens a folder picker. The folder is made if it isn't there. |

Your choices for format, options, range and stems stay for the next time you open the dialog while the app
runs. The folder starts at the default each time.

- **Files.** The mix is `<song>.wav` (or `.mp3`) for the whole song, `<song>_<section>` when the
  bars are exactly a section, and `<song>_bars_<a>-<b>` for other ranges. Stems go in
  `<name>_stems\<track>.wav`. `<name>_report.txt` has the render figures (before master, master,
  final loudness and true peak) and the `measure` report for the range. A change of rate and an
  MP3 or Ogg encode move the peaks, so the mix's true peak is measured again on the file (the
  decoded file for MP3 and Ogg). Over -1 dBTP, the level is lowered to keep it under; an MP3 or
  Ogg is encoded and checked again, up to 6 times. When the rate is not 48 kHz, the format is MP3
  or Ogg, or the level was lowered, the report has a `file:` line with the rate, the file's true
  peak and how far the level was lowered. The final loudness and true peak are the file's. The report also lists each stem's peak. A range that ends at the
  song's last bar includes the 4 s tail, as `render` does. A new export replaces files with the same
  names. A stems folder from an earlier export of ours (only WAV and MP3 files) is replaced whole,
  so stems of tracks the song no longer has don't stay.
- **While it runs.** The dialog shows the stage (`Rendering`, `Checking`, `Writing`) and a bar.
  **Cancel** (or Esc) stops it: nothing stays under a final name, and a file from an earlier export
  is not touched. The files are written into a `.export-<id>` work folder inside the destination
  and moved to their names at the end; the work folder is removed however the export ends.
- **Queue.** The export runs on the song commands' thread (`Sessions::export`), the same queue as
  the window's edits and the agent's batches. It waits for the command running, then reads the song
  as it is, and runs between two lines of an agent's batch. Edits you make wait for it; **Cancel**
  frees the queue. The menus are off while the dialog is open.
- **Errors** show in the dialog, in plain words, and the choices stay: a folder that can't be
  written (`Can't write to ...`), a file that is open in another program (`Can't replace ...`), a
  missing sample or plugin, bars outside the song. If the report can't be made, the audio is
  still written, and the dialog and the report file say so. Notes from plugins (missing, crashed
  or lost blocks) show in the dialog and go at the end of the report file. A stem that clips in a
  16-bit or 24-bit WAV or a FLAC (stems are taken before the master, so a loud track can go over
  full scale) gets `Stem "<name>" clips by <n> dB.` in the report, and the dialog shows it too.
- **Done** shows how many files were written and how many problems the report lists, with **Show
  folder** and **Close**.
- Code: `editor/src/export/` (`model.ts` the choices and text, `controller.ts` the behaviour,
  `dialog.ts` the page), `editor/src-tauri/src/export.rs` (`export_audio`, `export_progress`,
  `export_cancel`, `export_folder`, `export_show`), `editor/core/src/export.rs` and
  `session.rs` (the queue), `editor/songrender/src/seam/export.rs` (the export itself, through
  `Renderer::export`, `docs/songrender.md`). Tests: `editor/songrender/tests/export.rs` (formats,
  headers, ranges, stems against a direct render, cancel, unwritable folder),
  `editor/core/src/session/export_tests.rs` (the queue), `editor/tests/export.test.ts` (the dialog).

### Edit

| Item | Shortcut |
|---|---|
| **Undo**, **Redo** | Ctrl+Z, Ctrl+Y (Ctrl+Shift+Z also redoes) |
| **Cut**, **Copy**, **Paste** | Ctrl+X, Ctrl+C, Ctrl+V |
| **Duplicate** | Ctrl+D |
| **Delete** | Del |
| **Split at playhead** | Ctrl+E |
| **Select all** | Ctrl+A |
| **Settings...** | Ctrl+, |

Cut, Copy, Paste, Duplicate, Delete, Split at playhead and Select all work on the playlist's
clips (`docs/editor.md`, "Playlist"). They are greyed out while they have nothing to do: no clip
is selected, nothing was copied, or no selected clip plays across the playhead. Each is one Undo
step and saves to the song file. Their shortcuts belong to the playlist unless your last click was
in another panel (the channel rack, mixer or piano roll); the menu items always work. In a text
field, Ctrl+X, C, V, A and Del stay with the field. The clipboard lives in the app and is empty
again at the next start.

### View

| Item | Shortcut |
|---|---|
| **Browser**, **Channel rack**, **Piano roll**, **Mixer**, **Changes**, **Chat**, **Sound options** | Alt+F8, F6, F7, F9, none, none, none. Each shows or hides its panel, with a check mark while it shows (part 6). |
| **Reset layout** | Puts every panel back where it starts (part 6) |
| **Zoom in**, **Zoom out** | Ctrl+=, Ctrl+- |
| **Whole song** | Ctrl+0. Fits the whole song in the timeline. |
| **Follow playhead** | On or off |
| **Full screen** | F11 |

### Play

| Item | Shortcut |
|---|---|
| **Play or stop** | Space |
| **Go to start** | Home |
| **Loop** | Ctrl+L |
| **Loop selection** | Ctrl+Shift+L. Loops the bars of the selected playlist clips: from the bar the first one starts in through the bar the last one ends in, inside the song. Greyed out with no clip selected. |
| **Previous section**, **Next section** | Ctrl+Left, Ctrl+Right |

The player always loops. **Loop** switches between the whole song and the last part loop (the
section under the playhead, or 4 bars from it when the song has no sections).

### Agent

| Item | Shortcut | Does |
|---|---|---|
| The agent's name and state | | For example `Claude: waiting`. Not clickable. |
| **New chat** | | Starts a new thread. The old one stays in the project. **Check**: added so a long session can start fresh. |
| **Stop turn** | Ctrl+. | Stops the agent's turn. Works for both paths. |
| **Connect agent...** | | Opens **Settings > Agent**. |
| **Disconnect** | | Stops the agent. |

### Help

**Demo song**, **Keyboard shortcuts** (Ctrl+/), **Agent command guide** (`docs/guide/index.md`),
**Open log folder**, **Check for updates**, **Licences**, and **About**. **Licences** lists every
third-party licence; GPL and LGPL parts need it before sale.

**Keyboard shortcuts** shows a dialog with every shortcut from the menus. **About** shows the app
name and version. **Open log folder** opens the open song's log folder, or the settings folder
with no song open.

## 2. What a project is on disk

A project is one folder in the projects folder. The default projects folder is
`Documents\Music editor`; the folder keeps this name. You pick in onboarding
(part 7) whether the projects folder is one Git repository or a plain folder. You set it up once.

```
Documents\Music editor\
  .git\                       versions of every song (Git repository only)
  .gitignore                  renders, .history, chats, logs and lock files in every project
  riddim_01\
    riddim_01.song.toml
    riddim_01.notes.toml      only if the notes column stays (part 5)
    riddim_01.options.toml
    samples\                  audio files you imported (copied in)
    renders\                  exports, stems, measure reports
    .history\                 undo steps, gzip-packed (see "Working files")
    chats\                    chat threads (part 5)
    commands.log
    changes.jsonl
  lofi_rain\
    ...
```

- The file names are the spec's names (part 1). Only the folders around them change.
- A project is a folder `x` that holds `x.song.toml`. Any other song file is a flat song, as in
  `tools/music/songs`, and opens as before: undo steps in `.history\<song>\` beside it, logs and
  renders in `<reports>\<song>\` from the settings. The paths live in
  `editor/core/src/project.rs` (`Layout`) and `tools/music/daw/layout.py`, which agree.
- The `projects` setting holds the projects folder (default `Documents\Music editor`). The
  `song_folders` and `reports` settings stay for flat songs.
- The app's Git commits are made with `git2` and don't run Git hooks. The first version of a
  project in the projects folder's own repository also commits the `.gitignore`. In any other
  repository the app leaves `.gitignore` alone.
- Imported samples aren't in the versions, only the song, notes and options files.
- If the projects folder is already inside a Git repository, the app uses that repository.
- A project opened from somewhere else uses the repository it's inside. If it isn't inside one, it
  has no versions.
- Each commit still holds only one song's files, as the spec asks (part 7). The app stages only
  that project's song, notes and options files.
- Moving a project folder out of the projects folder leaves its history behind. **Save as...** to
  another place starts the copy with no history.
- The player's output files (about 520 MB for `riddim_01`) are a cache that can be rebuilt. They go
  in `%LOCALAPPDATA%\music-editor\cache\<project>-<8 hex digits>`, not in the project. So a project
  folder stays small enough to copy, mail or back up. The digits are a hash of the project folder's
  path, so two projects of the same name in different folders, and the cache's own `peaks` folder,
  never share a folder. A moved project builds its cache again; **Rename** moves it. The app keeps
  the cache folder under a size limit (see "Working files").
- **Save as...** starts the copy with an empty cache folder.
- Library samples stay where they are, by library id, as today. Only imported files are copied in.
  The command layer resolves `samples\...` paths against the project folder.
- Windows links a file type to an app by its last extension only. `riddim_01.song.toml` ends in
  `.toml`, so the app can't own double-click without claiming every `.toml` file. Open from the app,
  the recent list, or by dropping the file on the window.

### Git for buyers

- Buyers mostly don't have Git. The app commits with a built-in Git library: `git2` (the crate is
  MIT or Apache 2.0; libgit2 is GPL 2 with a linking exception, which allows a closed app).
  `gix` (gitoxide, MIT or Apache 2.0) was the other choice; `git2` won because it can build a commit
  that holds only the listed files.
- Pushing needs a remote and a sign-in. With GitHub connected (part 7), the app pushes after each
  version. Otherwise versions stay on this PC.
- **Check**: the built-in library can also make the repository itself, with nothing installed. The
  onboarding step follows your flow (part 7): set up by the app when GitHub is connected, or by the
  agent or a copied command when it isn't. If you'd rather the app always make it, that branch
  becomes one click.

### Working files

A song leaves two kinds of working files. The app keeps both small without asking.

**The cache folder.** `%LOCALAPPDATA%\music-editor\cache` holds one folder per project with the
last render the checks read (`measured`) and the last key check. All of it can be made again from
the song. Code: `editor/model/src/song_cache.rs`, `editor/core/src/storage.rs`.

- A render with stems replaces the one before it, so a folder holds one render.
- A render made for the checks keeps the mix and one small file of figures in place of the stem
  WAV files (`docs/songrender.md`, "Files a render leaves").
- Each folder has a `song.toml` that names its song file and when it was last used. A render and
  opening the project write it.
- 20 seconds after the app starts, on a thread of its own, it removes:
  1. Every folder whose song file is gone (the project was deleted or moved in Explorer). A song
     on a drive that is not connected does not count as gone.
  2. Every song folder with no `song.toml` that nothing changed for 30 days. Folders that older
     versions of the app made have no `song.toml` until their project is opened or rendered.
  3. The least recently used folders, until all song folders together are under
     `[storage] cache_gb` (default 5; 0 means no limit).
- It never removes the folder of a song that is open in a running editor
  (`%APPDATA%\music-editor\running\<pid>.toml`) or that a render is writing into, and it never
  touches `peaks`, `plugin-params`, `dictation` or any folder that is not a song's.
- **Rename** moves the folder and rewrites its `song.toml`.
- The app has no command that deletes a project. A project deleted in Explorer loses its cache
  folder at the next start.

**Undo history on disk.** `.history` holds one file per undo step: the whole song text as it was
before the change. Code: `editor/model/src/commands/steps.rs`.

- A step is a gzip file, `000123.toml.gz` (`000123.none` when there was no song file). It is
  written to `000123.toml.gz.tmp` and renamed, so a write that is cut off loses that one step and
  no other step.
- Steps that older versions wrote as plain `000123.toml` read as before. The app packs them when
  the project opens, 40 at a time under the song lock, on a thread of its own. A history of 482
  steps went from 42.6 MB to 2.7 MB.
- While a project is open it keeps up to 500 steps, as before.
- When a project closes, and when it opens, the app keeps the newest `[storage] undo_steps` steps
  (default 200, 1 to 500) and removes the older ones with their names. The 200 steps then took
  0.8 MB.
- What you lose: after a project was closed, you can undo at most `undo_steps` changes, not 500.
  Undo, redo, the step names and going to a step work the same for the steps that are kept.
  Versions and backups are not part of the undo history and are not trimmed.

Both limits are in `settings.toml` only; the settings window does not show them:

```toml
[storage]
cache_gb = 5       # most the songs' cache folders take together, in GB; 0: no limit
undo_steps = 200   # undo steps a project keeps when it closes, 1 to 500
```

## 3. Start screen

With no project open, the app shows the start screen:

- Left column: **New project**, **Open**, **Demo song**. At the bottom, the connected agent and
  **Change**.
- Right: **Recent**, a list of projects with name, a strip of the song's sections, BPM, key, when it
  changed, and folder. A search box filters the list. Click a row to open it.
- The section strip comes from the song file's `sections`, so the start screen reads nothing but
  song files.
- Built: the list shows the recent projects first, then the other projects in the projects folder,
  newest change first. A recent project whose song file is gone isn't shown. **Demo song** opens a copy of the
  bundled demo in the projects folder (part 9); it shows greyed out while the app ships none.
- **Check**: the app opens on the start screen every time. It doesn't reopen the last project;
  **Open recent** or the list's first row does that in one click.

## 4. New project and the empty project

**New project** opens a small dialog with one field, **Name** (`untitled_1`), and **Cancel** and
**Create**. The name becomes the folder and file names. The folder is the projects folder from
settings.

**Create** makes the folder and an empty song through the command layer, and opens it. In a Git
repository, it commits the empty song as the first version.

You tell the agent what song you want in the chat: genre, mood, and the sounds to use ("dubstep,
heavy grunge, I have these screams I want in the drop"). Choosing those is the agent's job.

BPM and key sit in the top bar. Both start empty. You can set them by hand; the agent reads them and
works to them. If you leave them empty, the agent sets them (`song bpm=`, `song key=`).

The empty project is the normal editor with nothing in it:

- The ruler shows 64 bars. No section bars, no tracks.
- **Piano roll**, **Changes** and **Sound options** are empty panels with their titles. The
  **Sound options** panel lists the agent's offers once there are any (`docs/editor.md`, part 6).
- The chat box has the focus.

Built:

- The name must be a plain file name; a taken name says `untitled_1 already exists.` The default
  is the first free `untitled_N`.
- **Create** runs `new bars=64` with no key, BPM or genre, as `user`.
- The BPM field and the key list in the top bar run `song bpm=` and `song key=` as `user`. An
  empty field clears the value; a song with clips keeps its BPM.
- The player plays an empty song at 120 BPM until a BPM is set.

## 5. Agent

### Paths

Both paths stay. The chat thread is the same for both.

| | Your subscription | API key |
|---|---|---|
| Agents | Codex (ChatGPT plan) and Claude (Claude plan), through their own CLIs | Codex and Claude with an OpenAI or Anthropic key. OpenRouter, and local models through Ollama or LM Studio, run by the app |
| You install | The CLI, and sign in once with the vendor's own login | Nothing. For local models: Ollama or LM Studio and a model |
| Who pays for tokens | You, through your plan | You, per token, on your own account. Local models cost nothing |

We pay for no tokens on either path.

How the app runs each agent, how it signs in, and the terms of each vendor: see
`docs/research/agent_subscriptions.md`. In short: the app starts the agent's own CLI as a hidden
process, reads its events, and draws them as a chat. It gives the agent the editor's tools through
the MCP server (`docs/editor.md`, part 8) for each session. It never sees your login.

- **Codex** and **Claude** come first, each with subscription or API key. Gemini CLI is out: it
  stopped serving consumer plans on June 18, 2026.
- **Names**: the app calls the agents "Claude" and "Codex" in plain text, as the research note says.
- **Claude with a subscription** is an open business decision (see Decisions). Claude shows in the
  list either way.

### Chat

The chat panel is a thread with the agent. Its title is the agent's name.

- You write and press Enter. The agent answers in the thread, and ends each turn with a short list
  of what it did.
- Each tool call shows as one short grey line. A call to the editor's `run` tool shows as
  `14 commands`; the commands themselves are in **Changes**. Lines don't link to **Changes** yet.
  A call that failed stays grey when the agent got past it: a later call in the same turn finished.
  A failed call the turn ended on turns red and shows under its line the command that failed and
  its error, for example `mix drums pan=-10` and `pan: -10 is outside -1 .. 1`; a failed call with
  no failed command shows the first line of its message.
- While the agent works, the top bar shows `Claude: working` and **Stop** stops the turn.
- A message sent during a turn reaches the agent at its next batch, as notes do in the spec. A
  message the agent hasn't read when the turn ends is sent as the next turn.
- After **Stop**, messages the agent hasn't read go back in the chat box instead, a blank line
  apart and before anything already typed there. They leave the thread, and nothing is sent.
- The agent's questions and approval requests show in the thread with their buttons.
- Limit and account errors show in the vendor's own words.
- **New chat** starts a new thread. A small menu in the chat header picks Claude or Codex; changing
  it starts a new thread.
- Threads are saved per project in `<project>\chats\<thread>.json` (git-ignored), so they move
  with the project. A flat song's threads go in `%APPDATA%\music-editor\chats\<song>\`. Opening a
  song shows its latest thread and continues the agent's session when the agent can load it.

### How the chat is built

The app speaks ACP (Agent Client Protocol) to an adapter for each agent, through the official
`agent-client-protocol` Rust crate. The adapter runs the user's own CLI.

| | Claude | Codex |
|---|---|---|
| Adapter | `@agentclientprotocol/claude-agent-acp` | `@agentclientprotocol/codex-acp` |
| CLI it runs | The user's `claude`, through `CLAUDE_CODE_EXECUTABLE` | The user's `codex`, through `CODEX_PATH` |
| Sign-in | The adapter's terminal method (`claude auth login --claudeai`) in the in-app terminal | `codex login` in the in-app terminal |
| Signed-in check | `claude auth status` | `codex login status` |
| Editor tools | Passed as an HTTP MCP server in each session, with its tools allowed | Passed as an HTTP MCP server in each session; Codex's default approval mode runs them without asking; 300 s per call |
| Permission mode | `default`, set after each new or loaded session | Codex's own setting |

- **Finding an adapter**: the app looks, in order, at `MUSIC_EDITOR_CLAUDE_ACP` or
  `MUSIC_EDITOR_CODEX_ACP`, then at `<tools>\agents\claude` or `<tools>\agents\codex`
  (`node_modules\<package>\dist\index.js`, run by Node.js), then at `claude-agent-acp` or
  `codex-acp` on `PATH`. `<tools>` is the tools folder in settings.
- **Installing an adapter**: `npm install --ignore-scripts --omit=optional <package>` into that
  folder. `--omit=optional` skips the CLI copies the packages bundle, so the adapter always runs
  the user's own CLI. The adapters need Node.js 22 or later. Step 6 puts this behind **Install** and
  **Update**.
- **Missing pieces** show one line: `Claude is not installed.`, `Node.js is not installed.` or
  `The Claude adapter is not installed.`
- **Processes**: adapters and the sign-in terminal run hidden, each in a Windows job object, so
  closing the app ends them and everything they started.
- **Sign-in**: **Sign in** opens a terminal in the chat panel and runs the agent's own login there.
  The vendor's login opens the browser. The app passes keys between the terminal and the login
  program and nothing else: it never reads, stores or forwards codes or tokens, and never sends
  `auth/login` for terminal methods. When the login program ends, the app checks sign-in again
  and closes the terminal.
- **Sign-out**: **Sign out** in **Settings > Agents** shows when the agent is signed in with a plan.
  It runs the vendor's own command (`claude auth logout`, `codex logout`) and starts the agent
  again, so the chat shows **Sign in**. The sign-in belongs to the vendor's CLI, so this signs the
  CLI out everywhere on the computer.
- **The first prompt** of a thread names the open song and its file. Sessions run in the code folder
  from settings (the music repo).
- **The MCP token**: each session gets its own token in its `mcpServers` entry, sent over the
  adapter's stdin. Adapters get no MCP URL or token in their environment or command line. The
  token is revoked when the session ends (`docs/editor.md` part 8).
- **The change log** shows MCP calls as `Claude` or `Codex`. The server takes the name from the
  session's token, not from anything the agent sends.

### Chat and the notes column (open)

The approved spec has a notes column above Sound options: notes fade when the agent reads them,
with a **History** tab (part 5 of the spec). The chat now does that job.

| | A: chat replaces the notes column | B: keep both |
|---|---|---|
| Where you write | Only the chat | Chat for talk, notes for direction on bars |
| Tie a message to bars | Select bars, tracks or clips; they attach to your next message | Write a note with them selected |
| Bars above the tracks | A message with bars shows over those bars until the agent reads it | As the spec says |
| Right column | Sound options only | Notes on top, Sound options below |

Recommended: A. One place to talk to the agent. Selecting bars still ties a message to them, and
those bars still show above the tracks until the agent reads them. With B you choose between two
boxes every time you write.

Your first-round pick for where you talk (C, chat in the bottom row) showed the notes column kept,
which is B. Pick on the page to settle it.

### Agent setup screen

One list (your pick A), with details on the right. In onboarding and in **Settings > Agent**.

- The list: **Codex** and **Claude** first, then **OpenRouter**, **Ollama** and **LM Studio**.
- Codex and Claude each have **Subscription** and **API key**.
- For a CLI agent, the app checks, in the background when the screen opens and again on
  **Check again**: installed, recent enough, signed in (and which login), and connected to the
  editor. Each failing state shows one short line and one button:

  | State | Line | Button |
  |---|---|---|
  | Not installed | `Claude is not installed.` | **Install** |
  | Too old | `Update Claude.` | **Update** |
  | Not signed in | `Sign in to Claude.` | **Sign in** |
  | Signing in | `Finish signing in in your browser.` | **Cancel** |
  | Crashed | `Claude stopped.` | **Restart** |

- When all checks pass, **Use Claude** connects it. The detail shows each passed check, for example
  `Signed in with your Claude plan`, so you see what is billed.
- API key: the key, the model and a spending limit per day. Keys go in Windows Credential Manager
  (the `keyring` crate), never in `settings.toml`.
- Built (2026-11-08): **Model** for Codex and Claude on both paths, saved as `[agent.<agent>]
  model`; the next chat's session starts on it (ACP `session/set_config_option`). Claude defaults
  to `claude-opus-5-5` and lists Fable 5.2, Sonnet 5.5 and Haiku 5.5; Codex lists **Default** plus the models its
  adapter reported in the last session. **Effort** (2026-11-08) is the adapter's effort option
  (ACP category `thought_level`), saved as `[agent.<agent>] effort`. The picker lists **Default**
  (the adapter's own) plus the levels the last session reported, and does not show when the
  adapter reported none (the levels depend on the model). The next chat's session is put on the
  model first, then on the effort, when the adapter offers that level. **Limit per day** (US dollars, `[agent] daily_limit`, empty
  is no limit) shows on the API key path with `Today: $0.42 of $5.00`. Today's spend is the cost
  the adapter reports (ACP `usage_update`), kept per agent in `spend.json` beside the settings
  file. At the limit the editor's `run` tool refuses new batches, a running batch finishes, the
  turn ends with `Today's limit of $5.00 is reached.` in the chat, and no turn starts until the
  limit is raised or the day changes. Claude's adapter reports cost; Codex's reports tokens only,
  so the limit can't stop Codex yet. Code: `editor/core/src/spend.rs`,
  `editor/core/src/mcp/halt.rs`, `src-tauri/src/acp_chat.rs`, `src/settings/agents.ts`.
- **Can play** and **Can record** (`[agent] play`, default on; `[agent] record`, default off) are
  On/Off lists under the model, the same for every agent. They let the agent start playing and
  recording from its tools, during its turn only, and never over the user's own playback or
  recording (docs/editor.md, Transport and levels). Code: `editor/core/src/mcp/transport.rs`,
  `src/settings/agents.ts`.
- Built-in agent (first slice, 2026-11-08, branch `feat/builtin-agent`): OpenRouter, Ollama and LM Studio follow
  Codex and Claude in the list. OpenRouter has a key (Credential Manager, `music-editor/openrouter`),
  a model box and the limit per day; Ollama and LM Studio pick from their server's `/v1/models`.
  Each shows one check line with one button: `Ollama is not running.` (**Check again**),
  `No models. Pull one in Ollama.` (**Check again**), `Key refused.` (**Remove key**). The model is
  `[agent.<provider>] model`. Code: `editor/core/src/builtin`, `src-tauri/src/acp_chat.rs`,
  `src/settings/agents.ts`.

### Built-in agent (OpenRouter and local models)

- The app runs the agent loop itself through the OpenAI-compatible chat API that OpenRouter,
  Ollama (port 11434) and LM Studio (port 1234) accept.
- The agent gets the same tools as the MCP server. Its system message is the text every agent
  works from (`mcp::tools::instructions`, docs/editor.md): the instructions, what this computer
  has, and the guide's index. Claude and Codex get the same text with the first prompt of a
  session. It reads the topics with the `guide` tool.
- A spending limit per day stops the agent when today's cost reaches it.
- Built (2026-11-08): the loop runs in `editor/core/src/builtin` against `<base>/chat/completions`,
  streamed, with tool calls. The tools are the MCP server's own list and run through the same code
  (`mcp::Direct`), so `commands.log` shows `agent:openrouter`, `agent:ollama` or `agent:lmstudio`.
  A turn stops after 40 tool rounds. **Stop** ends the request, and a running batch stops at its
  next line. OpenRouter is asked for its cost (`usage: {include: true}`), which goes into today's
  spend; local models cost nothing. Errors are one line in the chat.
- Local models are weaker at long tool-using work. The model list marks which models passed a test
  song; that test doesn't exist yet.

## 6. Panels and layout

The timeline is the main area. Around it: the bottom row (piano roll, **Changes**, chat by default)
and the right column (**Sound options**). The chat replaced the notes column (decisions), so the
right column holds one panel.

- **Swap.** Drag a panel by its title onto another panel. They swap places. This works with the
  main area too: drag the chat onto the timeline and the chat becomes the big panel while the
  timeline takes the chat's place. The timeline has no title bar: it moves by the grip in the empty
  corner at its top left, above the track names. A blue frame shows where the panel lands; letting
  go on the panel itself, or outside the panels, does nothing. Sizes stay with the places.
- **Resize.** One divider between the main area and the bottom row sets the row's height. One
  divider between the left side and the right column sets the column's width; the right column runs
  the full height. Inside a row or column, a divider between each pair of panels moves only those
  two. No panel has its own separate edge, so there's no dead space. Dividers are 4 px and turn
  blue under the mouse.
- **Minimum sizes.** Any panel 200 px wide and 110 px tall; the main area 320 px wide and 150 px
  tall. A divider stops at the limit. With three bottom panels, the left side is at least 608 px
  wide. The window's own minimum (900 x 480) leaves room for all of them. A smaller window shows
  panels smaller but keeps the sizes you set for when it grows again.
- **Fit.** The timeline, the chat and its sign-in terminal fit their panel after every resize and
  swap. A timeline that showed the whole song keeps showing it. At 110 px tall the chat has room
  for its box and about one terminal line.
- **Show and hide.** The **View** menu has an item for each panel. A hidden panel's row or column
  gives its room to the others; a row or column with no panels takes no room at all (no divider,
  no empty space). Showing a panel puts it back where it last was, in the same row at the same
  place and share, or in its default slot if it has never been shown (below). Hiding the main
  area's panel is refused: swap another panel into the main area first. Hiding keeps the panel's
  place for later; **Reset layout** shows the default panels again and forgets the places.
- **Saved.** The layout is saved per user in `%APPDATA%\music-editor\layout.toml` (next to
  `settings.toml`) after each swap and each divider drag, and comes back on the next start. A
  file that isn't TOML, has another `version`, places a panel twice or leaves out one of the
  five panels every earlier file held falls back to the default. **View > Reset layout** puts it back and saves.

```toml
version = 1
main = "timeline"
bottom = ["piano", "changes", "chat"]
right = ["browser", "options"]
bottom_widths = [0.26, 0.3, 0.44]   # shares of the row
right_heights = [0.6, 0.4]          # shares of the column
bottom_height = 290.0               # px
right_width = 330.0                 # px

[[hidden]]                          # one per hidden panel: where it goes back to
panel = "mixer"
row = "bottom"
i = 0                               # its place in the row
share = 0.5                         # its share of the row's width
```

The panels are `timeline`, `piano`, `changes`, `chat`, `options`, `mixer`, `rack` and `browser`.
A panel in none of `main`, `bottom` and `right` is hidden. The `[[hidden]]` tables are optional:
a file from before panels could hide still loads at version 1. A panel the file doesn't mention
(`mixer`, `rack`, `browser` in an old file) gets its default: the mixer and the channel rack
hidden, the browser at the top of the right column, taking 60% of its height.

Where a panel goes the first time it shows:

| Panel | Slot |
|---|---|
| Piano roll | Bottom row, first |
| Mixer | Bottom row, first, at half the row; the row grows to 400 px tall if it is smaller |
| Channel rack | Bottom row, first, at 35% of the row; the row grows to 300 px tall if it is smaller |
| Browser | Right column, top |

### Mounting a feature in its panel

A panel's page content comes from the feature that owns it. In `editor/src/layout.ts`:

```ts
mountPanel(id: PanelId, el: HTMLElement)          // puts el in the panel's body
panelShown(id: PanelId): boolean                  // is it on screen now
onPanelShown(id, (on: boolean) => void): () => void  // now, and when it appears or goes; returns "stop"
togglePanel(id: PanelId)                          // what the View item does
```

`mountPanel("rack", el)` once at start-up is enough: the panel may be hidden, `el` stays in the
page and is laid out when the panel shows. A feature that polls the player (the mixer's meters)
starts and stops its polling in `onPanelShown`. The View menu items and their keys are in
`editor/src/shell.ts` (`panelItem`). The mixer is the example: `editor/src/mixer/mixer.ts`.

Code: `editor/src/layout_model.ts` (the layout logic, tested by `npm test` in `editor`),
`editor/src/layout.ts` (the panels on screen, `resetLayout()`), and
`editor/src-tauri/src/layout.rs` (`layout_load`, `layout_save`).

### Browser

Samples, plugins and projects in one panel (roadmap wave 2).

- **Tree.** *Packs* (each pack with its folders, named as on disk), *Samples by type* (All, Loops,
  One-shots, each sample type, the catalogue instruments), *Tags*, *Plugins* (Instruments, Effects,
  from the plugin scanner's cache) and *Projects* (Recent, All). Every count is what its list shows.
- **Search.** The box takes the `find` syntax (`kick key=F bpm=130-150 length<2 loop pack=edmprod`,
  `docs/guide/samples.md`) and plain words, inside the node picked in the tree. A search that can't
  be read shows its error in the footer. For plugins and projects every word must be in the name,
  the maker or the folder. The list shows 1,000 lines at most; the footer says "1,000 of 8,538".
  Unlike the agent's `find`, the panel also lists libraries marked `ai_ok = false`.
- **Preview.** A click plays the sample through the app's sound output at -6 dB
  (`MUSIC_EDITOR_PREVIEW_DB` sets another level, for testing quietly; `MUSIC_EDITOR_MUTE=1` silences
  everything the window plays, song and preview, while the test tap still records it); a click on the
  playing sample, Esc, or starting a drag stops it. Up and Down move through the list and play each
  line. With **Follow song** on, a loop plays at the song's BPM and in the song's key, and a
  one-shot is tuned to the key; the footer says what changed ("140 to 120 BPM, +2 st"). A file
  that needs a stretch or a tune starts from its first 3 s and goes on in the whole file (the
  parts are the same sound, so there is no seam). Decoded and fitted audio is kept (128 MB).
  WAV, MP3, AIFF, FLAC and Ogg play.
- **Drag.** A sample or plugin line is dragged with the pointer (HTML5 drag and drop can't be used:
  the window's file drop handler takes it). The target is the element under the pointer. It gets
  three DOM events (`bubbles`), each with `detail = { payload, x, y }` (client pixels):
  - `browser-dragover`: call `preventDefault()` to accept the drop (the pointer is then blue).
  - `browser-dragleave`: the pointer left, or the drag ended elsewhere.
  - `browser-drop`: released over an accepting target.

  ```ts
  type SamplePayload = {
    type: "sample";
    id: string;            // library id, what `sample <name> <id>` takes
    name: string;
    path: string;          // the sound file
    sampleType: string;    // kick, snare, drum_loop, ...
    kind: "loop" | "one_shot";
    bpm: number | null;
    key: string | null;    // "Bm", "F#m", "C"
    length: number | null; // seconds
  };
  type PluginPayload = {
    type: "plugin";
    id: string;            // the scanner's id
    name: string; vendor: string;
    kind: "instrument" | "effect";
    format: string;        // vst3, clap
  };
  ```

  Targets. Each drop is one `edit` batch, so one Undo step, logged as `user`. The catalogue
  instruments have no sound file and can't be dragged.
  - **Timeline** (`browser/drops.ts`, rules in `drops_model.ts`): a sample goes on the plain track
    under the pointer, at the nearest bar (nearest beat once a beat is 14 px wide). A group, a
    return, the headers and the space past the song take no drop. The lines are `sample <name> <id>`
    (unless the song already has a sample from that id) and `clip <track> <bar[:beat]> <name>
    [loop] beats=<n>`. A loop lasts the whole bars it plays at its own tempo and loops; a one-shot
    lasts the beats it plays; neither runs past the last bar. The timeline gives the hit test as
    `window.timelineSpotAt(clientX, clientY)` (`timelineSpotAt` in `playlist/timeline.ts`, set on
    `window` by `main.ts`). It returns `{ track, row, bar, beat, below, x, y, h }` or `null`
    (`x`, `y` and `h` are the client position and height of the clip's start line, for the marker).
    The start is snapped with the playlist's snap setting, so `beat` can be a fraction. Groups,
    returns, the ruler and the headers give `null`. Under the last track `below` is `true` and `track`
    is empty: the drop then adds a track named after the sample (`track add <name>`) and puts the
    clip on it, in the same batch.
  - **Mixer insert chain** (`.mx-ins` of a strip): a `PluginPayload` with `kind: "effect"` becomes
    `fx <track> add <name> [at=<n>]` at the gap under the pointer (a blue line shows it). The song
    knows built-in effects by name only, so a third-party plugin is refused with the command's own
    message (`unknown effect 'Surge XT Effects'; effects: eq, comp, ...`). An instrument is not
    accepted.
  - **Channel rack** (`rack/rack.ts`): takes a `SamplePayload` anywhere on the panel and calls
    `addRowFromSample(payload)` itself.
- **Where.** The `browser` panel (right column, above Sound options; **View > Browser**, Alt+F8),
  mounted with `mountPanel("browser", ...)`. Hiding the panel stops a sample that is playing.
- **Plugin list.** From the plugin scanner: the standard VST3 and CLAP folders
  (`%CommonProgramFiles%` and `%LOCALAPPDATA%\Programs\Common`), plus the copies inside `tools`
  (`surge-xt/Surge Synth Team`, `sfizz_x/commoncf/VST3`). The `plugin_folders` of the settings file
  are not read yet (the app's settings reader leaves them out). VST2 files are not listed. The
  scan runs again each time the app starts, and reuses the cache for files that did not change
  (`%LOCALAPPDATA%\music-editor\plugin-scan.json`).

Code: `editor/src/browser/model.ts` (the panel's rules, tested by `npm test`), `panel.ts`,
`drops.ts`, `drops_model.ts` (tested), `browser.css`, `index.ts`; `editor/core/src/browser/` (`library.rs` the index and `find`, `tree.rs`,
`preview.rs` decode, fit and the voice; `mod.rs` the search); `editor/src-tauri/src/browser.rs`
(the commands `browser_load`, `browser_search`, `browser_preview`, `browser_stop`,
`browser_preview_state`, `browser_plugins` and the events `browser-preview`, `browser-plugins`).
`find` is checked against `tools/music/daw/library.py` by
`tools/music/daw/parity/browser_find.py` and `editor/core/tests/browser_parity.rs`.

## 7. Onboarding

First launch opens a wizard over the start screen. Each step is also in **Settings**. The wizard
shows once.

1. **Agent.** The setup screen from part 5. No **Skip**. **Next** works once an agent is connected.
   **Check**: the agent step comes first, because the app is agent first and the Projects step can
   use the agent.
2. **Sounds.** Sample folders and plugin folders. Plugin folders start with
   `C:\Program Files\Common Files\VST3`. The scan starts at once, shows its progress, and keeps
   running in the background through the next steps. **Skip**: the library holds only the sounds
   that ship with the app.
3. **Sound device.** The output device and **Test sound**. **Skip**: the Windows default output.
4. **Projects.** The projects folder (**Change**), and two choices: **Git repository** or
   **Plain folder, no version control**.
   - Git, and the folder is already inside a repository: nothing to do.
   - Git, and GitHub is connected: the app makes the repository and a private GitHub copy, and
     shows `Repository ready` with its address.
   - Git, and GitHub isn't connected: **Have the agent set it up** sends the agent a prompt to make
     the repository. **Copy command** shows one line, `git init "<projects folder>"`, with a copy
     icon, to run yourself. The step watches the folder and shows `Repository ready` when the
     repository appears.
   - **Next** works once the repository is ready, or with **Plain folder**. **Check**: no **Skip**
     here, since **Plain folder** is the way out.
   - GitHub counts as connected when the GitHub CLI or Git Credential Manager on this PC is signed
     in to GitHub. **Check**: how to detect this needs checking at build time.
5. **First song.** **Demo song**, **New project** or **Open project**.

A plugin scan takes time. The spec scans and measures each plugin like the built-in effects
(part 12), and loading one VST3 in Pedalboard takes 10 to 40 seconds (part 3). At that rate, 100
plugins take about 17 to 67 minutes. Proposal: list plugins from their files at once, and load and
measure each in the background, or the first time a song uses it.

## 8. Settings window

**Edit > Settings...** (Ctrl+,) opens one window with a section list on the left.

| Section | Holds | In `settings.toml` |
|---|---|---|
| General | Projects folder; tools folder (plugins, libraries, caches) | `projects`, `tools` |
| Audio | Output device, **Test sound** | `[audio] output` |
| Sounds | Sample folders, counts, **Rescan**; instrument folders (`docs/instrument_files.md`) | `sample_folders`, `instrument_folders` |
| Plugins | Plugin folders (the standard ones shown first), **Rescan** with progress, search, the plugin list with the format and state of each plugin (works, blocked, failed), **Block** and **Unblock**, and the failed files with the reason (`docs/editor.md`, "Plugin manager") | `plugin_folders`, `blocked_plugins` |
| Agent | The agent setup screen; model; spending limit per day; MCP port | `[agent]` (`use`, `daily_limit`, `play`, `record`, `[agent.<agent>] auth, model`), `[mcp] port`. Keys: Windows Credential Manager |
| Versions | Git repository or plain folder; GitHub; version after how many idle minutes (2); backups kept (10, 0 turns them off) | `[versions]` (`idle_minutes`, `backups`) |
| Render | Worker memory limit (4 GB); export defaults | `[worker]`, `[export]` |
| Keyboard | Every shortcut. Read-only at first | |
| (file only) | Size limit of the songs' cache folders (5 GB); undo steps a project keeps when it closes (200). See "Working files" in part 2 | `[storage]` (`cache_gb`, `undo_steps`) |

The recent projects list goes in `%APPDATA%\music-editor\recent.toml`, and the panel layout in
`%APPDATA%\music-editor\layout.toml`, not in the settings file.

## 9. Installer

`npm run installer` in `editor` makes `editor\target\release\bundle\nsis\otodaw_<version>_x64-setup.exe`
(NSIS, per-user: no admin prompt, default folder `%LOCALAPPDATA%\otodaw`). It builds the page,
`music-plughost.exe` and the app, then packs `editor/src-tauri/tauri.installer.conf.json`'s
resources beside the app. The extra config keeps the resources out of `tauri dev` and debug builds,
which would otherwise copy them beside the debug exe.

The install folder:

```
music-editor.exe
music-plughost.exe            found beside the app (songrender, plughost client)
uninstall.exe
docs\guide\                   Help > Agent command guide (index.md), the agent's guide tool
docs\licences.md
docs\music_research\genres\   loudness targets and measure ranges
docs\music_research\projects\ reference projects for measure
tools\music\framework\recipes\, tools\music\sfz\, tools\music\instruments.json,
tools\music\instruments.d\, tools\music\assets.lock.json, tools\music\CREDITS.md
```

- The app takes the install folder as its code folder when it holds the recipes and the command
  guide (`installed_code` in `editor/model/src/paths.rs`), so nothing resolves to the repository.
  With the program in the code folder, reports go to `%LOCALAPPDATA%\music-editor\reports`, not the
  install folder. Settings, the recent list, the layout and `running\` stay in
  `%APPDATA%\music-editor`; the tools folder stays `%LOCALAPPDATA%\music-editor\tools`.
- Uninstalling removes the install folder and its registry entry. Projects, settings, tools and
  reports stay.
- Not in the installer: third-party sample libraries (several forbid redistribution) and
  third-party plugins such as Surge XT (GPL 3) and sfizz. Every instrument the app offers is built
  in; a user's own plugins load from the plugin folders. Also not in it: the Python tools (only the developer
  setting `playback = "python"` needs them; the library rescan runs in the app) and demo songs (see **Demo song** below). The Visual C++ runtime is linked
  into both exes (`docs/licences.md`).
- **Check** (2026-11-08, installed into a scratch folder with scratch settings): the app starts on the start screen,
  **Help > Licences** shows the bundled `docs\licences.txt` (806,227 characters), plugin scans run
  `<install>\music-plughost.exe`, and uninstalling removes the install folder and its uninstall
  entry and keeps the projects folder and settings. The uninstaller leaves
  `HKCU\Software\dragginremix\otodaw` (the last install folder, Tauri's default).
- The data folders keep their old names: `%APPDATA%\music-editor`, `%LOCALAPPDATA%\music-editor` and
  `Documents\Music editor`. The program file is still `music-editor.exe`. A build from before the
  rename to otodaw installs separately in `%LOCALAPPDATA%\Music editor`; uninstall it by hand.
  Screenshots in `reports/release/`; `editor/tests/release_app.mjs` drives the installed window.

### Demo song

**Help > Demo song** and the start screen's **Demo song** copy `<install>\demo\<name>\` into the
projects folder (as `<name>`, or `<name>_2`, ... when taken) and open the copy, so the bundled
files are never changed (`demos` and `copy_demo` in `editor/core/src/project.rs`). With no `demo`
folder in the install, both stay greyed out.

No demo ships yet. Every song in the repository uses samples that can't be redistributed:

| Song | Samples it uses | Why it can't ship |
|---|---|---|
| `riddim_01` | EDMProd Analog, EDM Starter, Foley and Future Bass packs (13 places); SampleRadar Transition Tools and Vinyl Style (3) | EDMProd: licence not checked, treated as no redistribution (`docs/editor.md`). SampleRadar: royalty-free in your own music, no redistribution (`tools/music/CREDITS.md`) |
| `daw_test_riddim`, `daw_drop_rebuild` | Audio from the EDMProd riddim reference project | Same EDMProd terms; these are test songs |

To ship one: make a song from the built-in synths and libraries marked `redistribute: true` in
`tools/music/assets.lock.json` (CC0, or CC BY with its credit line), put it with its `samples\`
folder in `demo\<name>\` at the repository root, and add `"../../demo/": "demo/"` to the
resources in `editor/src-tauri/tauri.installer.conf.json`.

### Updates

**Help > Check for updates...** uses Tauri's updater (`tauri-plugin-updater`,
`editor/src-tauri/src/updates.rs`). It reads the update file at the `update_url` setting
(**Settings > General > Update address**). When that file names a higher version, it offers
**Install**: the app downloads the new installer, checks its signature against the public key in
`editor/src-tauri/tauri.conf.json` (`plugins.updater.pubkey`) and closes. The installer runs
passive (a progress bar, no questions), replaces the app in the same folder and starts the new
version.

- `update_url` is empty by default, so the app calls nothing on the internet until the user sets
  an address. It takes `https://` addresses, or `http://` to 127.0.0.1, localhost or [::1] for a
  local test server. The signature check applies either way.
- The updater's signing key is ed25519 (minisign), separate from Windows code signing. The private
  key and its password are in `C:\Users\dragg\.music-editor-release\` (`updater.key`,
  `updater.key.password`, `updater.key.pub`), never in the repository. Without the private key,
  installed copies can't take updates any more: back up that folder.
- Release build, in Git Bash from `editor`:

  ```
  export TAURI_SIGNING_PRIVATE_KEY="$(cat ~/.music-editor-release/updater.key)"
  export TAURI_SIGNING_PRIVATE_KEY_PASSWORD="$(cat ~/.music-editor-release/updater.key.password)"
  npm run installer
  ```

  `bundle.createUpdaterArtifacts` in `tauri.installer.conf.json` writes
  `otodaw_<version>_x64-setup.exe.sig` beside the installer; without the key the build
  fails at that step. Raise `version` in `tauri.conf.json`, `editor/src-tauri/Cargo.toml` and
  `editor/package.json` first.
- The update file the host serves (`latest.json`; the address may use `{{target}}`, `{{arch}}`
  and `{{current_version}}`):

  ```json
  {
    "version": "0.1.1",
    "notes": "",
    "pub_date": "2026-11-08T00:00:00Z",
    "platforms": {
      "windows-x86_64": {
        "signature": "<the text of otodaw_0.1.1_x64-setup.exe.sig>",
        "url": "https://<host>/otodaw_0.1.1_x64-setup.exe"
      }
    }
  }
  ```

- Needs the user: a host for `latest.json` and the installers (any static HTTPS host, for
  example GitHub Releases or an S3 bucket), and the address to give buyers or to build in as the
  default. Nothing is published.
- **Check** (2026-11-08): an installed 0.1.0 pointed at a local server on 127.0.0.1 serving
  a signed 0.1.1 found it, installed it in the same folder and started 0.1.1 (Help > About shows
  0.1.1). A 0.1.2 entry carrying another file's signature was refused (`The update didn't install:
  The signature verification failed`) and 0.1.1 kept running. Screenshots in `reports/release/`
  and `reports/release/bad_signature/`.

### Code signing

The installer and the exes are not code signed. Windows SmartScreen warns on first run until the
app is signed and has built up a reputation.

What's needed:

1. A code signing certificate the user buys: OV or EV from a certificate authority (DigiCert,
   Sectigo, SSL.com, GlobalSign), or Azure Trusted Signing (Microsoft's service, monthly fee,
   identity check). Since June 2023 OV and EV private keys must sit on a hardware token or a cloud
   HSM, so a plain `.pfx` file is no longer sold.
2. Where it plugs in, one of these in `bundle.windows` of
   `editor/src-tauri/tauri.installer.conf.json`:
   - A certificate in the Windows certificate store (the token's driver puts it there):
     `"certificateThumbprint": "<thumbprint>"`, `"digestAlgorithm": "sha256"` and
     `"timestampUrl": "<the CA's timestamp server>"`. Tauri runs `signtool` from the Windows SDK,
     which must be installed.
   - A cloud service (Azure Trusted Signing, a CA's cloud HSM): `"signCommand": "<tool> ... %1"`,
     where `%1` is the file to sign. For Azure:
     `trusted-signing-cli -e <endpoint> -a <account> -c <profile> %1`, with the Azure sign-in in
     environment variables.
3. Tauri then signs `music-editor.exe`, the installer and the uninstaller. `music-plughost.exe`
   is copied in as a resource, so sign it before packing: add
   `signtool sign /sha1 <thumbprint> /fd sha256 /tr <timestamp server> /td sha256 ../target/release/music-plughost.exe`
   to `beforeBuildCommand`, after `cargo build --release -p music-plughost`.
4. The updater's signature (above) is separate and stays as it is.

With none of these set, `npm run installer` builds unsigned, as now.

## 10. Not in this proposal

- Licence keys and payment.

## 11. Pick pages

To serve the round 2 page and save picks, run:

```
python C:/Users/dragg/.claude/tools/pickserve/pickserve.py "D:/music/docs/pages/app_shell2" 8853
```

Then open `http://127.0.0.1:8853/index.html`. Picks save to
`docs/pages/app_shell2/app_shell2.picks.json`.

The first round page is `docs/pages/app_shell`, served the same way on port 8852; its picks are in
`docs/pages/app_shell/app_shell.picks.json`.

Both pages save each click one at a time and retry until the save lands. The state shows at the top
right: **Saving**, **Saved**, or **Not saved, retrying**. A pick made before the earlier picks load
is kept and saved after.

## 12. Conflicts with the approved spec

1. **File locations (part 1).** The spec puts renders and `commands.log` in `reports/daw/<song>/`
   and the song files side by side in `tools/music/songs`. This proposal puts them in a folder per
   project and moves the player's output files to a cache folder. The `reports` and `song_folders`
   settings become `projects`. The flat layout still opens.
2. **Version history (part 7).** The spec commits to the repository that holds the song folder and
   pushes to GitHub through Git's own credential manager. Here the projects folder is one
   repository, Git is a built-in library, and pushing needs GitHub connected. A plain folder has no
   versions at all.
3. **Talking to the agent (decisions table, part 5).** The spec says notes are the one place to
   write. A chat thread is new. With A, the notes column, its fade and its **History** tab go, and
   build step 6 becomes the chat; `notes`, `note answer` and the `notes.toml` file become the chat's
   messages and replies. With B they stay beside the chat.
4. **How the agent runs (part 8).** The spec has two ways: the agent runs `daw.py` in its own shell,
   or connects over MCP. Here the app starts the agent's CLI itself, hidden, and gives it the MCP
   server per session. The spec's line "an app can't wake an agent between turns" no longer holds:
   the app starts each turn. The built-in agent for OpenRouter and local models is new scope: an
   agent loop, an adapter, key storage and cost limits.
5. **The token (part 8).** The spec's connect commands carry no token, but the server asks for one.
   The app passes it per session, not on the command line (research note, part 4).
6. **New project (`new`).** `new` needed `key=`. It now works with no key, BPM or genre, and
   `song` sets or clears them later (`docs/guide/song.md`).
7. **Build order (part 14).** Settings come at step 10, but onboarding needs sample folders, plugin
   folders and the agent setup much earlier. Menus, the start screen, panels and onboarding aren't
   in the build order at all. Proposal: add them to step 3 (app shell), with the settings window.
   The agent adapters (Codex, then Claude) join step 5 with the MCP server.
8. **The demo song.** `riddim_01` uses EDMProd samples in 13 places, and EDMProd packs can't ship
   (part 12). The demo needs a new song made only from sounds that can ship.
9. **Settings file.** `tools/music/settings.py` rejects unknown keys. Every new key in part 8 needs
   adding there first.
