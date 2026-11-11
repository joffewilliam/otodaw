# The song: tempo, key, length, sections, undo and templates

| Command | Example | Does |
|---|---|---|
| `new [key=] [bpm=] [bars=8] [genre=] [force]` | `new key="D# minor" bpm=140 bars=86` | Starts the song file. Key, BPM and genre can wait. With a genre and no bpm, bpm is the genre's common tempo. `force` replaces an existing file. |
| `song [bpm=] [key=] [bars=] [genre=]` | `song bars=96` | Shows or changes the song. An empty value (`key=`) clears BPM or key; a song with clips keeps its BPM. If BPM or key is empty, set it when the song needs it. If the user set it by hand, work to it. |
| `section <name> <bars> [key=] ...` | `section intro 1-8 build 9-24 drop 25-40` | Names the arrangement. `key="E major"` gives a section its own key for the note clips that start in it; `section <name> key=<key>` or `key=none` sets or clears it on a section that exists. `section remove <name>`. |
| `show [<bars>] [sound]` | `show 25-40 sound` | The arrangement as a grid with layer counts. `show sections`, `show tracks`, `show samples`. |
| `undo [<n>]` | `undo 3` | Steps back n changes, yours or the user's. |
| `redo [<n>]` | `redo` | Steps forward again after `undo`, until the next new change. |
| `template save <name> [force]`, `template new <name> [force]`, `template list`, `template remove <name>` | `template save my beat` | A template is a song kept as a starting point: `<name>.template.toml` in the `templates` folder beside the settings file. `save` writes the song with nothing rendered: frozen tracks are thawed, and samples that are audio files of the project (bounced, rendered, consolidated or recorded) go with the clips and pattern rows that play them. `new` starts the song from a template (the song file must not exist, or add `force`; undo brings the old song back); the song keeps its own name. `list` shows yours and the factory templates in `tools/music/templates` (Empty beat, Four-track band, Chords and bass: built-in instruments only). `remove` deletes one of yours. |

`template list`, `template new <name>` (the song file must not exist yet) and `template save <name>` keep a song as a start. The factory ones use only built-in instruments.

`tempo`, `signature`, `marker` and `time` change the tempo, the time signature, the markers and
whole bars of song time. Run `help tempo`, `help signature`, `help marker` or `help time`.
