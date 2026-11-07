# Full DAW roadmap

## Restart checkpoint (2026-11-06)

Read [the audited implementation tasks](daw_implementation_tasks.md) before assigning work.
That file records main versus unfinished worktrees, verification limits, dependencies, file
ownership, and passing conditions for GPT Terra sub-agents. The original waves below remain
the product scope; their starting-state descriptions are historical, not current completion status.

Main already contains the Rust model, engine, plugin host, DSP, instruments, recording and
song renderer. The running app still uses Python audio seams and rendered-WAV playback.
Existing unfinished plugin, live-playback and settings/onboarding work must be recovered and
integrated before implementing those features again. A crate existing does not mean its app
workflow is complete.

Status: working plan, 2026-11-06. Goal set by the user: a full DAW with AI agents, on par with
FL Studio, built in Rust, with third-party plugin support. This file lists what that takes, in
the order it gets built. Each wave is built by agents in parallel, then tested and merged before
the next wave starts.

## Where we start

- The editor (`editor/`, Tauri 2 + Rust) shows the song, plays it, and runs the agent chat (ACP)
  and the music tools (MCP).
- The song model, the commands, the renderer and the effects are Python (`tools/music/daw/`,
  Pedalboard). The Rust player only plays the per-track WAVs the Python worker renders.
- Third-party plugins (Surge XT, sfizz) load through Pedalboard, inside the Python worker.

## Where we end

Everything runs in Rust. The agent and the user edit the same song through the same commands.

| Part | Crate or folder | Does |
|---|---|---|
| Song model and commands | `editor/model` | Reads and writes the song file, runs every `daw.py` command with the same syntax and output, undo and redo. The MCP `run` tool and the UI call it directly. |
| Audio engine | `editor/engine` | A real-time graph: audio clips, note clips into instruments, insert chains, sends, groups, sidechain, automation, plugin delay compensation, the master. Offline render runs the same graph faster than real time, so a render sounds the same as playback. |
| Plugin host | `editor/plughost` | VST3 (SDK 3.8, MIT) and CLAP (`clack`) plugins in a separate process, so a crashing plugin can't take the app down. Scan with a time limit, plugin windows, state save and load, parameters for automation. |
| Built-in devices | `editor/dsp` | Our own instruments and effects, so the app sounds complete with no third-party plugin and can ship without GPL parts. |
| Library | `editor/library` | The sample index, tags, key and tempo analysis, and loudness measurement (port of `library.py`, `sample_analysis.py`, `measure.py`). |
| UI | `editor/src` | Playlist, channel rack, piano roll, mixer, browser, plugin windows, automation, menus, onboarding, settings. |

The Python tools retire once the Rust model passes the same command tests and renders match.

## Features for parity with FL Studio

| Area | Features |
|---|---|
| Playlist (timeline) | Audio clips drawn as waveforms, note clips as note previews, automation clips as curves. Move, trim, split, copy, slip, fade handles, snap, zoom, markers, sections, tempo and time signature changes, loop range, track mute, solo, color, height, groups. |
| Channel rack | One row per instrument or sample, step sequencer per row, swing, per-row volume, pan and mixer routing, patterns that place on the playlist. |
| Piano roll | Draw, select, move, resize, delete notes; velocity, pan and fine-pitch lanes; slide (glide) notes; scale highlight and snap to the song key; quantize; chord stamps; ghost notes from other tracks; audition on click. |
| Mixer | Insert tracks with fader, pan, mute, solo, peak and loudness meters; 10 effect slots per insert; sends and routing to any insert; sidechain; master with true-peak limiter; latency shown per insert. |
| Browser | Samples, packs, plugins, presets and projects; search and tags from the library; click to preview at song tempo and key; drag onto the playlist, channel rack or an effect slot. |
| Devices | Sampler with slicing (like Slicex), drum sampler, a synth (subtractive and wavetable), EQ, compressor, multiband compressor, limiter, clipper, saturation, filter, gate, chorus, flanger, phaser, delay, reverb, stereo width, pitch shift, formant, bitcrush, vocoder later. |
| Automation | Any device or mixer parameter. Draw curves, record knob moves, automation clips, LFOs. |
| Recording | Audio input with input monitoring and latency compensation, MIDI input (`midir`), MIDI controllers with learn, metronome, count-in. |
| Audio edits | Time stretch and pitch shift (`signalsmith-stretch`), reverse, normalize, fades, resample a track or group to audio, freeze. |
| Files | Projects, Save version (Git), Versions, export WAV, MP3 and stems, import audio and MIDI. |
| Agent | Every UI action has a command, so the agent can do anything the user can. Chat, sound options, hand edits as direction. |
| App | Menus, start screen, onboarding, settings, keyboard shortcuts, crash recovery, installer, updates. |

## Waves

Each wave lists its parts. Parts in one wave touch different files. A part is done when its
tests pass, it works in the real app, and its doc is updated.

1. **Foundation.**
   - Rust song model and command layer, with a parity test: the same command scripts through
     Python and Rust give the same song files and output. Done: `editor/model`, `docs/model.md`.
   - Rust audio engine: graph, clips, mixer, sends, automation, delay compensation, offline render.
   - Plugin host: VST3 and CLAP out of process, scan, windows, state, parameters.
   - Waveforms in the playlist, from a peak cache in Rust.
   - Unfinished step 5 and 6 work: token and chat box fixes, projects and menus.
2. **Editing.** Hand edits in the playlist, the piano roll, the mixer view, the channel rack and
   step sequencer, the browser, plugin windows in the UI, automation lanes. The engine is wired
   to the model, so edits play at the next bar without the Python worker.
   - The app and its MCP tools run commands through the Rust model, in process, with the
     `edit` command for hand edits. Done: `editor/core/src/session.rs`, `docs/editor.md` part 8.
3. **Devices.** Built-in instruments and effects in `editor/dsp`, each measured against the
   matching `fx.py` effect where one exists. Pedalboard retires.
4. **Product.** Onboarding, agent setup screen, settings window, sound options, version history,
   export, recording and MIDI input, the library in Rust, installer, crash recovery.
5. **Check.** A full song made by the agent in the app, a full song made by hand, every menu item,
   every shortcut, every test.
