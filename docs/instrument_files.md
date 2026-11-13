# Instrument files

An instrument file is a recorded instrument the app plays itself: a piano, a string section, a
drum kit. It is a folder with one `instrument.toml` and the audio the definition names. No plugin,
no download and no tool is involved, and the `tools` setting plays no part.

This page is the whole format. A converter (for example from SFZ) needs nothing else. To play an
SFZ file as it is, without converting it, see [SFZ files](sfz.md).

Code: the definition is read in `editor/model/src/instfile.rs`, the audio in
`editor/songrender/src/instfile.rs`, and it is played by `Sampler::instrument` in
`editor/instruments/src/sampler.rs`.

## Where instruments live

| Folder | Holds |
| --- | --- |
| `<code>/instruments/` | The instruments that come with the app: `instruments/` in the repository, and the same folder in the install folder (the installer copies it). |
| Each folder in `instrument_folders` | More instruments. `instrument_folders = ["E:/My instruments"]` in `settings.toml`, or **Settings > Sounds > Instrument folders**. |

Each instrument is one folder directly inside one of these:

```
instruments/
  grand_piano/
    instrument.toml
    samples/C4_soft.flac
    samples/C4_hard.flac
```

- The folder's name is the instrument's id: lower-case letters, digits and `_`, at most 64
  characters, not `synth`, `drums`, `sampler`, `none`, `samples` or `plugin`.
- Folders are read in the order above, and inside a folder in name order. An instrument whose id
  or name an earlier one already has is left out.
- A folder whose `instrument.toml` doesn't pass the checks is left out. The other instruments
  still load, and `instruments <words>` ends with what is wrong: `Instrument not loaded:
  <file>: zones: at least one [[zones]] table is needed`.
- The folders are read again at most every 0.3 seconds, so a new or changed instrument shows
  without a restart.

## `instrument.toml`

```toml
name = "Grand piano"
family = "piano"
kind = "pitched"
programs = [0, 1]
words = ["acoustic", "concert", "steinway"]
range = [21, 108]
licence = "CC0-1.0"
credit = "Recorded by A. Person"
gain_db = -3.0
loop_crossfade_ms = 10

[envelope]
attack_ms = 1
decay_ms = 0
sustain = 1.0
release_ms = 250

[[zones]]
file = "samples/C4_soft.flac"
root = 60
keys = [58, 62]
vel = [1, 63]

[[zones]]
file = "samples/C4_hard_1.flac"
root = 60
keys = [58, 62]
vel = [64, 127]
rr = 1

[[zones]]
file = "samples/C4_hard_2.flac"
root = 60
keys = [58, 62]
vel = [64, 127]
rr = 2
```

An unknown key anywhere is an error that names the key.

### Top level

| Key | Needed | Value | Default |
| --- | --- | --- | --- |
| `name` | yes | The name a user sees and loads it by. No `"`, no `:`, no line break; not one of the words an id can't be. | |
| `family` | yes | One lower-case word that groups it in lists: `piano`, `strings`, `brass`, `woodwind`, `sax`, `choir`, `drums`. | |
| `kind` | yes | `"pitched"` or `"kit"`. | |
| `licence` | yes | The licence of the audio, as an SPDX id where one exists (`CC0-1.0`, `CC-BY-4.0`). | |
| `id` | no | Must equal the folder's name. | The folder's name |
| `programs` | no | General MIDI programs it stands for, 0 to 127 (0 = Acoustic Grand Piano). | `[]` |
| `words` | no | More words the search finds it by. | `[]` |
| `range` | no | `[lowest, highest]` MIDI key it is meant to play. It is what lists show (`plays A0-C8`). | The lowest and highest key of the zones |
| `credit` | no | Who recorded it; any text. | `""` |
| `gain_db` | no | Level of the whole instrument, -60 to 12 dB. A new track's Volume starts here. | `0` |
| `loop_crossfade_ms` | no | Crossfade at a loop's end, 0 to 1000 ms. | `10` |
| `[envelope]` | no | See "Envelope". | |
| `[[zones]]` | yes | One or more, see "Zones". | |
| `[key_names]` | no | Kits only, see "Kits". | |
| `[sound]` | no | What it sounds like, see "What it sounds like". | Measured by the app |

MIDI keys are whole numbers from 0 to 127; 60 is C4, 21 is A0.

### Envelope

| Key | Value | Default |
| --- | --- | --- |
| `attack_ms` | 0 to 10000. A new track's Attack starts here. | `1` |
| `decay_ms` | 0 to 20000. | `0` |
| `sustain` | 0 to 1: the level a held note settles at after the decay. | `1` |
| `release_ms` | 0 to 20000. A new track's Release starts here. | `200` (`50` for a kit) |

Recorded notes carry their own shape, so most instruments keep `sustain = 1` and set only the
release.

### Zones

A zone is one audio file with the keys and velocities it plays on.

| Key | Needed | Value | Default |
| --- | --- | --- | --- |
| `file` | yes | The audio file, relative to the instrument's folder, with `/`. It must stay inside the folder (no `..`, no drive, no leading `/`) and end in `.flac` or `.wav`. | |
| `keys` | yes, or `root` | `[lowest, highest]` MIDI key, both included. | `[root, root]` |
| `root` | yes, or `keys` | The MIDI key the file sounds at. May have a fraction for a measured pitch (`58.51`); then `keys` is needed. | The lowest key of `keys` |
| `vel` | no | `[lowest, highest]` velocity, 0 to 127, both included. | `[0, 127]` |
| `rr` | no | Round-robin slot, 1 to 32. | `1` |
| `tune` | no | Cents added to the pitch, -1200 to 1200. | `0` |
| `gain_db` | no | Level of this zone, -60 to 24 dB. | `0` |
| `loop` | no | `[start, end]` in frames of the file; `end` is the first frame after the loop. A held note plays to `end` and then goes round the loop. | No loop |
| `one_shot` | no | `true`: the file plays to its end whatever the note's length. Can't be combined with `loop`. | `false` (`true` in a kit) |
| `choke` | no | Choke group, 1 to 16; 0 for none. | `0` |

How a note finds its zone:

- **Key.** The zones whose `keys` hold the note's key. A key no zone holds is silent, and a render
  says which notes: `Grand piano has no samples for C8: those notes are silent (it plays A0-B7)`.
- **Pitch.** The file plays faster or slower by the distance from `root` to the key, plus
  `tune`. That holds for a kit too: a hit on one key with no `root` plays at its own pitch, since
  `root` is then that key.
- **Velocity.** Of those, the zones whose `vel` holds the velocity. Layers that meet (`[1, 63]`
  and `[64, 127]`) leave no gap. A velocity that falls between two layers plays the nearer one.
- **Round robin.** Zones with the same `keys` and `vel` and different `rr` play in turn, in `rr`
  order, starting with the lowest when a render or playback starts. So a render is the same
  every time.
- At most 32 zones may cover one key at one velocity.

### Audio files

- FLAC or WAV (the content decides, not the file's ending). WAV: 8, 16, 24 or 32-bit whole
  numbers or 32-bit float. FLAC: any bit depth.
- Mono or stereo. Of a file with more channels, the first two are used.
- Any sample rate. The player reads the file at the rate the song needs.
- Two zones that name one file share one copy in memory.
- Leave no silence before the sound starts: it would delay the note.

### Kits

A kit (`kind = "kit"`) is a drum kit: each key is its own sound.

```toml
name = "Studio kit"
family = "drums"
kind = "kit"
programs = [0]
licence = "CC0-1.0"

[key_names]
36 = "Kick"
38 = "Snare"
42 = "Closed hi-hat"
46 = "Open hi-hat"

[[zones]]
file = "kick.flac"
keys = [36, 36]

[[zones]]
file = "snare_soft.flac"
keys = [38, 38]
vel = [1, 80]

[[zones]]
file = "snare_hard.flac"
keys = [38, 38]
vel = [81, 127]

[[zones]]
file = "hat_closed.flac"
keys = [42, 42]
choke = 1

[[zones]]
file = "hat_open.flac"
keys = [46, 46]
choke = 1
```

- Zones are one-shots unless a zone says `one_shot = false`.
- **Choke groups.** A note on a zone in group n stops every sounding note of group n with a short
  fade. Put the open and closed hi-hat in one group.
- `[key_names]` names keys: `<MIDI key> = "<name>"`. Lists show them (`keys C2 Kick, D2 Snare`),
  so the song agent knows which key is which drum. Use the General MIDI drum keys (36 kick,
  38 snare, 42 closed hi-hat, 46 open hi-hat, 49 crash, 51 ride) so MIDI files play right.
- `instruments <words>` finds a kit by the words of its key names too, and the row then says
  which key: `instruments cowbell` gives `track set <track> instrument="Drum kit"   (Cowbell is
  key G#3)`.
- A hit's level follows its velocity a little less than a held note's: Velocity sensitivity
  starts at 0.8 for a kit and at 1 for a pitched instrument.

## In a song

A track plays an instrument file through a `[plugins.<key>]` table, as it does every built-in
instrument (`docs/instruments.md`, "In songs"):

```toml
[plugins.grand_piano_keys]
name = "Grand piano"
id = "builtin:inst:grand_piano"
format = "builtin"
params = [
  { id = 3, name = "Cutoff", value = 4000.0 },
]
```

`track set <track> instrument="Grand piano"` writes it (`docs/guide/sounds.md`); the key
is the id and the track's name. The song holds the id and the values that were set, never the
audio or a path.

| Id | Parameter | Range | Starts at |
| --- | --- | --- | --- |
| 0 | Volume | -60 to 12 dB | The file's `gain_db` |
| 1 | Attack | 0 to 10000 ms | The file's `attack_ms` |
| 2 | Release | 0 to 20000 ms | The file's `release_ms` |
| 3 | Cutoff | 20 to 20000 Hz | 20000 (the filter is left out) |
| 4 | Tune | -48 to 48 semitones | 0 |
| 5 | Velocity sensitivity | 0 to 1 | 1 (0.8 for a kit) |

`fx <track> set instrument <parameter>=<value>` sets one and `automate <track> "<parameter>" ...
fx=instrument` draws a lane on one.

A song that names an instrument this computer doesn't have still opens. `tracks` says `(built-in,
not installed: it plays silence)`, a render's notes name the track and say the instrument is not
installed, that track is silent and every other track plays.

## How much is read

An instrument can hold more audio than fits in memory at once, so not all of it is read.

- **Offline render.** Before it starts, the render reads the zones the track's notes play, with
  every round-robin slot of them, and nothing else. A note it didn't foresee (an arpeggiator's,
  for example) reads its zone when it arrives; an offline render may wait for a file.
- **Live play.** Each playing instrument reads on a thread of its own, never on the audio
  thread. First the zones the song's notes play. Then the other zones, from the middle of the
  keyboard outwards, while all live instruments together hold less than 1 GiB of decoded audio
  (`PRELOAD_BYTES`). Past that, a zone is read only when a note asks for it.
- **A note whose zone isn't read yet is silent**, and asks for the zone, so the next note on it
  plays. Playback never stops to wait. Once the zones are read, live play gives the same output
  as the offline render.
- Decoded audio takes about 8 bytes per frame and channel (the file as 32-bit float, plus the
  half-rate copies the player uses to pitch a note up cleanly).
- An instrument's audio is dropped when no track plays it.
- A file that can't be read is named in the render's notes; its zone is silent.
- At most 64 notes of one instrument sound at once; one more takes the place of an older one.

## What it sounds like

`instruments <words>` shows each instrument with a measured description (`warm, sustains, attack
72 ms, plays A#1-F4`), and compares describing words (`dark`, `plucked`, `slow attack`) with it.

The description comes from the `[sound]` table of the definition when it has one. Nothing is
played then, so the search is fast and every program shows the same, also one that can't play
audio (`daw-rs` with the Python engine).

```toml
[sound]
tone = "warm"
attack_ms = 72
sustains = true
decay_ms = 0
mean_hz = 744.9
noise = 0.0
low = 34
high = 65
pitch = "follows"
off_semis = 0
off_cents = 0.0
```

| Key | Needed | Value |
| --- | --- | --- |
| `tone` | yes | `"dark"`, `"warm"` or `"bright"`. |
| `attack_ms` | yes | Milliseconds a note takes to reach its level, a whole number. |
| `sustains` | yes | `true`: a held note keeps playing. `false`: it fades. |
| `low`, `high` | yes | The lowest and highest MIDI key that sounded. The row shows them as note names. |
| `decay_ms` | no | Milliseconds a held note takes to fall to a tenth of its peak; 0 when it holds. |
| `mean_hz` | no | The mean frequency of the test note; higher is brighter. |
| `noise` | no | 0 (a pure tone) to 1 (noise). |
| `pitch` | no | `"follows"` (one pitch that moves with the key), `"fixed"`, `"many"` or `"none"`. |
| `off_semis`, `off_cents` | no | For `"follows"`: how far the sound is from the key played. |

The values are what the app's sound test measures: the tone, attack and fade of the middle key of
a pitched instrument (the lowest key of a kit), and the pitch over the whole range.
`build_instruments.py` writes the table (see "Building the recorded instruments"). It is not
measured again when the audio changes: run `python tools/music/build_instruments.py
--measure-only`.

For a definition without the table, a program that plays audio (`daw-rs-rust`, the editor) plays
the test notes in its own process and keeps the result in
`%LOCALAPPDATA%\music-editor\instrument-sounds.json` (the environment variable
`MUSIC_INSTRUMENT_SOUNDS` names another file). That result is measured again when the definition
or one of its audio files changes. `daw-rs` with the Python engine shows no description for it.

## Notes without an octave

`clip <track> <bars> notes "1 5"` and `pattern notes <name> <track> "1 5"` without `octave=` get
the octave in the middle of a pitched instrument file's range: the octave from the key's first
degree up whose middle is nearest the middle of `range` (of two equally near, the lower). A
trombone that plays A#1-F4 gets octave 3 in C major and octave 2 in G major. It depends on the
instrument and the key alone, so every clip of a track gets the same octave. A note written with
`octave=`, or moved outside the range with `'` and `,`, is where it was put, and is silent when
no zone holds its key. Kits, the synth, the drum sampler, the sampler and plugins keep octave 1.
Code: `named::default_octave`.

## Names, and generated instruments

Instrument files and generated instruments (devices that make their sound with no audio files)
are one list: `music_model::named`. The name lookup of `track set`, the **Instruments** list of
the `instruments` search and the instrument panel's list all read that list, so both kinds load,
search and show alike.

A name is matched without regard to case. The start of a name is enough when only one instrument
starts that way. An instrument file comes before a generated instrument with the same name.

To register a generated instrument:

1. Add one entry to `GENERATED` in `editor/model/src/builtin.rs`: `Generated { word, id, name,
   family, words, programs, range, set }`. `word` is the name
   `instruments::generated::percussion_keys::make` builds the device by, `id` is the id its song
   table has (`builtin:gen:<something>`), `range` is the lowest and highest key it plays and
   `set` is the short text of what can be changed, which ends its `instruments` row.
2. A device that `percussion_keys::make` doesn't build also needs an arm in `make` in
   `builtin.rs` and in `device_for` in `editor/songrender/src/builtins.rs`.

`named::generated()` turns the entries into the list's rows. The parameters, the song checks,
the measured description (`builtins::sound`) and the default octave come from the entry and the
device. Nothing in the commands, the search or the panel changes. The five registered now are in
`docs/instruments.md`, "Generated instruments".

The synth's factory presets are in the same list, with no entry in `GENERATED`:
`named::generated()` adds one row per preset of `instruments::synth::presets::LIST` after the
generated instruments, with the id `builtin:synth`, the preset's name as `preset` and the family
`synth <group>` (`docs/instruments.md`, "Factory presets"). A new preset in that list is an
instrument with a name without another step, apart from its line in
`editor/model/src/synth_sounds.txt`, which is its measured description
(`builtins::synth_preset_sound`).

No two instruments that come with the app have the same name
(`editor/model/tests/named_instruments.rs` checks the recipes, the generated instruments and the
presets). If a file a user adds has a name a generated instrument or a preset has, the file is
the one the name loads. `List::of_program` gives the instrument for a General MIDI program:
when several stand for it, an instrument file, then a generated instrument, then a synth preset.

## Building the recorded instruments

The instruments that come with the app are built from open-licensed recordings. Their audio isn't
in the repository (`/instruments/*/` is ignored). One recipe per instrument is:
`instruments_src/<id>.toml`.

Rebuild all of them from the repository folder:

```
python tools/music/build_instruments.py
```

It needs:

- Python 3.11 or later with `numpy`, `scipy` and `soundfile` (`pip install numpy scipy soundfile`).
- The source libraries in the tools folder of the settings (`VCSL`, `VSCO-2-CE` and
  `libs/<name>`), or in the folder the environment variable `MUSIC_SOURCES` names.
- `cargo`, for the checks and the demo audio. `--no-check` builds without it.

| Argument | Does |
| --- | --- |
| `<id> ...` | Builds only these instruments. |
| `--out <folder>` | Writes there instead of `instruments/`. |
| `--force` | Builds again an instrument whose recipe hasn't changed. |
| `--no-check` | Skips the checks. |
| `--check-only` | Runs the checks on what is built. |
| `--measure-only` | Plays the app's sound test on what is built and writes each `[sound]` table. Builds and changes no audio. With ids: only those. |
| `--demos <folder>` | Renders `<id>_phrase.wav` for each instrument, and `demo_list.json` when every instrument is built. |
| `--copy-to <folder>` | Copies the built instruments to another `instruments/` folder. |
| `--jobs <n>` | Instruments built at once. |

An instrument whose recipe is unchanged isn't built again. A folder in `instruments/` that this
tool built and that has no recipe any more is removed. The run ends with the size of each
instrument and the total, and fails when the total passes 1.4 GB. Results go to
`reports/instruments/` (`table.md`, one JSON per instrument in `build/`).

What the converter does to each recording:

1. Reads it (WAV, FLAC or OGG) and resamples it to 48 kHz when the source is above 48 kHz.
2. Cuts the silence before the note, 3 ms before the level first passes -40 dB of the peak, and
   the silence after it.
3. Shortens it to `max_seconds` with a fade of `fade_seconds`. A looped recording ends just after
   its loop instead.
4. Measures its pitch and writes the difference from the note as the zone's `tune`. The pitch is
   the note's period; where no period reads within a semitone (a timpani, a tremolo, the top of a
   piano), it is the partial at the note's pitch. A blend is measured after mixing.
5. Normalises it to -1 dBFS and writes the level it had in the zone's `gain_db`, so the layers keep
   their difference.
6. Writes FLAC: mono when the two channels are the same within -35 dB, 16-bit with dither unless
   the recording's range from peak to noise floor is above 90 dB.

After a build, the tool plays the app's sound test on each new instrument and writes what it
measured into the definition's `[sound]` table ("What it sounds like"). `--no-check` skips this
too, since it needs `cargo`.

A loop comes only from the source: `loop_start` and `loop_end` of its SFZ file, or the loop in the
WAV file. The instrument's `gain_db` puts the loudest 400 ms of a middle note at velocity 80 at
-28 dBFS RMS, lowered when the loudest zone at full velocity would pass -1 dBFS.

### The recipe

The top of a recipe is the definition's own keys (`name`, `family`, `kind`, `programs`, `words`,
`range`, `licence`, `credit`, `loop_crossfade_ms`, `[envelope]`) and these:

| Key | Meaning |
| --- | --- |
| `source` | The library's folder under the tools folder: `VCSL`, `libs/meatbass`. A part or a key can name another. |
| `licence_file` | The library's licence file, relative to `source`. The instrument isn't built when the file isn't there. `licence_files = { "<source>" = "<file>" }` for more than one source. |
| `blend` | `true`: the parts are mixed into one file per note instead of each playing its own keys (a section of several instruments). Needs `range`. |
| `level_db` | Moves the instrument's level from the common target. |
| `level_key` | The key the level is measured on. Default: the middle of the range, 38 for a kit. |
| `demo` | The phrase of the demo audio: `melody`, `chordal`, `pluck`, `kit`, `timpani`. `demo_notes`, `demo_range`, `demo_tonic`, `demo_minor` and `demo_keys` change it. |

`[options]` holds for every part:

| Key | Meaning | Default |
| --- | --- | --- |
| `step` | Keeps one note every this many semitones. | `3` |
| `layers` | Dynamics kept at most: the softest, the loudest and the middle. | `3` |
| `round_robins` | Takes kept per note and dynamic. | `1`, `2` for a kit |
| `max_seconds`, `fade_seconds` | Length kept and the fade at its end. | whole file, `0.5` |
| `octave` | Octaves added to the notes in the file names. Left out: found by measuring. | measured |
| `tune` | `false`: no pitch measurement. | `true` |
| `mono`, `bits` | Force mono or stereo, 16 or 24. | measured |
| `start_db`, `pre_ms` | Where a note starts: the level under the peak, and the time kept before it. | `-40`, `3` |
| `layer_step_db` | A louder layer is at least this much above the softer one. | `3` |
| `layer_range_db` | The softest and the loudest layer of a key are at most this far apart: the softer ones are raised. For hits whose recorded layers are much further apart than the velocity needs. | as recorded |

A pitched instrument has one or more `[[parts]]`:

| Key | Meaning |
| --- | --- |
| `folder`, `folders` | Where the files are, relative to the source. |
| `match` | A regular expression on the file name without its ending, with the groups `note` (`A#3`, `Bb3`, `As3`), `dyn`, `rr`, or `index` (a number: the key is `index_base + index_step * index`), or `label` (a name with no note: the note is the measured pitch, inside `pitch_range`). Left out: the note, `v<n>` or `vl<n>` and `rr<n>` are found in the name. |
| `skip` | A regular expression: files it finds are left out. |
| `files` | A table from file name (without its ending) to key, for names that hold no note: `[parts.files]` with `"F3_01" = 53`. Only the files in the table are used, a file of the table that isn't there is an error, and `octave` is 0. `match` can still name `dyn` and `rr`. |
| `dyn` | The dynamics to keep, soft to loud, instead of `layers`. |
| `keys` | The keys the part plays. Default: the range, or what it has recordings for. |
| `notes` | Only recordings between these two notes are used. |
| `step`, `round_robins`, `octave`, `max_seconds`, `fade_seconds`, `start_db`, `pre_ms` | As in `[options]`, for this part. |
| `gain_db`, `transpose` | Level of the part, and semitones added to its notes. |
| `loops`, `sfz` | `loops = true` takes the source's loops; `sfz` lists the SFZ files that hold them. |
| `tag` | Starts the part's file names, when two parts would write the same name. |
| `mic_folders`, `mic_suffixes`, `mic_gains_db` | One recording made with several microphones, in folders or as name endings: they are summed. With both, microphone `n` is in folder `n` and its names end in ending `n`. |
| `fade_keys`, `fade_low`, `fade_high`, `reach` | In a blend: the part fades in and out over this many keys where another part shares the range, and a recording is used at most `reach` semitones from its note (default 4). |

A kit has one `[[keys]]` per key: `key`, `name` (the key's name in the piano roll), the part keys
`source`, `folder`, `match`, `skip`, `mic_folders`, `mic_suffixes`, `mic_gains_db`, and `layers`,
`round_robins`, `choke`, `tune` (semitones), `gain_db`, `max_seconds`, `fade_seconds`. `level_db`
is for a key taken from another library than the kit's own: its loudest hit plays this many dB
under the kit's loudest hit.

After a change to a recipe's `licence`, `credit` or source, run `python tools/music/credits.py`
and `python editor/tools/licences.py --instruments`. They rewrite `tools/music/CREDITS.md` and the
recorded instruments' part of `docs/licences.md` and `docs/licences.txt` (Help > Licences). The
notices that CC BY 4.0 and MIT ask for are in `instruments_src/notices/`.

## Tests

From `editor/`. All of them make their own audio (short sines), except the last, which checks
the built instruments in `instruments/` and passes with a printed line when there are none.

| Command | Covers |
| --- | --- |
| `cargo test -p music-model --lib -- instfile named` | The definition's checks, which zone a note plays, names. |
| `cargo test -p music-model --test named_instruments` | Loading by name, the errors and their usage line, the values, save and reload, a kit's keys, a missing instrument, the search rows (order, a kit found by a key's name, the sound from `[sound]`), the octave of notes without one, `sample`. |
| `cargo test -p music-library --lib -- find_leaves` | `find` leaves the catalogue's instruments out. |
| `cargo test -p music-instruments --test instrument` | The player: late zones, one-shots, choke groups, round robin, the parameters. |
| `cargo test -p music-instruments --features rt-check --test rt_alloc` | No allocation on the audio thread. |
| `cargo test -p music-songrender --test instrument_files` | Offline render: pitch, level, layers, loops, the same output twice, kits, a missing file, the measured description. |
| `cargo test -p music-editor-core --test live_instrument_file` | Live play before and after the zones are read, against the offline render. |
| `cargo test -p music-songrender --test recorded_instruments` | Every built instrument: it loads, every key in its range sounds, each key is within 10 cents, nothing clips at full velocity, a louder layer is louder and brighter, every kit key has a name, the definition has a `[sound]` table. `RECORDED_INSTRUMENTS` names another folder, `RECORDED_INSTRUMENTS_ONLY` a list of ids. `build_instruments.py` runs it and writes `reports/instruments/table.md`. |
