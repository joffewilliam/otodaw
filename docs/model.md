# Song model and commands

The song model and the command layer are the `editor/model` crate (`music-model`, library name
`music_model`). It is a port of `tools/music/daw/` (`song.py`, `commands.py`, `edit.py` names,
`changes.py`, `notes.py`, `songlock.py`, `songgit.py`, `settings.py`). It reads and writes the
song file and runs every `daw.py` command with the same syntax, output and errors.

Status: wave 1, 2026-11-06, branch `feat/rust-model`. The app and the MCP server still use the
Python worker; switching them to this crate is wave 2.

## The crate

| Module | Holds |
|---|---|
| `song` | The song file types, their checks (unknown keys are errors) and the TOML reader and writer. The writer keeps `song.py`'s key order and number format, so a save gives the same bytes as Python. |
| `fx`, `edit`, `theory` | The effect list and value ranges, the edit names, keys and note names. |
| `commands` | `Session` (one song and the commands run on it), the tokenizer, the parsers, batches, and the 30 commands in `commands/cmds.rs`. |
| `changes`, `sidefiles` | `changes.jsonl` (what each command changed), the notes file and the options file. |
| `lock`, `git`, `settings`, `paths` | The song lock, the song commit for `done` and `pick`, the settings file and path rules. |
| `py` | Python's text rules where output depends on them: number formats, rounding, `repr`, `str.split`. |
| `seams` | The traits the audio side implements (below). |
| `pybridge` | The seams backed by the Python tools, for `daw-rs` until the engine implements them. |

The `Session` keeps these rules from `commands.py`:

- Each command takes the song lock and reads the song again if the file changed.
- A changing command runs on a copy. When the song changed, it is saved and the old text goes to
  `songs/.history/<song>/` (the last 500). A new change clears `.redo/`.
- Each command is appended to `reports/daw/<song>/commands.log` as
  `time <tab> who <tab> result <tab> command`. Changes go to `changes.jsonl`.
- Errors carry the command's usage. A Python bug that `commands.py` reports as an internal
  error is reported with the same text.

## The `daw-rs` command line

`daw-rs` runs like `daw.py`, so the same scripts run on both:

```
daw-rs [--who <name>] <song> <command ...>     one command
daw-rs [--who <name>] <song> -                 commands from stdin, one per line
daw-rs help [<command>]
```

Build it with `cargo build --release -p music-model` in `editor/`. It reads the same settings
file (`MUSIC_SETTINGS`, else `%APPDATA%\music-editor\settings.toml`).

## The seams

The model never touches audio. Commands that need audio or the library call one of three traits
in `src/seams.rs`. The engine and the library implement them in wave 2.

| Trait | Methods | Used by |
|---|---|---|
| `SampleBuilder` | `build` (run a sample's edit chain: frames, rate, peak, slices), `root_midi`, `chroma_key`, `write_wav` | `sample`, `synth`, `clip` add, `clip set sample=`, `pattern` slices, `audition`, `clip split` of a looped clip |
| `Renderer` | `render` (WAV, MP3, stems and the master figures), `sounding` (per track, per bar: audible or not), `measure` (the report lines) | `render`, `measure`, `show ... sound`, `show sections` |
| `Library` | `parse_query`, `find`, `table`, `get`, `ids` | `find`, `audition <library id>`, `sample <name> <library id>` |

A seam error is `User` (shown with the command's usage, like a bad edit or a slice past the end)
or `Internal` (shown as an internal error; the song is unchanged). `NoAudio` implements all three
and fails every audio call, for tools that only edit the song.

Until the engine implements them, `daw-rs` backs all three with one Python process,
`tools/music/daw/rs_bridge.py`, which runs the same Python code `commands.py` calls and shares one
memory cache between requests. The Python used is `DAW_RS_PYTHON`, else the music venv, else
`python`.

## Tests

`cargo test -p music-model` runs 36 tests:

- `tests/commands.rs` (26): the command tests of `test_commands.py` and the song tests of
  `test_daw.py`. Audio goes through a fake `SampleBuilder` and `Renderer` that know four generated
  sources by length and root note and follow the edits that change them. What only a real engine
  can check (measure flags, rendered levels, a split playing the same, a resample following its
  track, Surge builds) stays with the Python tests and the parity check.
- `tests/song_files.rs` (1): every song in `tools/music/songs` reads and writes back
  byte for byte as `song.py` writes it.
- Unit tests (9): Python number formats, path rules, keys and notes, effect specs, edit names,
  song checks and round trips, close-match hints.

## Parity check

`tools/music/daw/parity/parity.py` runs the same command scripts through `daw.py` and `daw-rs`
on two scratch folders that start the same (a `songs/` git repository, `reports/` and a settings
file), then compares them.

```
python tools/music/daw/parity/parity.py              every script in parity/scripts
python tools/music/daw/parity/parity.py --only 02    one script
python tools/music/daw/parity/parity.py --log <commands.log> --log-name riddim_01
```

Lines run as stdin batches. When a line fails, the batch stops and the runner starts a new batch
at the next line, so every line runs on both sides.

**Compared**, after taking out the scratch folder path, clock times, timings and git hashes:

- the output of every batch and every one-command run, line for line, with exit codes;
- every file under `songs/` (song, notes, options, `.history`, `.redo`) and `reports/`
  (`commands.log`, `changes.jsonl`, WAV, MP3, auditions, stems); text after the normalizing
  above, other files byte for byte; line endings too;
- the subjects and files of the commits in the songs repository.

**Not compared:** the audio itself on its own terms. Both sides build and render audio with the
same Python code (`daw-rs` through the bridge), so matching audio says the commands asked for
the same audio, not that a Rust engine sounds right. The engine has its own tests
(`docs/engine.md`).

### Results

Run on 2026-11-06. Every script matched.

| Script | Lines | Files compared | Result |
|---|---|---|---|
| `01_mix`: song, sections, tracks, groups, returns, sends, sidechain, fx, automate, show, help, one-command runs | 153 and 9 one-command runs | 64 | Match |
| `02_clips`: find, sample, synth, audition, every clip form, pattern | 126 | 54 | Match |
| `03_undo`: undo and redo, including undo of `new` | 32 | 9 | Match |
| `04_turns`: changes, notes, note, offer, option, pick, picks, done, with commits | 106 | 18 | Match |
| `05_render`: render, stems, measure, show sound, show sections, resample | 30 | 31 | Match |
| `riddim_01` replay: the command column of `reports/daw/riddim_01/commands.log` on a new song | 537 (553 less 16 render and measure lines) | 502 | Match |

The scripts run all 30 commands and most aliases, with about 200 lines that fail on purpose to
compare the errors. The `riddim_01` replay made by `daw-rs` is byte for byte the
`tools/music/songs/riddim_01.song.toml` in the repository, with the same four failing lines as
the original log.

Two differences were found and fixed on the way: `commands.log` now has Windows line endings, as
Python writes it, and the timing in `measure`'s first line is now left out of the compare.

### Known differences

These are left as they are on purpose. None of them changes a song file.

- `daw.py help <unknown>` crashes with a Python traceback. `daw-rs` prints
  `error: no command '<unknown>'`. Both exit with 1.
- A song file broken by hand reads with a different TOML error text (the `toml` crate and
  `tomllib` word errors differently).
- A number written with digits from another script (for example Arabic-Indic digits) reads in
  Python and is an error in Rust, which reads ASCII digits only.
- In a library record, NaN travels through the bridge as a marker and comes back as NaN.
