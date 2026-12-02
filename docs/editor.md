# Music editor: front-end spec

Status: approved 2026-11-05. Building in the order of part 14. The app shell (`docs/app_shell.md`,
approved 2026-11-06) changes parts 5 and 8 and the layout: the agent chat replaces the notes
section, and agents connect through ACP. Where the two specs differ, `docs/app_shell.md` wins.

The editor is a Windows desktop app that sits on the music creator app (`docs/daw.md`). It shows
the song while the agent builds it with `daw.py` commands, plays the song on a loop, and lets you
edit by hand, write notes for the agent, and pick between sounds the agent offers. The agent keeps
working through commands. The editor shows each change as it lands and plays the new audio from
the next bar.

This spec replaces the Paperwing draft (`docs/music_app/spec.md` on the Paperwing branch
`docs/music-app`). That draft described the old note-based JSON song files and `compose.py`; the
editor now reads and writes the TOML song file through the command layer.

Layout: C, picked 2026-11-05. The timeline runs the full width, with sections and notes shown as
bars above the tracks. The bottom row holds the piano roll and the change log. The new notes
section and the sound options panel sit together, notes on top, in a full-height column on the
right (layout B on the mockup page, picked 2026-11-05).

## Decisions

| Question | Answer (2026-11-05) |
|---|---|
| Do your hand edits lock clips? | No. They guide the agent: it sees what you changed and takes it as direction (part 4). |
| When does a changed track start playing while the song loops? | At the next bar (part 3). |
| How does the agent show sound choices? | In the sound options panel: it offers 2 to 6 versions, you play each in place and pick one (part 6). |
| How do you talk to the agent? | In the agent chat in the bottom row (changed 2026-11-06; was notes, part 5). Drag notes or clips into the chat as context. |
| Where do the options go? | A full-height column on the right (layout B on the mockup page). The chat took the notes' place. Every panel can be dragged to another spot. |
| Version history | Git commits of the song file, pushed to GitHub. The editor's undo works on top of that (part 7). |
| Where do song commits go? | The code repository, beside the code (`tools/music/songs`). Each commit holds only one song's files (part 7). |
| Effects | Pedalboard for now. It gets replaced before the product makes money (part 10). |
| Scope | General from the start. Buyers bring their own sounds and plugins (part 12). |

## 1. Files

The editor uses the files the command layer already writes, plus two new ones beside the song.

A song is a project folder (`docs/app_shell.md`, part 2): the folder `<song>` holds
`<song>.song.toml`. The projects folder comes from the `projects` setting (default
`Documents\Music editor`).

| File | What it holds | Who writes it |
|---|---|---|
| `<song>\<song>.song.toml` | The song (`song.py`): sections, samples with edits, tracks, groups, returns, clips, automation | The command layer only |
| `<song>\commands.log` | Every command with its time and result | The command layer |
| `<song>\changes.jsonl` | Each change in a form the editor and the agent read (`changes`) | The command layer |
| `<song>\.history\` | One snapshot per change, for `undo` | The command layer |
| `<song>\<song>.notes.toml` | Your notes for the agent (part 5) | The editor; the agent marks notes read |
| `<song>\<song>.options.toml` | The agent's sound offers and your picks (part 6) | The agent offers; the editor records picks |
| `<song>\samples\` | Imported audio; `samples\...` paths in the song resolve against the folder | The editor (**Import audio**) |
| `<song>\renders\` | Renders, auditions, measure reports | The render worker |
| `<song>\chats\` | Chat threads | The editor |
| `%LOCALAPPDATA%\music-editor\cache\<song>-<hash>\` | The player's output files, a cache that can be rebuilt; the hash is of the project folder's path | The render worker |

A flat song file (any other `*.song.toml`, as in `tools/music/songs`) still opens. Its snapshots go
in `.history\<song>\` beside it, and its logs, renders and player output in `<reports>\<song>\`
from the settings (default `reports/daw`). The paths live in `editor/core/src/project.rs`
(`Layout`) and `tools/music/daw/layout.py`.

Rules:

- The editor never writes the song file itself. Every change, yours or the agent's, runs as a
  command through `commands.Session.run`. So `song.py` checks every value, each change gets a
  snapshot for undo, and each change lands in `commands.log`.
- The log gets one more column: who ran the command (`user`, or the agent's name, such as
  `claude` or `codex`). Lines without the column are the agent's. The new line format is
  `time <tab> who <tab> result <tab> command`.
- The song file and the command line can change from two places at once (the editor and a
  `daw.py` run in the agent's shell). A lock file beside the song (`<song>.song.toml.lock`)
  makes commands run one at a time. Before each command, `Session` reloads the song if the file
  changed since it last read it. Today a batch reads the file once at the start, so this is a
  change to `commands.py`.

### Waveform peaks

Audio clips show their waveform on the timeline (note clips keep their plain block).

- The worker's render reply lists each sample's cached edited audio (`samples`: `file`, `source`,
  `edits`). That file, an `.npz` in `daw_edits`, is what the renderer plays, so the waveform
  matches what you hear. A sample with no edits that isn't cached yet is read from its source WAV.
- `editor/core/src/peaks.rs` computes min and max peaks per channel at 64, 512, 4096 and 32768
  frames a peak, on a thread of its own. It keeps them in
  `%LOCALAPPDATA%\music-editor\cache\peaks\`, one file per audio file, named by a hash of its
  path, size and modified time. A changed file gets new peaks; an unchanged one is never computed
  again; files unused for 60 days are deleted.
- When peaks land, the app sends a `peaks-ready` event. `peak_info` lists the samples that have
  peaks; `peak_data(id, level)` returns one level as binary f32 pairs, stereo combined.
- `src/waveform.ts` draws each clip from the level with about one peak a pixel, mirrored around
  the row's middle, with the clip's start offset, loop, reverse, gain and fades
  (`src/waveform_model.ts` has the math). A clip without peaks shows its plain block.

## 2. Playback while building

The editor doesn't run instruments live. It plays rendered audio and mixes it itself. Rendering
stays in the Python code in `tools/music/daw/`.

### How it plays

- The render worker (part 9) renders the whole song with `Renderer.render(stems=True,
  master=False, levels=False)` and writes one audio file per top-level output: each group that
  feeds the master, each return, and each track outside a group. `riddim_01` has 9 (`mixbus`,
  `music`, `beds`, `impact`, `zap`, `vox`, `verb`, `echo`, and the muted `bdesign`).
- The player reads those files from disk (memory-mapped, not loaded whole) and sums them. For
  `riddim_01` (86 bars at 140 BPM, about 2.5 minutes) the 9 files are about 520 MB as 32-bit
  float.
- The player runs the master itself: the gain from the last full render, then a true-peak
  limiter. It sounds close to the final file. **Render** runs `render all` and `measure all` and
  writes the exact final files with the checks.
- Volume, pan, mute and solo on a top-level output apply in the player at once, without a
  render. A change to a track inside a group re-renders that group from the cached outputs of
  its other tracks.
- Solo on a track inside a group plays that track's own output, which the worker renders on
  request and keeps.
- The song loops. The playhead, the loop range and a click-to-jump ruler work like any DAW.
  Click a section bar to loop that section.

### Swapping in a changed track

1. A command changes the song. The clips it touches show striped until their new audio is ready.
2. The render worker renders the outputs that changed and writes new files.
3. The player switches to the new files at the next bar line that is at least 100 ms away, with
   a 5 ms crossfade so there's no click. The song keeps playing.
4. If the song changes again during the render, the worker finishes, drops the stale result and
   renders the newest version.

The next bar is the only switch point. There is no setting for it.

## 3. Render times

Measured 2026-11-05 on this PC (24 threads) on `riddim_01`, with every sample and plugin sound
already cached on disk from the agent's last `render all`. Each change was made in memory; the
song file was not touched.

| Render of the whole song (86 bars), with track outputs, no master stage | Time |
|---|---|
| Nothing changed, track chains in memory | 9.0 s |
| Nothing changed, track chains read from the disk cache | 26.2 s |
| `hat` volume changed (a track in the `drums` group) | 11.1 s |
| `bass_a` effect changed (`ott depth=60%`) | 11.9 s |
| `pad` volume changed (a track in the `music` group) | 11.8 s |
| Bars 31-38 only, first render of that window | 14.8 s |
| Bars 31-38 only, `bass_b` effect changed | 9.8 s |

One run each. Another agent may have been working on the PC, so treat the times as rough.

What this means for the swap:

- Today a changed track plays from the next bar about 12 seconds after the command.
- Most of that is a fixed cost: 9 seconds with nothing changed. `render.py` caches each track's
  chain output (clips and effects), but redoes every track's sidechain, fader and pan and sums
  all 37 tracks on every render. Build step 2 caches each track's final output too, so a render
  redoes only the tracks a change touches and the groups they feed, then profiles what's left.
  Target: a one-track change heard within 2 seconds.
- A render of only some bars isn't faster today (9.8 seconds for bars 31-38). The cache key of a
  track includes the render window, so it also can't reuse the whole-song cache. The worker
  renders the whole song.
- A new sound costs more. The first `synth` build of a Surge sound takes about 2 minutes, then
  it's cached (`docs/guide/samples.md`). Loading a VST3 in Pedalboard on Windows waits 10 to 40
  seconds (`engine.py`), so the worker keeps loaded plugins.

## 4. Hand edits guide the agent

Your edits don't lock anything. The agent may change what you changed, but it reads your edits
first and takes them as direction.

- Each hand edit runs as a command and lands in `commands.log` with `user` as who.
- At the start of each turn the agent runs `changes`. It prints your commands since the agent's
  last `changes`, each with what it changed:

  ```
  22:04 user  track set hat vol=-6dB           hat volume -3 dB -> -6 dB
  22:05 user  clip remove zap 34               removed 1 zap clip in bar 34
  22:05 user  clip move growlhold 36 to 37     growlhold clip now bars 37-38
  ```

- When an agent command touches a track or clip you changed since its last turn, the command's
  output adds one line: `you changed hat volume at 22:04 (-3 dB -> -6 dB)`.
- The agent guide (`docs/guide/user.md`) gets these rules:
  - Treat the user's edits as direction. Keep them, and carry the same intent to similar places
    when it fits (the hats in `drop2a` went down 3 dB, so check the hats in `drop1a`).
  - Change something the user edited only when the song needs it, and say why in the turn
    summary (`done`, part 7).
  - Never put back a user edit without saying so.

## 5. Notes

The notes section sits above the sound options panel. It has two tabs: **Notes** and
**History**.

1. Optional: select bars on the ruler, or some tracks, or some clips.
2. Write a note and press Enter.
3. The note shows in the notes section. If you selected something, the note also shows as a bar
   above the tracks over those bars.
4. At its next turn the agent reads new notes with `notes`. Reading marks them read.
5. The editor fades a read note out of the notes section, and its bar above the tracks, over
   2 seconds. The note moves to **History**.

- You can edit or delete a note until the agent reads it. To add to a read note, write a new one.
- The agent can answer a note with `note answer <id> "<text>"`. The answer shows under the note
  in **History**.
- **History** lists every note, newest first, with when you wrote it, when the agent read it,
  its answer, and the commands the agent ran in that turn.
- The notes file stores for each note: `id`, `text`, `bars` (optional), `tracks` (optional),
  `written`, `read` (empty until read) and `answer` (optional).

Each batch the agent runs ends with one line when something new waits, so an agent on a long
turn sees it between batches:

```
2 new notes, 1 pick: run notes, picks
```

## 6. Sound options

The agent designs and mixes several versions of a sound, then offers them in the sound options
panel. You play each version in the song, at its place, and pick one. The pick goes back to the
agent.

### Offer

An offer is a short command block. Each option is one or more commands, applied on top of the
current song. The song file doesn't change until you pick.

```
offer bass "Bass" drop1a
option 1 "FM growl" sample bass resample track bsrc_fm 1-4 normalize -3 chop beats 1
option 2 "Square formant" sample bass resample track bsrc_sq 1-4 normalize -3 chop beats 1
option 3 "Both layered" current
offer end
```

- `offer <name> "<title>" <bars or section>` starts an offer. The bars are where the options play.
- `option <n> "<label>" <command>` adds a command to option n. Repeat the line for more commands.
  `current` means the song as it is.
- `offer end` checks every option on a copy of the song and saves the offer. If a command fails,
  the offer isn't saved and the output names the option and the line.
- An offer has 2 to 6 options. `offer remove <name>` takes one back.

The options file stores for each offer: `name`, `title`, `bars`, the options (`n`, `label`,
`commands`), `state` (`open`, `picked`, `none`) and the pick time.

### Play

- After an offer lands, the editor builds each option's samples in the background, on the
  sample builder's thread, at low priority, one sample at a time and only when no song job waits.
  Only the samples the option changes build; the rest are the song's own. A built sample is
  kept under its edit-chain key, the same key **Play** and a pick look up, so neither builds it
  again. **Play** on an option whose sample is still building waits for that build and doesn't
  start a second one.
- A pick, `offer remove`, or a new offer under the same name stops the builds still waiting for
  it. A build that fails shows one short line on its option; the other options still play.
- Click **Play** on an option. The player loops the offer's bars with that option in the song.
  Click **Play** on another option to switch at the next bar, so you compare in place.
- Click **Stop** to go back to the song as it is.
- If the song changes under an open offer, the editor builds its options again against the new
  song (samples whose key didn't change aren't built again). An option whose commands no longer work shows **Can't play**.

### Pick

- Click **Pick**. The editor runs that option's commands on the song as `user`, logs
  `pick bass 2`, and moves the offer to the notes **History**.
- Click **None** when no option fits. The agent can offer again.
- At its next turn the agent reads picks with `picks`:

  ```
  bass (drop1a): picked 2 "Square formant"
  hats (drop1a): none
  ```

### Built: the sound options panel

Built 2026-11-07 (branch `feat/sound-options`). Code: `editor/src/options/` (`model.ts` the
logic, `panel.ts` the panel), `editor/src-tauri/src/options.rs` (the window's commands),
`editor/core/src/options.rs` (the offers as the panel reads them), `Session::option_song` in
`editor/model/src/commands/cmds.rs`, and the player's sound option in
`editor/core/src/playback/player.rs`. Tests: `editor/tests/options.test.ts`; the session side in
`editor/core/src/session/tests.rs` (`an_option_song_...`, `a_pick_...`); the live player in
`editor/core/tests/live_options.rs`; pick undo in `editor/model/tests/commands.rs`.

- The panel lists each open offer: its title, its place (the section or `bars 9-16`) and
  **None**, then one row per option: **Play**, the number, the label and **Pick**. Picked offers
  leave the list. The panel reads the options file every 0.4 seconds while it shows, so an offer
  the agent makes, changes or takes back in a batch shows at once.
- **Play** makes the song with that option in it on a copy of the song as it is now. This runs in
  the window's command queue, so it runs between two lines of an agent batch and never writes the
  song. The live engine then plays that song in place of the song, looping the offer's bars (the
  section's bars as the song has them now). The transport starts, at the offer's first bar when
  the playhead is outside them.
- An option starts only once all its samples are built. Until then, what played goes on, so
  **Play** on another option switches at a bar line with no gap, and two options never mix. The
  builder keeps the last 48 samples a newer version replaced, so going back to an option heard
  before builds nothing.
- While an option plays, the row shows **Stop**. **Stop** stops the transport and puts the song
  and the window's loop back.
- If the song changes while an option plays (a hand edit or an agent line), the option keeps
  playing and the panel makes it again on the new song. An option whose commands no longer work
  shows **Can't play** until the song or the offers change.
- **Pick** and **None** stop the option, then run `pick <offer> <n>` or `pick <offer> none` as
  `user` through the window's edit path, the same command the agent's tools run. The pick is one
  undo step, also for an option that is the current song and for **None**. The step keeps the
  options file as it was, so **Undo** puts the song back and opens the offer again, and **Redo**
  picks it again. This is an intended change from `daw.py`, which left the offer picked.
- Not built: rendering every option in the background as soon as an offer lands. Each option's
  samples build the first time it plays. The notes **History** doesn't exist since the chat
  replaced the notes column, so picked offers just leave the list.

## 7. Version history and undo

- Songs are project folders in the projects folder (`docs/app_shell.md`, part 2); the flat songs
  in `tools/music/songs` still open. The editor commits only the song's own files (the song file,
  the notes file and the options file), so each commit holds one song's change. It commits with
  the built-in `git2` library to whichever Git repository holds the song's folder; a song outside
  any repository has no versions. Built so far: the first version at **New project** (`New
  project`), **Save as** (`Copied from <song>`), **Rename** (`Renamed from <song>`), and **Save
  version** (Ctrl+S, `Saved`). It also commits (`docs/app_shell.md`, "What Save means"):
  - when the agent ends a turn with `done "<summary>"`; the summary is the commit message,
  - when you pick an option (`Picked option 2 "Rolling" for bass`),
  - after 2 minutes with no commands, if anything changed (a hand edit, or an agent that didn't
    run `done`): `Saved automatically`.
- After each commit the editor pushes to GitHub when the repository has a remote. Git's own
  credential manager signs in; the editor stores no tokens.
- **Undo** (Ctrl+Z) steps back one change, yours or the agent's, from the `.history` snapshots.
  A change from the window is one `edit` batch (a playlist gesture, a paste, a drop, a recorded
  take): the command layer makes the whole batch one undo step, so one Ctrl+Z takes back all of
  it (`editor/core/src/session.rs`, `Session::merge_history_since` in `editor/model`). The commands
  still each have a row in `commands.log`, and **Changes** lists the ones that changed the song (a command that read only, such as `measure`, shows nowhere there; a failed one does show). An agent's batch keeps one undo step
  per command, and `undo 3` in a command line steps back three.
  **Redo** (Ctrl+Y) steps forward again until the next new change. Undo runs as the `undo`
  command, so the agent sees it in `changes`.
- The editor keeps 500 snapshots per song instead of today's 50, so undo covers a long session.
- **Versions** in the top bar lists the commits of the song: message, time and who. Click one to
  hear it (the worker renders it in the background), then click **Restore** to make it the
  current song. Restore is one change, so undo takes it back. Built: the list, what each version
  changed, and Restore, which first makes a version of the song as it is (`docs/app_shell.md`,
  "Versions"). Hearing a version before restoring it isn't built yet.

## 8. Agent hookup

Changed 2026-11-06: the app starts the agent itself through ACP and shows it as the chat
(`docs/app_shell.md`). The MCP server below stays: the app registers it in each ACP session, so
the agent gets the music tools without setup. Built 2026-11-06 as below.

The agent can work two ways. Both show the same in the editor.

- **Shell:** the agent runs `daw.py` as today. The editor watches the song file and
  `commands.log` and shows each change.
- **MCP:** the editor runs an MCP server on `http://127.0.0.1:7391/mcp`. The tools run the same
  commands, without a shell.

### Song sessions

Changed 2026-11-06 (roadmap wave 2): the app and its MCP tools run the commands in the app's own
process, through the Rust song model (`editor/model`, `docs/model.md`), instead of starting
`daw.py` for each call. `editor/core/src/session.rs` holds them:

- One model `Session` per song and who (`user` or `agent:<name>`), kept open on one thread, so
  a command doesn't reload the song or its history. Opening a song in the window, or `open_song`,
  opens its sessions and drops those of other songs.
- The sound commands (render, measure, new sounds, the library) go through one Python process,
  `tools/music/daw/rs_bridge.py`, started when the app starts and kept alive. Its errors go to
  `reports/editor/commands_audio.log`.
- With no Python, song edits still work. A sound command fails with `sound commands can't run:
  there is no Python at <path> (setup.py installs it)`, and the window's problem line says `No
  sound: … Song edits still work.`
- Hand edits come first: they run between two lines of an agent batch, the way they ran between
  two `daw.py` commands. Agent batches run one after the other, in the order they came.
- The song lock, `commands.log`, `changes.jsonl` and `.history` are the same files `daw.py` uses,
  so `daw.py` in a shell still works beside the app.

The window calls `invoke('edit', { lines: string[] })`. It runs the lines as one batch on the
open song as `user` and returns `{ ok, output }`: the same lines `daw.py <song> -` prints, ending
with `ok: N commands` or the failing line and `stopped: …`. The file watcher shows the change and
the next bar plays it, as for an agent's edit. **Undo** and **Redo** in the Edit menu (Ctrl+Z,
Ctrl+Y) are `edit` with `undo` or `redo`. A simple edit on `riddim_01` (7082 lines) takes about
45 ms.

### The server

- Streamable HTTP, built on the official Rust SDK (`rmcp`), in `editor/core/src/mcp/`. The app
  starts it when the window opens.
- Listens only on 127.0.0.1.
- The port is `mcp_port` in `settings.toml` (default 7391). If the port is taken, the server
  takes a free one. Agents started by the app get the real URL, so they still connect.
- Each request is checked in this order:
  1. The `Host` header must be `127.0.0.1:<port>` or `localhost:<port>`. Anything else gets
     `403`. This blocks DNS rebinding.
  2. Any `Origin` header gets `403`. Agents send none; web pages always do.
  3. `Authorization: Bearer <token>` must hold a live token. A missing, wrong or revoked token
     gets `401`. Tokens are compared in constant time.
- Each agent session gets its own token, made when the session starts. The token is revoked when
  the session ends: the agent stops, you pick the other agent, **New chat** leaves the session
  behind, or the app closes. Tokens live only in memory.
- The token reaches the agent only in the session's `mcpServers` entry, which the app sends over
  the adapter's stdin. It never goes in an environment variable or on a command line.
- Each token is bound to an agent name when it is made. `run`, `changes` and `picks` run as
  `agent:<name>` with that name, so `commands.log` shows `agent:claude` or `agent:codex`.
  Nothing the client sends changes the name.

### Tools

| Tool | What it does |
|---|---|
| `open_song` | Opens a song in the editor by name. Without a name, lists the songs. |
| `run` | Runs commands on the open song, one per line: the same text as `daw.py <song> -`. Returns the output and the time it took. A failing line comes back as a tool error. A batch still running after 50 seconds goes on in the background (below). |
| `changes` | What the user or another agent changed since the agent's last `changes` (part 4). |
| `picks` | The user's picks since the last `picks`, and the offers still open (part 6). |
| `status` | The open song, the play position in bars, the loop, whether the render worker is busy, and a batch running in the background with its output. |
| `guide` | The command guide (`docs/guide`). With no `topic`: a short index with how commands are run, the order of work and the list of topics. With a `topic`: that topic's file. An unknown topic is an error that lists the topics. |
| `play` | Starts the open song, from a bar or section when given. |
| `stop` | Stops playback the agent started. |
| `seek` | Moves the play position to a bar or the start of a section. |
| `loop` | Sets the loop range: a section, `all`, or bars `from` to `to`. |
| `record` | `start` a recording pass on a track (bar, count-in, punch, loop), or `stop` it (keeps the takes) or `cancel` it. |
| `levels` | The measured levels of the last render, per track and for the master; with `render` it renders first; with `source` `live` it listens to the meters for a few seconds. |

There is no `notes` or `wait` tool: the chat replaces notes. When you write in the chat while the
agent works, the chat puts your message in the inbox. The next `run` adds it after its output as
`The user wrote while you worked: …` and empties the inbox. Messages still waiting when the turn
ends go into the next prompt. After **Stop**, they go back in the chat box instead.

Every agent works from one text, whatever the model (`mcp::tools::instructions`):

1. `INSTRUCTIONS` in `editor/core/src/mcp/tools.rs`: the tools, how to work (start each turn with
   `changes` and `picks`, one section per batch, fix what a line names, end with `done`), and how
   music works (parts, register, harmony, melody, playing, rhythm, balance, form).
2. "What you have" (`mcp/inventory.rs`): every kind of sound, effect and tool with what it is for
   and its guide topic. It is built when asked for: the recorded instruments are counted from
   this computer's instrument folders, and the generated instruments, synth presets and effects
   come from their registries. A test fails when an effect has no line or a guide topic is named
   nowhere.
3. The guide's index (`docs/guide/index.md`).

How it reaches each agent:

| Agent | How |
|---|---|
| Built-in agent (OpenRouter, Ollama, LM Studio) | The system message of every request. |
| Claude and Codex in the chat | The first block of the first prompt of a session (`acp_mcp::first_prompt`). The thread remembers it (`told`), and the session's token is marked, so it is not sent again. |
| Any other MCP client | In front of the result of its first tool call, once for each token (`mcp::Told`). |

The MCP `initialize` reply carries only a short pointer (`POINTER`), because clients cut that
field short: Claude Code keeps 2048 characters of it. `guide` with the topic `instructions` gives
the whole text again, for a session whose context was summarised. The guide is a tool because
every agent calls tools without setup.

#### Transport and levels

`play`, `stop`, `seek`, `loop` and `record` (`editor/core/src/mcp/transport.rs`) act on the open
editor through the same calls as the page's buttons. The user's playback stays in charge:

- They work only while an agent turn runs. The chat holds a guard for each turn; a call outside one
  is refused with `The transport works only during your turn.`
- `[agent] play` (default on) lets the agent start, seek and loop; `[agent] record` (default off)
  lets it start a recording pass. Both are switches in Settings, Agent, read at each call. With a
  switch off the call is refused and nothing happens.
- The agent starts playback only from a stop. It moves or stops playback only when it started that
  playback; if the user is playing, `play`, `stop`, `seek` and `loop` are refused.
- A recording pass the agent started blocks `play`, `stop`, `seek`, `loop` and a second pass. The
  agent can end its own pass even after the switch is turned off. The pass stops, keeping its
  takes, when the turn ends. The record panel's input, monitor and metronome stay the user's.
- While the user records (audio or MIDI), every tool except `status` and `guide` is refused with
  `The user is recording.` No command runs, the song is not opened or changed, and nothing renders.
- Sound goes to the device the editor opened, so `MUSIC_EDITOR_MUTE=1` keeps it silent.

`levels` (`editor/core/src/mcp/levels.rs`) is how an agent checks what it cannot hear. It reads
the newest WAV in the song's renders folder and its `_stems` folder, and gives each of the master
and the tracks: peak (dBFS), true peak (dBTP), integrated loudness and the loudest 3 s (LUFS), RMS,
the share of energy in seven bands (sub, bass, low mid, mid, upper mid, presence, air), stereo
width (0 is mono, 50 is two unrelated channels) with the correlation, and the number of clipped
places. `levels` with `render` (`9-16`, a section or `all`) runs `render <range> nomp3 stems` first, as
`agent:<name>`, through the same batch queue, spending limit and undo model as `run`. The loudness
and peak figures come from the code `render` and `measure` use (`songrender::analysis`,
`songrender::resample`, `engine::loudness`); the bands, width and clip count are new. With `source`
`live` it reads the live meters for 0.5 to 10 s: the highest peak of each output and the loudest
momentary loudness. The page's meters read the same peaks, so a live read can miss a peak the
page already took.

#### Project, version and library tools

These tools do what the File menu, the Versions list, Open backup, the plugin presets list and the
sample folders do. The code is the page's: each tool calls the same function the page's handler
calls (`project::save_as`, `project::rename`, `project::import_audio`, `backups::open`,
`versions::restore`, `presets::preset_list`, `midi::file_line`, and the app's `samples_rescan`), and
`Host` (`core/src/mcp/mod.rs`) carries the parts that need the window: opening the copy, the
renamed project, the scan. The rules are in `core/src/mcp/gaps.rs`.

| Tool | Page action |
|---|---|
| `save_as` | File > Save as |
| `rename_project` | Rename |
| `import_audio` | Import audio, and audio dropped on the window |
| `import_midi` | Import MIDI, with the file given |
| `rescan_samples` | Rescan in the sample folder settings |
| `plugin_presets`, `plugin_favourite` | The preset list of a plugin and its stars |
| `backups`, `open_backup` | File > Open backup |
| `versions`, `restore_version` | The Versions list and Restore |

Rules:

- A tool that changes something works only while an agent turn runs, never while a recording is
  going (the user's, or the agent's own pass), and logs as `agent:<name>` (`commands.log` and the
  changes log). `plugin_presets`, `backups` and `versions` only read, and are marked read-only. The
  others are marked like `run`: neither destructive nor open-world, because the rules below are
  their approval.
- `restore_version` and `open_backup` first save the song as it is now as a version (the page's
  restore does too; open backup saves only a rolling backup, so the agent's version is stricter).
  The change is one undo step. The tool says the version it saved, and `restore_version` with that
  hash goes back. A song with no versions (a plain folder) is refused, because nothing would hold
  what it was.
- `save_as` and `rename_project` stay inside the projects folder and refuse a name that exists.
  They refuse while the song plays (opening the copy or reloading the renamed project would stop
  the user's playback) and while a batch still runs.
- `import_audio` and `import_midi` take files from the open project's folder and the user's sample
  folders (`sample_folders` in the settings), by real path, so `..` and links don't get out. The
  page takes any audio or MIDI file the user picks or drops; it has no path rule, only the file
  type (audio extensions, `.mid` or `.midi`). The agent has no file dialog, so the folders the user
  has already named stand in for the pick. A loose song takes no imports, as on the page.
- `import_midi` runs its line through the song sessions as the agent, so it is one undo step, takes
  the spending limit and waits for a running batch like `run`.
- `plugin_favourite` writes the star to the settings file, as the page does. It takes only a name
  that `plugin_presets` lists.
- A change shows in the page the way the page's own actions do: `save_as` and `rename_project`
  open the project (the title bar and project state update), a restore or an opened backup changes
  the song file and the page's `versions` event fires, `import_audio` and `import_midi` are song
  changes the timeline and rack pick up, and `rescan_samples` emits the same `samples-scan`
  events as the Rescan button.

#### What the agent can't do that you can

`editor/tools/agent_gaps.ts` lists every command the page can call (the list in
`src-tauri/src/main.rs`) against `editor/tools/agent_gaps.json`, which says for each how the agent
does the same, why it stays with the user (hardware, sign-in, settings, listening), or that it is a
gap. Run `node --experimental-strip-types --no-warnings tools/agent_gaps.ts` from `editor/`. A
test (`tests/agent_gaps.test.ts`) fails when the page gets a command the table doesn't know, so
the list stays whole.

The tools that change the song (`open_song`, `run`, `changes`, `picks`) are marked neither
destructive nor open-world: they touch only the open song, and every change can be undone
(part 7); the transport tools and `levels` are marked the same way, because the settings and the
rules above are their approval. `status` and `guide` are marked read-only. With those marks, Codex's default approval
mode (`auto`) runs the tools without asking, inside the app and in `codex exec`.

Codex gives each MCP tool call 300 seconds by default. The app can't raise this for its server:
Codex takes `tool_timeout_sec` only from its config, and a session's `mcpServers` entry replaces
the whole `mcp_servers` config table. A `run` batch that builds several new Surge sounds (about 2
minutes each) can pass 300 seconds, so long batches go on in the background:

- `run` waits up to 50 seconds (`RUN_WAIT`; Claude Code gives a tool call 60 seconds). If the batch is still running then, `run` returns the output so
  far and the line `The batch is still running (line i of n: <line>, <time> so far, by
  agent:<name>) and goes on in the background. …`.
- `status` then shows `batch: still running, …` and the output lines since the last look. Once
  the batch ends, `status` shows `batch: ended after <time>` and the rest of the output, once.
  `status` with `wait=true` first waits for the batch to end, up to the run wait, so an agent
  that can't sleep between calls doesn't call it again and again.
- While the batch runs, a new `run`, `changes` or `picks` is refused at once with `The last batch
  is still running (…). Batches run one at a time: call status to follow it, then send this
  again.` Refusing keeps batches in order and tells the agent where things are. Waiting instead
  would use up the new call's own 300 seconds behind a batch that may take longer.
- `levels` with `render` runs its render as a batch of one line and waits the same way. A render
  still running after the wait goes on in the background; once `status` says the batch ended,
  `levels` with no `render` reads it.
- A client that sends a progress token with a call gets a progress notification every 10 seconds
  while the call runs.
- Hand edits still run while the batch runs.
- If the agent cancels the call before 50 seconds, the batch stops before its next line. The
  lines run so far stay.

### For the chat side

The app manages the `McpServer` (`app.state::<editor_core::mcp::McpServer>()`):

| Call | Returns |
|---|---|
| `url()` | `http://127.0.0.1:<port>/mcp`, with the real port |
| `tokens().issue(name)` | A `Grant` for one session: `token()`, `headers()` (`[("Authorization", "Bearer <token>")]`) for the session's `mcpServers` headers. Dropping it revokes the token. |
| `tokens().revoke_all()` | Revokes every token. Dropping the server does this too. |
| `inbox()` | The `Inbox`: `push(text)` for each message sent during a turn, `drain()` at turn end |

### Outside the app

The app's tokens exist only inside the app, so an agent outside the app can't connect to the
app's server. For a check by hand, `cargo run -p music-editor-core --example mcp_serve --
<settings.toml> <port> <song> [<name>]` runs the server with the real engine and no window, and
prints the URL and one token for `agent:<name>` (default `agent`). Then:

```
claude -p --mcp-config <file> ...
```

with this in the file:

```json
{"mcpServers": {"music-editor": {"type": "http", "url": "http://127.0.0.1:<port>/mcp",
  "headers": {"Authorization": "Bearer <token>"}}}}
```

For Codex, in `~/.codex/config.toml` or as `-c` overrides:

```toml
[mcp_servers.music_editor]
url = "http://127.0.0.1:<port>/mcp"
bearer_token_env_var = "MUSIC_MCP_TOKEN"
```

## 9. Render worker

- One long-running Python process that uses `tools/music/daw/` as it is: `render.py`, `edit.py`,
  `fx.py`, `library.py`, `measure.py`, and Surge XT through `engine.py`.
- It keeps one `Renderer` memory cache for the open song, as `Session.renderer` does today, plus
  the disk caches in `TOOLS/cache/daw_tracks` and `TOOLS/cache/daw_edits`. When memory passes a
  set limit (4 GB by default), it drops the least recently used entries; the disk cache stays.
- It keeps loaded plugins between renders.
- The editor starts it and talks to it over a local pipe, one JSON message per line.
- Jobs, in this order: the change you're hearing, the option you're playing, other options,
  `audition`, then **Render** (`render all` and `measure all`).

## 10. Effects: Pedalboard now, replaced later

Today every effect in `fx.py` and every edit in `edit.py` runs on Pedalboard, and Pedalboard
loads Surge XT. Pedalboard is GPL-3, so the render worker built on it is GPL-3 too.

Plan: keep Pedalboard while the product is built and tested. Before the product makes money,
replace it with our own effects and our own VST3 host (VST3 SDK, MIT licence since 3.8), behind
the same effect list, names and ranges in `fx.py`, so song files don't change. The effect tests
(`test_fx.py`) measure level change, tail and distortion; the new effects must pass the same
tests.

## 11. Editing by hand

Every hand edit is a command (part 4). Some commands exist today; the editor needs a few more.

- Timeline: see [Playlist](#playlist) below.
- Tracks: mute, solo, fader and pan per track and group, in the mixer view (below). Solo is for
  listening only and isn't saved.
- Piano roll: see "The piano roll" below.
- Effects: the track's chain from `fx.py`, with each value limited to its range (`fx set`).
- Automation: draw points on a lane under the track (`automate`); see "Automation lanes" in
  [Playlist](#playlist).
- Sections: rename, move or resize the section bars (`section`).
- Samples: the track's samples with their edits; **Play** runs `audition`. A library list runs
  `find`; drag a result onto a track to place a clip.
- Tempo and key: in the top bar (`song bpm=`, `song key=`). A change re-renders every output.

New commands:

| Command | Does |
|---|---|
| `clip move <track> <bars> to <bar[:beat]> [track=]` | Moves the clips that start in those bars |
| `clip set <track> <bar[:beat]> [beats=] [gain=] [start=] [notes=]` | Changes one clip: length, gain, start in the sample, notes |
| `clip copy <track> <bars> to <bar[:beat]> [track=]` | Copies clips |
| `clip split <track> <bar:beat>` | Splits a clip at a point |
| `clip move\|copy\|remove\|split ... clip=<index,...>` | Acts on exactly those clips (indexes in the song's clip list) |
| `track move <name> before\|after <track>`, `track move <name> first\|last` | Reorders a track |
| `offer`, `option`, `offer end`, `offer remove` | Sound offers (part 6) |
| `changes`, `notes`, `note answer`, `picks` | What the agent reads at the start of a turn (parts 4, 5 and 6) |
| `done "<summary>"` | Ends the agent's turn; the editor commits (part 7) |
| `roll <track> <bar[:beat]> ...` | A note clip's notes one by one: add, remove, move, copy, set, slice, quantize, chop, arp, strum, legato, humanize, transpose, flip, bars (`docs/guide/roll.md`) |

### The piano roll

The **Piano roll** panel shows one note clip: its notes on a keyboard grid, with a lane under them
for velocity, pan or fine pitch. Code: `editor/src/pianoroll/` (`model.ts` the logic, `view.ts` the panel,
`audition.ts` the keyboard sound) and `editor/src-tauri/src/audition.rs`. Tests:
`editor/tests/pianoroll.test.ts`; the note model's are in `editor/model` (`src/roll.rs`,
`tests/commands.rs`).

**Notes in a pattern.** The clip list has a row for each pattern part (`verse: bass`).
`openPatternRoll(pattern, track)` opens one. Edits go through `roll <track> pattern:<name>`, and
every clip of the pattern follows. The bars input and the bend lane are off for a pattern.

**Opening a clip.** `openPianoRoll(track, clip)` (exported from `src/pianoroll/view.ts`, and
`window.openPianoRoll`) shows a clip and opens the panel when it is closed. `clip` is the clip's
index in the song's clips, as in `roll ... clip=`. When the piano roll doesn't have that song
version yet (the playlist just made the clip), it opens the clip when the version arrives.
`openPianoRoll(ref)` also works, with `ref` the clip's index or `{ track, bar, beat }` (where it
starts; `beat` 1 by default). The playlist calls it on double-click. The clip list in the panel's
toolbar opens any note clip too. The panel follows the clip through edits; it closes when the clip
is gone. The panel mounts through `mountPanel("piano", ...)` and runs its loop (it reads `state`
every frame) only while `onPanelShown` says it is on screen.

**Every edit is one `roll` command.** A gesture sends one line through `edit` (the in-process song
commands, part 8) on mouse-up, so it is one undo step (Ctrl+Z) and one `user` entry in the change
log. While dragging, the notes on screen are a preview; they stay until the
song shows the change, or go back with an error message if the command fails. Notes are numbered
as `roll` lists them, so the line names notes by number.

**What it shows:**

- Rows: the notes C-1 to G9. Notes of the song key are lighter and the root note bluer,
  and the keys have a blue mark. Click or drag along the keys to hear the clip's sample, or the
  track's instrument when it has one.
- The ruler gives song bars. Past the clip end is dark.
- The note text repeats over the clip when it is shorter: the repeats are dim, and a line marks
  where the first repeat starts. Edit the first copy; **Bars** sets how long the text is.
- Notes: brighter for a higher velocity, gray when muted, a white corner for a slide, the name
  when there's room. Selected notes are orange.
- **Ghosts:** outlines of the notes of other note clips that play at the same time, on any track.
- The playhead. **Follow** scrolls to it while playing.

**Tools** (letter keys while the panel has focus):

| Tool | Key | Does |
|---|---|---|
| Draw | P | Click to add a note (or the chord in the chord list); drag right for its length. Click a note to select it and drag to move it; drag its right end to resize. |
| Select | E | Drag a box to select. Click and drag notes the same as Draw. |
| Delete | D | Click or drag over notes to delete them. A right-click deletes with any tool. |
| Slice | C | Click a note, or drag up or down across notes, to cut them at that place. |
| Mute | T | Click a note to mute or unmute it (the selected notes, when it is selected). |
| Slide | S | Click a note to make it a slide (its pitch glides from the note before) or not; draw to add slide notes. |

**Mouse and keys:**

- Ctrl-click adds a note to the selection or takes it out; Ctrl-drag on the grid adds a box.
- Alt while moving copies. Shift while dragging turns snap off.
- A new note takes the length and velocity of the last note drawn, moved or resized.
- Del deletes the selected notes, Ctrl+A selects all, Esc clears the selection.
- Up and Down move the selection a semitone; Shift for an octave. With **Key** on, Up and Down
  move each note to the next note of the scale.
- Left and Right move it one snap step; Shift for a bar. Ctrl+B copies it after itself.
- Q quantizes the selection, or every note when none is selected.
- Wheel scrolls up and down; Shift+wheel scrolls in time; Ctrl+wheel zooms in time; Alt+wheel
  zooms the rows.

**Toolbar:** the clip, the tools, **Snap** (Bar, Beat, 1/2 to 1/12 beat, None; the same values as
the playlist), **Key** (new and moved notes land on the song's scale), the chord list (Major,
Minor, 7, Major 7, Minor 7, Sus2, Sus4, Dim, Aug, Add9, 6, Minor 6, 9, In key: stacked thirds of
the scale), **Invert up** and **Invert down**, the riff list with **Save riff** and **Delete riff**,
**Quantize** with a
strength (100%, 75%, 50%, 25%) and **Ends** (the ends move to the grid too), the **Tools**
list and its **Amount**, **Bars**, **Ghosts** and **Follow**.

**Chord inversions.** Invert up lifts the lowest note of each selected chord (notes that start
together) over its highest; Invert down drops the highest under the lowest. Up then down gives the
chord back. Each press is one `roll ... set ... note=` line, so one undo step. The logic is in
`src/pianoroll/chords.ts`.

**Riffs.** Save riff keeps the selected notes under a name: their places and lengths from the first
note, and their pitches as semitones from it (as scale steps too when the song has a key and every
note is in it). Riffs are kept in the window's own storage (`localStorage`, as the theme and the
snap are), not in the song: a riff is for reuse in other songs, and the song file and its render
do not change. Saving a name that exists replaces it. Pick a riff in the list and click the grid
to stamp it with its first note on the clicked pitch; in a song with a key, a riff saved in a key
follows it (the same scale steps from the clicked note). Notes past the clip's end are left out.
The stamp is a few `roll add` lines sent as one batch, so one undo step (notes that start
together are one line). An agent has no riff list: it adds a chord with `roll ... add` and the
note names, and inverts by `roll ... set <note> note=` (`docs/guide/roll.md`).

**Tools list.** Picking an entry runs it on the selected notes, or on every note when none is
selected; each is one `roll` line, so one undo step. Chop in 2, 4 or 8, or by the snap. Arp up,
down, up-down or random, with the snap as the rate (a chord is notes that start together).
Strum up or down. Legato. Humanize. Up or down a semitone or an octave. Flip pitch or time.
**Amount** (Low, Mid, High) sets the strum offset (3, 6 or 12 ticks of 1/48 beat) and humanize
size (1, 2 or 4 ticks of start, 5, 10 or 20 velocity). Random arp and humanize send a new seed
each time; the result is saved in the note text. The selection stays on the notes after legato,
transpose and flip.

**The lane under the notes.** The switch on its left picks what it edits: **Velocity** (1 to
127, from the bottom), **Pan** (-100 left to 100 right), **Fine pitch** (-100 to 100 cents) or
**Release** (release velocity, 0 to 127, from the bottom); pan and fine pitch have 0 in the middle,
and release has its default, 0, at the bottom. One bar per note. Drag across the lane to set the
value of the notes under the pointer to its height (only the selected notes, when some are
selected). Double-click a bar to set it back to the default (127, centred, in tune, release 0). Each drag or
double-click is one `roll ... set <notes> vel=|pan=|fine=|release=` line, so it is one undo step. A click
without a drag waits 280 ms before it is sent, so a double-click makes one edit, not two. The
values are the note text's `v`, `p`, `c` and `r` marks (`docs/guide/notes.md`, "Note text"); the
offline render and live playback both play velocity, pan and fine pitch
(`editor/songrender/src/notes.rs`).

**Release velocity.** The `r<1-127>` mark (after `c`, before `m`) is the note's release velocity.
No mark (0) is the default: the note off is sent with velocity 0, as before the mark existed, so a
song without the mark plays and exports byte for byte as it did, and it is written to the song
only when set. A note on a hosted plugin ends with a MIDI note off whose velocity is `r`/127: a
VST3 note-off event's velocity, a CLAP note-off event's velocity, and the note off of a plugin
running in the built-in host. `export midi` writes `r` as the velocity byte of the note off. The
built-in synth and sampler have no release velocity, so for them the mark changes nothing. The
Python renderer reads and writes the mark and, as the built-in instruments ignore it, renders such
a song as before; a plugin that uses it is a plugin song, which it refuses.

**The bend lane.** **Pitch bend** edits the clip's bend curve (`bend`, `bend_range`): click to add a point, drag a point to move it (Shift: off the grid; Ctrl: whole semitones), double-click it to delete it, right-click it to switch its segment between line and hold. Each segment between two points has a small square at its middle: drag it up or down to curve the segment (-1 to 1, the middle follows the mouse), or Alt-drag anywhere on the segment; a filled square is a curved or held segment, and a held segment becomes a curve when dragged. The number field in the lane's top right corner is the range in semitones (1 to 48); a range too small for the points is refused with the reason. A curve edit sends the whole curve as one `roll ... bend points ...` line, a range edit sends `roll ... bend range=<n>`; each is one undo step (`bendShapeFor`, `bendRangeOf` in `model.ts`).

**The controller lane.** **Controller** edits the clip's controller lanes (`controllers`). The list in the lane's top right corner picks the lane: the named controllers, pressure, the lanes the clip has, the selected note's per-note lanes, and every CC number. Drag on empty space to draw (Shift: off the grid; Ctrl: draw even over points); a stroke replaces the points it passes over. The rest works as in the bend lane: drag a point, double-click it to delete it, right-click it to switch between line and hold, drag a segment's square to curve it. A gesture sends the whole lane as one `roll ... lane <name> points ...` line, so a stroke is one undo step (`ctlStroke`, `ctlLine` in `model.ts`). Values are whole steps from 0 to 127. It is off for a pattern, as the bend lane is.

**Keyboard sound.** `audition_sample` builds the clip's sample after its edits once, through the
model's audition seam (the Python bridge until the Rust engine has one), and sends it with its
root note. The page pitches it the way a note clip plays it (resampled from the root), so after
the first build a key plays at once. The sample builds again when its definition or source file
changes. Every sample plays with its peak at -27 dBFS at full velocity (`AUDITION_PEAK_DB`), so
keys sound about as loud for any sample, and a key with the fade of the key before it stays under
-20 dBFS.

On a track with an instrument (a built-in instrument or a plugin), a key plays on that instrument
in the live engine instead: `audition_key` sends a note on and, when the key is let go, a note off
(`Player::play_key`). It plays stopped or playing, through the track's fader and the master, so it
sounds as the song does. It needs the live engine (playback = "rust").

**Not done:** the scale-aware arpeggio, and pattern hits (the piano roll is for note clips).
The keyboard sound (`audition_sample`) plays a clicked note without its pan or fine pitch.

### The sample browser

The browser panel lists the library's samples (code: `editor/src/browser/`, `editor/core/src/browser/`;
more in `docs/app_shell.md`, "Browser"). Two things in it belong to the user, not to a song or to the
library:

- **Favourites.** The star at the left of a sample line (click it) keeps the sample. **Favourites**
  at the top of the tree lists the starred ones; the search box works inside it.
- **My tags.** With a sample selected, a bar under the list shows its tags and an **Add tag** box:
  type a word and press Enter; click the x on a tag to take it off. A tag is one lower-case word
  (spaces become `-`, at most 32 characters, no `=`, comma or quote). **My tags** in the tree lists
  every tag with its count; a click filters to it. `tag=<word>` in the search box does the same
  with the other words (more than one `tag=` need all of them), and it also matches the library's
  own tags.

They are kept in `sample-tags.json` beside the settings file (`%APPDATA%\music-editor\`, or the
folder of `MUSIC_SETTINGS`), keyed by library id: `{ "favourites": [ids], "tags": { id: [tags] } }`
(`music_model::userlib`). Plugin preset favourites are in `settings.toml` (`[preset_favourites]`);
that file is written only by the app (`editor_core::settings`, with comment-keeping TOML editing),
while the `favourite` and `tag` commands (`docs/guide/samples.md`) run in the model, which has no
settings writer, so the library marks have a file of their own. The file is written whole through a
temp file, so a kill leaves the old or the new one. It is not touched by a rescan of the library,
a restart, or song undo; marks of a sample the index no longer has stay in the file and are not
counted. A file that doesn't read is an error on the next change, not a blank list that would
overwrite it.

### Channel rack

A step sequencer in the `rack` panel (`editor/src/rack/`; **View > Channel rack**, F6; hidden until
first shown). `rack.ts` mounts itself with `mountPanel("rack", ...)`. The logic is in
`rack_model.ts` (no DOM, tested with Node); `rack.ts` draws it and sends edits.

What the rack maps to in the song file:

| Rack | Song file |
|---|---|
| Pattern | A `[[patterns]]` entry: `name`, `bars` (1 to 64), `step` (`1/4` to `1/32`, triplets `1/8T`), `swing` (50 to 80), `placed` (bars), `rows` |
| Row | A track plus the sample it plays, in every pattern (a pattern's row has a `steps` line). The UI adds and removes a row in all patterns together |
| Step | A token in `steps`: `x` is velocity 127, `x@80` is velocity 80, `-` is a rest; marks after a hit set its pan, pitch and filter: `x@80p-40t7f800q4` (pan -100 to 100 percent, pitch -24 to 24 semitones, low-pass cutoff 20 to 19999 Hz, resonance 0.5 to 12 with a cutoff) |
| Hit | An audio clip, not a note clip: it plays the sample at its own pitch unless the step has a `t` mark (the clip's `pitch`), so drums are not shifted. It lasts until the row's next hit or the end of the pattern |
| Velocity | The clip's `gain_db`: `20*log10(velocity/127)` |
| Swing | Every odd step starts later: `(swing - 50) / 100 * 2` step lengths, written as the clip's fractional `beat`. A row's `swing` replaces the pattern's for that row; the **Swing** list on the row picks it, its first choice follows the pattern |
| Notes | A part in `notes`: note text one pattern long, on a plain track. The note button on a row opens it in the piano roll; **+ Notes** adds one |
| Place | `pattern place <name> <bar>` writes the clips at that bar and lists the bar in `placed`. Editing the pattern re-writes its placed clips; a clip you moved or changed by hand stays as it is |
| Volume, pan, mute, output | The row's track (`track set`) |

How it works:

- Click a cell to toggle it. Drag to paint (a drag that starts on a set cell erases). Right-click
  and drag erases. **Velocity** (or Alt) sets a cell's velocity from how high the pointer is in
  it.
- **Graph** shows, under the rows, a lane each of bars for the velocity, pan, pitch, filter cutoff and resonance of the steps
  of one row (the list at its left picks the row). A drag in a lane sets every hit it crosses from
  the pointer's height; a rest has no bar and a drag leaves it alone. Pan and pitch run from the top
  (right, up) through the middle (0, which the pointer sticks to) to the bottom, in whole percent
  and whole semitones. It reuses the velocity drag: `laneAtFy` and `setLaneRange` in
  `rack_model.ts` are `velAtFy` and `paintRange` for a lane, the row is a `RowSteps` (`vel`, `pan`,
  `pit` per step) and the draft, the redraw and the send are the grid's. One drag is one
  `pattern row` command, so one undo step. Painting a cell keeps the marks of the cells it does not
  touch, and an erased cell loses its marks.
- A gesture is one batch of commands sent with `edit`, on mouse-up: one undo step. The grid
  draws the change at once and keeps it until the app has read the changed song; a second gesture
  in between starts from what the grid shows, and batches go in the order the gestures ended. An
  error from the model (a pattern that would run past the song, hits that miss a finer step) shows
  in the bar and the grid goes back to the song.
- The rack has no solo button: the mixer owns solo (listening only, not saved).
- `addRowFromSample(payload)` takes the browser's `SamplePayload` and adds a track named after the
  sample and a row in every pattern; the song takes the library id. The panel accepts a sample
  from the browser's pointer drag: it calls `preventDefault()` on `browser-dragover` for a
  `sample` payload and adds the row on `browser-drop`.
- Rows play audio clips only. Note clips stay in the piano roll.
- **Instrument** in a row's menu opens the instrument panel (`instrument.ts`, logic in
  `instrument_model.ts`): Samples, Synth, Drums or Sampler for the row's track, or an instrument
  by name from the **Instrument** list under them (the instruments of `docs/instrument_files.md`,
  grouped by family; the list is left out when there are none), then the
  synth's preset, the sampler's sample or the 16 drum pads, and a slider per value of one group
  at a time. A slider sends `fx <track> set instrument <param>=<value>` on release; a double
  click sends `=default`. Each change is one undo step. The panel reads the parameters from the
  `builtin_instrument` command and the names from `named_instruments` (`src-tauri/src/main.rs`).
- For the synth, **Open synth** in the panel's preset row opens the track's synth window and
  closes the panel. The sliders stay as the short view. The mixer's instrument slot opens the
  same window.
- The same panel has an **Arp** row for an instrument track (a built-in instrument or a plugin):
  Off or a mode (up, down, updown, random, played), the rate, and when on a gate, octaves and,
  for random, a seed. A change sends one `track arp` command (`arpLine` in `instrument_model.ts`),
  so one undo step. **Layer** (last button of the row) shows the children of a layer track with
  level in dB, lowest and highest key, lowest and highest velocity, and Remove; **Add** picks
  another instrument track (`track layer ... add`). A track with an instrument gives it up when
  its first child is added; a layer track goes back to samples or an instrument with the other
  buttons. Layer and arp state is part of the panel's key, so changes made elsewhere (undo, the
  agent) show.
- While a layer track is armed for MIDI (and when its keys are played from the app), each key goes
  to the children whose key and velocity ranges take it, at the child's level. A track with an
  arpeggiator arpeggiates live input: held keys play as a run on the song's beat grid.

#### Slice editor

The sampler's panel shows its sample's waveform with a line where each slice starts
(`rack/slices.ts`, logic in `rack/slices_model.ts`, tests in `tests/slices.test.ts`). The
waveform and the slices come from the peak cache (`waveform.ts`), so the lines are what plays.

- Drag a line to move that slice's start (`slice <sample> move <n> <time>`). A line stays 1 ms
  from its neighbours.
- Double-click to add a start (`slice <sample> add <time>`).
- Right-click a line, or click it and press Delete, to remove it (`slice <sample> remove <n>`).
- **Transients**, **8 slices** and **16 slices** send `slice <sample> onsets` and
  `slice <sample> equal 8|16`.
- Click a slice to hear it once at its own speed, through the piano roll's audition path
  (`playSample` in `pianoroll/audition.ts`, peak at -27 dBFS). The clicked slice stays picked and
  its **Pitch**, **Gain** and **Reverse** show under the waveform. Each change sends
  `slice <sample> set <n> pitch= gain= reverse|forward`, and the values come back from the song
  when the panel opens again.

Each change is one command, so one undo step. Until the new peaks come in, the panel shows the
starts it sent. A slice of a sample (`loop.3`) as the sampler's sample has no editor.

Model commands (`docs/guide/named_patterns.md`): `pattern new`, `clone`, `rename`,
`set`, `row`, `place`, `unplace`, `remove`, `list`. The old one-shot `pattern <track> ...` still
works.

### Playlist

The timeline panel edits the song by hand, the way FL Studio's playlist does. Code:
`src/playlist/model.ts` (pure: snapping, hit-testing, command lines) and
`src/playlist/timeline.ts` (drawing and input). `main.ts` feeds it the song and the play state.

Under the lanes is a foot bar. **−** and **+** (below the track names) zoom out and in by a
step, around the playhead when it is in view, as View > Zoom out and Zoom in do. The scroll bar
(`src/playlist/scroll_model.ts` is its pure part) shows which part of the song is in view: drag the
thumb to scroll, press the track beside it to move a view at a time, or use the wheel over it. With
the whole song in view the thumb fills the bar. Dragging it stops the follow-the-playhead scroll
until it is released.

Each gesture is drawn locally while the mouse is down. On mouse-up it sends its command lines in
one `invoke('edit', { lines })` call, so the song changes once and Undo takes the whole gesture
back. The preview stays on screen until the changed song comes back. A failed edit shows its
error line and the clips go back.

**Pattern clips.** The pattern list above the track names picks the current pattern, shared with
the channel rack (`src/rack/current.ts`). With a pattern picked, the paint tool draws a block of
it (`pattern clip`). A block draws its hits and notes through trim and repeats (`patternPreview`).
Move, copy, delete and both edges work as on other clips. A double-click opens the pattern in the
channel rack. The clip menu (the icon at its top-left corner, below) has Loop and Make unique
(`pattern unique`).

**Tools** (the buttons above the track names; keys work after a click in the timeline):

| Tool | Key | Click or drag on a clip | On an empty lane |
|---|---|---|---|
| Select | E | Select, move, trim, fade, gain | Drag a box to select |
| Draw | P | Same as Select | Click places a copy of the last clicked clip; drag paints copies |
| Slice | C | Splits the clip at the snapped point | Nothing |
| Delete | D | Deletes what the drag crosses | Drag deletes what it crosses |
| Mute | T | Mutes or unmutes what the drag crosses | Nothing |

Esc cancels a drag, or clears the selection.

**Mouse, in any tool:**

- Click selects a clip, Ctrl-click adds or removes one, and a drag on an empty lane selects with
  a box. A click on a track name selects the track's clips.
- Drag a clip to move the selection in time and across tracks. Ctrl-drag copies it.
- Drag either edge to trim. Growing the left edge of an audio clip that doesn't loop starts it
  earlier in its sample. Shift-drag the body of an audio clip to slip the sample under the clip.
- Shift-drag an audio clip's edge to stretch it, as in FL Studio: the sample plays longer or
  shorter with its pitch kept (0.25 to 4 times its length). The edge snaps to the grid (Alt: no
  snap); the new stretch shows while dragging and a stretched clip shows it after its name
  (`1.5x`). The drag sends one `clip stretch` line, so it is one Undo step.
- The selected audio clip has **Warp**, **Detect** and pitch buttons at its top right. **Warp**
  turns tempo following on and off (`clip warp`). **Detect** puts a marker on each transient. The
  pitch button shows semitones: drag it up or down (a semitone per 6 pixels; Alt: a cent per
  pixel), or click it and type a value. The clip keeps its length.
- A warped clip draws its warp markers on the strip along its top. Drag a marker to move its beat;
  the drag snaps to the grid (Alt: no snap) and sends one `clip warp` line, so it is one Undo step.
  Double-click the strip to add a marker, and right-click a marker to remove it. The waveform
  follows the markers while dragging. Docs: `docs/model.md`, "Clip warp".
- Drop an audio clip so it overlaps another audio clip on the same track and the two crossfade:
  the earlier clip fades out and the later one fades in over the overlap, on an equal-power curve.
  The drag sends the move and one `clip crossfade` line in the same batch, so it is one Undo step.
  A clip dropped inside another, or on the same start, does not crossfade. Both fades are drawn on
  their clips as a curve in place of the straight fade line; the fade handles still drag the
  length (the curve stays until `clip set ... fade_curve=linear`).
- Right-click a track's name and choose Takes when the track has the takes of a loop recording.
  Each take is a line; the one that plays the whole range has a check. Choosing one sends a
  `clip take` line (that take plays, the others mute). With a time selection, each take also has a
  line "in selection" that comps the selected bars from that take. Each choice is one Undo step.
- The top corners of an audio clip are its fade handles. The top middle handle is its gain; drag
  up or down (-60 to +24 dB). The value shows while dragging.
- Right-click or right-drag deletes clips, as in FL Studio. Middle-drag pans.
- Double-click a note clip to open it in the piano roll (`openPianoRoll(track, clip)` from
  `pianoroll/view.ts`, with the clip's index in the song's clips). A single click only selects, as for audio clips: no clip type loads an editor on one click, so this is the rule, not a gap.
- Alt turns snap off while dragging. Snap is the list in the corner: Bar, Beat, 1/4T (2/3 beat),
  1/2 beat, 1/8T (1/3 beat), 1/4 beat, 1/16T (1/6 beat), 1/8 beat, 1/16 beat, 1/32 beat or None.
  Every clip gesture uses it: move, trim, paint, split, duplicate, paste, drops, the ruler click and
  the loop drag. A grid line is `k * step`, computed in one step so a third of a beat is exact in the
  page; the song file keeps places to a millionth of a beat, so a triplet is stored as 1.333333.
  Moves go the whole distance from where the clip is stored to the line, so repeated moves never
  add up that rounding; paint puts copies on the line when their length is a stored triplet.
  The loop drag snaps both ends (any place with Alt); the time selection stays whole bars.
  Note clips split on their 1/12-beat grid (thirds and sixths of a beat), else on quarter beats.

**View:** Ctrl+wheel zooms around the mouse, wheel scrolls tracks, Shift+wheel scrolls in time,
Alt+wheel changes every track's height. View > Zoom to selection (Ctrl+Shift+0). While playing,
the view follows the playhead. The bottom edge of a track name sets that track's height
(20 to 240 px, 72 by default); waveforms and note previews grow with it. Heights are saved per
song in the window, not in the song file.

**Edit menu:** Cut, Copy, Paste, Duplicate, Delete, Split at playhead and Select all work on
the selected clips; **Play > Loop selection** loops their bars. Each goes through the `clip`
commands (`clip` to add, `clip copy`, `clip remove` and `clip split`, with `clip=<index>` naming the clips), so it
saves to the song file and is one Undo step.

**Clip menu.** An audio clip that is wide and tall enough has a small menu icon (three bars) at its
top-left corner; the fade-in handle sits just right of it. A click opens a menu in the same style as
the other playlist menus. Each item is one batch, so one Undo step:

| Item | Sends |
|---|---|
| Sample editor | opens the sample editor on the clip's sample (below) |
| Rename | asks for a name, then `clip set ... name="<text>"`; an empty name takes it off |
| Colour | a swatch picker, then `clip set ... color=#rrggbb` |
| Reverse, Loop | `clip set ... reverse` / `noreverse`, `loop` / `noloop` (ticked when on) |
| Normalize | `sample <name> + normalize` when only this clip plays the sample, else a copy first (`sample <name>_copy <name> normalize` and the clip pointed at it), so other clips keep their sound |
| Split | `clip split` at the playhead when it is inside the clip, else in the middle (off for a clip too short to cut) |
| Duplicate | the same lines as Edit > Duplicate |
| Make unique | `sample <name>_copy <name>` and the clip pointed at the copy (a slice is kept) |
| Consolidate | `consolidate clip=<index>` |
| Delete | the same lines as the right-click |

A pattern clip has the same icon and its own short menu (no sample, so no sample items). A double-click
on its body still opens the pattern in the channel rack:

| Item | Sends |
|---|---|
| Loop | `pattern trim <track> <bar> loop=on` or `loop=off` (ticked when on) |
| Make unique | `pattern unique <track> <bar> clip=<index>` |
| Split, Duplicate, Delete | the same lines as for an audio clip |

Note clips have no icon. A clip with a name shows it instead of its sample name; a clip with a colour draws in it. Lines:
`clip_menu_model.ts`.

**Sample editor.** A double-click on an audio clip, or Sample editor in the clip menu, opens a
window over the playlist with the clip's sample as it plays after its edits. Drag in the waveform to
select; drag a selection edge to move it; the wheel zooms around the pointer, Shift+wheel or a middle
drag pans. The buttons work on the selection, or on the whole sample when there is none (Trim and
Silence need a selection):

| Button | Adds the edit |
|---|---|
| Trim | `trim <from> <to>` |
| Fade in, Fade out | `part <from> <to> fade in` / `fade out` |
| Reverse | `part <from> <to> reverse` (`reverse` for the whole sample) |
| Normalize | `part <from> <to> normalize` (`normalize` for the whole sample) |
| Gain | `part <from> <to> gain <dB>` (`gain <dB>` for the whole sample); the dB box takes -96 to 24 |
| Silence | `silence <from> <to>` |
| Tune | `tune <note>` |
| Apply | `apply <sample>` and the clip pointed at the new sample, in one batch |

Each button is one `sample <name> + <edit>` line, so the edit is non-destructive and one Undo step
takes it back, and the waveform shows the result. The edits belong to the song sample, so every clip
that plays it changes with it. Apply writes the edits into a new file and sample and points this
clip at it; the original sample and its file are never changed. Apply is off while the sample has no
edits. Keys (Settings > Shortcuts, Sample editor): Esc closes, Ctrl+Shift+A selects all, T trim,
S silence, Shift+R reverse, N normalize, Z zooms to the selection, 0 shows it all. The maths and
lines are in `sample_editor_model.ts`; the window is `sample_editor.ts`. The edits `gain`,
`silence` and `part` and the command `apply` are `daw-rs` only: Python's `daw.py` reads and writes
them and refuses to render a sample that has one.

**Consolidate** (Edit menu, on when the selected clips are audio clips) sends `consolidate clip=<ids>`:
the selected clips of one track become one new sample and one clip, as one Undo step. The render has
each clip's gain, fades, stretch and reverse, not the track's effects. Clips on more than one track,
and note clips, are refused with the reason. A right-click on a clip still deletes it (FL Studio); the clip menu below has Delete too. Line: `consolidateLine` in `model.ts`; command:
`docs/guide/clips.md`.

- Paste puts the copied clips at the playhead, snapped (Snap in the corner), keeping their places
  around the first one. Clips copied from one track go on the selected track: the plain track all
  selected clips are on, else the track they came from. Clips copied from several tracks keep
  their tracks. A track that is gone is left out. The clipboard stays in the app.
- Cut is Copy, then Delete. Delete with an automation point picked removes the point.
- Duplicate copies the clips right after the selection: one grid step past the end of the
  selection, or whole bars when the clips are longer than the step.
- Split at playhead splits the selected clips that play across the playhead, at the playhead
  exactly (note clips on quarter beats). Clips the playhead doesn't cross stay as they are.
- Loop selection sets the loop to the first bar the selected clips start in through the last bar
  they end in (never past the song's end). With no clips selected it loops the time selection.
- The shortcuts (Ctrl+X, C, V, D, E, A and Del) work unless the last click was in another panel.

The Edit menu's code is `edits` in `timeline.ts`; the lines come from `src/playlist/model.ts`
(`copyOf`, `pasteLines`, `duplicateLines`, `removeLines`, `splitLines`, `selectionLoop`).

**Track names:** M mutes. S solos, on the rows of outputs (tracks outside a group, groups and
returns); it is the mixer's solo, so both show the same. Double-click renames. The arrow folds a group. Drag a name up or down
to reorder (`track move`). Right-click for Add track, Rename, Mute, a color, Default color, Move
up, Move down and Delete track. The color is saved in the song (`track set <t> color=#rrggbb`); a
group's tracks take its color unless they have their own.

Right-click a plain track for **Freeze** (`track freeze <t>`) and **Bounce** (`track bounce <t>`).
While a track is frozen, the menu has **Unfreeze** (`track unfreeze <t>`), Bounce is off, the track's
clips are drawn faded and its mixer strip is dimmed like a muted strip. Edits to a frozen track are
refused until it is unfrozen. A frozen track plays a render of itself and its plugins and
instruments are not run.

**Groups:** a click on a track name picks the track (its name is highlighted); Ctrl-click adds or
removes one. Right-click a picked track for **Group**: the picked tracks and groups (not returns;
a track whose group is picked too stays in it) go into a new group named `group` (`group_2`, ...),
which feeds the group they all shared, else the master (`groupLines`: `group <g> <tracks...>`, and
`track set <g> group=<parent>`). Right-click a group for **Ungroup** (`ungroup <g>`: its tracks go
to where it fed, the group goes with its effects and lanes; a group used as a sidechain key
stays), and **Collapse** or **Expand** (as its arrow). Rename (double-click) renames a group; its
tracks follow. **Move to group** in a track's menu lists the groups it can go into (not the one it is in, itself or the groups under it; not for a return) and **No group** (`track set <t> group=<g>` or `group=none`, `groupTargets` and `moveToGroupLine`). Each is one batch, so one Undo step. Which groups are collapsed is kept per song
on this PC, not in the song. Esc clears the picked tracks.

**Ruler and sections:** a click in the ruler moves the playhead, and a drag makes a time
selection of those bars and loops them (**Whole song** in the top bar plays everything again).

**Time selection:** whole bars across every track, shown as a shaded band over the lanes. Esc
clears it. With no clips selected, the Edit menu works on it:

- **Delete time** (Ctrl+Del) takes the bars out and pulls everything after them left: clips (cut
  at the edges), automation, tempo changes, time signatures, markers, sections and pattern
  placements. The selection goes.
- **Insert time** (Ctrl+Insert) puts as many empty bars in before the selection and pushes
  everything from its first bar right.
- A tempo ramp keeps its start and end BPM: Insert time inside it makes it longer, Delete time
  inside it or across one end makes it shorter, and deleting all of it takes it out.
- **Split at selection** cuts every clip at both edges.
- **Copy** takes the clips in the bars, cut at the edges; **Cut** also takes them out; **Paste**
  puts them at the playhead as for copied clips (keeping their places from the selection's
  start). **Delete** takes the clips in the bars out and keeps the bars.
- **Play > Loop selection** loops it.

Each is one `time` command (`time delete 9 to 13`, `time insert 9 bars=4`, `time split`,
`time clear`; copy reads `time clips 9 to 13`, which changes nothing), so one Undo step. The
command is in docs/model.md, "Song time". The selection is whole bars: the commands keep the
bar grid after it, so tempo changes and signatures stay on bar lines. In the section strip, drag a section to move it, drag an edge to resize it,
double-click it to rename it and double-click an empty spot to add one. Right-click for Add
section, Rename, Loop and Delete section. Names use letters, digits, `_` and `-`. The tempo shows
in the top bar and the time signature (4/4) in the corner.

**Tempo, signature and marker row:** the row above the ruler shows each tempo change, time
signature and marker (`[[tempo]]`, `[[signature]]`, `[[marker]]`) at its bar. Double-click an
empty spot (or right-click) to add a tempo, a time signature or a marker at the nearest bar;
double-click an item to change it; right-click it for Change and Remove; drag it to another bar.
A tempo change's right-click menu also has Ramp (No ramp when it ramps), which turns the ramp on
or off at the same BPM. A click on a marker moves the playhead there. Each edit is one command
(`tempo 17 150`, `tempo 17 150 ramp`, `signature 9 7/8`, `marker 9 Drop`, `... off`,
`... move 9 to 13`), so one Undo step.

**Tempo and signatures in the playlist:** the playlist places everything in beats, so a 7/8 bar
is 3.5 beats wide and a tempo change keeps the bar widths. Bar lines, bar numbers, beat ticks,
the snap grid (it starts again at each bar line), clip places, drags, seek, loops, the playhead
and the piano roll's bar lines follow `src/playlist/timing.ts`, a copy of the model's
`music_model::timing` (checked against a table the model writes:
`editor/model/tests/timing_table.rs` -> `editor/tests/timing_table.json`). A song without
changes uses the old formulas. A sample plays at its own speed, so a clip that crosses a tempo change draws its waveform in pieces, one for each tempo, and its fades follow the tempo map.

**Drawing:** note clips show their notes; automation shows in lanes under its track (a hidden
lane shows as a line over the track); fades show as slopes in the clip's corners; a clip with gain
shows it after its name; a muted clip is grey and faded (`clip set ... mute`, which both renderers
leave out).

**Automation lanes:** every lane in the song shows as a row under its track, named by what it
moves (`Volume`, `Pan`, `2 eq gain` for effect 2's gain, `3 Surge XT Effects Mix` for a plugin
parameter). Right-click a track name for **Add lane**: a list with a search box of volume, pan,
each automatable parameter of the track's built-in effects (the `effect_params` command lists
them from `fx.rs`), then the parameters of its insert plugins and its instrument, hosted or
built-in (the `lane_params` command, from `music_model::commands::lane_params`; read-only
parameters are left out). **Show lanes** brings hidden ones back.
In a lane:

- Click to add a point there; drag a point to move it. Points snap to the grid in time (Alt for
  free) and stay between their neighbours, so the order holds.
- Right-click a point, or click it and press Delete, to remove it.
- Each segment between two different values has a small circle at its middle. Drag it up or
  down to bend the segment (a curve from -1 to 1; the middle follows the mouse). Alt-click it to
  switch hold on or off (the value stays until the next point, then jumps); right-click it for
  **Straight** and **Hold**. A filled circle is a bent or held segment. A point added inside a
  bent segment takes its curve.
- Right-click the lane's name for **Hide lane** and **Delete lane**.
- Volume uses the mixer fader's scale (0 dB at three quarters, -inf at the bottom); pan is
  linear; Hz parameters are on a log scale; others are linear over their range (a plugin
  parameter over the plugin's range, in whole steps for a stepped one).

Each edit sends one `automate <track> <param> <bar:value[~curve|~hold]> ... [fx=<n>|instrument]` line with the lane's whole
new point list (`automate ... off` when the last point goes), so it is one Undo step, saves to the
song file, and plays live from the next bar and in renders like the agent's edits. Opened and
hidden lanes are kept per song on this PC, not in the song. The logic is in
`src/playlist/automation.ts`.

**Automation clips:** a clip is a piece of automation placed on a lane, drawn as a box over the lane
with its own line (`automate clip ...`, `docs/model.md` "Automation clips"; inside the box it plays
instead of the lane). Shift+drag across a lane turns that range into a clip (Ctrl+Shift+drag draws
a new flat clip at the height pressed); on a lane with no points a Shift+drag also draws one. Drag
a clip to move it, Ctrl+drag to copy it, and drag it onto another lane row to give it that lane's
parameter. Drag an edge to trim it (Shift+drag an edge to stretch it, the points scale with it).
Right-click or Delete removes it. Each edit sends one `automate clip` line, so it is one Undo step.
A clip's target with no lane still gets a lane row.

The points inside a clip edit as a lane's do, with the same code: drag a point, drag a segment's
middle to bend it (Alt-click for hold, right-click for the menu), right-click or Delete removes a
point. Removing a clip's last point removes the clip. A point can't leave the clip's bars, and the
points past a trimmed edge stay. Because a press on the clip's body moves the clip, a new point is
added by pressing on the clip's line; on a lane a press anywhere adds one. A press looks in this
order: a point, a segment's middle, an edge, the line, the body. Ctrl and Shift skip the first
two and the line, so Ctrl+drag always copies and Shift+drag on an edge always stretches. One drag
is one `automate clip points` line, so it is one Undo step.

**Recording knob moves:** **Automation** in the top bar switches automation record on. While it
is on and the song plays, a mixer fader or pan, a channel rack volume or pan knob, or an instrument panel slider that is
held writes into its lane (touch: it
writes while held and stops on release; outside the bars it covered the lane keeps its old
values, and a new lane holds the value the control had when it was pressed). A MIDI-learned
control writes the same way until it rests. The moves are thinned (a point is left out when it
is within half a percent of the control's range of the line through the kept ones), and the
pass goes into the song as one `automate` line, so Undo takes the whole pass back. The position
is the live player's (playback = "rust"). The recorder is `core/src/autorec.rs`; the window's
side is `src/mixer/autorec.ts` and `src-tauri/src/autorec.rs`. Effect and plugin values have no
knob in the window, so they record only through MIDI learn.

**MIDI learn on a control:** right-click a mixer fader or pan, a rack volume or pan knob or an
instrument panel slider, then move a controller. The recording panel's learn list also offers
the track's effect values and its plugins' values. Same learn, same soft takeover
(`src/recording/midi.ts`, `learnControl`).

**LFO lanes:** `automate <track> <param> lfo <shape> <rate> ...` makes a lane that moves by
itself (song format in `tools/music/daw/song.py`). Both renderers and the live player turn it
into points from bar 1 to the end (`Lfo::points`), so they play the same values. Shapes: sine,
triangle, saw, square, random (a new value each cycle, held) and smooth (a new value each cycle,
reached by half a cosine: the engine's `Shape::Smooth`; only an LFO's points have that segment,
so a recorded pass over a smooth lane writes it as 16 straight pieces a cycle).

In the playlist an LFO lane draws its wave (the lane's name ends in `LFO`). Right-click the lane's
name for **LFO** (a lane of points becomes a sine a bar long around its first value, a quarter of
the range each way, 6 dB on volume, kept inside the range) or **Points** (an LFO lane becomes one
point at its center at bar 1). A click on an LFO lane, or **LFO settings** in its menu, opens its
settings: Shape, Rate (1/16 bar to 4 bars, or Hz with a speed box), Depth, Center and Phase. Each
change sends one `automate ... lfo` line (`lfoLine`, `lfoWith`, `lfoFrom` and `pointsFrom` in
`src/playlist/automation.ts`), so it is one Undo step; a number goes on Enter or when its box
loses focus. The wave the lane draws is `lfoValue`, the model's `Lfo::value_at_on` (the same
random values, bit for bit).

Lanes the editor shows but can't edit (grey name): plugin parameters whose plugin can't be read
(not installed) and lanes whose `fx` names the effect instead of numbering it.

**Files from Explorer:** while audio files or a `.mid` file are dragged over the playlist, a line
shows where they will land: at the snapped place on the track under the mouse, or below the last
track where a new track goes (`fileDropAt` in `playlist/model.ts`, from the webview's `enter`
and `over` drag events; their positions are physical pixels, divided by `devicePixelRatio`).
Drop audio files (WAV, MP3, FLAC, Ogg, AIFF) on the playlist and each
is copied into the project's `samples` folder and added as a song sample, as **Import audio**
does (`project::import_audio_lines`, the Tauri command `project_import_lines`). The first file's
clip goes on the track under the drop at the snapped place, the next ones on the plain tracks
below it, and past the last track each gets a new track named after its sample. A clip lasts its
sample, rounded up to the snap step. The `sample`, `track add` and `clip` lines go in one batch,
so the whole drop is one Undo step. A `.mid` file dropped on a track becomes a note clip from the
bar it was dropped in, as **Import MIDI file** does (`midi_import_file`; the track needs an
instrument). A drop anywhere else in the window works as before (audio is imported, a song
opens). The logic is `fileDropLines`, `dropLen` and `dropKind` in `src/playlist/model.ts`; the
drop handler is in `src/shell.ts` and `dropFilesOnTimeline` in `timeline.ts`. There is no marker
under the pointer while dragging files in yet.

**For other panels:** `dropOnTimeline(sampleRef, clientX, clientY, before = [])` in
`timeline.ts` (also `window.dropOnTimeline`) places a clip of a sample where it is dropped. It
returns `false` when the point is not over a plain track or the space under the last track.
Under the last track it adds a new track first. The clip starts at the snapped beat under the
mouse and lasts the sample's length, rounded up to the snap step. `before` holds command lines to
run first in the same batch (for example a `sample add`), so the drop is one Undo step.

**Not done:**

- The channel rack's "place at the playhead" bar still counts 4/4 bars at the song BPM.
- Moving one track into or out of an existing group from the playlist (`track set <t> group=`
  does it); a drag reorders only.
- Recording from effect knobs, built-in instrument knobs and plugin parameters on screen (the
  recorder takes them, `src/mixer/autorec.ts` `touch`, but only the mixer's faders and pans and
  MIDI-learned controls call it so far).
- An LFO's seed has no control in the playlist (`automate ... lfo ... seed=` sets it).
- Smooth (half-cosine) segments on drawn points: the song file's points have curve and hold
  only; the smooth LFO shape uses it.

**Tests:**

| File | Run | Covers |
|---|---|---|
| `tests/playlist.test.ts` | `npm test` | Snapping, hit-testing, drag math, names, note previews and the command lines of each gesture |
| `tests/clip_menu.test.ts` | `npm test` | The clip menu's items and the lines each sends |
| `tests/sample_editor.test.ts` | `npm test` | Selection and zoom maths, the edit each button sends, Apply's lines |
| `tests/playlist_model.test.ts` | `npm run test:model` | Runs those lines through `daw-rs` on a scratch copy of riddim_01 and checks the song file |
| `tests/pattern_clips.test.ts` | `npm run test:model` | Pattern clip gestures through `daw-rs`, a time copy, what the preview shows through trim and repeat, notes on and off a track |
| `tests/playlist_app.mjs` | `node tests/playlist_app.mjs [port]` | Drives the running app over WebView2's DevTools port; see the file's top comment |
| `model/tests/commands.rs` | `cargo test -p music-model` | `clip=` and `track move` |
| `core/src/session/tests.rs` (`a_user_batch_is_one_undo_step...`) | `cargo test -p music-editor-core` | A batch from the window is one undo step and one redo step; an agent's batch is not |
| `tests/playlist.test.ts` (paste, cut/split, loop selection, menu items) | `npm test` | The Edit menu's lines, the selected track, the bars of Loop selection, and that no Edit or Play item is switched off |
| `tests/playlist_model.test.ts` (Edit menu actions) | `npm run test:model` | Copy and paste onto another track, duplicate, cut and paste back, delete and split through `daw-rs`, each undone |
| `tests/automation.test.ts` (clip tests) | `npm test` | The lane a clip's target gets, a clip's window and path, the hit test (edges, later clip on top, a point before an edge before the line before the body), the point math with `offset` and a trimmed clip, trim keeps the points, stretch scales them, each `automate clip` line |
| `model/tests/commands.rs` (`automate_clip_*`) | `cargo test -p music-model --test commands automate_clip` | Every `automate clip` form, undo, errors, a lane's range made into a clip, `track rename`, the `fx` commands and `time` edits on clips |
| `core/tests/automation_edit.rs` (clip tests) | `cargo test -p music-editor-core --test automation_edit` | A clip drawn while playing and a moved clip with no lane: live equals the offline render, and the clip wins inside its bars |
| `tests/automation.test.ts` | `npm test` | Lane parameters (plugin ones too), values in a lane's height, point edits, curves (values at segment ends and middle, the bend a drag of the middle gives, the handle hit test), the picker's search and the `automate` line of each |
| `tests/playlist_model.test.ts` (automation test) | `npm run test:model` | Draw, move and delete points through `daw-rs`; undo and redo; an effect lane keeps its `fx` |
| `tests/playlist.test.ts` (Group test) | `npm test` | The tracks Group puts in a group, the group it feeds, returns left out, free names, the `ungroup` line |
| `tests/playlist_model.test.ts` (groups test) | `npm run test:model` | Group from tracks on the master and in a group, rename, ungroup, each undone, through `daw-rs` |
| `model/tests/commands.rs` (`ungroup_takes_tracks_out`) | `cargo test -p music-model --test commands ungroup` | `ungroup`: tracks to where the group fed, order kept, lanes go, errors, sidechain key, undo |
| `tests/automation.test.ts` (LFO tests) | `npm test` | LFO values against the model's numbers (each shape, phase, Hz, tempo changes), the `automate ... lfo` line, points to LFO and back, each setting of the LFO panel |
| `tests/playlist_model.test.ts` (LFO lanes test) | `npm run test:model` | Points to an LFO, each setting, undo and redo, back to points and Delete lane through `daw-rs` |
| `core/tests/automation_edit.rs` | `cargo test -p music-editor-core --test automation_edit` | An edited volume lane plays live from the next bar, matches the offline render, and drops the level from the right bar; a curved and held lane plays live as the offline render, and the render follows the shapes; an LFO lane (square and smooth) and a recorded fader pass play live as the offline render |
| `core/src/autorec.rs` (tests) | `cargo test -p music-editor-core --lib autorec` | Thinning a move to a few points within the tolerance, a pass keeping the lane outside it (new lane, loop jump), the recorder's `automate` line |
| `model/tests/commands.rs` (`automate_lfo_lanes`, `lfo_values_and_points`) | `cargo test -p music-model --test commands lfo` | `automate ... lfo` lines, replies, errors and undo; LFO values (phase, Hz against tempo, depth), the points of each shape, seeded random, smooth |
| `tests/autorec.test.ts` | `npm test` | The lane a control records into and the thinning tolerance |
| `tests/timesel.test.ts` | `npm test` | The bars a ruler drag selects, the `time` line of each action, the clipboard from `time clips`; delete, insert, split, clear, copy and paste through `daw-rs`, each undone |
| `tests/filedrop.test.ts` | `npm test` | What a drop from Explorer is, a dropped clip's length, which track each file lands on, and a two-file drop through `daw-rs` |
| `tests/crossfade.test.ts` | `npm test` | Which moves get a `clip crossfade` line (partial overlaps on the destination track, copies, no clip inside another), the fade curve's gain and power, a pasted clip keeping its curve, and the lines through `daw-rs` |
| `tests/takes.test.ts` | `npm test` | The take groups read from a song, the pick and comp lines, and those lines through `daw-rs` with undo |
| `model/tests/commands.rs` (`clip_take_*`, `a_clip_takes_*`, `a_comp_of_note_takes_*`) | `cargo test -p music-model --test commands take` | `take=` on a clip and in the song file, `clip take` list, pick and comp (pieces, mutes, seam fades, notes, undo, errors) |
| `engine/src/clip.rs` (`equal_power_crossfade_keeps_the_power`) | `cargo test -p music-engine equal_power` | An equal-power fade out and fade in over the same frames add to a power of 1; a straight fade dips |
| `model/tests/commands.rs` (`clip_crossfade_*`, `a_clips_fade_curve_*`) | `cargo test -p music-model --test commands crossfade` | `clip crossfade`: the pair, the fade lengths under tempo changes, undo, `fade_curve` in the song file, errors |
| `core/tests/live_player.rs` (`..._with_a_crossfade`) | `cargo test -p music-editor-core --test live_player crossfade` | Two overlapping looped clips with equal-power fades null live against offline across a tempo change, and differ from straight fades |
| `core/tests/midi_export.rs` | `cargo test -p music-editor-core --test midi_export` | MIDI export read back by MIDI import: the same notes (note clips, a pattern, cut clips), tempo steps for a ramp, signatures, markers, one track per song track, ranges |
| `model/tests/commands.rs` (`export_midi_*`) | `cargo test -p music-model --test commands export_midi` | `export midi`: the file, a range, a name with no extension, errors, the song file untouched |
| `songrender/tests/export_options.rs` | `cargo test -p music-songrender --test export_options` | WAV 16/24/float, FLAC and Ogg at 44.1/48/88.2/96 kHz read back (bits, rate, frames), resampled mix keeps tempo (shift test), dither noise floor measured (present with TPDF, absent off, not on 24-bit/float), MP3 bit rate and rate read from the frame headers, bad options refused with nothing written, default export hashes equal to the code before the options (taken again when the engine began to smooth a looped clip's seam; with that smoothing off the files are the ones from before) |
| `songrender/tests/export.rs` (`flac_*`, `ogg_*`) | `cargo test -p music-songrender --test export` | FLAC is the 24-bit WAV sample for sample (decoded with claxon), Ogg decodes (lewton) to the same length and within the measured error of the WAV (-38 dB under the signal on a render, -30 dB on loud noise), FLAC and Ogg stems, cancel |
| `core/src/backups/tests.rs`, `core/src/versions/tests.rs` (idle backup) | `cargo test -p music-editor-core backups` | Backups: copy, keep N, remove the oldest, no copy when nothing changed, a failure never stops the save and gives the error, open a backup with Undo, the idle timer in a repository and in a plain folder |
| `core/tests/consolidate.rs` | `cargo test -p music-editor-core --test consolidate` | `consolidate` on the Rust renderer: the new sample matches the clips on the track (gain, fades, reverse, stretch, start), the track's effect is not in it |
| `parity/rust_only/export_audio.txt`, `consolidate.txt`, `templates.txt` | `python daw/parity/parity.py --rust-only --only templates` | `export` errors, `consolidate` and `template` through `daw-rs`, then the Python twin reads and writes the songs back unchanged and refuses to render what it can't |
| `tests/stretch.test.ts` | `npm test` | Shift-drag stretch: the snapped edge, the stretch under tempo changes and signatures, the `clip stretch` line, the clip's stretch text, a stretch through `daw-rs` and its undo; where the drop marker for files from Explorer shows |
| `tests/snap.test.ts` | `npm test` | Every playlist snap value on its grid, through tempo changes, ramps and signatures; move, trim, paint, split, duplicate, ruler and loop; triplet places saved to the song file and read back without drift |
| `tests/chords.test.ts` | `npm test` | Every chord type, inversions up and down, riffs saved and stamped (in a key and out), and each action's lines through `daw-rs` as one undo step |
| `model/tests/commands.rs` (`clip_stretch_*`) | `cargo test -p music-model --test commands clip_stretch` | `clip stretch` to and from: length, stretch, start, bar-long clips, tempo changes, signatures, errors, undo; the `stretch` key in the song file |
| `core/tests/live_player.rs` (`..._with_stretched_clips`) | `cargo test -p music-editor-core --test live_player stretched` | Three clips of one sample at different stretches (one after a tempo change) null live against offline |
| `tests/warp.test.ts` | `npm test` | Clip warp on the page: the map, a marker's range, the lines it sends, pasted keys, the waveform following the markers, one undo step per line through the Rust model. |
| `model/tests/commands.rs` (`clip_warp_*`, `clip_set_transpose_*`, `a_warped_clip_*`) | `cargo test -p music-model --test commands clip_warp` | `clip warp` forms, turning `stretch` and `pitch` into tempo and `transpose`, marker limits, split, stretch, undo, and the file reading back to the same text. |
| `core/tests/live_clip_warp.rs` | `cargo test --release -p music-editor-core --test live_clip_warp` | Measured from the render: bursts land on their marked beats, a clip keeps its beats through a tempo change and a ramp, `transpose` moves the frequency and keeps the length; the live player equals the offline render to the sample. |
| `core/tests/live_master_gain.rs` | `cargo test --release -p music-editor-core --test live_master_gain` | The master gain limit: a sparse song and a very quiet song stop at +24 dB, a silent song and one under the loudness gate stay at 0 dB; each plays live as it renders offline. |
| `parity/rust_only/clip_warp.txt` | `python daw/parity/parity.py --rust-only --only clip_warp` | `clip warp` output and errors, `help clip`, and the Python renderer's refusal. |
| `model/tests/commands.rs` (`time_*`) | `cargo test -p music-model --test commands time_` | `time delete`, `insert`, `split`, `clear` and `clips`: clips cut at the edges, automation, tempo changes, signatures, markers, sections; errors; one undo step |

### The mixer view

**View > Mixer** (F9) shows a strip for each track, group and return in song order (a group's
tracks under it), the returns after the tracks, and the master at the right. A strip has the color
of its timeline row.

A strip has, top to bottom:

| Part | Does |
|---|---|
| Name | The track's name |
| Instrument | What the track plays. The synth shows a small picture of oscillator A's wave in the track's color, with the values the track plays now, above a row with **Synth** and the preset. The drum sampler shows **Drums**, the sampler **Sampler** and its sample, a plugin its name. Click it: the synth opens its window (or brings it up), a plugin opens its own window, the drum sampler and the sampler open the instrument panel under the slot. The slot of a synth whose window is open is lit. A track that plays samples, a layer track, a group and a return have no slot; their strips keep the same room empty, so the parts below line up. It follows the song (a preset or instrument change, undo, the agent). |
| Inserts | The effect chain. Click an effect to bypass it (a dimmed effect is bypassed), drag it to another place in the chain, right-click it to remove it. **+** adds an effect from the model's list (`fx list`). |
| Sends | One row per send: the target, a **Pre** button and the level. Drag to change the level, double-click for -10 dB, right-click to remove the send. **Pre** (lit when on) takes the send before the fader; one click, one undo step. **+** adds a send to any other track that doesn't feed back into this one and that this track doesn't send to yet. |
| Stereo | Stereo separation, -100% (mono) to +100% (wider). Drag to change it, double-click for 0. Automatable. |
| Key | One list per comp, gate, and plugin on the strip: the track that keys it, or no key. |
| Outputs | One button per plugin on the strip: turns on the plugin's extra output strips. |
| Ø | Flips the polarity. Automatable. |
| Output | Master or a group (`track set <t> group=`). A track can't go to itself or to a group below it, and a return always feeds the master. |
| Sidechain | The track that ducks this one, or none. Changing the key keeps the depth, attack and release the track has. With a key, Depth (0 to 48 dB), Attack (0.1 to 100 ms) and Release (5 to 2000 ms) show under it: drag to change, double-click for the default (6 dB, 1 ms, 120 ms). |
| Pan | Drag; double-click for center; a small hold at center. |
| Fader | In dB, -inf at the bottom, 0 dB at three quarters of the way up, +6 dB at the top. Double-click for 0 dB. Hold Ctrl while dragging to move a tenth as far. |
| Meter | The peak of the strip's sound, with a hold line. A red mark shows it went over 0 dB; click the meter to clear it. |
| M, S | Mute (`track set <t> mute`) and solo. |

The master strip has a peak meter and the loudness of the output (momentary LUFS, a 400 ms window,
BS.1770 weighting). Its fader is the listening volume: how loud the speakers play, -inf at the
bottom to +6 dB at the top, 0 dB as the song is (double-click for 0 dB, same scale as the other
faders). It is for listening only: the song has no master volume, so it sends no command, makes no
undo step and isn't in renders or exports. The window sends it as `invoke('listen_volume', { db })`;
`editor_core::output` applies it after the test taps and keeps the sound inside full scale. The
level glides in dB to each new value, as the faders do (`smooth::Glide`), so a drag makes no
zipper noise and a single move takes 30 ms. The level is kept on this PC (`localStorage`,
`master.listen_db`) and set again at start.

**What each gesture sends.** Every change is a command line sent through `edit` as one batch
(`who` = user), so it is one undo step and shows in **Changes**:

| Gesture | Command |
|---|---|
| Fader | `track set <t> vol=<dB>` |
| Pan | `track set <t> pan=<-1 to 1>` |
| Mute | `track set <t> mute` or `unmute` |
| Output | `track set <t> group=<group>` or `group=none` |
| Send level, new send, remove send | `send <t> <target> <dB>` or `off` (a level keeps the send's pre or post mode) |
| Pre button | `send <t> <target> pre` or `post` |
| Ø button | `track set <t> polarity=on` or `off` |
| Stereo drag | `track set <t> stereo=<percent>` |
| Key list | `fx <t> key <n\|instrument> <track>` or `off`. Not shown for a built-in instrument, which has no side-chain input |
| Outputs button | `outputs <t> <n\|instrument> on` or `off` |
| Sidechain, depth, attack, release | `sidechain <t> from <key> [depth= attack= release=]`, or `sidechain <t> off` |
| Add, remove effect | `fx <t> add <effect>`, `fx <t> remove <n>` |
| Bypass, enable | `fx <t> bypass <n>`, `fx <t> enable <n>` |
| Reorder | `fx <t> move <n> to <n>` |

A fader or pan drag is heard while you drag it: the page tells the player the value (`preview`),
which applies it to the output without touching the song. The engine glides the fader or pan to
each value (at least 30 ms), so the drag makes no zipper noise. On mouse-up the page sends the
one command and stops the preview. A drag that ends where it started sends nothing.

**Meters are real.** The player's mixer holds one atomic per output and one for the master. The
audio thread raises it with the loudest sample of each block and the page reads and clears it
(`levels`, about 20 times a second while the mixer shows). Each window that asks gets every peak
since its own last call, so the mixer and a synth window can both show levels (`merge_levels` in
`editor/src-tauri/src/mixer.rs`). The master's peak is taken after the
limiter, so it is what reaches the speakers. A strip with no output of its own has no meter.

**Pop-ups.** Every pop-up menu and pop-up panel (the menus, the rack's row menu, the instrument panel,
the mixer's pick lists and the knob panel) goes on screen through `src/popup.ts`, which puts it in the
browser's top layer. It sits above every panel and window of the page whatever their `z-index`, so a
click on it never reaches the panel under it.

**Limits.** The player mixes the top-level outputs only: a group, a return, and a track outside a
group (part 2). So a track inside a group has no meter and no solo; its sound is in the group's
meter. Mute, volume and pan of such a track change the song and re-render the group. Solo is for
listening only and isn't in the song file; it holds until you clear it or the track goes.

Code: `editor/src/mixer/model.ts` (strip order, fader taper, meter behavior, the instrument slot
and the command lines; tested by `editor/tests/mixer.test.ts`), `editor/src/mixer/mixer.ts` and
`mixer.css` (the panel), `editor/src/mixer/synthwins.ts` (which synth windows are open),
`editor/src-tauri/src/mixer.rs` (`levels`, `solo`, `preview`, `preview_clear`, `effect_names`),
and in `editor/core`: `mixer.rs` (meters), `loudness.rs` (momentary loudness) and `engine.rs`
(solo and preview in `gains_for`).

#### Effect and plugin knobs

The arrow on an insert opens its values as knobs. The channel rack's instrument panel shows a
plugin instrument's values the same way. A built-in effect shows its number values as knobs and
its choices (eq and filter mode, a tremolo's shape) as lists. A step gate's pattern is a line of `x` and `-` above its knobs; a pattern that isn't 1 to 32 of those characters is outlined and not sent. A hosted plugin shows every value that isn't
read-only, one group at a time, as the song sets it, else as the playing plugin has it, else its
default; a knob the song doesn't set has a grey pointer.

| Gesture | Command |
|---|---|
| Drag (Shift: a fifth as fast), on release | `fx <t> set <n> <name>=<value>`, a plugin's by id: `fx <t> set <n\|instrument> <id>=<value>` |
| Double-click | An effect value back to its default; a plugin value out of the song (`<id>=default`) |
| Right-click | MIDI learn for that value |

While automation record is on and the song plays, a knob with a lane (every plugin value, and the
effect values `automate` takes) records into its lane instead, as the rack knobs do.

An on/off value is a switch, not a knob. The effect table (`editor/model/src/fx.rs`, `P.switch`, set by
`sw(...)`) marks them; `knob_params` sends `switch: true` and the page does not guess from the range.
They are the multiband `bN_solo` and `bN_bypass`, the splitter `bN_mute`, the pitchfix `note_*` and the
eq `bN_on`. The panel shows them as buttons under the knobs, in a row for each word before the first `_`
in the name (`b1`, `b2` and so on; `note` is one row of 12; a name with no `_` is a row of its own). A
click sends one `fx <t> set <n> <name>=1` (or `=0`), which is one undo step; with automation record
on, the click records into the value's lane like a knob does. The switches are in
`editor/src/mixer/knobs_model.ts` (`effectSwitches`, `switchLine`, `switchLane`).

The **spectrum** effect shows its bands above the knobs: 64 bars from 20 Hz to 20 kHz, 0 dB at the
top and `floor` at the bottom. The display reads the playing sound only; it changes nothing in the
song. It reads the engine the way the meters do: the page polls the `spectrum` command
(`editor/src-tauri/src/mixer.rs`) every 50 ms with the track and the effect's place, and the
command returns the 64 levels in dB and an update count (null when the song isn't playing that
effect). The effect writes the levels into a row of atomics (`Device::tap`), which
`editor/songrender/src/taps.rs` keeps by track and place while the live engine maps the song; the
audio thread never waits for a read. Tests: `editor/dsp/tests/spectrum.rs`,
`editor/core/tests/live_engine_fx.rs` and `editor/tests/knobs.test.ts`.


#### The eq graph

An `eq` effect opens as a graph instead of knobs. The curve is the eq's response, 20 Hz to
20 kHz on a log axis, -30 to +12 dB. Each band that is in use has a handle on the curve; a band
that is off is drawn hollow.

| Gesture | Command |
|---|---|
| Drag a handle | `eq <t> set <band> freq=<f> gain=<g> [fx=<n>]`, one command when the drag ends (one undo step); a cut or notch moves in frequency only |
| Wheel on a handle | `eq <t> set <band> q=<q>`, sent 300 ms after the last tick |
| Click on empty space | `eq <t> add <mode> <f> <g>`: a bell at that frequency and gain, in the first band not in use; "All 8 bands are in use" when there is none |
| Type list in the bar | `eq <t> set <band> mode=<mode>` |
| Slope list (a cut) | `eq <t> set <band> slope=<12\|24\|48>`; a band that has 36 shows 36 |
| On and Off | `eq <t> on <band>`, `eq <t> off <band>` |
| Remove, or Delete on the selected band | `eq <t> remove <band>` |

While automation record is on and the song plays, a drag records the band's frequency and gain
into their lanes instead (`b3_freq`, `b3_gain`; band 1 is `freq`, `gain`).

The spectrum of the track's first `spectrum` effect is drawn behind the curve, polled the way the
spectrum effect polls it (above). A track with no `spectrum` effect shows the grid only.

The gain axis shows 30 dB below flat to 24 dB above, because the eq's gain range is -24 to +18 dB on
every band (the Python renderer plays at most +3 dB and refuses a song with more: render with the
Rust engine or the editor). The curve is computed in `editor/src/mixer/eq_model.ts` (no DOM), from
the same band maths as the engine: the test `editor/tests/eq.test.ts` compares it with the
response `editor/dsp/tests/eq.rs` measures from the real device (17 settings, 41 frequencies,
fixture `editor/tests/eq_response.json`; the largest difference is 0.001 dB). The canvas is
`editor/src/mixer/eq_panel.ts`, opened from `knobs.ts`. Colours come from `C.*`.
Tests: `editor/tests/eq.test.ts` (curve, geometry, hit testing, command lines) and
`editor/dsp/tests/eq.rs`.

#### Plugin presets

A hosted plugin that reports presets has a preset bar at the top of its knobs, on an insert and in
the instrument panel. The bar shows the preset the plugin's state came from, so undo and redo
show the right name (**Presets** when no preset made that state); a click opens the list. A plugin that reports none has no bar and no message.

- **Choosing** a preset is one command, `fx <t> set <n|instrument> preset=<name>`, so one undo
  step. The command stores the plugin's whole state in a state file beside the song, as a preset
  load always has (`preset_state` of the `Plugins` seam).
- **Search** (a box over the list) and **previous/next** (‹ and › beside the name) show
  from 12 presets on. A search needs every word in the name, in any case; previous and next go
  through the presets the search shows and wrap round.
- **Favourites**: the star on a row keeps that preset at the top of the plugin's list. Stars are in
  the app's settings, not in the song: `[preset_favourites]` in settings.toml, plugin id = list of
  preset names (`editor_core::settings::favourites` and `set_favourite`). Stars are per plugin; the
  Python and Rust settings readers accept the table.
- **Sources**: the host reads VST3 `.vstpreset` files from the standard folders
  (`Documents\VST3 Presets`, `ProgramData\VST3 Presets`, `AppData\VST3 Presets`, each as
  `<vendor>\<plugin>`) and the bundle's own `Contents\Resources\Presets`, and Surge XT's factory
  patches (`.fxp`). The host does not read VST3 program lists or CLAP preset discovery, so a plugin
  that offers presets only that way has no bar.

The page asks `plugin_presets` (names and stars) and `plugin_favourite` (star on or off); the
files are `editor/src/mixer/presets.ts` (the bar), `presets_model.ts` (order, search, step, the
command line) and `editor/src-tauri/src/mixer.rs`. Tests: `editor/tests/presets.test.ts`,
`preset_list` in `editor/src-tauri/src/plugwin.rs`, the settings test in `editor/core`, and with
the installed Surge XT `songrender/tests/real_presets.rs` (`--ignored`).

#### Plugin windows

**Plugin window** in a hosted plugin's knobs opens the plugin's own editor in a window of the app
(one per plugin; a second click brings it up). The plugin host puts the editor inside that window
(`PluginHandle::open_editor` with the window's HWND); each window has its own thread that made it
and handles its messages while the host's open and close calls run. The window follows the
editor's size: its client area is the editor's size exactly, sized for the window's own DPI, and
the whole window stays inside the monitor's work area. A plugin that can resize is asked for a size
that fits; a plugin that can't fit goes to the work area's top-left corner. The plugin host is per-monitor DPI
aware (`editor/plughost/music-plughost.manifest`), and the editor gets the window's DPI as its
scale (VST3 `setContentScaleFactor`, CLAP `set_scale`). When the window moves to a monitor with
another scale, the editor gets the new scale and the window fits itself again. When the live player launches the plugin again (a song change), the editor opens
again in the same window; if the plugin doesn't come back within 10 seconds, the window closes.
When the plugin crashes and is started again, the editor opens again in the same window; when it
crashes too often and stays silent, the window closes.
A plugin with no editor gives its error in the status line.

When the window closes, what was changed in the editor goes into the song as one command, one undo
step: `fx <t> set <n|instrument> state=<file> <id>=<value> ...`. The values are the ones that
differ from when the editor opened (read-only and hidden ones left out). The state file holds the
plugin's whole state as it saves it, written beside the song as a preset load writes it, and only
when the state differs from when the editor opened. Changes made in the editor are written when
the window closes only: if the plugin is launched again while its window is open, those changes
are lost and the editor shows the song's values. Opened by a test run (`MUSIC_EDITOR_WINDOW`
set), the window opens beside the app's window without taking focus.

Code: `editor/src/mixer/knobs_model.ts` (knob ranges, text, drag and command lines; tested by
`editor/tests/knobs.test.ts`), `knobs.ts` and `knobs.css` (the knobs), `editor/src-tauri/src/mixer.rs`
(`knob_params`), `editor/src-tauri/src/plugwin.rs` (the window), and in `editor/songrender`:
`plugins.rs` (`live`, `editor_start`, `editor_changes`; tested by `tests/plugin_window.rs`).

#### Synth window

A track that plays the built-in synth has a window of its own that looks like a piece of
equipment: wooden sides, a black panel printed in cream, knobs, toggle switches, screens and a
keyboard. Every synth parameter has one control on it (the retired pitch bend and mod wheel ids
128 and 129 have none; the wheels are live controls). The window's label is `synth-<n>`; it
shows only the synth, and the app's keys (undo, play, save and the rest) work in it as in a panel
window. The window asks `synth_window_track` for its track. When the track is renamed, the window
goes on with the new name (`renamedTo` finds it by its place in the track list, then
`synth_window_retrack {track}`); when the track is deleted or plays something else, it closes.

The screen is drawn at 1180 px wide and scaled as a whole to fit the window, centred, so it reads
the same from half size to double size. From the top:

- **Head**: the track's name on a label strip in its colour; the preset with previous and next
  arrows (they go round, Default first) and a click on the name for the list; a readout that shows
  the name and value of the control under the pointer or being turned; the track's output meter.
- **Osc A, B, C**: on and random phase switches; a screen with the wave (the classic shape, or
  the wavetable as a stack of its frames with the frame at the position lit); mode, shape, table and
  FM source; octave, semitones, fine, level, pan, FM amount, position, pulse width, unison, detune,
  spread and phase. Controls that do nothing in the current setting are dimmed (the shape in
  wavetable mode, the table and position in classic mode, the pulse width away from the square, the
  FM amount with no source); an oscillator that is off has a dim screen.
- **Sub, noise**: the sub and noise as they add up over a few cycles; octave, shape, level, noise
  level and colour.
- **Filter 1, Filter 2**: type in the header; the response curve of the filter as the engine runs
  it (cutoff and resonance; drive is not drawn); the knobs; Filter 2 also has the routing.
- **Shaper**: type in the header; the transfer curve with drive and mix.
- **Amp**: the track's output level with its held peak; gain, pan and velocity to level.
- **Voice**: the voice count as bars (one in mono); mono, legato, glide only when legato and MPE
  switches; voices, glide, bend range, velocity to cutoff, tune and MPE bend range.
- **Envelope**: Amp, 2 and 3 switches pick which envelope the screen and knobs show. The four
  handles on the screen move attack, decay and sustain, sustain, and release.
- **LFO 1, LFO 2**: the shape with a dot moving at the LFO's rate (the rate knob, or the synced
  rate at the song's tempo where the playhead is); shape, sync, rate, phase and retrigger.
- **Modulation**: the 8 slots, each a source, a target and a two-sided amount bar. A slot with no
  source or no target is dimmed.
- **Keyboard and wheels**: C2 to C7. A click plays the key on the track (lower on the key is
  louder); dragging across the keys plays each key reached; held keys light up. The pitch wheel
  springs back to the middle when let go; the mod wheel stays where it is left.

How controls behave:

- A knob turns by dragging up or down (200 px for the whole turn; Ctrl turns it ten times finer).
  Envelope times and glide turn on a cube curve so short times get most of the turn; cutoff and
  LFO rate turn on a log scale. The wheel steps a stepped value by one and anything else by 1% of
  the turn (0.2% with Ctrl), and sends the change when the wheel rests for 0.4 seconds.
- A double click sends the default. A right click starts MIDI learn for the control.
- On and off values are toggle switches; choices are readout windows that open a list; mod amounts
  are bars dragged left or right (the bar is the whole range; Ctrl is finer).
- While a control moves, the engine plays the new value at once (`instrument_preview`, about 60
  a second); when it is let go, the change goes into the song as one command batch, one undo step:
  `fx <track> set instrument <param>=<value>` (an envelope handle that moves two values sends both
  lines in one batch). Automation recording takes the move instead when it is armed, as in the
  instrument panel. A change that fails shows its error in the readout and plays the song's value
  again.
- The window follows the song: changes from the agent, undo or the instrument panel show at once,
  except on a control being held. When the track is deleted or stops playing the built-in synth,
  the window closes.
- The trace, knob pointers and lights take the track's colour as the playlist shows it. The
  equipment's own colours are the same in both themes.

Commands the window uses: `synth_window_track` (its track, or null), `song` and `state` (polled
every 250 ms), `builtin_instrument` (the parameters and a preset's values), `synth_tables` (the
wavetables' frames, read once), `edit`, `instrument_preview {track, id, value}`, `levels` (every
50 ms; a track with no level of its own shows nothing), `audition_key {track, key, velocity, on}`
and `audition_control {track, kind, value}` (`kind` is `bend`, -1 to 1, or `wheel`, 0 to 1).

Code: `editor/src/synth/synth_model.ts` (the layout, which control each parameter gets, knob maths,
the filter, shaper, envelope and LFO curves, the keyboard and wheels, the track colour, the command
lines), `wave.ts` (oscillator waves and the wavetables, shared with the mixer's instrument slot),
`synth.ts` (the window), `skin.ts` (the equipment colours, as CSS variables) and `synth.css`;
`editor/src/popmode.ts` (`SYNTH`). Tests: `editor/tests/synth.test.ts` with the parameter list in
`editor/tests/synth_params.ts`.

### Recording

The top bar has a Record button (red dot) and an **Input** button that opens the recording
panel. Recording needs the live engine (`playback = "rust"`) and a project folder (the takes go
in its `samples` folder).

The panel:

- **Track**: the plain track to record on (arming). Groups and returns are not listed.
- **Input** and **Channels**: the input device (the Windows default first) and one channel or a
  stereo pair (`1`, `2`, `1-2`). The panel remembers the pick for each track of the song and
  opens it when you pick the track.
- **Monitor**: hear the input through the app, after the device's latency.
- **Metronome**: a click on every beat while the song plays. **Count-in**: off, 1 or 2 bars
  before the take; the count-in clicks even with the metronome off.
- **Loop** with bars (`5-8`): the transport loops over those bars and every pass is a take.
- **Punch** with bars: only those bars are recorded; the music starts a bar earlier.
- **Offset**: a manual latency offset in milliseconds, added to what the device reports.
- A level meter, the input's name, rate and the latency the next take uses, and the last error.
- **Cancel take**.
- A close button (×). Esc closes the panel too, whatever has the focus. Closing it does not touch
  a take that is going; the Record button stays lit.

Record (button, R, or Play > Record) starts a take from the bar the playhead is in (from the
loop's first bar with Loop on). It needs no setup: with no input open it opens the default one.
If no track is ready, the take goes on the first that fits: the track picked in the panel if it
can take a recording; an audio track named `vocals`; the first audio track with no clips; or a new
track named `vocals` (`vocals_2` and so on if that name is taken). A new track is added with the
take, so it appears when the take ends, Undo removes both in one step, and a canceled take leaves
the song as it was.

Record again, or Space, stops the take and keeps it, also in the count-in (where nothing has been
recorded yet). With the panel closed, Esc or Cancel take stops and keeps nothing: the song stays as
it was and the partial file is deleted.

When a take session ends, its files are complete and the app adds them to the song in one batch
through the same command path as every hand edit (`edit`): a song sample for each file (`samples/<track>_rec<n>_take001.wav`) and a clip on the track where
the take starts, with no fades. With loop passes the last pass plays and the earlier ones are
muted clips under it. The song changes only then; nothing is written to it while recording.
The window's edit batch is one undo step, so one Undo removes the take: the clip and its sample.

An input that can't open (Windows privacy settings block it, or there is no microphone) opens the
panel with a short message; the panel closes as always and the app stays usable. An input that stops sending sound during a take (unplugged) ends the session: the take is
not kept, the panel says so, and the song keeps playing.

Code: `editor/src/recording/record.ts` (the panel), `editor/src/recording/model.ts` (channel
choices, bar ranges, start arguments; tested by `editor/tests/recording.test.ts`),
`editor/src-tauri/src/record.rs` (the `rec_*` commands and the thread that adds finished takes)
and `editor/core/src/recording.rs` (see docs/recording.md, "In the app").

### Plugin manager

**Settings > Plugins** (`editor/src/settings/folders.ts`, `model.ts`) holds:

- **Folders.** The standard VST3 and CLAP folders are shown first and can't be removed. **Add
  folder** picks another folder, and each added folder has a remove button. The list is `plugin_folders`
  in `settings.toml`; the scan searches the standard folders, these, and the copies inside the
  tools folder.
- **Rescan** scans again, retrying the files that failed before. A bar shows how many files are
  done, and the file now being read. A plugin that crashes or hangs the scan costs one scan
  process (`docs/plughost.md`, "Scanner"); the scan goes on with the next file, and the app
  stays up. Failed files appear under the bar as they happen, each with the reason, and stay in
  the list afterward.
- **The list.** One row per plugin: name, vendor, format (`VST3` or `CLAP`), and **Works**,
  **Blocked** or **Failed**. The search box keeps the rows whose name, vendor, format, kind or failure
  reason has every word typed.
- **Block** and **Unblock** edit `blocked_plugins` in `settings.toml` (a list of plugin ids). A
  blocked plugin isn't offered in the plugin picker or the browser's Plugins section, can't be
  loaded, and isn't listed for the agent. The block holds in the backend, not the page:
  `browser_plugins` returns only the plugins that aren't blocked, and `songrender::plugins`
  refuses a blocked id when it lists, looks up or loads a plugin, reading the settings file each
  time, so a change counts at once. A song that uses a blocked plugin opens, and the render says
  `track lead: plugin "Name" (vst3): is blocked (blocked in Settings > Plugins); it plays
  silence`. Unblocking brings the sound back.

The agent can list plugins (`plugins`) and never gets a blocked one. It has no tool or command
that changes `blocked_plugins` or `plugin_folders` (`plugin_block` and the folder list are page
commands), and `tests` in `core/src/builtin/tests.rs` fail when a tool named for settings, folders
or blocking appears. Tauri: `browser_plugins` (with `rescan` and `retry`), `plugin_block`, and
the `plugin-scan` and `browser-plugins` events (`editor/src-tauri/src/browser.rs`). Tests:
`editor/tests/settings.test.ts`, `plughost/tests/scanner.rs` (a scan that survives a crash),
`songrender/tests/plugin_folders.rs` (the folder list is saved and used),
`songrender/tests/plugin_block.rs`, and the settings tests in `core/src/settings.rs`.

### Undo history

**View > Undo history** (F8, `view.history` in the shortcut table) opens a panel on the right with
every step of the open song's undo history, oldest first: the name of the change (its command
line, or "A change" when it has none), who made it (**You** or **Agent claude**, in the accent
colour), and the time. The first row is **Start**, the oldest state kept. The row the song is at
is marked; rows after it are dimmed, and a click on one is a redo.

- **A click** on a row takes the song to that state as one command, `undo n` or `redo n`, run as
  the user like Edit > Undo, so it is one operation, the agent sees it in `changes`, and Ctrl+Z
  and Ctrl+Y go on from there. Up and Down in the list go one step. The same row does nothing.
- **It updates** by itself: the panel reads the list twice a second while it is shown, so the
  agent's edits and yours appear. It draws only when the list changed, and a list scrolled up by
  hand stays where it is.
- **Names** come from `.history/labels/` (`docs/model.md`, "Undo steps and the block list"). A
  gesture from the window that holds several commands is one step, named after its first command
  and `and N more`. The window joins a gesture's steps before it reports the batch as done, so
  the panel never shows the steps apart. A batch that holds `undo` or `redo` is not joined: `redo
  3` puts three steps back into the history, and each stays.

Files: `editor/src/history/panel.ts` (the panel), `model.ts` (rows, names, keys; no DOM),
`editor/core/src/undo.rs` (`list`, `goto`), `editor/src-tauri/src/undo.rs` (`undo_history`,
`undo_goto`). Tests: `editor/tests/history.test.ts`, `editor/core/src/undo.rs`,
`editor/model/tests/undo_steps.rs`.

### Shortcuts, themes and panel windows

**Shortcuts.** Edit > Settings > Shortcuts lists every command by area (File, Edit, View, Play,
Agent, Help, Timeline, Piano roll, Sound slices, Browser, Recording, Sample editor). Click a key, press the new
one. **None** takes the key off, **Reset** puts one back, **Reset all** puts all back. A key that
another command has where both would work (the app's commands work everywhere, a panel's only
in that panel) is refused with the name of the command, and **Swap** gives the two commands each
other's key. A swap that would clash somewhere else is refused whole. Keys the window keeps
(reload, print, find, back) can't be used. Only changed keys are saved, in `settings.toml`:

```toml
[shortcuts]
"timeline.draw" = "B"
"file.new" = ""        # no key
```

All key handling goes through one table, `editor/src/shortcuts_model.ts` (the commands, their
default keys, the rules), and `commandFor(event, scope)` in `editor/src/shortcuts.ts`. The menus
show the key the table has now; tool tips follow it too. **Typing in a text box never runs a
command:** a letter, digit, sign or editing key goes to the box whatever it is bound to, and so
do the box's own Ctrl keys (Ctrl+A, C, V, X, Z, Y). Function keys, Esc and the other Ctrl keys
still reach the commands. Nothing answers while the settings window, the wizard, a dialog (for a
panel's keys) or the key capture of the Shortcuts page has the keys.

Keys that stay as they are, because they are not commands: Enter, Esc and the arrows inside
dialogs, popups, lists and the browser tree; typing keys in text boxes; Alt and Alt+letter for
the menus and the arrows inside an open menu; the sign-in terminal gets every key. Edit >
Select all and Delete also work in the piano roll and the slice view (they act on notes and
slices there).

**Themes.** Edit > Settings > Theme: **Dark** or **Light**, and an accent colour (**Reset**
returns to the theme's own). Kept in `settings.toml` (`[theme] mode = "light"`,
`accent = "#aa33cc"`); the last choice is also cached in the page's local storage so the first
paint is right. Every style sheet reads colours from CSS variables (`var(--page)`); the canvases
(playlist, piano roll, channel rack, mixer meters, slice view) read `C.page` from
`editor/src/theme.ts`, which follows the same values. The colours and the accent shades are in
`editor/src/theme_model.ts` (`PALETTE`: dark and light value of each name). The track colours
(`PALETTE` lists in the mixer, rack and playlist, the change log's agent colours) are song data
and the same in both themes. A new style sheet or canvas must use these names; the tests fail on
a colour written into a style sheet (`editor/tests/theme.test.ts`).

**Synth windows.** View > Synth windows (F12) hides every synth window, or shows them all again;
it has a check mark while they are shown and is off while no synth window is open. It calls
`synth_windows_show` with no value (a toggle). The main window keeps the list of open synth
windows from `synth_windows` at start and the `synth-windows` event (`editor/src/mixer/synthwins.ts`).

**Panel windows.** View > Mixer in own window (and Channel rack, Piano roll) moves the panel
to a window of its own; the same item, or closing the window, puts it back. The window loads the
same page with the label `pop-<panel>` (`editor/src/popmode.ts`), which shows that panel alone
(`editor/src/layout.ts`), and reads the song from Rust like the main window, so it follows
edits, the agent and undo. The app's keys work there (Ctrl+Z, Space, F-keys) except the menus.
The piano roll shows the clip opened in the main window (events `piano-ref`, `pop-ready`).
The panel must not be the main panel of the layout. Where a window was is kept in
`settings.toml` (`[windows.mixer] x, y, w, h` in physical pixels, checked against the monitors
when opened); a window with no saved place opens 60 px down and right of the main window, each
panel (mixer, rack, piano roll) another 50 px further, so they don't cover each other. A run with `MUSIC_EDITOR_WINDOW` set opens the window beside the main window
without taking the focus. Closing the main window closes the panel windows. Code:
`editor/src-tauri/src/panels.rs` (`panel_pop`, `panel_back`, the place saving and the
`panel-closed` event), `editor/src/popout.ts`.

Settings keys: `[shortcuts]`, `[theme]` and `[windows.<panel>]` are read and written by
`editor/core/src/settings.rs`; `editor/model/src/settings.rs` and `tools/music/settings.py`
accept them. Tests: `editor/tests/shortcuts.test.ts`, `editor/tests/theme.test.ts` and the settings
tests in `core/src/settings.rs`.

## 12. General from the start

The editor has no Paperwing paths or sounds built in.

- The library indexes any folder of samples you add in settings, beside the default `TOOLS/libs`.
  Folder and file names give the first tags; the analysis gives the rest. **Rescan** and the
  agent's `rescan_samples` run in the app (`editor/core/src/samples_scan.rs`, `music-library`) on
  low-priority threads, with no Python. They write the index `library.py` reads, with the same
  keys and ids. A file that can't be read is left out, named in the `samples-scan` lines and in
  the index's `errors`, and counted under **Rescan** (`3 files could not be read.`). Unchanged
  files are not measured again. `find` in an open song reads the index again after a scan.
- Plugins: you add VST3 folders in settings. Surge XT is the first synth; any VST3 instrument or
  effect you add is listed for `synth` and `fx` after a scan measures it like the built-in
  effects.
- Genres: genre files (`docs/music_research/genres/*.toml`) and reference maps ship as data.
  `new genre=` lists what's installed.
- Paths come from settings, not code. Today `paths.py` and `TOOLS` point at
  `D:\New folder\tools\music`; build step 1 moves that into settings.

### What can't ship inside the app

| Sound or code | Why |
|---|---|
| EDMProd packs | Licence not checked yet. Treat as no redistribution until it is |
| Spitfire BBC Symphony Orchestra Discover | Spitfire EULA: no redistribution. A buyer with their own free copy can use it |
| LABS and Splice samples | Splice Terms 5.3: no redistribution. Buyers install their own |
| Sonniss GDC bundles | No redistribution, no use with AI tools |
| SampleRadar, Philharmonia, Voxengo | No redistribution |
| ElevenLabs chops made on the free plan | Not for commercial use |
| Surge XT | GPL-3: free for buyers to install, not bundled inside a closed app |
| Pedalboard | GPL-3: replaced before sale (part 10) |

Can likely ship: VCSL (CC0), sfizz (BSD), our SFZ mappings, genre files and catalogue. VSCO 2 CE
is CC0, but Versilian asks people not to resell the raw samples, so offer it as a download link.
The repository README already says every licence gets a full review before anything is sold.

## 13. Tech choice

The editor needs: a fast timeline and piano roll, a player that sums output files and switches
them on a bar line, an MCP server, file watching, a Python render worker, and a Windows
installer for a paid download.

| | Tauri 2 (Rust and web UI) | Electron (Node and web UI) | JUCE (C++) |
|---|---|---|---|
| UI (timeline, piano roll) | Web (TypeScript, canvas). Fast to build | Same | C++ drawing. Slowest to build |
| Player | Rust (`cpal`), sample-exact switch, streams from disk | Web Audio holds whole files in memory, or a native add-on | Best: built for audio apps |
| MCP server | Official Rust SDK (`rmcp`) | Official TypeScript SDK | No SDK; we write it |
| Hosting plugins later (part 10) | Needs a VST3 host (VST3 SDK, MIT) | Same | Built in |
| Install size | About 10 MB plus the worker | About 150 MB plus the worker | About 10 MB plus the worker |
| Licence cost | None (MIT or Apache) | None (MIT) | Paid licence above a revenue limit, or AGPL |

Recommendation: Tauri 2. The player is the one part that must be solid, and Rust gives a
native, sample-exact player that streams long files from disk. The UI stays web code, which is
fast to build and change. MCP has an official Rust SDK. JUCE would be the pick for a live audio
engine, which the editor doesn't need: the Python worker renders.

## 14. Build order

1. Command layer changes: the `who` column in `commands.log`, the song lock and reload before
   each command, 500 snapshots, redo, paths from settings, and the new commands (`clip move`,
   `clip set`, `clip copy`, `clip split`, `changes`, `notes`, `note answer`, `picks`, `offer`,
   `option`, `done`). Tests in `test_commands.py`.
2. Render worker: whole-song output files, cached final outputs per track, the job order, kept
   plugins, the memory limit. Measure each against the table in part 3.
3. App shell, timeline (view only) and the player with the next-bar switch and the live master.
4. Live view of agent changes: file watching, outlines, striped clips, the change log.
5. Agent chat through ACP: start Claude (`claude-agent-acp`) and Codex (`codex-acp`), sign-in
   through each agent's own login, the chat thread in the bottom row, and the MCP server with its
   tools registered in each session. Test with Claude Code and Codex.
6. App shell: the menus, the start screen with recent projects, **New project**, the onboarding
   wizard (agent, sounds, sound device, projects folder and Git), panels that drag and resize, and
   the saved layout. Built: the panels and saved layout; project folders, the title bar and menus,
   the start screen and **New project**. Not yet: onboarding, the settings window and the agent
   setup screen.
7. Chat context: drag notes or clips into the chat.
8. Sound options panel: offers, option renders, **Play**, **Pick**, **None**. Built: the panel,
   **Play** in the live engine, **Stop**, **Pick**, **None**, pick undo and building the options
   in the background when an offer lands (part 6).
9. Editing by hand: timeline edits, then the piano roll, effects, automation, samples.
10. Version history: commits, pushes, **Versions**, **Restore**.
11. **Render** with checks, settings (sample folders, plugin folders, paths), the Pedalboard
    replacement (part 10), and the installer.

## 15. Open questions

None.

## Mockup page

To serve the mockup page and save picks, run:

```
python C:/Users/dragg/.claude/tools/pickserve/pickserve.py "D:/music/docs/pages/editor" 8838
```

Then open `http://127.0.0.1:8838/index.html`. Picks save to `docs/pages/editor/editor.picks.json`.
