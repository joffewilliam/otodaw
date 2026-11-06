# Music editor: app shell

Status: proposal, 2026-11-06. Not approved. Nothing here is built.

Picks on 2026-11-06: menu bar A (menus in one dark title bar), start screen A (recent list), agent
paths C (both: CLI over MCP and an API key in the app). Every option was turned down for: new
empty project, agent setup screen, where a CLI agent runs, where you talk to a built-in agent,
onboarding, and what a project is on disk. Those need new options.

This proposal covers what sits around the editor (`docs/editor.md`): the window and menu bar,
projects on disk, the start screen, new projects, agent setup, onboarding, and the settings
window. The editor layout itself (layout B, picked 2026-11-05) doesn't change.

Every real choice is on the pick page, `docs/pages/app_shell/index.html`. Each section marks the
option the pick page recommends. Part 9 lists where this proposal differs from the approved spec.

## Decisions on the pick page

| Decision | Options | Recommended |
|---|---|---|
| Menu bar | A: in a dark title bar. B: under the Windows title bar. C: native Windows menu | A |
| Start screen | A: recent list. B: project cards. C: no start screen | A |
| New empty project | A: small dialog, then empty editor. B: no dialog. C: pick a genre first | A |
| Agent paths the app supports | A: CLI agent over MCP only. B: API key inside the app only. C: both | C |
| Agent setup screen | A: one list. B: two paths first. C: found on this PC first | C |
| Where a CLI agent runs | A: its own terminal. B: a terminal panel in the app | A |
| Where you talk to a built-in agent | A: notes only. B: Chat tab. C: chat in the bottom row | A |
| Onboarding | A: short wizard. B: checklist on the start screen. C: minimal | A |
| What a project is on disk | A: folder per project, own git repository. B: folder per project, one git repository. C: today's layout | A |

## 1. Window and menu bar

The window has no standard Windows title bar. The app draws one dark row with the app icon, the
menus, the project name in the middle, and the minimize, maximize and close buttons (option A).
Bitwig, Reaper and VS Code do the same.

- In Tauri 2 this is `decorations: false` plus a drag region. Windows 11 shows its snap layouts
  when you hover the maximize button only if the app handles that itself. A plugin such as
  `tauri-plugin-decorum` does it; check its licence before use.
- Alt opens the menus from the keyboard (Alt+F for **File**), as in any Windows app.
- Option C, the native Windows menu bar, stays light in dark mode. Win32 menus have no supported
  dark mode.

### What Save means

Every change already saves. Each command, yours or the agent's, writes the song file through the
command layer and keeps an undo step (`docs/editor.md`, part 1). Nothing is ever unsaved, so the
title bar has no unsaved marker.

**Save version** (Ctrl+S) makes a version now: a git commit of the song's files with the message
`Saved`. If nothing changed since the last version, it does nothing. Versions still happen on
their own as the spec says (part 7): at the agent's `done`, at each pick, and after 2 minutes with
no commands.

### File

| Item | Shortcut | Does |
|---|---|---|
| **New project** | Ctrl+N | Opens the new project dialog (part 4). |
| **Open project...** | Ctrl+O | A Windows file picker for song files (`*.song.toml`). Dropping a project folder or song file on the window also opens it. |
| **Open recent** | | The last 10 projects. **Clear list** at the bottom. |
| **Save version** | Ctrl+S | Makes a version now. |
| **Save as...** | Ctrl+Shift+S | Copies the project to a new folder and name, then opens the copy. The copy starts its own history with one version, `Copied from riddim_01`. This is also how you duplicate a project; there is no separate **Duplicate** item. |
| **Rename...** | | Renames the project folder and its song, notes and options files. Waits for the song lock, so no command runs during the rename. |
| **Show in Explorer** | | Opens the project folder. |
| **Import audio...** | Ctrl+I | Copies audio files into the project's `samples` folder and adds them to the library, so the song still plays if the original file moves. |
| **Export audio...** | Ctrl+Shift+R | Format (WAV 24-bit, WAV 32-bit float, or MP3 320 kbps), range (whole song, loop, or a section), and stems (none, one file per top-level output, or one per track). Runs `render` and `measure` and writes to the project's `renders\export` folder. |
| **Render and check** | Ctrl+R | The **Render** button in the top bar: `render all` and `measure all`. |
| **Project settings...** | | Name, BPM, key, length, genre, and the git remote for pushes. |
| **Versions...** | | The **Versions** list from the top bar. |
| **Close project** | Ctrl+W | Goes back to the start screen. |
| **Exit** | Alt+F4 | Closes the app. |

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

### View

| Item | Shortcut |
|---|---|
| **Piano roll**, **Changes**, **Notes and options** | Turn each panel on or off |
| **Zoom in**, **Zoom out** | Ctrl+=, Ctrl+- |
| **Whole song** | Ctrl+0 |
| **Follow playhead** | On or off |
| **Full screen** | F11 |

### Play

| Item | Shortcut |
|---|---|
| **Play or stop** | Space |
| **Go to start** | Home |
| **Loop** | Ctrl+L |
| **Loop selection** | Ctrl+Shift+L |
| **Previous section**, **Next section** | Ctrl+Left, Ctrl+Right |

### Agent

| Item | Shortcut | Does |
|---|---|---|
| The agent's name and state | | For example `Claude Code: waiting`. Not clickable. |
| **Connect agent...** | | Opens **Settings > Agent**. |
| **Stop turn** | Ctrl+. | Stops a built-in agent's turn. Not shown for a CLI agent, which you stop in its own window. |
| **Copy setup command** | | The command that connects the current CLI agent, with the token. |
| **Copy token**, **New token** | | **New token** disconnects every CLI agent until it gets the new one. |
| **Disconnect** | | Stops the built-in agent, or closes the MCP session of a CLI agent. |

### Help

**Demo song**, **Keyboard shortcuts** (Ctrl+/), **Agent command guide** (`docs/daw_commands.md`),
**Open log folder**, **Check for updates**, **Licences**, and **About**. **Licences** lists every
third-party licence; GPL and LGPL parts need it before sale.

## 2. What a project is on disk

A project is one folder under a projects folder you choose. The default is
`Documents\Music editor`; it follows the product name once there is one. The recommended layout
(option A):

```
Documents\Music editor\
  riddim_01\
    .git\                     versions of this song only
    .gitignore                renders, .history, commands.log
    riddim_01.song.toml
    riddim_01.notes.toml
    riddim_01.options.toml
    samples\                  audio files you imported (copied in)
    renders\                  exports, stems, measure reports
    .history\                 undo steps
    commands.log
```

- The file names are the spec's names (part 1). Only the folders around them change.
- The player's output files (about 520 MB for `riddim_01`) are a cache that can be rebuilt. They go
  in `%LOCALAPPDATA%\music-editor\cache\<project>`, not in the project. So a project folder stays
  small enough to copy, mail or back up.
- Library samples stay where they are, by library id, as today. Only imported files are copied in.
  The command layer has to resolve `samples\...` paths against the project folder.
- The app can still open a song file in a shared folder, as `tools/music/songs` is today. Files
  beside it with the same song name belong to it, and paths follow the spec's part 1.
- Windows links a file type to an app by its last extension only. `riddim_01.song.toml` ends in
  `.toml`, so the app can't own double-click without claiming every `.toml` file. Open from the app,
  the recent list, or by dropping the file on the window.

### Version history

The spec says versions are git commits, and for buyers the editor commits to whichever git
repository holds the song folder (part 7). With option A, each project folder is its own git
repository, made by the app when it creates the project.

- Copy, move, back up or delete a project folder and its versions go with it.
- Each commit holds one song's files, as the spec asks, without extra rules.
- Buyers don't have git. The app uses a git library built in: `gix` (gitoxide, MIT or Apache 2.0)
  or `git2` (libgit2, GPL 2 with a linking exception, which allows a closed app). Nothing to install.
- Pushing needs a remote and sign-in. Git Credential Manager comes with Git for Windows, which
  buyers mostly don't have. Proposal: push only when the project has a remote (set in
  **Project settings**) and Git Credential Manager is installed. Otherwise versions stay local.
- Option B, one repository for the whole projects folder, matches how the code repository holds
  songs today. Its cost: moving a project out loses its history, and one damaged repository takes
  every project's history with it.

## 3. Start screen

With no project open, the app shows the start screen (option A):

- Left column: **New project**, **Open**, **Demo song**. At the bottom, the connected agent and
  **Change**.
- Right: **Recent**, a list of projects with name, a strip of the song's sections, genre, BPM,
  key, when it changed, and folder. A search box filters the list. Click a row to open it.
- The section strip comes from the song file's `sections`, so the start screen reads nothing but
  song files.

Option C (no start screen) opens the last project at start, as Ableton and FL Studio do. A first
launch then needs some other screen anyway.

## 4. New project and the empty project

**New project** opens a small dialog (option A):

| Field | Default |
|---|---|
| Name | `untitled_1`; becomes the folder and file names |
| Folder | The projects folder from settings |
| Genre | The installed genre files (`riddim`, `deep_house`, `lofi_hip_hop`, `bossa_nova`, `cinematic_orchestral`) |
| Key, BPM, Length | **Agent picks** |

**Create** runs `new` through the command layer with the fields you set, makes the folder and its
git repository, and opens the empty project. A field left on **Agent picks** stays empty, and the
agent sets it with `song key=`, `song bpm=` or `song bars=`. BPM starts at the genre's common tempo
when you pick a genre, as `new` already does.

The empty project is the normal editor layout with nothing in it:

- The ruler shows 64 bars, or the length you set. No section bars, no tracks.
- **Piano roll**, **Changes** and **Options** are empty panels with their titles.
- The **New note** box has the focus. Type what you want the song to be and press Enter. That note,
  with no bars selected, is the agent's first direction.

Option C fills the section bars from the genre file's `[arrangement]` before the agent starts, so
you can write notes on bars at once. It costs one more screen before every new project.

## 5. Agent

### Paths

The spec's part 8 covers an agent that runs in its own shell or connects over MCP. Option C adds a
second path: the app runs the agent itself with your API key.

| | API key inside the app | CLI agent over MCP |
|---|---|---|
| Agents | Anthropic, OpenAI, Google, OpenRouter (many models through one key), and local models through Ollama or LM Studio | Claude Code, Codex, Gemini CLI, and any client that speaks MCP |
| You install | Nothing. For local models: Ollama or LM Studio and a model download of several GB | The CLI and what it needs (some need Node.js), then sign in |
| Who pays for tokens | You, per token, on your own provider account. Local models cost nothing | You, through your plan with that vendor (for example a Claude or ChatGPT plan, or Gemini CLI's free quota) or your own API key |
| Works offline | Only with Ollama or LM Studio | No. Some CLIs can point at local models; that's their setup |
| How you talk to it | Notes in the app (see "Where you talk") | In the CLI's own window, plus notes in the app |
| How notes reach it | The app runs the loop, so a new note or pick starts a turn | The agent calls `changes`, `notes` and `picks` each turn, or loops on `wait` |
| What we build | An agent loop, two provider adapters, key storage, cost limits | The MCP server (build step 5), config writing, token handling |

We pay for no tokens on either path. Selling tokens ourselves (our own account, billed to buyers)
is out of scope.

Recommendation: both (option C). Most buyers of a music app don't use a CLI agent, so they need the
API key path. People who do use one keep their agent and their plan. Build the MCP path first; it
is already step 5 of the spec, and the built-in agent calls the same tools.

### Built-in agent (API key)

- Two adapters cover every provider: the Anthropic Messages API, and the OpenAI-compatible chat API
  that OpenAI, OpenRouter, Ollama (port 11434), LM Studio (port 1234) and Google's Gemini
  compatibility endpoint all accept.
- The agent gets the same tools as the MCP server (`open_song`, `run`, `changes`, `notes`, `picks`)
  and the agent guide (`docs/daw_commands.md`) as its instructions. It runs as `who` = the
  provider's name in `commands.log`.
- A turn starts when you write a note or make a pick while the agent is idle. A note written during
  a turn reaches it at its next batch (the existing `2 new notes, 1 pick` line).
- Keys go in Windows Credential Manager (the `keyring` crate), never in `settings.toml`.
- A spending limit per day stops the agent when today's cost reaches it. The Agent page shows
  today's cost and tokens. Each turn's cost goes in its `done` line in **History**.
- Long sessions need context trimming: old command output drops out of the agent's context, and the
  song file and recent changes stay. On Anthropic, prompt caching keeps the guide and tool list
  cheap.
- Local models are weaker at long tool-using work. The model list marks which models passed a test
  song; that test doesn't exist yet.

### CLI agent over MCP

- The app runs the MCP server on `http://127.0.0.1:7391/mcp` with a token, as the spec says.
- **Set up for me** writes the config for the chosen CLI after you confirm. For Claude Code it runs
  `claude mcp add --transport http music-editor http://127.0.0.1:7391/mcp --header "Authorization: Bearer <token>"`.
  For Codex it adds a `[mcp_servers.music_editor]` table to `~/.codex/config.toml`. For Gemini CLI it
  adds an `mcpServers` entry to `~/.gemini/settings.json`. The build checks each key name against
  that CLI's current docs. **Copy** gives the same text to paste yourself.
- The MCP server sends the agent guide as its `instructions`, so any MCP client gets the rules
  without a project file.
- The app finds installed CLIs on `PATH` and running local model servers on their ports. That is
  what the setup screen lists first (option C).

### Where a CLI agent runs

Recommended: in its own terminal (option A). The CLI keeps its window, updates and permission
prompts. The `wait` tool brings your notes to it.

Option B runs the CLI in a terminal panel in the bottom row (`portable-pty` and `xterm.js`, both
MIT). The app can then type a line into the agent when you write a note, so the agent doesn't need
to loop on `wait`. Before selling, check each vendor's terms on running their CLI inside another
app.

### Where you talk to a built-in agent

Recommended: notes only (option A). Notes stay the one place to write, as the approved spec decided.
A note with nothing selected is direction for the whole song. The top of the notes section shows
the agent's name, what it's doing (`measure drop2a`) and **Stop**. Answers and turn summaries land
in **History**.

Options B and C add a chat for talk that isn't tied to bars. That makes two places to write, and
the spec's notes decision changes.

## 6. Onboarding

First launch opens a short wizard over the start screen (option A). Every step has **Skip**, and
every step is also in **Settings**. The wizard shows once.

1. **Sounds.** Sample folders and plugin folders. Plugin folders start with
   `C:\Program Files\Common Files\VST3`. The scan starts at once, shows its progress, and keeps
   running in the background through the next steps. If Surge XT isn't found, **Get Surge XT**
   opens its download page; the app can't bundle it (GPL 3). Skipped: the library holds only the
   sounds that ship with the app.
2. **Sound device.** The output device and **Test sound**. Skipped: the Windows default output.
   Nothing plays live (part 2 of the spec), so there's no buffer size, input or ASIO setting.
3. **Agent.** The setup screen from part 5. Skipped: the app works without an agent (play, edit by
   hand, render), and **Agent > Connect agent...** sets it up later.
4. **First song.** **Demo song**, **New project** or **Open project**.

A plugin scan takes time. The spec scans and measures each plugin like the built-in effects
(part 12), and loading one VST3 in Pedalboard takes 10 to 40 seconds (part 3). At that rate, 100
plugins take about 17 to 67 minutes. Proposal: list plugins from their files at once, and load and
measure each in the background, or the first time a song uses it.

## 7. Settings window

**Edit > Settings...** (Ctrl+,) opens one window with a section list on the left.

| Section | Holds | In `settings.toml` |
|---|---|---|
| General | Projects folder; tools folder (plugins, libraries, caches) | `projects`, `tools` |
| Audio | Output device, **Test sound** | `[audio] output` |
| Sounds | Sample folders, counts, **Rescan** | `sample_folders` |
| Plugins | Plugin folders, the plugin list with each plugin's state (works, failed, not measured yet), **Scan** | `plugin_folders` |
| Agent | The agent setup screen; model; spending limit per day; MCP port; token (**Show**, **Copy**, **New token**) | `[agent]`, `[mcp] port`. Keys and the token: Windows Credential Manager |
| Versions | Version after how many idle minutes (2); push when a remote is set | `[versions]` |
| Render | Worker memory limit (4 GB); export defaults | `[worker]`, `[export]` |
| Keyboard | Every shortcut. Read-only at first | |

The recent projects list goes in `%APPDATA%\music-editor\recent.toml`, not in the settings file.

## 8. Not in this proposal

- The product name. "Music editor" stands in for it in folder names and titles.
- The installer, and how it ships Python and the render worker.
- Updates, licence keys and payment.

## 9. Conflicts with the approved spec

1. **File locations (part 1).** The spec puts renders and `commands.log` in `reports/daw/<song>/`
   and the song files side by side in `tools/music/songs`. This proposal puts them in a folder per
   project and moves the player's output files to a cache folder. The `reports` and `song_folders`
   settings become `projects`. The flat layout still opens.
2. **Version history (part 7).** The spec commits to the repository that holds the song folder and
   pushes to GitHub through Git's own credential manager. For buyers, each project folder is its own
   repository, git is a built-in library, and pushing needs Git for Windows. Without it, versions
   stay local.
3. **A third way to run the agent (part 8).** The spec has two ways: shell and MCP. The built-in
   agent with an API key is new scope: an agent loop, provider adapters, key storage and cost limits.
   It also lifts the limit the spec states ("an app can't wake an agent between turns") for that
   path.
4. **The token (part 8).** The spec's connect commands for Claude Code and Codex carry no token, but
   the server asks for one. The commands need the `Authorization` header.
5. **Talking to the agent (decisions table).** Notes are the one place to write. Options B and C for
   the built-in agent would add a chat and change that decision.
6. **Build order (part 14).** Settings come at step 10, but onboarding needs sample folders, plugin
   folders and the agent setup much earlier. Menus, the start screen and onboarding aren't in the
   build order at all. Proposal: add them to step 3 (app shell), with the settings window.
7. **The demo song.** `riddim_01` uses EDMProd samples in 13 places, and EDMProd packs can't ship
   (part 12). The demo needs a new song made only from sounds that can ship.
8. **Settings file.** `tools/music/settings.py` rejects unknown keys. Every new key in part 7 needs
   adding there first.

## Pick page

To serve the pick page and save picks, run:

```
python C:/Users/dragg/.claude/tools/pickserve/pickserve.py "D:/New folder/music/docs/pages/app_shell" 8852
```

Then open `http://127.0.0.1:8852/index.html`. Picks save to `docs/pages/app_shell/app_shell.picks.json`.
