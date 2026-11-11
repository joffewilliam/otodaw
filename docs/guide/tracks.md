# Tracks, groups, returns and sends

<!-- test-setup: track add fx2 -->
<!-- test-skip: track unfreeze bass :: freezing needs the audio engine -->
<!-- test-skip: outputs drums on :: needs a plugin with extra outputs -->

| Command | Example | Does |
|---|---|---|
| `track add <name> [vol=] [pan=] [group=] [mute]` | `track add tom group=drums vol=-4` | Adds a track. `pan=` is -100 (left) to 100 (right), as a note's pan; `%` may follow. A name may be an option word (`loop`, `mute`): where a command takes the track, the word is the track. |
| `track set <name> ...` | `track set bass vol=-3` | Changes a track: `vol=`, `pan=` (-100 to 100), `group=` (or `none`), `mute`, `unmute`, `color=#rrggbb` (or `none`), `instrument=` (topic `sounds`), `swing=<50-80>` and `accent="1 .6 .8 .6"` (or `none`) for its note clips (topic `notes`). |
| `track mute <name>` | `track mute drums` | Mutes a track; `track unmute <name>` unmutes it. The same as `track set <name> mute`. A track called `mute` or `unmute` keeps the name unless a track follows. |
| `track remove <name> [clips]` | `track remove fx2 clips` | Removes a track (and its clips). `track rename <old> <new>`. |
| `track move <name> before\|after <track>` | `track move hat before clap` | Changes the track order (the editor's rows). `track move <name> first\|last`. |
| `track freeze <name>` | `track freeze bass` | Renders a plain track, with its instrument and effects, to `samples/frozen/<track>_<n>.wav` in the project (a loose song: `<song>.frozen/` beside it) and plays that, so its plugins and instruments are not run. Its clips, instrument and effects stay in the song. Its fader, pan, mute, sends, duck and volume, pan or send automation stay live. While it is frozen, edits to what was rendered are refused: its clips, effects, instrument, effect automation, the samples its clips play, and song tempo, signatures and length. One undo step. |
| `track unfreeze <name>` | `track unfreeze bass` | Plays the track live again, with nothing lost. The WAV stays on disk, so undo brings the frozen state back. |
| `track bounce <name>` | `track bounce bass` | Replaces a plain track's clips with one audio clip of its render over the whole song, and takes off its instrument, effects, effect automation and pattern rows, which are in the render. One undo step. |
| `group <name> <tracks...> [vol=]` | `group music keys pad strings` | Makes a group bus and routes tracks into it. |
| `ungroup <group>` | `ungroup drums` | Takes a group's tracks out to where it fed and removes the group. |
| `return <name> <effect>` | `return verb reverb size=60% wet=100%` | Makes an effect bus. |
| `send <track> <target track> <dB\|off> [pre\|post]` | `send clap verb -14` | Sends a track to any other track, as well as to its main output. A loop is refused. `pre` takes the send before the fader. `automate <track> send <target> ...` moves its level (topic `automation`). |
| `outputs <track> [<n\|effect\|instrument>] on\|off` | `outputs drums on` | Turns on a plugin's extra output buses: one new mixer strip per bus, named `<track>_<bus name>` (characters a track name can't hold become `_`; a name already taken gets `_2`, `_3` ...), with its own fader, effects, sends, and delay compensation. `off` removes those strips. `outputs <track>` shows the state. Off by default. A track with a plugin's outputs on can't be frozen. |

`track set` also takes `job=`, `raw=` and `stereo=` (topic `mixing`).
