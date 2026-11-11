# Running commands

Read this when a batch fails, or for the rules on names, history and files.

In the editor, send command lines with the `run` tool, one per line. Outside the editor, the same
lines go to `daw.py`:

```
python tools/music/daw/daw.py [--who <name>] <song> <command ...>   one command
python tools/music/daw/daw.py [--who <name>] <song> -              many commands from stdin, one per line
python tools/music/daw/daw.py help [<command>]                     usage and examples
```

Use the venv Python (`<tools>/venv/Scripts/python.exe`; on this PC
`D:/New folder/tools/music/venv/Scripts/python.exe`) with `-I`.

- `<song>` is a file path or a name. `night_01` means `night_01.song.toml` in the song folders
  from the settings (default `tools/music/songs`). `python tools/music/settings.py` shows the
  settings.
- `--who` is your name in `commands.log` and in `changes` (`claude`, `codex`). Without it the name
  comes from `DAW_WHO`, else `claude` or `codex` when run from their shells, else `agent`. The
  editor's commands run as `user`.
- Put a whole section in one stdin batch. Lines that start with `#` are comments.
- A batch stops at the first line that fails. It says which line and why. The lines before it are
  saved; the song is as it was before the failing line. Fix that line and send the rest again.
- Every change saves the old file (the last 500). In a project folder (`x/x.song.toml`) the steps
  go in `x/.history/`; for a flat song file, in `.history/<song>/` beside it. `undo` steps back;
  `redo` steps forward again until the next new change.
- In a project folder, `samples/...` paths resolve against the folder, renders go in `x/renders/`,
  and `commands.log` and `changes.jsonl` sit beside the song. For a flat song they go in
  `<reports>/<song>/` from the settings.
- The editor can change the song while you work. Each command takes the song lock and reads the
  song again first, so nothing is lost. A command waits while the other side's command runs.
- Quote values with spaces: `key="D# minor"`, `notes "1 . . - | 1 . 5, ."`, file paths.
- Bars are 1-based and inclusive. `9-16` is bar 9 to the end of bar 16. `9` is bar 9. `9:2.5` is
  bar 9, beat 2.5. A section name works anywhere a bar range does.
- Values take units: `-3dB`, `120Hz`, `3kHz`, `120ms`, `35%`, `2b` (beats).
- Each command prints what changed in a line or two, with numbers where they help.
