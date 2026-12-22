# otodaw

otodaw (say "auto DAW") is a music program for Windows that you and an AI agent work in together.
The agent writes a song with short text commands. You see it appear on the timeline, play it, and
change anything by hand.

A song is made of real samples, recorded instruments, a built-in synth and your plugins. No model
generates the audio. Every note and clip stays editable.

![The otodaw timeline with the tracks, sections and clips of a song](docs/screenshot.png)

## Features

- A timeline with clips, sections, tempo changes and automation
- A piano roll, a sample editor, and a mixer with groups, returns and effects
- A built-in synth, sampler and drum sampler
- VST3 and CLAP plugins, loaded in a separate process
- Audio and MIDI recording
- A sample browser over your own folders
- Versions of each song, saved with Git, and undo for your edits and the agent's
- Export to WAV, MP3, FLAC, Ogg Vorbis or MIDI
- A chat with an agent: Claude or Codex through their own command-line tools, or OpenRouter,
  Ollama or LM Studio

## Requirements

- Windows 10 or 11, 64-bit
- [Node.js](https://nodejs.org) 22.6 or later
- [Rust](https://rustup.rs), stable, with the Microsoft C++ Build Tools
- [WebView2](https://developer.microsoft.com/microsoft-edge/webview2/) (part of Windows 11)
- For the agent chat, one of the agents in the list above, with your own account or a local model
- To build the recorded instruments, Python 3.11 and Git

## Build and run

In the `editor` folder:

```powershell
npm ci
cargo build -p music-plughost   # the program that loads plugins
npm run app                     # builds and starts otodaw
```

The first build takes several minutes.

`npm run installer` makes a Windows installer. It needs the built instruments and a signing key for
updates. See [docs/app_shell.md](docs/app_shell.md), "Installer".

## Instruments and samples

A clone of this repository has no recorded instruments and no sample libraries. otodaw starts
without them: you can use the built-in synth, your own plugins and your own samples.

### Get the recorded instruments

`instruments_src/` has one recipe for each instrument. Two scripts download the open-licensed
sample libraries and build the instruments into `instruments/`. Run them in the repository folder:

```powershell
python tools/music/setup.py
& "$env:LOCALAPPDATA\music-editor\tools\venv\Scripts\python.exe" tools/music/build_instruments.py
```

The download is large: allow about 55 GB of disk space. It goes to the tools folder
(`%LOCALAPPDATA%\music-editor\tools`, unless you set another in Settings; then use that folder's
`venv` in the second command). The scripts also install Surge XT, sfizz and an audio analyzer.

There is no ready-made instrument download yet.

Each library has its own licence. The recipes name it, and
[tools/music/CREDITS.md](tools/music/CREDITS.md) lists the sources.

### Add your own samples and plugins

In otodaw, open **Edit > Settings**:

- **Sounds**: add your sample folders, then select **Rescan**. You can also add instrument folders.
  The format is in [docs/instrument_files.md](docs/instrument_files.md).
- **Plugins**: the standard VST3 and CLAP folders are included. Add others if you need them.

## Tests

In the `editor` folder:

```powershell
npm ci
npx tsc --noEmit
cargo build --release -p music-songrender --bin daw-rs-rust
npm test
npm run build
cargo build -p music-plughost
cargo test --workspace
```

Tests that need the sample libraries or other local files are skipped when those are missing. To
point the tests at another tools folder, set `MUSIC_TOOLS_DIR`. Tests that need installed plugins
are ignored unless you ask for them with `-- --ignored`.

## Documentation

| File | What it covers |
|---|---|
| [docs/app_shell.md](docs/app_shell.md) | The app: projects, menus, agents, settings, installer |
| [docs/editor.md](docs/editor.md) | The editor and the agent's tools |
| [docs/guide/](docs/guide/index.md) | The guide the agent reads |
| [docs/engine.md](docs/engine.md), [docs/dsp.md](docs/dsp.md), [docs/instruments.md](docs/instruments.md) | The audio engine, effects and built-in instruments |
| [docs/plughost.md](docs/plughost.md) | Plugin hosting |
| [docs/licences.md](docs/licences.md) | Third-party parts and their licences |

Many of these are design documents, so parts can describe work that is planned.

## Contributing

1. Open an issue before you start a large change.
2. Make a branch and keep each commit to one change.
3. Run the tests your change affects. Add a test for new behaviour.
4. Open a pull request. The tests run automatically.

Don't commit samples, plugins or songs you don't have the right to share.

## Licence

otodaw is free software under the [GNU Affero General Public License, version 3](LICENSE)
(AGPL-3.0-only). You can use it, change it and share it. If you share or sell a copy, or run a
changed version for others over a network, you have to give those people its full source under the
same licence.

The licence covers the program, not your music: songs you make with otodaw are yours. Samples and
plugins keep their own licences.

By opening a pull request, you agree to license your change under AGPL-3.0-only.

Third-party parts and their licences are in [docs/licences.md](docs/licences.md).
