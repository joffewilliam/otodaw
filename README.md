# otodaw

otodaw (say "auto DAW") is a music program for Windows that you and an AI agent work in together.
The agent writes a song with short text commands. You see it appear on the timeline, play it, and
change anything by hand.

A song is made of real samples, recorded instruments, a built-in synth and your plugins. No model
generates the audio. Every note and clip stays editable.

**[Download otodaw for Windows x64](https://github.com/joffewilliam/otodaw/releases/download/v0.1.1/otodaw_0.1.1_x64-setup.exe)**

[Installation](#install-on-windows) · [Release notes](https://github.com/joffewilliam/otodaw/releases/tag/v0.1.1) · [Build from source](#build-from-source)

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
- Agent chat with Claude, Codex, OpenRouter, Ollama or LM Studio

## Install on Windows

1. [Download the Windows installer](https://github.com/joffewilliam/otodaw/releases/download/v0.1.1/otodaw_0.1.1_x64-setup.exe) for Windows 10 or 11 (x64).
2. Run `otodaw_0.1.1_x64-setup.exe` and follow the prompts. The installer is unsigned.
   You can check its SHA-256 against the [release notes](https://github.com/joffewilliam/otodaw/releases/tag/v0.1.1).
3. Open **otodaw** from the Start menu and [connect an agent](#first-launch) to finish setup.

The installer includes the app and plugin host. You can use the built-in synth, your own
samples and plugins without installing Rust, Cargo or the C++ build tools. You can also
[build the recorded instruments](#build-the-recorded-instruments-optional) separately.

## First launch

In **Set up > Agent**, connect one provider. **Next** stays disabled until an agent connects.

- **Claude or Codex** — use **Get Claude** or **Get Codex** if you need the command-line
  tool. Install [Node.js](https://nodejs.org/en/download) 22 or later with npm for the
  adapter. Click **Install** in otodaw, then sign in or add your API key.
- **OpenRouter** — save your API key and enter a model ID.
- **Ollama or LM Studio** — start the local server with a model available, click
  **Check again** and pick the model.

Choose **Use** for your provider if prompted. Once it shows **In use**, click **Next**.
You can skip **Sounds** and **Sound device**. Under **Projects**, choose **Plain folder**
or set up a Git repository for version history. Choose **New project** to start a song.

## Instruments and samples

You can start with the built-in synth, your own samples and plugins. A fresh clone has no
recorded instruments or sample libraries.

### Add your own samples and plugins

Open **Edit > Settings** in otodaw.

- In **Sounds**, add your sample folders and select **Rescan**. You can also add folders of
  [instrument files](docs/instrument_files.md).
- In **Plugins**, add any folders outside the standard VST3 and CLAP locations and select **Rescan**.

### Build the recorded instruments (optional)

For this optional step, get the [source and build tools](#build-from-source) for the
instrument checks. You can skip building the installer. You also need Python 3.11 and
about 55 GB of free space. Setup downloads Surge XT, sfizz and an audio analyzer too.
Run this from the repository root, one level above `editor`.

```powershell
py -3.11 tools/music/setup.py
```

Some libraries require manual downloads. If setup stops, follow the printed instructions,
put the requested file at the path shown and rerun the same command. Setup reuses completed
downloads. Once it reports `toolchain ready`, build the recipes in `instruments_src/`.

```powershell
& "$env:LOCALAPPDATA\music-editor\tools\venv\Scripts\python.exe" tools/music/build_instruments.py
```

If you changed the tools folder in Settings, use that folder's `venv\Scripts\python.exe`
instead. The instruments appear in `instruments/`. If you already installed otodaw,
add that folder under **Edit > Settings > Sounds**.

Each library has its own licence. The recipes name it, and
[tools/music/CREDITS.md](tools/music/CREDITS.md) lists the sources.

## Build from source

### 1. Install the build tools

- Install [Git for Windows](https://git-scm.com/install/windows) to download the source.
- Install [Node.js](https://nodejs.org/en/download) 22.6 or later with npm. The automated
  tests use Node.js 22.
- In [Microsoft C++ Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/),
  select **Desktop development with C++**. Keep the MSVC x64/x86 build tools and a Windows
  10 or 11 SDK selected.
- **Install [Rust with rustup](https://rust-lang.org/tools/install/) to get Cargo.** Run
  `rustup-init.exe` for Windows x64 and accept the default stable MSVC toolchain.
  `npm ci` does not install Cargo.
- If the [Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/en-us/microsoft-edge/webview2/)
  is missing, install it with the **Evergreen Bootstrapper**.

### 2. Check your tools

Close and reopen PowerShell after installation. If you use an integrated terminal, restart
the editor too. Run these checks before building.

```powershell
git --version
node --version
npm.cmd --version
rustc --version
cargo --version
rustup show active-toolchain
```

The first five commands should print versions. The last should show `x86_64-pc-windows-msvc`.
If a check fails, fix it before continuing.

**If PowerShell can't find `cargo`** or Tauri can't run `cargo metadata`, check whether
Cargo exists in the default location.

```powershell
Test-Path "$env:USERPROFILE\.cargo\bin\cargo.exe"
```

- **False** means Cargo is missing from that location. Run the x64 rustup installer and
  reopen PowerShell.
- **True** means the file is there. Add `%USERPROFILE%\.cargo\bin` to your user `Path`
  in Windows Environment Variables, reopen PowerShell and retry `cargo --version`.

If rustup reports no default toolchain, run `rustup default stable-x86_64-pc-windows-msvc`.
If the build can't find `link.exe` or `kernel32.lib`, use **Modify** in Visual Studio Installer
and check the C++ tools and Windows SDK in step 1.

### 3. Build a local installer

Open PowerShell in a folder where you want to keep the source. If you already have the
repository, open its `editor` folder in PowerShell and start at `npm.cmd ci`.

```powershell
git clone --depth 1 https://github.com/joffewilliam/otodaw.git
Set-Location .\otodaw\editor
npm.cmd ci
npm.cmd run installer -- --no-sign
```

Allow several minutes for the first build. The `--no-sign` flag lets you build a local
installer without the private key used for [signed updates](docs/app_shell.md#updates).
The installer includes the plugin host and any instruments you have built.

In File Explorer, open `editor\target\release\bundle\nsis` inside the repository.
Run `otodaw_<version>_x64-setup.exe` and follow the prompts. Launch **otodaw** from the
Start menu. The default install folder is `%LOCALAPPDATA%\otodaw`.

## Run from source

After [checking the build tools](#build-from-source), run `npm.cmd ci` once in `editor`.
To run otodaw from the checkout without creating an installer, use these commands.

```powershell
cargo build --release -p music-plughost
npm.cmd run tauri -- build --no-bundle
.\target\release\music-editor.exe
```

Keep the executables in the checkout so otodaw can find its resources. On later launches,
just run `.\target\release\music-editor.exe`.

For development with live reload, use the debug plugin host and keep PowerShell open.

```powershell
cargo build -p music-plughost
npm.cmd run app
```

`npm.cmd run dev` starts only the web interface. `npm.cmd run app` starts the desktop app
and the local development server on port 1420.

## Tests

Run the test suite from `editor`.

```powershell
npm.cmd ci
npx.cmd tsc --noEmit
cargo build --release -p music-songrender --bin daw-rs-rust
npm.cmd test
npm.cmd run build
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
