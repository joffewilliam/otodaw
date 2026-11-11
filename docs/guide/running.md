# Running commands

Read this when a batch fails, or for the rules on names, history and files.

## Batches

- Send command lines with the `run` tool, one per line. Put a whole section in one batch. Lines
  that start with `#` are comments.
- A batch stops at the first line that fails. It says which line and why, and the error ends with
  the command's usage. The lines before it are saved; the song is as it was before the failing
  line. Fix that line and send it and the lines after it again. Don't send the lines that ran.
- Each command prints what changed in a line or two, with numbers where they help. Read the
  replies: they say which octave notes landed in, which notes are outside the key, and what a
  search found.
- After a batch, a line such as `2 new notes, 1 pick, 3 hand edits: run notes, picks, changes`
  says the user did something. Run those commands (topic `user`).

## Values

- Quote values with spaces: `key="D# minor"`, `instrument="Grand piano"`, file paths.
- Bars are 1-based and inclusive. `9-16` is bar 9 to the end of bar 16. `9` is bar 9. `9:2.5` is
  bar 9, beat 2.5. A section name works where a bar range does.
- Values take units: `-3dB`, `120Hz`, `3kHz`, `120ms`, `35%`, `2b` (beats).
- Give tracks, samples, sections and patterns names of letters, digits and `_`, with no spaces.
  Don't name a track after a word a command uses as an option (`loop`, `mute`, `reverse`, `notes`):
  commands then read the name as the option.

## When a command fails

- Read the error: it names what was wrong and often the command that fixes it.
- `help <command>` prints the usage, options and examples. For a long command it prints a short
  form: `help <command> <word>` prints one form or option (`help clip remove`),
  `help <command> all` all of it. `help` alone lists the commands.
- A control or setting name that is wrong lists the names it has.

## Undo and history

- Every change saves the song as it was (the last 500). `undo` steps back one change, `undo 3`
  three; `redo` steps forward again until the next new change. They step through the user's
  changes too, so undo only what you did.
- The user can change the song while you work. Each command reads the song again first, so
  nothing is lost.

## Files

- A project is a folder with the song file in it: `x/x.song.toml`. Its samples are in
  `x/samples/`, its renders in `x/renders/`.
- Your name in the song's log and in `changes` is the agent's name; the user's commands run as
  `user`.
- Save text files, such as a new genre file, with the `save_file` tool (topic `projects`).
