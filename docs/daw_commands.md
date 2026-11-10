# Music creator app: commands

This is the guide for the song agent. You make a song the way a producer works in a DAW: find
samples, change them for the song, place clips on tracks, add effects, groups and sidechain, then
render and measure each section and fix it before you move on. You write short commands, never code.

## Run commands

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

## Commands

Each command prints what changed in a line or two, with numbers where they help.

| Command | Example | Does |
|---|---|---|
| `new [key=] [bpm=] [bars=8] [genre=] [force]` | `new key="D# minor" bpm=140 bars=86` | Starts the song file. Key, BPM and genre can wait. With a genre and no bpm, bpm is the genre's common tempo. `force` replaces an existing file. |
| `song [bpm=] [key=] [bars=] [genre=]` | `song bars=96` | Shows or changes the song. An empty value (`key=`) clears BPM or key; a song with clips keeps its BPM. If BPM or key is empty, set it when the song needs it. If the user set it by hand, work to it. |
| `genre`, `genre show <id>`, `genre template`, `genre check <id>` | `genre show deep_house` | Lists the genres, shows one, gives the format and folder for a new one, or tests a new file. |
| `section <name> <bars> [key=] ...` | `section intro 1-8 build 9-24 drop 25-40` | Names the arrangement. `key="E major"` gives a section its own key for the note clips that start in it; `section <name> key=<key>` or `key=none` sets or clears it on a section that exists. `section remove <name>`. |
| `find <words> [key=] [bpm=] [length<] [attack<] [tail>] [bright=] [pack=] [loop] [n=] [page=]` | `find punchy kick` | Lists the library samples that fit, in the song key (`key=any` for all). Describe the sound; see "Choosing a sample". `tune` is the semitones to the key. |
| `favourite <library id> [off]` | `favourite <id from find>` | Stars a library sample (or a unique end of its id); `off` takes the star off; alone it lists the starred samples. The stars are the user's, kept in `sample-tags.json` beside the settings file, not in the song. They stay across restarts and library rescans. `daw-rs` only. |
| `tag add\|remove <library id> <word> ...` | `tag add <id from find> punchy` | Gives a library sample your own tags (one lower-case word each; spaces in a quoted tag become `-`), or takes them off. `tag show <id>` lists a sample's tags, `tag samples <word>` the samples with a tag, `tag` alone every tag with its count. Kept like the stars. `find` does not read them; the browser's `tag=<word>` does. `daw-rs` only. |
| `audition <sample or id>` | `audition bass.3` | Measures a song sample after its edits and writes a WAV to listen to; or shows a library sample's tags. |
| `sample <name> <id or file> [edits]` | `sample 808 <id from find> tune D#1 fade out 20ms` | Adds or replaces a song sample. |
| `sample <name> + <edits>` | `sample 808 + drive 6dB` | Adds edits to the end. `sample <name> edits ...` replaces them. |
| `sample <new> <song sample> [edits]` | `sample bass_lo bass pitch -12` | Copies a song sample with more edits. |
| `sample <name> resample track\|group <name> <bars>` | `sample bassbus resample group bass 25-26 chop beats 1` | Renders a track or group (after its effects, before its fader) to a new sample. |
| `synth <name> <part> [recipe=] [note=] [seed=] [words]` | `synth growl1 growl seed=3 chop beats 1` | Builds a Surge sound from the genre recipes and keeps it as a sample. `synth` lists parts and recipes. The first build of a sound takes about 2 minutes; then it is cached. |
| `track add <name> [vol=] [pan=] [group=] [mute]` | `track add kick group=drums vol=-4` | Adds a track. |
| `track set <name> ...` | `track set bass vol=-3` | Changes a track: `vol=`, `pan=`, `group=` (or `none`), `mute`, `unmute`, `color=#rrggbb` (or `none`), `instrument=` (see "Built-in instruments"), `swing=<50-80>` and `accent="1 .6 .8 .6"` (or `none`) for its note clips (see "Swing, accents and keys on note clips"). |
| `track mute <name>` | `track mute drums` | Mutes a track; `track unmute <name>` unmutes it. The same as `track set <name> mute`. A track called `mute` or `unmute` keeps the name unless a track follows. |
| `track remove <name> [clips]` | `track remove fx2 clips` | Removes a track (and its clips). `track rename <old> <new>`. |
| `track move <name> before\|after <track>` | `track move hat before clap` | Changes the track order (the editor's rows). `track move <name> first\|last`. |
| `track freeze <name>` | `track freeze bass` | Renders a plain track, with its instrument and effects, to `samples/frozen/<track>_<n>.wav` in the project (a loose song: `<song>.frozen/` beside it) and plays that, so its plugins and instruments are not run. Its clips, instrument and effects stay in the song. Its fader, pan, mute, sends, duck and volume or pan automation stay live. While it is frozen, edits to what was rendered are refused: its clips, effects, instrument, effect automation, the samples its clips play, and song tempo, signatures and length. One undo step. Needs the Rust engine for a song with plugins (`daw-rs-rust` or the editor). `daw-rs` only. |
| `track unfreeze <name>` | `track unfreeze bass` | Plays the track live again, with nothing lost. The WAV stays on disk, so undo brings the frozen state back. `daw-rs` only. |
| `track bounce <name>` | `track bounce bass` | Replaces a plain track's clips with one audio clip of its render over the whole song, and takes off its instrument, effects, effect automation and pattern rows, which are in the render. One undo step. `daw-rs` only. |
| `group <name> <tracks...> [vol=]` | `group bass bass_a bass_b sub` | Makes a group bus and routes tracks into it. |
| `ungroup <group>` | `ungroup drums` | Takes a group's tracks out to where it fed and removes the group (Rust only). |
| `return <name> <effect>` | `return verb reverb size=60% wet=100%` | Makes an effect bus. |
| `send <track> <target track> <dB\|off> [pre\|post]` | `send clap verb -14` | Sends a track to any other track, as well as to its main output. A loop is refused. `pre` takes the send before the fader. |
| `outputs <track> [<n\|effect\|instrument>] on\|off` | `outputs drums on` | Turns on a plugin's extra output buses: one new mixer strip per bus, named `<track>_<bus name>` (characters a track name can't hold become `_`; a name already taken gets `_2`, `_3` ...), with its own fader, effects, sends, and delay compensation. `off` removes those strips. `outputs <track>` shows the state. Off by default. A track with a plugin's outputs on can't be frozen. `daw-rs` only. |
| `sidechain <tracks...> from <key> [depth=] [release=]` | `sidechain bass from kick depth=6dB` | Ducks tracks or groups when the key track hits. `sidechain <track> off`. |
| `fx <track> key <n\|effect\|instrument> <key track\|off>` | `fx pad key comp kick` | Takes a comp's or gate's key, or a plugin's aux input, from another track. The song still plays that track. Comp and gate keys need a track name of letters, digits, `_`, and `-`. A plugin with no aux input ignores the key, and the render warns. Python renders refuse a keyed comp or gate. |
| `fx <track> add <effect>` | `fx bass add clip 6dB trim=-3dB` | Adds an effect at the end (`at=1` puts it first). A setting measured in beats (a delay's `time`, a `note`) takes beats (`0.5`, `0.5b`), a note (`1/8`), or a time (`227ms`, `0.227s`) that is turned into beats at the song tempo. |
| `fx <track> set <n\|effect> <values>` | `fx bass_a set ott depth=50%` | Changes values, keeps the rest. Starting with an effect name replaces it. |
| `fx <track> remove <n\|effect>` | `fx bass_a remove sat` | Removes an effect. `fx <track>` lists the chain; `fx list` shows every effect and range. |
| `fx <track> bypass <n\|effect>` | `fx bass_a bypass 2` | Keeps the effect in the chain but the audio passes it by. The chain lists it with `bypass` at the end. `fx <track> enable <n\|effect>` takes the bypass off. |
| `fx <track> move <n\|effect> to <n>` | `fx bass_a move ott to 1` | Puts an effect at another place in the chain. Automation follows the effect. |
| `eq <track> add <mode> <freq> [<gain>] [q=] [slope=]` | `eq lead add bell 2.5kHz -3dB q=2` | Adds a band to the track's eq, in the first band that is not in use (the eq has 8), and switches it on. Mode: `lowcut`, `highcut`, `bell`, `lowshelf`, `highshelf`, `notch`. A cut has a `slope` of 12, 24, 36 or 48 dB per octave and no gain or Q; a notch has no gain; `slope` is only for cuts. `fx=<n>` names the eq when the track has more than one. Errors: all 8 bands in use, no eq on the track, a value out of range, a gain or Q the type does not have. One undo step. Rust only. |
| `eq <track> set <band> [mode=] [freq=] [gain=] [q=] [slope=]` | `eq lead set 2 freq=3kHz gain=-4dB` | Changes the values you give on band 1 to 8 and keeps the rest. The band must be in use. |
| `eq <track> on <band>`, `off <band>`, `remove <band>` | `eq lead remove 2` | `on` and `off` switch a band without losing its values; `remove` puts every value of the band back to its default (band 1 is then off). A band is in use when it is on or its mode, freq, gain, q or slope is not the default. |
| `eq <track>` | `eq lead` | Lists the bands in use: `2. bell 2.5kHz -3dB q=2 on`. |
| Band values in `fx` and `automate` | `fx lead set 1 b3_freq=300Hz`, `automate lead b3_gain 1:0dB 4:-6dB fx=1` | Band 1 has the names `mode`, `freq`, `gain`, `q`, `slope`, `on`; bands 2 to 8 repeat them as `b2_mode` to `b8_on`. `freq`, `gain`, `q` and `on` can be automated (the band's `on` fades in and out); `mode` and `slope` cannot. The Python renderer refuses an eq with a notch, band 1 off, any value of bands 2 to 8, or an automated Q. |
| `fx <track> add plate decay=0.6` | `fx vox add plate wet=30%` | Plate reverb. Rust only: render with `--engine rust` or in the editor. |
| `fx <track> add convolution ir=<name>` | `fx vox add convolution ir=cathedral` | Convolution reverb with a made impulse response (`room`, `chamber`, `hall`, `cathedral`, `plate`). `sample=<name>` uses a song sample as the impulse response; `sample=none` goes back. Rust only. |
| `fx <track> add vocoder bands=<n>` | `fx pad add vocoder bands=24` | Vocoder. The track is the carrier and the modulator is the track in its `sidechain` (`sidechain pad from vox depth=0dB`: depth 0 keeps the key without ducking). Rust only. |
| `fx <track> add tremolo rate=<Hz> depth=<n%>` | `fx pad add tremolo sync=on note=1/8 depth=60%` | Tremolo. `rate` in Hz, or `sync=on` and `note=<1/8, 1/4T, ...>` for one cycle per note, locked to the song position. `shape=sine\|triangle\|square`; `phase=<0 to 180>` puts the right channel ahead. Rust only. |
| `fx <track> add autopan rate=<Hz> depth=<n%>` | `fx pad add autopan sync=on note=1/2 shape=triangle` | Auto-pan with a constant-power law. Same `rate`, `sync`, `note` and `shape` as tremolo. Rust only. |
| `fx <track> add midside mid=<dB> side=<dB> width=<x>` | `fx bus add midside side=3dB width=1.2` | Mid and side gains (-60 to 12 dB) and a width (0 to 2). The defaults pass the sound unchanged. Rust only. |
| `fx <track> add stepgate pattern=<x-...> note=<1/16>` | `fx pad add stepgate pattern=x-xx--x- note=1/8 level=-20dB` | Step gate: `x` plays a step, `-` is off, 1 to 32 steps, each `note` long, locked to the song position. `level` is the off steps' level (-80 dB is silence); `attack` and `release` in ms. Change the pattern with `fx pad set stepgate pattern=x--x`. Rust only. |
| `fx <track> add tape drive=<dB>` | `fx drums add tape drive=9dB wow=10% rolloff=10kHz` | Tape: `drive` (soft saturation), `wow` and `flutter` depth, `bump` (low end, dB), `rolloff` (high end, Hz) and `mix`. Adds no noise. Reports a latency of about 3 ms. Rust only. |
| `fx <track> add multiband bands=<n>` | `fx bus add multiband bands=4 b2_threshold=-30dB` | Multiband compressor, 2 to 4 bands with Linkwitz-Riley crossovers (`cross1` to `cross3`). Per band: `b<n>_threshold`, `b<n>_ratio`, `b<n>_attack`, `b<n>_release`, `b<n>_makeup`, `b<n>_solo`, `b<n>_bypass` (solo and bypass are 0 or 1). Rust only. |
| `fx <track> add splitter bands=<n>` | `fx bus add splitter bands=3 b1_level=-3dB` | Splits into 2 or 3 bands through the same crossovers (`cross1`, `cross2`), with `b<n>_level` and `b<n>_mute`, and adds them back up. It is an insert: the bands stay on the track. Rust only. |
| `fx <track> add pitchfix [root=] [scale=]` | `fx vox add pitchfix speed=50ms` | Pitch corrector for one voice. `root` and `scale` (`major`, `minor`, `chromatic`, `custom`) choose the notes. What you leave out comes from the song's key, and the chain then shows it; another mode becomes `scale=custom` with its notes. With no key and no `root`/`scale` it fails: set the key first. `scale=custom` uses `note_c` to `note_b` (1 on, 0 off). `speed` is the pull time, 0 ms instant; `strength` scales the pull. 39 ms of latency, compensated. Rust only. |
| `fx <track> add spectrum` | `fx drums add spectrum` | Spectrum analyser. The sound is not changed; the editor shows the bands on the effect's knobs. Rust only. |
| `automate <track> <param> <bar:value...>` | `automate bass_a cutoff 23:250Hz 24.9:2kHz 25:3kHz` | Draws a lane. `volume` and `pan` are the track's; any other name is an effect parameter on the track. `automate <track> <param> off`. `~` after a point shapes the segment to the next point: a curve from -1 to 1 (`9:-10~0.5`; above 0 starts slow, below 0 fast) or `~hold` (the value stays until the next point). The editor's automation lanes send this with the lane's whole point list. |
| `automate clip new <t> <p> <from> <to> [<bar:value> ...] [fx=]` | `automate clip new lead volume 5 9` | A piece of automation to place on the playlist (`docs/model.md`, "Automation clips"). Inside its bars it plays instead of the lane. With points (song bars), a new clip; with no points, the lane's range becomes a clip and the lane keeps its shape on both sides. One undo step for each `automate clip` form. |
| `automate clip move <t> <p> <bar> to <bar> [clip=<index>] [fx=] [track=] [param=] [to_fx=]` | `automate clip move lead volume 5 to 9` | Moves the clip that plays at `<bar>` to a new start. `track=`, `param=`, and `to_fx=` give it another parameter (the values must fit). |
| `automate clip copy <t> <p> <bar> to <bar> [clip=<index>] [fx=] [track=] [param=] [to_fx=]` | `automate clip copy lead volume 5 to 13 track=pad` | The same as `move`, on an independent copy: reuse a clip on another track or parameter. |
| `automate clip trim <t> <p> <bar> to\|from <bar> [clip=<index>] [fx=]` | `automate clip trim lead volume 5 to 7` | Moves the end (`to`) or the start (`from`). The points past the edge stay, so moving it back restores them. |
| `automate clip stretch <t> <p> <bar> to\|from <bar> [clip=<index>] [fx=]` | `automate clip stretch lead volume 5 to 11` | Moves an edge and scales the points with it. |
| `automate clip delete <t> <p> <bar> [clip=<index>] [fx=]` | `automate clip delete lead volume 5` | Removes the clip. |
| `automate clip points <t> <p> <bar> [<position:value> ...] [clip=<index>] [fx=]` | `automate clip points lead volume 5 0:-20 2:-40~0.5 4:-10` | Gives the clip a new point list, as `automate` takes a lane's: positions are bars from the clip's point 0, the numbers in the song file, with the same `~<curve>` and `~hold`. With no points, shows them and the part of them that plays. The clip's bars don't change. |
| `automate clip list [<t>]` | `automate clip list lead` | The clips with their indexes (the `clip=` of the other forms). |
| `clip <track> <bars> <sample> [loop] [beats=] [start=] [gain=]` | `clip choir 1-16 choir_dark` | Places an audio clip. `loop` repeats the sample to fill the clip. |
| `clip <track> <bars> <sample> notes "<text>" [glide=] [swing=] [accent=] [key=]` | `clip sub 25-40 808 notes "1 . . - \| 1 . 5, ." glide=60ms` | Plays a sample as an instrument. Notes are scale degrees of the song key, or of `key=`; `.` holds, `-` rests, `5,` is the 5th an octave down; velocity, mutes, slides and chords too (Note text, below). `swing=<50-80>\|none`, `accent="1 .6 .8 .6"\|none`, and `key="E major"\|none` are in "Swing, accents and keys on note clips". |
| `clip remove <track\|*> [<bars>] [<sample>] [cut]` | `clip remove bass_a 25-32`, `clip remove * 49-64` | Removes the clips that start in those bars. `*` does every track (tracks with no clips there are skipped, one undo step). `cut` splits the clips that cross the edges of the bars first, so exactly those bars go. `clip <track> [<bars>]` lists them. |
| `clip move <track\|*> <bars> to <bar[:beat]> [track=]` | `clip move growlhold 36 to 37` | Moves the clips that start in those bars. The bar (or `bar:beat`) you name lands on the target; the clips keep their places around it. `track=` moves them to another track. |
| `clip copy <track\|*> <bars> to <bar[:beat]> [track=] [steps=<n>] [octave=<n>] [thin=<percent>] [seed=<n>] [flip]` | `clip copy hat 33-40 to 9`, `clip copy * 9-24 to 33`, `clip copy lead 9-16 to 33 steps=2 thin=25` | Copies clips the same way. `steps`, `octave`, `thin`, `seed` and `flip` change the notes of note clips (Copies that change the notes, below); audio and pattern clips refuse them, and with `*` they are copied as they are. `*` copies every track's clips in those bars (each stays on its track; `track=` can't go with it). |
| `clip set <track> <bar[:beat]> [beats=] [gain=] [start=] [notes=] [sample=] ...` | `clip set bass_a 9:1.5 sample=bass.4 gain=-3` | Changes one clip: the one that starts there (`clip=<index>` picks one when several do). Also `fade_in=`, `fade_out=`, `octave=`, `glide=`, `vel=`, `release=`, `swing=`, `accent=`, `key=`, `loop`, `noloop`, `reverse`, `noreverse`, `mute`, `unmute`. A muted clip stays in the song and doesn't play. |
| `clip split <track> <bar:beat>` | `clip split pad 13:3` | Splits every clip on the track that plays across the point. The parts play the same as the clip did. |
| `clip stretch <track> <bar[:beat]> to\|from <bar[:beat]> [clip=<index>]` | `clip stretch loop 9 to 11` | Moves an audio clip's end (`to`) or start (`from`) and stretches its sample to fill the new length, pitch kept (0.25 to 4 times). `daw-rs` only. |
| `clip warp <track> <bar[:beat]> [on [bpm=<n>]\|off\|bpm <n>] [clip=<index>]` | `clip warp loop 9 on bpm=128` | Shows or sets warp on an audio clip. A warped clip keeps its length in beats through tempo changes and ramps. `on` keeps what the clip plays now, and turns its `stretch` and `pitch` into the sample's tempo and `transpose`. `bpm=` names the sample's tempo. `off` plays the sample at its own speed and keeps the tempo and markers. |
| `clip warp <track> <bar[:beat]> add <time> <beat>\|move <n> <beat> [sample=<time>]\|remove <n>\|clear [clip=<index>]` | `clip warp loop 9 add 1.25s 9:3` | Warp markers pin a place in the sample to a beat. Between markers the sample stretches. `<time>` is seconds of the sample (`1.25s`, `200ms`) or beats at the clip's tempo (`2b`). `<beat>` is a number of beats after the sample's first frame, or `bar:beat`, a place in the song. Each stretch can run 1/16 to 16 times the clip's tempo. One command, one undo step. |
| `clip warp <track> <bar[:beat]> detect [<dB>] [snap=<note>] [clip=<index>]` | `clip warp loop 9 detect snap=1/16` | Replaces the markers with one on each transient of the sample. A lower dB finds more (default 9). `snap=` moves each marker to a note value (`1/16`, `1/8T`) or a number of beats (`0.5b`). |
| `clip set <track> <bar[:beat]> name=<text> color=<#rrggbb>` | `clip set loop 9 name="Verse loop" color=#e0a030` | Names an audio clip and colours it on the timeline. The name is one line of up to 64 characters. An empty value (`name=`) takes it off; a clip with no colour takes its track's. They change no sound. |
| `apply <sample> [<new name>]` | `apply bass bass_final` | Writes a song sample's edits into a new 32-bit float WAV file (`samples/applied`, or `<song>.applied` beside a loose song) and adds a song sample that plays it, with no edits. The original sample and its source file are not changed, and a name that is taken is refused. A `chop` edit at the end stays on the new sample, so its slices still work. Playing the same sound twice shares the file. `daw-rs` only. |
| `clip set <track> <bar[:beat]> transpose=<semitones>` | `clip set loop 9 transpose=-3.5` | Shifts an audio clip's pitch and keeps its length, -24 to 24 (0.25 is 25 cents). `clip <track> <bars> <sample> transpose=<n> warp=<bpm> warp_markers=<seconds>:<beat>,...` sets the same on a new clip. |
| `clip crossfade <track> <bar[:beat]> [clip=<index>]` | `clip crossfade pad 13:3` | Two audio clips that overlap on a track get matching fades over the overlap: the earlier one fades out, the later one fades in, each as long as the overlap, on the equal-power curve (`fade_curve=equal_power`, a quarter sine, so the power stays level). The clip at the point is either one of the pair: it pairs with the clip that runs into its start, else with the clip that starts inside it. The fade lengths are milliseconds set from the tempo as it is now. One undo step. Errors: a note clip, no overlap, a clip inside the other. `clip set ... fade_curve=linear` puts the straight fades back. `daw-rs` only; Python's `daw.py` reads and writes the key and refuses to render it. |
| `clip take <track> [<group> [<take> [<bar[:beat]> to <bar[:beat]>]]]` | `clip take vox vox_rec1 3 5 to 7` | The takes of a loop recording. Clips with the same `take_group` on a track are takes of one pass; `take` numbers them. `clip take vox` lists the groups on a track. With a group (`clip take vox vox_rec1`) it lists the takes and where each plays. With a take number it picks that take for the whole range and mutes the others. With a range too it comps: that take plays from the first place to the second (a bar or `bar:beat`; the second is where it stops) and the others mute there; the takes are cut at both places, so a comp is plain clips and mutes and plays the same live and offline. Where pieces of different audio takes meet they get a 5 ms fade, and pieces of one take have none. One undo step. Errors: no such group or take, a range that ends before it starts, a take with nothing in the range. A new clip takes `take=<group>:<number>` (`clip vox 2 take beats=8 take=vox_rec1:2 mute`); a recording writes it for the passes of a loop. `daw-rs` only; Python's `daw.py` reads and writes the keys, and renders the clips as they are. |
| `export midi <file> [<bars>]` | `export midi drop.mid 9-24` | Writes the song's note clips and patterns as a Standard MIDI file (format 1, 480 ticks to a quarter note): a first track with the song name, tempo changes, time signatures and markers, then one track per song track (plain tracks, in order), named like it. A tempo ramp is a tempo event on each beat of it. Pattern hits are General MIDI drum notes on channel 10 (kick 36, snare 38, closed hat 42, then free drum notes); a track with a built-in drum instrument also plays on channel 10. Muted clips, muted notes and audio clips are left out; a slide note holds the note before it; a note's release velocity (`r`) is the velocity of its note off (0 without it). `<bars>` writes only those bars; the first starts at tick 0, with the tempo and signature that hold there. A name with no folder goes in `renders/export`; no extension adds `.mid`. The song is not changed. `daw-rs` only. |
| `export wav16\|wav\|wav32f\|mp3\|flac\|ogg [<bars>] [folder=<dir>] [stems=none\|outputs\|tracks] [rate=<Hz>] [dither=off\|tpdf] [kbps=<n>]` | `export wav16 rate=44100` | Renders the bars (the whole song without `<bars>`; a section name works too) and writes the mix, the stems and `<name>_report.txt` to `folder` (default: the song's `renders/export` folder), as the editor's Export audio does. `wav16` is 16-bit, `wav` 24-bit, `wav32f` 32-bit float, `mp3` 320 kbps, `flac` 24-bit lossless (the same samples as `wav`), `ogg` Ogg Vorbis (quality 0.6). `rate=` is 44100, 48000, 88200 or 96000 (also 44.1, 48, 88.2, 96 as kHz; default 48000; an MP3 takes 44100 or 48000). The renderer works at 48 kHz, so any other rate is the final mix and each stem resampled (`resample_poly`); length in seconds and tempo are kept. `dither=off\|tpdf` is for `wav16` only (default `tpdf`: triangular noise of one bit, added last, after resampling); the other formats keep the render's bits and take none. `kbps=` is 128, 192, 256 or 320 for `mp3` only (default 320). An option that doesn't fit the format is an error and nothing is written; with no option the files are byte for byte as before. Stems are the post-fader signal before the master; `outputs` writes each track in no group, each group and each return, `tracks` every track. The song is not changed. Needs the Rust audio engine: `daw-rs-rust` or the editor. |
| `consolidate clip=<index,...>` | `consolidate clip=3,4,7` | Renders the audio clips of one track into one new sample and puts one clip in their place, as one undo step. The render has each clip's gain, fades, stretch, reverse, loop and start, and the tempo of its bars; it has nothing of the track (no effects, fader, pan, sends or automation). Clips of the track that aren't picked stay. The new clip runs from the first bar of the picked clips to the last bar any reaches. The sample is `<track>_consolidated` in `samples/consolidated` (beside a loose song: `<song>.consolidated`). Refuses note clips, clips on more than one track and a frozen track, with the reason. Needs the audio engine. |
| `template save <name> [force]`, `template new <name> [force]`, `template list`, `template remove <name>` | `template save my beat` | A template is a song kept as a starting point: `<name>.template.toml` in the `templates` folder beside the settings file. `save` writes the song with nothing rendered: frozen tracks are thawed, and samples that are audio files of the project (bounced, rendered, consolidated or recorded) go with the clips and pattern rows that play them. `new` starts the song from a template (the song file must not exist, or add `force`; undo brings the old song back); the song keeps its own name. `list` shows yours and the factory templates in `tools/music/templates` (Empty beat, Four-track band, Chords and bass: built-in instruments only). `remove` deletes one of yours. `daw-rs` only. |
| `clip=<index,...>` on `clip move`, `copy`, `remove`, `split` | `clip move hat 9:2.5-9 to 10:2.5 clip=41,44` | Takes only those clips (indexes from `clip <track>`). Each must be one the command takes without it. The editor names every clip this way. |
| `roll <track> <bar[:beat]> [<action>]` | `roll sub 25 set 1-4 vel=110,90,100,80` | A note clip's notes one by one (below). Alone it lists them. `daw-rs` only. |
| `pattern <track> <bars> <sample> "<steps>" [loop] [gain=] [swing=] [add]` | `pattern bass_a 25-32 bass "0 1 - 2 . - 8 - \| 0 1 - - 12 . - 3" loop` | Places a repeated pattern from one line (below). `swing=<50-80>` plays every second step of each bar later. |
| `pattern new <name> [bars=1] [step=1/16] [swing=50] [from=<pattern>]` | `pattern new beat swing=58` | Starts a named step pattern (the channel rack). See "Named patterns" below. |
| `pattern clone <name> <new>`, `pattern rename <old> <new>` | `pattern clone beat beat_b` | Copies a pattern (without its placements), or renames it. |
| `pattern set <name> [bars=] [step=] [swing=] [sig=]` | `pattern set beat swing=62` | Changes the length, the step grid, the swing or the time signature. The placed clips follow. |
| `pattern row <name> <track> ["<steps>"] [sample=] [swing=<50-80>\|none] [remove]` | `pattern row beat kick sample=kick "x - - - x - - -"` | Sets one row's steps; a new row needs `sample=`. `swing=` gives the row its own swing in place of the pattern's, `swing=none` makes it follow the pattern again; the steps and the swing are kept when you set only the other. `remove` takes the row out. |
| `pattern notes <name> <track> ["<notes>"] [sample=] [octave=1] [remove]` | `pattern notes verse bass sample=bass "1 . - 5," octave=2` | Gives a track notes in the pattern, or changes them. `remove` takes them out. |
| `pattern clip <name> <track> <bar[-bar]> [loop] [mute] [start=] [beats=]` | `pattern clip verse lane 9-16 loop` | Puts the pattern on the playlist as one block. See "Pattern clips" below. |
| `pattern trim <track> <bar[:beat]> [clip=] [left=] [beats=] [start=] [loop=on\|off]` | `pattern trim lane 9 left=2` | Moves the edges of a pattern clip. |
| `pattern unique <track> <bar[:beat]> [clip=] [name=]` | `pattern unique lane 13` | Gives one pattern clip its own copy of the pattern. |
| `pattern place <name> <bar> [times=1]`, `pattern unplace <name> <bar>` | `pattern place beat 1 times=8` | Puts the pattern on the playlist as clips, or takes one placement back. |
| `pattern remove <name> [clips]`, `pattern [list]` | `pattern remove beat clips` | Deletes a pattern (with `clips`, its placed clips too), or lists them. |
| `show [<bars>] [sound]` | `show 25-40 sound` | The arrangement as a grid with layer counts. `show sections`, `show tracks`, `show samples`. |
| `render [<bars>\|<section>\|all]` | `render drop1` | Writes WAV and MP3 to the song's renders folder; prints loudness, master figures and per-bar levels. |
| `measure [<bars>\|<section>\|all]` | `measure drop1` | Renders and checks the bars against the genre and the reference project, and checks the key of the samples, the written notes and each track's sound (Staying in key). Lists plain problems. |
| `undo [<n>]` | `undo 3` | Steps back n changes, yours or the user's. |
| `redo [<n>]` | `redo` | Steps forward again after `undo`, until the next new change. |
| `changes` | `changes` | What the user (or another agent) changed since your last `changes`. |
| `notes [all]` | `notes` | Reads the user's new notes and marks them read. `notes all` lists every note. |
| `note answer <id> "<text>"` | `note answer 3 "took the hats down 3 dB"` | Answers a note. |
| `offer`, `option`, `offer end` | see below | Offers 2 to 6 versions of a sound for the user to pick. `offer remove <name>` takes one back. |
| `picks` | `picks` | Reads the user's picks. |
| `repeats [<bars>\|<section>\|all]` | `repeats`, `repeats chase` | Lists which bars play what an earlier section already played, without rendering (Finding repeats, below). |
| `done "<summary>"` | `done "drop 1: hats down 3 dB"` | Ends your turn and commits the song's files with the summary as the message. When more than 40% of the song's bars repeat an earlier section on most tracks, it says so in one line. When this turn added sound to a track that has no active effect, or the last render shows a track you touched too loud, the first `done` stops and lists them; the next `done` in the turn goes through and says what is still unresolved (see Balance rules). The same goes for key problems on tracks whose pitch this turn changed, and for a key that was not checked since those changes (see Staying in key). |
| `help [<command>]` | `help pattern` | Usage, options and examples. |

### Sample edits

Edits run in order at render time; the source file is never changed.

`tune <note>` (measures the root, then shifts to the note), `pitch <semitones>`,
`stretch <from bpm> [<to bpm>]` (to the song tempo by default), `trim <start> <end>`
(`0.2s`, `200ms`, `2b`, `end`; past the end pads with silence), `fade in|out <time>`, `reverse`,
`chop beats <n>` (slices of n beats: `bass.0`, `bass.1`, ...), `chop onsets [<dB>]`,
`chop at <time> ...` (slices that start at these times and at 0; `slice` writes it),
`layer <sample> [<dB>]`, `drive <dB>`, `normalize [<peak dB>]`, `resample synth|track|group ...`.

Three edits work on a span and are `daw-rs` only (Python's `daw.py` reads and writes them and
refuses to render them): `gain <dB>` (-96 to 24, every frame), `silence <from> <to>` (the frames
between the times become silence), and `part <from> <to> reverse | gain <dB> | normalize [<dB>] |
fade in | fade out` (one edit on those frames only; the rest is untouched). Times are as in
`trim`. A span past the end of the sample is cut to it; one that covers nothing is an error.

Separate edits with spaces or commas: `tune D#1 trim 0 2b fade out 30ms`.

### Copies that change the notes

`clip copy` of note clips takes options that change the copies. The result is ordinary note text,
so the song file and the piano roll treat it like any other note clip.

| Option | Does |
|---|---|
| `steps=<n>` | Moves each note up or down n scale degrees in the key at its destination. A note between scale notes keeps its distance above the scale note under it. |
| `octave=<n>` | Moves the clip n octaves up or down. |
| `thin=<percent>` | Removes that percent of the notes that play, the weakest and most off-beat first. The first note of each bar stays. The same input always gives the same result; `seed=<n>` picks a different result among notes that are otherwise alike. |
| `flip` | Plays the pitches of the copied notes backwards, keeping each note's place, length and velocity. Clips copied together count as one phrase. `roll ... flip` is a different thing: it mirrors notes around the middle of their pitch range. |

### Finding repeats

`repeats` compares what each track plays, bar by bar, against every earlier part of the song. It
reads the song only, so it needs no render. Run it before `done` on a song that has `clip copy` in
it, because a copied section doesn't sound wrong in a report.

This checks repetition inside the current song, not resemblance to other songs. Use it to find
accidental duplication; keep a recurring hook, ostinato or groove when it serves the music.
Zero repeats is not a creative goal. Transposing, changing octaves or deleting notes can develop
a motif, but passing this check does not establish a distinct melodic rhythm or musical identity.

```
chase (33-48): 16 of 16 bars repeat trail + ruins (9-24) on 8 of 8 tracks: marimba, kalimba, bass, pizz, flute, bobobo, chops, shaker
clearing (49-56): 8 of 8 bars repeat trail (9-16) on 3 of 3 tracks: marimba, kalimba, bass
ruins (17-24): nothing repeats an earlier section
32 of 56 bars repeat an earlier section on most tracks
```

- Each line names the earlier place and how many of the tracks that sound in the section repeat
  it. `on 1 of 10 tracks: shaker` is a shaker pattern coming back, not a copied section. A part
  that repeats a different earlier place gets an `also` line.
- Notes count as the pitch, place and length they play; a velocity change alone doesn't make a part
  different. Audio clips and step hits count as the sample and where in it they start.
- A song or stretch of bars with no section is cut in 8-bar blocks.
- One clip that plays over both places doesn't count. A track that plays one sample through most of
  the song in long clips is left out.
- A section where every track loops every 1, 2, 4 or 8 bars gets one extra line, like
  `verse (9-16): every track loops every 2 bars`.

### Note text

A note clip's `notes` are scale degrees, one token a step, `|` between bars. They read against the clip's `key=`, else the key of the section the clip starts in, else the song key.

| Token | Means |
|---|---|
| `5` | the 5th of the scale in the clip's octave (`octave=`, 1 by default) |
| `5'`, `5,` | an octave up, an octave down (`5''` two up) |
| `b3`, `#4` | a degree of the major scale lowered or raised a semitone |
| `n3` | the major scale's 3rd, as it is (a note outside a minor key) |
| `.` | hold the note one more step |
| `-` | rest |
| `5v90` | velocity 90 (1 to 127; no `v` is 127). The clip's `vel=` scales it |
| `5p-40` | pan: -100 (left) to 100 (right); no `p` is centred. A balance like a track's: the far side keeps its level, the near side drops to 1 - \|pan\| |
| `5c15` | fine pitch in cents: -100 to 100; no `c` is in tune |
| `5r64` | release velocity 1 to 127, the velocity of the note off (MIDI, VST3, CLAP); no `r` is the default, 0, as before the mark existed |
| `5m` | muted: kept in the text, not played |
| `~5` | slide: the note before glides into it without a new attack, even with gaps or no `glide=` (60 ms then) |
| `;` | starts another voice: the voices play at once and have the same number of bars (chords) |

A bar has 1, 2, 3, 4, 6, 8, 12, 16, 24, 32, 48, 64, 96 or 192 steps, so a note can start and end
on a 1/48 beat. Marks combine in this order: `~b3'v90p-40c15r64m`. A `+` may come before a pan or
fine pitch (`p+40`); 0 is the same as no mark and is written without it (`r` has no 0: no mark is
the default). Text written before the
marks existed reads and plays as it always did. Pan and fine pitch play in both renderers and live;
a plugin instrument gets them as note expressions (pan and tuning). A plugin instrument gets the
release velocity as the velocity of the note off; the built-in instruments ignore it, and
`export midi` writes it as the note off velocity. `daw.py` reads and writes `r` and renders as if
it was not there.


`roll` changes the notes one by one and writes the text back. `daw.py` renders every mark; to
`clip split` text with voices or with 32, 64, 96 or 192 steps in a bar, use `daw-rs`.

`clip split` on a note clip needs a place on its 1/12-beat grid (1/48 for text with marks). A place is kept
to a millionth of a beat, so a third (`1.333333`) or a sixth (`1.166667`) of a beat counts as on the grid.

```
roll sub 25                                    list:   1 1:1  3 beats  1  C1  vel 90 pan -40 fine +15 cents
roll sub 25 add 1:3 D#1 len=1 vel=100          a note by name (D#1) or degree (3, b2'); also pan=, fine=
roll lead 9 add 2:1 1,3,5 len=2                a chord: one note each, voices as needed
roll sub 25 move 2,3 by=0.5 pitch=12           later by half a beat and an octave up
roll sub 25 copy 1-4 by=4                      copies, one bar later
roll sub 25 set 1-4 vel=110,90,100,80          one value for all or one per note
roll sub 25 set 2,3 pan=-40,40 fine=15         pan -100 to 100 (% may follow), fine in cents (c may follow)
roll sub 25 set 1 release=64                   release velocity 1 to 127 (release=0 is the default); add takes it too
roll sub 25 set 2 len=0.75 note=G1 mute        also at=, unmute, slide, noslide
roll sub 25 slice 1 1:2.5                      cuts note 1 in two at 1:2.5
roll sub 25 remove 3                           (or delete)
roll lead 9 quantize all grid=1/16 strength=50%  starts only; len moves the ends too
roll lead 9 chop all parts=4                   each note in 4 equal parts (2 to 64); or grid=1/8 cuts at every grid line
roll lead 9 arp 1-3 dir=updown rate=1/8        a chord (notes that start together) as a run; up, down, updown, random
roll lead 9 arp all dir=random seed=7          the same seed always gives the same run (seed defaults to 1)
roll lead 9 strum all by=0.125 dir=down        chord notes start 0.125 beat apart, high to low; up is low to high
roll lead 9 legato all                         each note runs to the start of the next one that starts later
roll lead 9 humanize all time=0.0625 vel=10 seed=3  starts move up to 0.0625 beat, velocities up to 10, either way
roll lead 9 transpose all pitch=2 oct=-1       semitones and octaves; one of the two is required
roll lead 9 flip all pitch                     mirror around the middle of the pitches; flip all time mirrors in time
roll lead 9 bars 4                             how many bars the text has before it repeats
roll lead 9 lanes                              the clip's controller lanes
roll lead 9 lane cc1                           list one lane's points
roll lead 9 lane cc1 add 1:3 64 curve=-0.5     a point: value 0 to 127; also hold
roll lead 9 lane cc1 set 2 at=1:2.5 to=90      also curve=, line, hold
roll lead 9 lane cc1 remove 1,3                by number from the list
roll lead 9 lane pressure points 0,0 2,127,hold  the whole lane: beats from the clip start, value, optional curve or hold
roll lead 9 lane pressure:60 points 0,40 1,90  per-note pressure for key 60; also expression:60, brightness:60, vibrato:60
roll lead 9 lane cc74 clear                    takes the lane out
```

`lane` writes a note clip's controller lanes: `cc0` to `cc127` (`cc1` is the mod wheel), `pressure`,
and per key `pressure:<key>`, `expression:<key>`, `brightness:<key>` and `vibrato:<key>`, with `key`
a MIDI note number. Lanes loop with the note text and move and copy with the clip. Each command is one
undo step. `clip=<index>` picks a clip when several start in the same place. The Python renderer
refuses a song with lanes on an unmuted clip. See `docs/model.md`, "Controller lanes".

`chop`, `arp`, `strum`, `legato`, `humanize`, `transpose` and `flip` work on the notes you name
(`all` for every note), and each is one command, so one undo step. `arp` and `strum` only touch
chords: picked notes that start at the same place. `arp` fills the chord's length with notes
`rate=` apart (default 1/16, the same values as quantize `grid=`); the last note is cut short at
the chord's end. `strum` keeps each note's end, so the later notes get shorter, and refuses an
offset longer than a note. `legato` also shortens a note that overlaps the next one. `humanize`
and `arp ... dir=random` use a seeded generator: the same line and seed give the same notes, and
the result is written into the note text (velocities as `v` marks), not played live. Notes end
inside the clip: `humanize` keeps starts in the clip, and the others refuse a result that would
leave it or the MIDI range.

Notes are numbered from 1 in time order, low to high, as the list shows them. Places are
`bar:beat` in the clip (1:1 is its start); lengths and moves are beats. A note past the end of the
text makes the text longer: it repeats the old notes first, so the rest of the clip sounds the
same. `clip=<index>` picks the clip when several start at that place.

`roll <track> pattern:<name> <action>` edits the notes of a pattern on that track with the same
actions, and every clip of the pattern follows: `roll bass pattern:verse add 5 2 0.5`. Places are
`bar:beat` in the pattern. `bars` is refused, because the notes are as long as the pattern (use
`pattern set <name> bars=`).

### Swing, accents and keys on note clips

`swing=` and `accent=` go on a note clip or on its track (`track set <track> swing=58`). A clip's value beats its track's.

- `swing=` is a percent from 50 to 80, as in patterns: 50 is straight, 66.7 is triplet, and every second step of a bar plays later. The step is the bar's own cell: a bar of 16 cells swings 16ths, a bar of 8 cells swings 8ths. A note that ends on a late step ends later too.
- `accent=` is a list of velocity scales from 0 to 2, one a step (`accent="1 .6 .8 .6"`). The list repeats and starts over at each bar. It scales velocities typed on notes too, the result stays in 1 to 127, and the clip's `vel=` applies after it.
- `swing=none` and `accent=none` clear the value. On a clip that means following the track again. To play one clip plain under a swung or accented track, use `swing=50` or `accent=1` on the clip.
- `key="E major"` on a clip, or on a section (`section end 57-64 key="E major"`), sets the key the degrees read against. `key=none` clears it. A clip reads its own key, else the key of the section it starts in, else the song key. A clip plays its whole length in that one key.
- The notes of a pattern (`pattern notes`) stay as the pattern writes them: a track's `swing=` and `accent=` are for its note clips, and a section's `key=` doesn't change them. They read the song key.

### Writing bounce

A part bounces when it leaves space and leans off the beat.

- Use 16 cells to a bar for busy parts.
- Leave space on the beat and put notes on off-beats: `- 1 - 5 - - 3 -`.
- Use short notes rather than held ones: follow a note with `-`, not `.`.
- Set `swing=` from 54 to 62 for a loose bounce, or 66.7 for triplet.
- Set `accent=` for the pulse rather than typing a velocity on every note.
- Use `sidechain <tracks...> from <key>` so the mix pumps with the kick, where the style has one: `sidechain bass pad from kick depth=6dB`.

An example with all of it: `clip marimba 9-24 notes "- 1 - 5 - - 3 - - 1 - 5 - 1' - 3" octave=4 swing=58 accent="1 .6 .8 .6"`.

### Patterns

`pattern <track> <bars> <sample> "<steps>"` places one clip per hit and repeats the steps to fill
the bars. It replaces the track's clips that start in those bars (`add` keeps them).

| Step | Means |
|---|---|
| `x` | the sample |
| `3` | slice 3 of the sample (`bass.3`) |
| `clap2` or `bass_lo.4` | another song sample or slice |
| `.` | hold the last hit one more step |
| `-` | rest |
| `\|` | end of a bar |

A bar has 1, 2, 3, 4, 6, 8, 12, 16, 24 or 48 steps: 4 = quarter notes, 8 = eighths, 16 =
sixteenths, 12 = eighth triplets. With `step=1/8` (or `1/16`, `1/8T`) a pattern can have any
length. `loop` makes a held slice repeat; without it a held slice plays once and then rests.

```
pattern kick 25-40 kick "x - - - - - - - | x - - - - - x -"     kick on 1, extra on bar 2 beat 4
pattern clap 25-40 clap "- - - - x - - -"                        half-time clap on beat 3
pattern hats 25-40 hat "x x x x x x x x" gain=-3                 eighths
pattern growl_a 32 growl "0 1 2 3 4 5 6 7"                       a fill in bar 32 only
```

### Notes in patterns

`pattern notes <name> <track>` gives a track a part in the pattern: note text, as in `notes` on a
clip, one pattern long. A pattern has one part per track. A track with an instrument or a layer
plays its notes on that; any other plain track needs `sample=`, the song sample the notes play.
Without text, the part starts with rests. `octave=` is the octave of degree 1. The notes follow the
pattern's length: `pattern set <name> bars=` cuts them or adds rests.

### Pattern clips

`pattern clip <name> <track> <bar[-bar]>` puts the pattern on the playlist as one block. `<track>`
is only the lane the block sits on: the hits and notes play on the tracks of the pattern's rows and
parts, with those tracks' effects and volume. `mute` on the track of the lane does not mute the
block; `clip set ... mute` does.

```
pattern clip verse lane 9                   one pass of the pattern, at bar 9
pattern clip verse lane 9-16 loop           repeats the pattern to fill bars 9-16
pattern clip verse lane 9 beats=6 start=1   six beats long, from beat 1 of the pattern
pattern trim lane 9 left=2                  the left edge 2 beats later (less than 0: earlier)
pattern trim lane 9 beats=3                 the right edge: 3 beats long
pattern trim lane 9 loop=off                one pass
pattern unique lane 13 name=verse_b         this clip gets its own copy of the pattern
```

An edit of the pattern changes every clip of it. `clip move`, `copy`, `split` and `remove` work on
pattern clips. `clip set ... mute|unmute` works too; other clip keys are refused. Without `loop`, a
clip plays one pass from `start` to the end of the pattern. With `loop`, it starts again at the
start of the pattern. A hit before the left edge does not play; a note held across the left edge
starts there. `pattern remove` refuses a pattern with clips unless you add `clips`. `daw.py` keeps
pattern clips in the file and refuses to render them.

### Named patterns

The channel rack in the editor edits named patterns. They exist only in the Rust model
(`daw-rs`, the editor); `daw.py` keeps them in the song file but doesn't know the commands.

A pattern is a loop of hits on a step grid: `bars` (1 to 64) long, `step` one of `1/4`, `1/8`,
`1/16`, `1/32` or the triplets `1/4T`, `1/8T`, `1/16T`, `1/32T`. It has rows. A row is a plain
track, the song sample its hits play, and a step line with one token per step (`|` between bars
is allowed and ignored):

| Step | Means |
|---|---|
| `x` | a hit at full velocity (127, 0 dB) |
| `x@80` | a hit at velocity 80 (1 to 127). The velocity is the clip's gain: `20*log10(v/127)` dB. |
| `-` | no hit |
| `x@80p-40t7f800q4` | marks after a hit set its pan, pitch and low-pass filter (below) |

Marks follow the velocity, in the order `p`, `t`, `f`, `q`: `p<percent>`, `t<semitones>`, `f<Hz>` and `q<resonance>`. `p-40` pans the hit 40%
left, `p100` is hard right (-100 to 100, whole numbers). `t7` plays the sample 7 semitones up, `t-3.5`
3.5 down (-24 to 24, up to two decimals). Speed and pitch change together, as on a sampler key, so
a hit pitched up is shorter. A `+` may come before the number (`xp+40`). A mark of 0 is the same
as none and is written without it, so a row with no marks is written exactly as before, and a
song file that has none is byte for byte the same. A rest takes no marks. The placed clip gets
`pan` (-1 to 1) and `pitch` (semitones) in the song file, written only when they are not 0; the
hit's velocity is still the clip's gain. The Python renderer refuses a song with a clip that has
one ("render with --engine rust (daw-rs-rust) or the editor"); `daw.py` reads and writes the keys
and the marks as they are.

`f800` plays that hit alone through a low-pass at 800 Hz (a whole number, 20 to 19999; `f20000` is
the same as none). `q4` sets its resonance (0.5 to 12, one decimal, default 0.7) and needs an `f`.
The placed clip gets `filter_hz` and `filter_q`, written only when they are not their defaults; the
clip's sample is built once through the filter (docs/model.md, "Clip filter and row swing"). A step
with no `f` is not filtered, and no other step is changed. The Python renderer refuses a clip with
a `filter_hz`.

`pattern row ... swing=<50-80>` gives one row its own swing, used instead of the pattern's for that
row (pattern clips and `pattern place` both play it). `swing=none` goes back to the pattern's.

A hit plays until the next hit of its row, or the end of the pattern. `swing` is a percent from 50
(straight) to 80: every second step plays later, so that step sits `swing` percent of the way
through its pair (66.7 is triplet swing). A track has one row per pattern.

`pattern place <name> <bar> [times=]` puts the pattern on the playlist at that bar (and again
every `bars` bars). It adds one plain audio clip per hit; it does not remove what is already
there. The pattern keeps the bars it sits at. Every later `pattern row`, `pattern set` or
`pattern row ... remove` takes the clips of each placement out and makes them again, so all
placements follow the pattern.

- A placed clip the user moved or changed by hand no longer matches what the pattern makes, so
  it stays where it is as a plain clip.
- A placement whose clips are all gone (deleted or moved) is dropped when the pattern changes.
- `pattern set step=` or `bars=` keeps the hits. It fails when a hit would fall off the new grid.
- Time signatures: `sig=3/4` (or `sig=3/4,4/4`, one per bar) gives the pattern its own bar length,
  4/4 when left out. A bar has as many steps as fit its beats: at `1/16`, 16 in 4/4, 12 in 3/4 and
  6/8, 14 in 7/8; at `1/8`, 7 in 7/8. A grid that doesn't fit (`1/4` in 7/8) is refused. Every hit
  sits on the beat its step shows. `pattern place` and the song file check that the song's bars
  under each placement have the pattern's lengths; a `signature` command that would break a
  placement is refused until the pattern is unplaced. `[[patterns]]` writes `sig = ["3/4", ...]`
  only when a bar is not 4/4.
- The one-shot `pattern <track> <bars> <sample> "<steps>"` spreads each bar of the line over the
  song bar it lands on, so it follows 3/4, 6/8, 7/8 and signature changes; in a bar that isn't
  4 beats long the line may also have as many steps as the signature's top number (7 in 7/8).
  `step=` is a fixed length in beats and ignores bars.
- `track remove` and `sample remove` refuse while a pattern row uses the track or sample;
  `track rename` renames the rows' track.

```
pattern new beat bars=1 swing=58
pattern row beat kick sample=kick "x - - - x - - - x - - - x - - -"
pattern row beat hat sample=hat "- - x@70 - - - x@70 - - - x@70 - - - x@70 -"
pattern place beat 1 times=8
pattern set beat swing=62            # the 8 placements follow
```

In the song file:

```toml
[[patterns]]
name = "beat"
bars = 1
step = "1/16"
swing = 58.0                 # left out at 50
placed = [1, 2, 3, 4]        # left out when empty
rows = [
  { track = "kick", sample = "kick", steps = "x - - - x - - - x - - - x - - -" },
]
```

### Composing a distinct song

Start from the user's scene, style and emotional direction. Decide what will make this piece
recognizable: a characteristic timbre, a rhythmic gesture, and how its tension develops. Make
these choices yourself and get to writing; they are not a questionnaire or an approval gate.
For an edit to an existing song, preserve its identity unless the user asks to change it.

- When recent song details are already available in the session or supplied references, compare
  the lead sound, hook rhythm and contour, harmonic movement and arrangement. Avoid falling back
  on the same combination. Don't claim a cross-song comparison when that information is absent,
  or open unrelated projects just to satisfy this step. An intentional sequel may share a motif.
- For a new hook, sketch a couple of short ideas with different rhythms or contours and develop
  the one that best fits the brief. Think about entrances, rests, note lengths, accents and phrase
  endings before filling a grid with pitches. Even eighth notes and ascending triads followed by
  descending scales are options, not a default melody template. A sparse repeated note can have
  more character than a busy run. Examples in this guide teach syntax, not melodies to reuse.
- Give each part a job and a relationship to the others: an answer in the lead's gaps, a sustained
  voice against short attacks, or a bass rhythm that changes the feel. Don't automatically double
  the lead with the same preset or a continuous root-third-fifth arpeggio. Shared sounds, unison
  and arpeggios are welcome when they express the brief.
- Keep memorable motifs and useful repetition. Make contrasting sections change the musical
  argument through rhythm, phrasing, harmony, register, texture or instrumentation. Choose what
  the song needs; don't force odd meters, constant fills, new instruments or surprise chords just
  to seem original. Octave shifts and thinning alone don't turn an old hook into a new one.
- Before finishing, review the actual note patterns and sound choices against the brief. Is the
  hook identifiable, does the groove have a purpose, and do the sections create the intended arc?
  Check this separately from render levels. Neither a clean mix nor zero detected repeats proves
  originality or emotional impact, and measurements aren't listening.

### Choosing an instrument

Choose each part's sound before you write its notes. The genre file's `[layers]` list the parts.
Run `instruments` for each part. Name the instrument and describe the sound this part of this
song needs:

```
instruments bright plucked lead
instruments dark sub bass
instruments warm electric piano with a slow attack
instruments airy pad long tail
```

The search compares the describing words with what a test note of each sound measured, not with
the sounds' names. It reads bright, dark and warm; plucked and held; short and long; noisy and
clean; a slow or fast attack; a long or short tail. So a different description lists different
sounds, and the same instrument name alone lists the same ones every time.

It lists only what this computer has: plugins and their presets, sampled instruments and the
built-in instruments. Sounds that fit equally come in turn from each plugin and preset folder and
from dark to bright, so the first rows are different sounds. Each list says how many fit
(`Plugins, 1-10 of 44 that fit:`). When the rows shown miss the sound, run the last line's
command for the next rows (`instruments lead page=2`) or describe the sound another way. A word
that matched no name and no measurement is named at the end. Each result is the command that
loads it. Replace `<track>` with the track's name:

| Command | Does |
|---|---|
| `track set <t> instrument=plugin:"<name>" preset="<preset>"` | A plugin instrument with a preset. A sampled instrument loads the same way. |
| `track set <t> instrument=plugin:"<name>"` | A plugin instrument with its own default sound. |
| `plugins "<name>" presets` | Every preset the search can see for a plugin. |
| `plugins "<name>" test "<preset>"` | Plays test notes on one preset or sampled instrument now and shows what it found. `plugins "<name>" test` alone has all the plugin's sounds tested again in the background. |

- Use a plugin or sampled instrument when one fits.
- Use a built-in instrument only when nothing else fits, and say why in `done`.
- For a new lead or signature sound, compare a few suitable candidates with different attacks,
  sustain or textures. Refine the query or inspect a plugin's presets if the results miss the
  intended sound; a generic pad match for an organ request is not enough. Choose a strong default
  without asking the user to do the search. Reuse a known sound when continuity is wanted.
- Judge the actual timbre and role, not the plugin brand or preset name. One synth can make many
  distinct sounds, while several presets can sound alike. Effects can shape a good choice, but
  adding reverb or bitcrushing to a habitual lead doesn't by itself make a new musical identity.
- Stay inside a sampled instrument's MIDI notes.
- Every plugin and sampled result has been played with a test note, and silent ones are left out.
  The note after each result says how it sounds: dark, warm or bright; whether a held note
  sustains or fades; how fast it starts; the lowest and highest test notes that played; and when
  its pitch isn't the written note. Choose by these and by what the part needs. You don't need
  the user to choose a sound. Write notes inside the range it plays.
- The rows shown are one page of what fits, not all of it and not a ranking of taste. If none of
  them is the sound you described, look at the next page or say it another way before you settle.
- A preset that made no sound in the test says so when you load it: `this preset made no sound in
  the sound test`. Choose another sound, or run `plugins "<name>" test "<preset>"` to test it again.
  The test also shows the pitch against the note written, such as `sounds an octave lower than
  written`, `the same pitch on every key` (a drum) or `more than one pitch on a key` (a chord or
  a sequence). When a sound is whole octaves off, write its notes that much higher or lower.

### Choosing a sample

For one-shot drums and loops, `find` searches the sample library. Say the type and describe the
sound the part needs:

```
find punchy kick
find bright clap length<1
find 808 long tail
find dark snare attack<0.01
find bass loop bpm=140-150
```

- A describing word is compared with what each sample measures, not with its name: bright, dark,
  warm (how bright it is among samples of its type), short, long (its length), punchy, soft (its
  attack), tight (its tail), noisy, clean, and the pairs slow or fast attack, long or short tail.
  Any other word must be in the sample's name or tags.
- The table has the measurements: `len`, `attack` (seconds to the loudest point), `tail` (seconds
  the sound takes to fade), `peak` and `hz` (brightness). Filter by them with `length<2`,
  `attack<0.02`, `tail>1`, `bright=bright` (or `dark`, `mid`, `2000-6000`), and by pack with
  `pack=<part of a pack's name>`.
- With a type, a sample named for the type comes before one that has the type from another word
  (a clap called `clap` before one called `snap`). A sample far longer than is usual for the type
  comes after the rest. To get the long ones, say a length: `long`, `short`, `length>5`.
- The first line says how many samples fit (`1-10 of 93 samples that fit:`). Samples that fit
  equally come in turn from each pack and from dark to bright, short to long, so the first rows
  are different sounds. `page=2` lists the next rows; the last line gives the command.
- A word that fits no sample is left out and named under the table. Say it another way.
- Choose by the measurements and by what the part needs. If none of the rows is the sound you
  described, look at the next page or describe it another way before you settle.

### Built-in instruments

Rust only (`daw-rs`, `daw-rs-rust`, the editor). A track's note clips play on a built-in
instrument instead of their samples (`docs/instruments.md`, "In songs").

| Command | Does |
|---|---|
| `instruments <the sound the part needs> [page=]` | Finds what can play a part; see "Choosing an instrument". |
| `track set <t> instrument=synth [preset=<name>]` | The synth. Presets: Sub, Reese, Growl, Pad, Pluck, Lead, Choir lead, Noise riser (any case). |
| `track set <t> instrument=drums [pads=<a>,<b>,...] [pad<n>=<sample>]` | The 16-pad drum sampler on keys 36 to 51 (`Base key` moves them). |
| `track set <t> instrument=sampler [sample=<name>]` | The sampler with one song sample; slices from its `chop` edit or its transients. |
| `fx <t> set instrument <param>=<value> ...` | A value by name or id, a number in range or `n%`; `<param>=default` goes back to the preset's value. |
| `fx <t> set instrument preset=<name>\|none` | A new preset; the values set before it go. |
| `fx <t> set instrument sample=<name>\|none`, `pad<n>=<name>\|none` | The sampler's sample, a drum pad's sample. |
| `automate <t> "<param>" <bar:value> ... fx=instrument` | A lane on a parameter. |
| `track set <t> instrument=none` | Back to samples; the note clips need a sample first. |

Slice points (Rust only) are kept as a `chop at <seconds> ...` edit on the sample. A `slice`
command replaces the sample's last `chop` edit in its place, or adds `chop at` at the end, and is
one undo step. Slice n starts at point n; slice 0 starts at 0. The sampler in slice mode plays
slice n on the key n above `First slice key` (60, C4, by default).

| Command | Does |
|---|---|
| `slice <sample>` | Lists the slices with their start in seconds and a few words about each (below). |
| `slice <sample> onsets [<dB>]` | Slices at the hits (the `chop onsets` detector, default 9 dB) and keeps the points. |
| `slice <sample> equal <n>` | n slices of the same length (1 to 128). |
| `slice <sample> add <time>` | A new slice start (`0.5s`, `200ms`, `2b`), at least 1 ms from the others. |
| `slice <sample> move <n> <time>` | Moves the start of slice n (not 0), between its neighbours. |
| `slice <sample> remove <n>` | Joins slice n to the one before it. |
| `slice <sample> clear` | Takes the `chop` edit out. |
| `slice <sample> set <n> [pitch=<semitones>] [gain=<dB>] [reverse\|forward]` | What slice n plays with: pitch -24 to 24, gain -60 to 12 dB, reverse. Stored on the sample as `slices = [{ slice = 2, pitch = 3.0, gain_db = -2.5, reverse = true }]`; the defaults (0, 0, forward) are never written. A clip on `<sample>.n` and the sampler in slice mode play them. `add` and `remove` move the settings of the slices after them; `onsets`, `equal` and `clear` drop them. The Python renderer refuses a song that plays them. |

A change that would leave a clip or an instrument on a slice past the last one is refused.

`sample` and `synth` with a `chop`, `slice <sample>`, and `slice <sample> onsets` or `equal` describe
each slice, measured on the chopped audio after every edit, so you can pick a slice without
hearing it:

```
bongo: 17 slices
 0  0.000 s  low hit, loud
 1  0.227 s  high hit, quiet
 2  0.455 s  mid tail, quiet
```

- `low`, `mid` or `high`: half of the slice's energy is below 300 Hz, between 300 Hz and 2 kHz, or
  above 2 kHz.
- `hit` or `tail`: the level jumps at least 6 dB in the slice's first half, to near its loudest,
  or it doesn't (a sound that started earlier and goes on, or a slow fade in).
- `loud` or `quiet`: within 6 dB of the sample's loudest slice, or below that.
- `silent`: the peak is under -60 dBFS.
- A slice with its own `slice set` is measured as it plays. With more than 32 slices the first line
  counts each kind and the list stops at 32.

Setting the same kind again keeps its preset, samples and values. Note clips on the track lose
their samples. A sample a pad or the sampler uses can't be removed. Every change is one undo
step.

### Layer and split tracks

Rust only (`daw-rs`, `daw-rs-rust`, the editor). A layer track has no sound of its own: its note
clips, and the keys played live while it is armed, go to other instrument tracks (its children).
A split is a layer whose children have key ranges. Python reads and writes the `layer` key and
refuses to render it ("render with --engine rust (daw-rs-rust) or the editor").
Note clips go on a layer track the way they go on an instrument track: `clip lay 1-4 notes "1 3 5"`, with no sample.

| Command | Does |
|---|---|
| `track layer <t> add <child> [db=<dB>] [keys=<low>-<high>] [vel=<low>-<high>]` | Adds a child, a track with a built-in or hosted instrument. `db` is its level, -60 to 12 (the notes' velocity is scaled by it, not the child's output). `keys` and `vel` are ranges; keys are numbers or note names (C4 is 60), `all` is the whole range, velocities are 1 to 127. The note clips of `<t>` lose their samples and play through the layer. |
| `track layer <t> set <child> [db=] [keys=] [vel=]` | Changes a child; what is not given stays. |
| `track layer <t> remove <child>` | Takes a child out. Refused for the last child while `<t>` has note clips (`clip remove` them first). |
| `track layer <t> off` | Ends the layer (same refusal). |
| `track layer <t>` | Lists the children. `track <t>` shows the layer too. |

A child keeps its effects, fader, pan and sends, and plays its own clips as well. Layers don't
nest, a child can't be frozen, and a layer track has no instrument or arpeggiator. A muted layer
track sends nothing; a soloed one lets its children sound. A child with an arpeggiator
arpeggiates what the layer sends. A child can't be removed while a layer uses it. Every command
is one undo step. A song with no layer plays and saves as before. File: `layer = [{ track =
"bass", db = -3.0, low = 0, high = 59, vel_low = 20, vel_high = 100 }]`; keys at their default
(db 0, low 0, high 127, vel_low 1, vel_high 127) are left out.

### Arpeggiator

Rust only. An instrument track (built-in or hosted) can play the notes held at each moment as a
run, one at a time, on a grid of note values. It is off by default.

| Command | Does |
|---|---|
| `track arp <t> <mode> [rate=] [gate=] [octaves=] [seed=]` | Turns it on, or changes what is given. Modes: `up`, `down`, `updown`, `random`, `played` (the order the notes were pressed). `rate` is `1/1` to `1/64`, with `t` for triplets and `d` for dotted (`1/8t`, `1/4d`); default `1/16`. `gate` is the length of each step as a share of the step, 0.05 to 1 (or `50%`); default 0.8. `octaves` is 1 to 4 (default 1). `seed` is a whole number for `random`: the same seed plays the same order every time. |
| `track arp <t> <options>` | Changes the options of an arpeggiator that is on. |
| `track arp <t> off` | Turns it off. |
| `track arp <t>` | Shows it. |

The grid is the song's beat grid, so it follows tempo changes and ramps. Each step keeps the
velocity, pan, tune and release of its source note. A run restarts when every note has been
released. It works on notes from clips and on live MIDI input; live input runs on the grid while
the transport plays and free-running when stopped. File: `arp = { mode = "up", rate = "1/16",
gate = 0.8, octaves = 1 }` (`seed` only for `random`). Every command is one undo step.

## The editor's tools: transport and levels

These are tools like `run`, not commands. Call them as tools.

You can't hear, so you check a render with numbers. After `render`, call `levels`:

- `levels` reads the last render: the master and each track (when the render had stems), with peak
  (dBFS), true peak (dBTP), loudness (LUFS, whole file and loudest 3 s), RMS, the share of energy in
  sub, bass, low mid, mid, upper mid, presence and air, the stereo width and the clipped places.
  Width 0 is mono; 50 is two unrelated channels; correlation below 0 means the channels fight.
- `levels render="9-16"` (or a section name, or `all`) renders those bars with stems first. Use it
  after each section. It is the same render as the `render` command, as you.
- `levels source=live seconds=3` listens to the meters while the song plays. It reports silence if
  nothing plays.
- After the figures, `levels` lists problems in the render, one line each: bars, the worst track
  when the render has stems, and the cause. If there are none it prints `no problems found`. See
  "Problems in a render".
- Then come the key lines of the render and, under `key problems`, each sound that is out of key
  or out of tune. A render with no stems prints `key: not checked on this render`. See "Staying in
  key".
- Use it with `measure`, which says what to change. `levels` says how much: a track that peaks near
  0 dBFS or clips needs `track set <t> vol=`; a bass with little energy in `sub` and `bass` has lost
  its low end; a master with a low correlation may not hold in mono.

The transport tools move the editor's playhead:

| Tool | What it does |
|---|---|
| `play` (`from` optional: a bar or section name) | Starts playing. |
| `stop` | Stops playing that you started. |
| `seek` (`to`: a bar or section name) | Moves the play position. |
| `loop` (`section`, or `all`, or `from` and `to`) | Sets the loop range. |
| `record` (`action` start, stop or cancel; `track`, `from`, `count_in`, `punch_from`, `punch_to`, `loop_from`, `loop_to`) | A recording pass on a track, as the record panel does. |

The transport belongs to the user. Rules:

- Use it only in your turn. The user can switch off play and record in Settings, Agent. Record is off
  until they switch it on. When a tool says the user has not allowed it, don't ask again in the same
  turn; say in `done` what you wanted.
### Problems in a render

`levels` prints a line for each of these, and `done` says when the last render has any (these
don't stop it). The line names the bars and, with stems, the worst track. Fix the track it names,
render the bars again with `levels render=<bars>`, and repeat until the line goes.

| Line | What it means | What to do |
|---|---|---|
| `harsh` | 2-6 kHz carries more than 200 Hz-2 kHz and most of the energy. | Cut 2-6 kHz on that track: `eq <track> add bell 3.5kHz -4dB q=1` (a track with no eq needs `fx <track> add eq lowcut 30Hz` first), or turn it down with `track set <t> vol=`. |
| `resonance` | One narrow peak at the same frequency stays far above the frequencies around it. | Cut that frequency: `eq <track> add notch <Hz>` or `eq <track> add bell <Hz> -6dB q=8`. |
| `clipping` | Samples sit flat at the top of the wave. | Turn down what makes the mix too hot with `track set <t> vol=`. Don't leave it to the master. |
| `low crest` | Peaks are close to the average level for a long stretch, as in a square wave. | Turn the track down, or take off its distortion or limiter with `fx <track> remove <n>`. `fx <track>` lists its chain. |
| `phase` | Left and right barely match in a loud part. | Narrow the track: `track set <t> stereo=-50`, or `fx <track> add midside side=-6dB`. |
| `pushed loud` | Few tracks play, and the master raised this render to full loudness. It needs stems, so `levels render=<bars>` shows it. | Render the whole song with `render all` so the loudest part sets the level, or add tracks to the part. |

A `harsh` or `resonance` line in quiet bars still counts: the fix is the same cut.

- Never fight the user for the transport. If the user is playing, `play`, `stop`, `seek` and `loop`
  are refused. If the user is recording, every tool is refused until they stop.
- Don't play to check your work. Use `levels`. Play only when the user asked to hear something, and
  stop what you started.
- A recording pass you start ends when your turn ends. `record action=stop` keeps the takes in the
  song (a loop pass makes a take group; see `clip take`). The input, the monitor and the metronome
  are the user's to set; you can't change them.

## Projects, versions and library tools

These are tools like `run`, not commands. They do what the File menu, the Versions list, Open backup,
the plugin presets list and the sample folders do. They change things in your turn only, never
while the user records, and the user's playback stays theirs.

| Tool | Use it when |
|---|---|
| `save_as` (`name`, `folder` optional) | You want a copy to try something risky on, or a loose song needs to become a project. It copies the project into the projects folder (or a folder inside it) and opens the copy. The old project stays as it was. A name that exists is refused. |
| `rename_project` (`name`) | The user asks to rename the project. Only a project folder in the projects folder; a loose song needs `save_as` first. A name that exists is refused. |
| `import_audio` (`files`) | The user says audio is in their project folder or a sample folder and it is not in the song yet. It copies the files into the project's `samples` folder and adds each as a sample; place them with `clip`. Other folders are refused: ask the user to add the folder to the sample folders in Settings. |
| `import_midi` (`track`, `path`, `at_bar`) | The user has a MIDI file to use. The track needs an instrument. One note clip from `at_bar` (default 1), one undo step. Same folders as `import_audio`. |
| `rescan_samples` | Files were added to a sample folder and `find` does not see them. It waits for the scan. |
| `plugin_presets` (`track`, `fx` optional) | Before you pick a preset for a plugin: lists its presets and the ones the user starred. `fx` is the effect's place in the chain, or `instrument` (the default). A user's star is a hint of taste. |
| `plugin_favourite` (`track`, `name`, `on`) | The user asks to star or unstar a preset. Don't star on your own. |
| `backups`, `open_backup` (`name`) | The song was damaged or the user wants an earlier copy. `open_backup` first saves the song as it is now as a version, then makes the backup the song, as one undo step. |
| `versions` (`limit`), `restore_version` (`hash`) | The user wants an earlier state back. `restore_version` first saves the song as it is now as a version, so nothing is lost, and is one undo step. Both tools say the version they saved: `restore_version` with that hash goes back. |

Prefer `undo` for your last few steps. Use `restore_version` or `open_backup` when the state you want
is older than the undo steps. A song with no versions (a plain folder) can't be restored; use
`save_as` to make a project.

## Blocked plugins

The user can block a plugin in Settings > Plugins. `plugins` and `find plugin` leave a blocked
plugin out, and `fx <track> add plugin <name>` and `track set <track> instrument=plugin:<name>`
refuse it with `plugin '<name>' is blocked; the user can unblock it in Settings > Plugins`. Don't
look for another way to load it. You have no command that changes the block list or the plugin
folders; the user does that in Settings. A song that already uses a blocked plugin loads, and
that track plays silence until the user unblocks the plugin.

## Newer commands: when to use them

The table above has the syntax. Use these when the song calls for them.

- **Recorded takes.** After a loop recording, `clip take <track>` lists the passes, `clip take
  <track> <group> <take>` picks one for the whole range, and `clip take <track> <group> <take> 5 to 7`
  comps that take into bars 5 to 7. The comp is plain clips, so it plays the same everywhere.
- **Moving automation.** `automate clip new <t> <p> <from> <to>` turns a stretch of a lane into a
  clip you can `move`, `copy` to another track or parameter, `trim`, `stretch` and `delete`.
  `automate clip points` rewrites its shape. Use a clip to repeat one filter sweep at each drop.
- **Loops that follow the tempo.** `clip warp <track> <bar> on bpm=<the sample's tempo>` makes an
  audio clip keep its beats through tempo changes. `clip warp ... detect snap=1/16` pins a marker on
  each transient; `add`, `move` and `remove` fix single markers. `clip set ... transpose=<n>`
  shifts pitch without changing length.
- **Several sounds on one key.** `track layer <t> add <child> db= keys= vel=` plays the note clips of
  `<t>` through child tracks, each with its own level, key range and velocity range. Use it for a
  bass that is a sub below C3 and a growl above. `track layer <t>` lists the children.
- **Arpeggios.** `track arp <t> up rate=1/16 gate=50% octaves=2` arpeggiates the notes of a track's
  chords. Modes: up, down, updown, random (with `seed=`), played.
- **Merging clips.** `consolidate clip=3,4,7` renders audio clips of one track into one clip (no
  effects, fader or sends in it). Use it before heavy chops, or to lighten a song with many clips.
- **Starting points.** `template list`, `template new <name>` (the song file must not exist yet) and
  `template save <name>` keep a song as a start. The factory ones use only built-in instruments.
- **Effects.** `fx <track> add plate decay=0.6 wet=30%` is a plate reverb; `convolution ir=<name>` a
  room from an impulse response; `multiband bands=4` a multiband compressor; `splitter` a band split with levels; `pitchfix root=A scale=minor` a pitch corrector; `vocoder bands=24` a vocoder (the track is the carrier, the
  track in its `sidechain` the modulator); `spectrum` an analyser with no effect on the sound; `tremolo`, `autopan`, `midside`, `stepgate`
  and `tape` are modulation, stereo, rhythm and tape effects (see the table). Plate, convolution,
  vocoder, multiband, splitter, pitchfix and these five need the Rust engine, which the editor has. Check a reverb with `levels`: a tail that
  fills `low mid` clouds the mix.
- **Step marks in the rack.** A pattern row's steps take marks after a hit: `x@80p-40t7` is a hit
  at velocity 80, panned 40 percent left, 7 semitones up (pan -100 to 100, pitch -24 to 24). Use
  `p` for stereo hat patterns and `t` for tuned drum fills. A hit with no `t` plays the sample at its
  own pitch.

<!-- word-bank -->
## Word bank

`words` is there only on machines set up for it. It cuts vocals into one playable file per word,
so you can write new lines from those words and place them in a song.

1. `words add "<file, folder or YouTube link>"` queues sources. Add `raw` to skip separating the
   vocals. The work runs in the background, one source at a time.
2. `words` lists each source and its status: queued, downloading, separating, transcribing,
   cutting, ready or failed. Only ready sources have words.
3. `words vocab` lists every word and its number of takes. `words vocab b` lists the words that
   start with b. Add `source=<s>` for one source.
4. Write lines using only listed words.
5. `words place <track> <bar[:beat]> "<line>" [step=1/8] [source=<s>] [tune] [seed=<n>] [level=off]
   [fit=start]` puts one word per step on a track as ordinary audio clips, in one undo step.

In a line, `-` is a rest and `word#3` picks take 3. Repeats of a word use different takes, the
same way every time; `seed=` picks another order. If a word doesn't exist, nothing changes and the
error names it with close matches.

`tune` moves each word with a clear pitch to the nearest note in the song's key and leaves the
rest alone. A line longer than the song runs on, makes the song longer, and reports where it
ended.

`words place` does three things by default and reports each one:

- **Level.** It sets each clip's `gain_db` so the sounding part of the word reaches -20 LUFS, so
  words from different songs match. The boost stops at +12 dB and keeps the peak under -1 dBFS.
  `level: gains -2.1 to 6.7 dB, 0 held by the limit` gives the range. `level=off` leaves the gain
  at 0.
- **Joins.** A word longer than the gap to the next word plays 40 ms past the next word's start,
  then fades out over 10 ms (20 ms on a take with rough edges). A word followed by a rest keeps its
  natural tail up to the next word. `12 words shortened by 4 to 245 ms` gives the cost, and
  `9 words run past their step` counts the words too long for the step. If either number is
  high, use a larger `step=`.
- **Beat.** Each clip starts early enough that the first strong syllable of the word lands on
  its step. The move is at most 120 ms and half a step. At the very start of the song the clip
  is trimmed with `start=` instead. `fit: started 4 to 120 ms early, 14 held by the limit` gives
  the range; a held word's strong syllable lands late by what the limit kept back. `fit=start`
  starts each clip on its step.

`words find <word>` lists a word's takes, the most confident first (clean edges count a little),
with id, source, time, length, pitch and confidence. Words under 0.5 confidence stay hidden from `vocab` and `find` unless you add `all`.
`words remove <source>` deletes a source.
<!-- /word-bank -->

## Working with the user in the editor

The user edits the same song in the editor while you work (docs/editor.md, part 4).

**Each turn:**

1. Start with `changes`, `notes` and `picks`. After a batch, a line such as
   `2 new notes, 1 pick, 3 hand edits: run notes, picks, changes` says something is waiting.
2. Do the work. Answer each note with `note answer <id> "<text>"`.
3. End with `done "<summary>"`. It commits the song file and its notes and options files, with the
   summary as the commit message. Nothing is pushed.

**Rules:**

- Treat the user's hand edits as direction. If they took one hat down 3 dB, carry that to the
  similar places.
- Change a user edit only when you need to, and say why in `done`.
- Never put back a user edit without saying so. If you change something the user changed since your
  last `done`, the command says `you changed <what> at <time> (<detail>)`; mention it in `done`.

**Notes.** The user writes notes in the editor (`<song>.notes.toml` beside the song). `notes` shows
the new ones and marks them read:

```
1 new note:
  [3] (bars 33-40; hat) hats too loud in the drop
```

**Offers.** When offering alternatives, make 2 to 6 versions with meaningfully different choices
around the relevant musical decision. Keep a strong default and continue working. A reverb or
level comparison is useful for ambience or balance, but doesn't demonstrate a distinct lead or
composition. The user hears each version in the editor and picks one, or None. Each `option` line
holds one command; repeat the
number for an option with several commands (the label can be left off on the repeats). `current`
means the song as it is now.

```
offer bass "Bass for drop 1" drop1
option 1 "Square formant" fx bass_a add ott depth=50%
option 1 track set bass_a vol=-3
option 2 "Growl" clip set bass_a 33 sample=growl.2
option 3 "As it is" current
offer end
```

`offer end` tries each option on a copy of the song; if one fails, the offer is not saved and the
error names the option and the command. Offers live in `<song>.options.toml`. `picks` shows the
user's picks; the picked option is already applied to the song. Undo of a pick puts the song back
and opens the offer again. `offer remove <name>` takes an open offer back.

### Tuning a recorded vocal

After the user records, `changes` has a line such as
`new recorded take on track vocals at bar 1, 12.4 s, sample vocals_rec1_take001`. It names the
track to work on. A new take mutes the audio clips it was recorded over on that track, so a second
try plays alone; `clip set ... unmute` brings one back.

1. Check that the song has a key: `song`. If it has none, ask the user or set it with
   `song key="A minor"`.
2. Add the corrector to that track. Leave out `root` and `scale` so it follows the song's key:

   ```
   fx vocals add pitchfix speed=50ms strength=80%
   ```

   That is a natural starting point: the singer's slides and vibrato stay. Use a lower `speed`
   (20 ms) for a tighter hold, or `speed=0ms strength=100%` for the hard, robotic effect the user
   may ask for. Add it before any delay or reverb on the track (`at=1`). A corrector has one
   scale. If the song's sections change key, give `root=` and `scale=` for the section the take
   sings in; if the take crosses a key change, put each part on its own track.
3. Check it. `fx vocals` shows the chain with the root and scale it took from the key.
   `levels render=<bars>` shows the track still sounds at the level it had. To compare, use
   `fx vocals bypass 1` and `fx vocals enable 1`. `measure` reads the sample before the chain, so
   its pitch notes on the take do not show the correction; do not pitch the sample to answer them.
   The user decides how it sounds, so ask them to listen.

The take itself is not changed: `fx vocals remove 1` or Undo gives back the original.

## Staying in key

Every pitched sound stays in the song's key, or in the key of its section or clip. You can't hear a
wrong note, so read the key lines. `measure` and `levels render=<bars>` check the key and print
three lines (`render <bars> stems` checks it too and prints only the key problems):

- `key of the samples:` each audio clip's sample as the clip plays it, with its `pitch`, its
  `transpose` and a pattern's `t`. A sound up to 4 seconds shows its root note; a longer one shows
  the notes it holds. `OUT` marks one that is out of key or out of tune. `no pitch read` and
  `no clear pitch` mean it could not be checked. A sample named as a drum or an effect is listed
  only when it holds a clear, steady note (an 808, a tom).
- `notes outside the key:` how many written notes on each track are outside the key. The replies of
  `clip ... notes`, `clip set`, `roll` and `pattern notes` list such notes when you write them. The
  commands still write them. A drum track's notes choose the drum, so they are not listed.
- `key of the stems:` each track's rendered sound: `in key`, `OUT (bars)`, `no clear pitch`
  (drums, noise, risers) or `SILENT` (it has notes and the render has no sound). It is read from
  the sound, after the instrument and the effects.

Each `OUT` has a line under `problems` in `measure` and under `key problems` in `levels` and
`render ... stems`. The line names the bars and the track:

| Line | What it means | What to do |
|---|---|---|
| `notes outside the key` | Notes you wrote are not in the scale. The line lists them with their place in the clip. | Change them with `roll` or `clip set <track> <bar> notes=`. If the key changes there, say so with `section <name> key=<key>`, or `key=` on the clip, and write the notes in that key: the same note text plays other pitches in another key. Keep a note that is meant (a passing note, a borrowed chord) and say so in `done`. |
| `out of key`, with a sample name | A short sample's root is not in the scale, or 20% or more of a longer sample's tones are outside it. | Retune it: the line gives the semitones for `clip set <track> <bar> transpose=` or for the sample's `pitch` edit. Or use another sample; `find` lists samples in the key. |
| `out of key`, with `it sounds` | 20% or more of the track's tones are outside the key and are not notes you wrote. | Audio: transpose the clips as the line says, or use another sample. An instrument: choose another preset. |
| `not the notes written` | The track sounds other notes than its clips say. The line lists the notes written and the notes heard. `N semitones higher` or `lower` is a transposed preset, or a sample read at the wrong note. `more notes than written` is a chord, an arpeggio or a sequence in the preset. `other notes than written` is a preset that plays its own notes. A note that sounds below C3 can have overtones (a fifth or a major third above it) louder than itself, as a cello or a tuba does; those count as the note. | Choose another preset, or turn the transpose, chord or sequence off in the plugin. Or write the notes the other way: `roll <track> <bar> transpose all pitch=<n>`. For a sample, use another one. |
| `no sound` | The track has notes in these bars and its render is silent: the plugin's preset is silent, it did not load, or the instrument has no sample on those notes. A track that is muted, or whose fader is automated, is not listed. | Test the preset with `plugins "<name>" test "<preset>"`, or choose another sound with `instruments`. |
| `out of tune` | The sound sits 25 cents or more off concert pitch (35 for a short sample). | Audio: `clip set <track> <bar> transpose=<n>` with the value in the line. A sample that notes play: add `tune <note>` to its edits. A plugin: set its tuning to 440 Hz and its fine tune to 0, or choose another preset. |

Fix every key problem before `done`. The first `done` stops when a track whose notes, sample,
instrument or plugin you changed this turn has a key problem, when one of them has notes outside
the key, or when the key was not checked since those changes. Send `levels render=all` (or
`measure all`), fix what it lists and check again. A new song key or section key checks every
track again. If a line is meant, say why in the next `done`'s summary; the next `done` goes
through and says what is still unresolved.

What the check allows, so it doesn't flag a sound that is right:

- A bar may hold the notes and the key of the two bars before it, so a reverb or delay tail over a
  chord change or a key change passes.
- An overtone a fifth or a major third above a note of the key is not a note of its own.
- A glide between notes and vibrato are not notes. A bar under a pitch bend curve is not checked.
- A note that is a whole multiple of a lower note on the same track (an octave and a fifth above it,
  two octaves and a major third) reads as that note's overtone.

What it can't read: notes shorter than about a quarter of a second below C2, and audio made of
short hits with no held tone. Those show as `no clear pitch`.

## Balance rules

These hold in every genre. `done` and `levels` report the number beside each one. You can't hear,
so read the numbers instead of trusting the mix to be fine.

| Rule | The number that shows it |
| --- | --- |
| One thing owns the low end. | `same frequencies` names two tracks that both fill `sub` or `bass` at the same moments, 25% or more of that band each, for about 9 seconds. Cut one with eq or duck one with `sidechain`. |
| One thing is the loudest at any moment. | `too loud` names a track 3 dB or more over the kick's hits, a hat less than 9 dB under them, a backing sound over the vocal, or anything but kick and bass with half of all the tracks' energy. Turn it down or thin it. |
| The sound gets fuller and thinner between sections. | The `fullness` line in `levels`: how many tracks play and how far the level moves across the bars. The same count all the way through means the song stands still. |
| Every sound gets treated. | `done` lists each track you added sound to that has no active effect. A bypassed effect, a level trim, an effect on a group or a send doesn't count. |

To say what a track does when the sound can't, use `track set <t> job=`: `kick`, `drum`, `hat`,
`bass`, `vocal`, `lead` or `pad` (`none` works it out from the sound; a name with `vocal` or `vox`
in it counts as a vocal). To say a track has no effects on purpose, such as a lo-fi sample, use
`track set <t> raw="<why>"`.

`done` only looks at tracks this turn added or gave new clips or an instrument (the raw check) and
tracks this turn changed (the loud check), so a small edit stays small. It needs a render with stems
newer than your last change: `levels render=all` or `render all stems`. When it stops, fix the lines
or say why in the next `done`'s summary; the next `done` goes through.

## Mixing vocals

Use this order for any vocal track. The examples use a
vocal track `vox` and a group `music` that holds everything else. You can't hear the result, so
measure each step with `levels render=<bars>`, compare with the numbers before the step, and ask
the user to listen at the end. The target numbers are starting points.

`levels` reports the vocal and the group before the master, so compare them with each other. The
master figures include the master's own gain.

1. Group the music, so one line of `levels` shows the whole backing:

   ```
   group music keys sub
   ```

2. Clean up the low end. Add a low cut:

   ```
   fx vox add eq lowcut 100Hz slope=24
   ```

   Check: `sub` is 0 and `bass` is under 10 on the `vox` line.

3. Control the dynamics. Set the threshold 3 dB below the vocal's loudest 3 s figure:

   ```
   fx vox add comp threshold=-24dB ratio=3 attack=3ms release=120ms
   ```

   Check: the vocal's peak and loudest 3 s each fall by 3 to 7 dB. If they fall by less, lower the
   threshold. Bring the level back in step 6.

4. Control sibilance. The app has no de-esser, so compress only the top band of a multiband:

   ```
   fx vox add multiband bands=4 cross1=200Hz cross2=2kHz cross3=6kHz b1_ratio=1 b2_ratio=1 b3_ratio=1 b4_threshold=-36dB b4_ratio=6 b4_attack=1ms b4_release=60ms
   ```

   Check: `presence` and `air` on the `vox` line each fall by 1 to 3. If they don't move, lower
   `b4_threshold`.

5. Make room in the music. Use a dip, a duck, or both:

   ```
   fx keys add eq bell 3kHz -3dB q=1.5
   sidechain keys sub from vox depth=2dB release=120ms
   ```

   Check: `upper mid` falls on the track with the dip. The loudest 3 s of a ducked track falls by
   about half of `depth`.

6. Set the vocal against the beat:

   ```
   track set vox vol=+2
   ```

   Check: the loudest 3 s of `vox` is 2 to 5 dB below the loudest 3 s of `music`. Use 2 dB for
   rap and pop and 5 dB for dance music. The `vox` peak stays under -3 dBFS.

7. Add reverb and delay on sends, so the vocal itself stays dry:

   ```
   return verb plate decay=0.45 wet=100% predelay=20ms lowcut=300Hz highcut=9kHz
   send vox verb -16
   return echo delay time=1/4 feedback=30% wet=100% lowcut=400Hz highcut=6kHz
   send vox echo -20
   ```

   Check: the loudest 3 s of `verb` is 10 to 15 dB below `vox`, and of `echo` 15 to 22 dB below.
   If `low mid` on `verb` is over 25, raise its `lowcut`.

To compare a step with and without its effect, use `fx vox bypass <n>` and `fx vox enable <n>`.

## Worked example: an 8-bar riddim drop

This batch was run on one computer with ids its `find` listed (song `guide_drop`, 7 seconds with
the samples cached). Each `<... id from find>` stands for one of those ids: put in an id from
your own `find`, chosen for this song.

```
new key="D# minor" bpm=140 bars=8
section drop 1-8

# find, then change the samples for the song
find 808 long tail
sample 808 <808 id from find> tune D#1 fade out 20ms
find bass loop bpm=140-150
sample growl <bass loop id from find> stretch 150 140 pitch -7 chop beats 1
find punchy kick
sample kick <kick id from find>
find tight clap
sample clap <clap id from find>
find short bright hat
sample hat <hat id from find>

# tracks and buses: one bass sound on several tracks with different chains
group drums vol=-3
track add kick group=drums
track add clap group=drums vol=-3
track add hat group=drums vol=-10
group bass
track add sub group=bass vol=-4
track add growl_a group=bass vol=-6
track add growl_b group=bass vol=-8
fx growl_a add eq lowcut 120Hz
fx growl_a add ott 35%
fx growl_b add eq lowcut 200Hz
fx growl_b add crush 10 mix=40%
fx growl_b add width 1.4
fx sub add eq highcut 120Hz
fx bass add clip 6dB trim=-3dB
fx drums add clip 2dB trim=-2dB
sidechain sub growl_a growl_b from kick depth=6dB release=120ms

# clips
pattern kick 1-8 kick "x - - - - - - - | x - - - - - x -"
pattern clap 1-8 clap "- - - - x - - -"
pattern hat 1-8 hat "x x x x x x x x"
clip sub 1-8 808 notes "1 . . - | 1 . 5, ."
pattern growl_a 1-8 growl "0 - 1 2 | 0 - 3 ."
pattern growl_b 1-8 growl "- 5 - - | - - - 6"
pattern growl_a 8 growl "0 1 2 3 4 5 6 7"        # fill at the phrase end

show
render
measure
```

`measure` answered with these problems (shortened):

```
- the mix peaks +1.2 dBFS before the master (over 0 dBFS): it arrives too hot; loudest is drums ...
- the bus clipper cuts 13.9 dB on 10.6% of samples: the peaks are too high for the loudness ...
- too few layers in drop: median 6 per bar, the reference drop sections have 7.5 to 10
- out of key: bar 25: growl_a: growl.0 measures C1 +11c: not in D# minor: pitch -1.11 puts it on B ...
- clip [84] on sub play 808 at +0.3 dBFS: lower their gain= or add normalize to 808
```

Fix them, then measure again (run the same way):

```
sample 808 + normalize -1
fx kick add clip 4dB
track set drums vol=-6
audition growl.5                       # listen to a slice and read its pitch
sample growl_up growl pitch -1         # shift the whole bass towards the key
pattern growl_a 1-8 growl_up "0 - 1 2 | 0 - 3 ."
pattern growl_a 8 growl_up "0 1 2 3 4 5 6 7"
find texture loop bpm=140-150            # a quiet layer under the drop
sample amb <texture loop id from find> stretch 150 140 pitch -7
track add texture
clip texture 1-8 amb loop              # a 7th layer
measure drop
```

Two problems were left: the bus clipper still cut 12.9 dB on 10.5 % of samples (the bass group's
peaks, mostly the sub: clip them with `fx bass add clip 4dB` or lower the sub), and slice 3 still
measured G. Keep going until `measure` lists no problems, then move to the next section.

## Genres

Use the genre the user asks for. Never use another genre in its place.

Keep reusable genre guidance separate from individual composition choices. A previous project's
key, preset, exact progression or melody shape is not a rule for every future song. If an existing
file mixes them, treat the project-specific details as examples unless the current brief calls for
them. When writing a genre file, record supported stylistic habits and their flexibility; keep
this song's decisions in the song and turn summary. Do not fill research gaps with personal
defaults that later become mandatory. The user's requested blend takes precedence.

1. Run `genre` to see which genres have a file. Run `genre show <id>` before you write any parts,
   and follow that file's tempo, drums, bass, harmony, layers, arrangement and mix.
2. If the genre isn't listed, look it up on the web: tempo, drum patterns, bass, chords, usual
   sounds, song structure and loudness. Use several sources and name them in `[sources]`.
3. Run `genre template`. Write the file where it says, with lower-case letters, digits and `_` in
   the name. Write "unknown" where the sources don't say. Leave `[measured]` and `[references]`
   empty.
4. Run `genre check <id>` and fix what it lists. Then run `song genre=<id>`.

`synth` needs recipes, and only riddim has them. Other genres use samples, plugins and the
built-in instruments. With no `[measured]` data, `measure` skips its comparison with the genre.

## Riddim rules

Use these only for a song in the riddim genre.

From the EDMProd riddim project (`docs/music_research/projects/edmprod_riddim.md`).

- Layers: drops have 7 to 10 sounding tracks per bar; intros 5 to 7; builds 6 to 9. `measure`
  counts them.
- The bass is one sound, resampled and chopped into 1-beat slices (a few half beats), placed on
  two to four tracks with different chains (clean low pass, crushed and wide, filtered). About 4
  slice clips per bar in the first drop, up to 6.5 in the second, covering about 75 % of the beats.
  Use 5 or 6 different slices per section, some an octave down (`sample bass_lo bass pitch -12`).
- The sub is its own track, a held note clip under the bass, mono, low passed, ducked by the kick.
- Kick on beat 1, clap or snare on beat 3 (half-time). Sidechain every bass track or the bass group
  from the kick.
- Group the drums and the bass, and clip each group a little (`fx bass add clip 6dB trim=-3dB`).
  The mix must arrive near the target before the master: the master only polishes.
- Every 8-bar phrase ends with a fill in its last 1 or 2 bars: a bass FX run, a held growl note, a
  zap, a snare tail, or the drums cut for a beat. Before a drop: four eighth-note kicks, then a gap
  with vocal slices, then the drop on the downbeat.
- Drops change every 8 bars: the second half uses other slices, more slices per bar, more track
  changes, a ride or a new layer. Drop 2 sits higher (0, +1, +12 semitones) than drop 1.
- Levels per section against the loudest: intro about -26 dB, build -18 to -10 dB, false drop
  -5 dB, drop -3 to 0 dB, outro -20 dB.
- Work one section at a time: build it, `render`, `measure`, fix, then the next.
