# The song: tempo, key, length, sections, undo and templates

| Command | Example | Does |
|---|---|---|
| `new [key=] [bpm=] [bars=8] [genre=] [force]` | `new key="D# minor" bpm=140 bars=86` | Starts the song file. Key, BPM and genre can wait. With a genre and no bpm, bpm is the genre's common tempo. `force` replaces an existing file. |
| `song [bpm=] [key=] [bars=] [genre=]` | `song bars=96` | Shows or changes the song. An empty value (`key=`) clears BPM or key; a song with clips keeps its BPM. If BPM or key is empty, set it when the song needs it. If the user set it by hand, work to it. |
| `section <name> <bars> [key=] ...` | `section intro 1-8 build 9-24 drop 25-40` | Names the arrangement. `key="E major"` gives a section its own key for the note clips that start in it; `section <name> key=<key>` or `key=none` sets or clears it on a section that exists. `section remove <name>`. |
| `show [<bars>] [sound]` | `show 25-40 sound` | The arrangement as a grid with layer counts. `show sections`, `show tracks`, `show samples`. |
| `undo [<n>]` | `undo 3` | Steps back n changes, yours or the user's. |
| `redo [<n>]` | `redo` | Steps forward again after `undo`, until the next new change. |
| `template save <name> [force]`, `template new <name> [force]`, `template list`, `template remove <name>` | `template save "my beat"` | A template is a song kept as a starting point: `<name>.template.toml` in the `templates` folder beside the settings file. `save` writes the song with nothing rendered: frozen tracks are thawed, and samples that are audio files of the project (bounced, rendered, consolidated or recorded) go with the clips and pattern rows that play them. `new` starts the song from a template (the song file must not exist, or add `force`; undo brings the old song back); the song keeps its own name. `list` shows yours and the factory templates in `tools/music/templates` (Empty beat, Four-track band, Chords and bass: built-in instruments only). `remove` deletes one of yours. |

## Tempo changes, time signatures, markers and whole bars

| Command | Example | Does |
|---|---|---|
| `tempo <bar> <bpm> [ramp]` | `tempo 49 100`, `tempo 57 90 ramp` | Changes the tempo from the start of a bar. Bar 1 plays at the song BPM. `ramp` moves smoothly from the change before it and reaches the new BPM at this bar: a slow-down into an ending, a speed-up through a build. `tempo` lists the changes. |
| `tempo <bar> off`, `tempo move <bar> to <bar>` | `tempo move 49 to 53`, `tempo 53 off` | Removes or moves a change. |
| `signature <bar> <n>/<d>` | `signature 33 3/4` | Changes the time signature from a bar on (4/4 until then). A beat stays a quarter note, so a 7/8 bar is 3.5 beats long. `signature` lists the changes. |
| `signature <bar> off`, `signature move <bar> to <bar>` | `signature move 33 to 41`, `signature 41 off` | Removes or moves a change. |
| `marker <bar> <name>` | `marker 33 "Drop"` | Names a bar for the user to see. It changes no sound. `marker` lists them. |
| `marker <bar> off`, `marker move <bar> to <bar>` | `marker move 33 to 34`, `marker 34 off` | Removes or moves a marker. |
| `time insert <bar> bars=<n>` | `time insert 33 bars=4` | Puts empty bars in before a bar and pushes everything after it right: clips, automation, tempo changes, markers, sections. Use it to add a section in the middle of a song. |
| `time delete <bar> to <bar>` | `time delete 33 to 37` | Takes bars out and pulls the rest left. The range runs to the start of the second bar: `33 to 37` is bars 33 to 36. |
| `time clear <bar> to <bar>` | `time clear 49 to 57` | Removes the clips in the range, cut at its edges, and keeps the bars. |
| `time split <bar> to <bar>` | `time split 33 to 37` | Cuts every clip at both edges of the range. |

Clips, notes and automation keep their bars and beats through a tempo change; later bars play
faster or slower.
