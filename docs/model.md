# Song model and commands

The song model and the command layer are the `editor/model` crate (`music-model`, library name
`music_model`). It is a port of `tools/music/daw/` (`song.py`, `commands.py`, `edit.py` names,
`changes.py`, `notes.py`, `songlock.py`, `songgit.py`, `layout.py`, `settings.py`). It reads and writes the
song file and runs every `daw.py` command with the same syntax, output and errors.

Status: wave 1, 2026-11-06, branch `feat/rust-model`. Wave 2, 2026-11-06, branch
`feat/app-model`: the app and its MCP tools run commands through this crate in process
(`editor/core/src/session.rs`, `docs/editor.md` part 8). The render worker (`worker.py`) still
makes the audio the window plays, and the sound commands still reach Python through `PyBridge`.

Added in wave 2:

- `commands::Batch` runs a batch one line at a time: `step` runs the next command, `stop` ends
  the batch before its next line, and `finish` adds the closing lines. `run_batch` is `step` until
  it returns false, then `finish`, so its output is unchanged. The app uses it to show a long
  batch's progress and to run hand edits between its lines.
- `Session::new_run` resets the per-run state, for a session kept open across many runs.
- Speed-ups for a session kept open. A simple edit on `riddim_01` (7082 lines) went from about
  110 ms to about 45 ms:
  - The song file isn't read again when its time and size are the ones this session wrote.
  - The new song is dumped once per edit, and the text that was validated is the text written;
    it isn't read back.
  - `changes::diff` skips tracks whose clips are equal.
  - The changes log finds its last entry number from the end of the file instead of parsing it
    all, and a hand edit's log entry doesn't read the agent's past entries.
  - `toml` 0.9 (with `preserve_order`) parses a song about twice as fast as 0.8.
- `PyBridge` takes the Python path, extra environment variables and a log file for the bridge's
  errors, and `warm()` starts the process before the first sound command.

## Built-in instruments

`builtin` (in `editor/model/src/builtin.rs`) describes the built-in instruments for the song checks
and the commands: their ids, parameters (with panel groups), presets and the values under a
preset. It reads them from `editor/instruments`, so the model depends on `music-instruments` and
`music-engine`. A built-in instrument is a `[plugins.<key>]` table with `format = "builtin"` and
the new keys `preset` and `samples`; `PluginInst::is_builtin` tells them apart. `HOSTED_FORMATS`
is the VST3 and CLAP list the plugin commands take.

**Instruments with a name.** `instfile` (`editor/model/src/instfile.rs`) reads instrument files
(`docs/instrument_files.md`): the definitions and the folders they live in (`<code>/instruments`
and the settings key `instrument_folders`), no audio. In a song one is a built-in table with the
id `builtin:inst:<id>` and the kind word `instrument`; `builtin::base_values` gives its starting
values from the file. `named` (`editor/model/src/named.rs`) is the one list of every instrument
that loads by a plain name: the instrument files, then what `generated()` adds: the generated
instruments (`builtin::GENERATED`) and the synth's presets.
`track set <t> instrument="<name>"` looks the name up there (`List::find`: any case, a start of
the name that only one has, and errors that list the close names), the `instruments` search
lists them under **Instruments** with the command that loads each, and the instrument panel
shows them by family (`List::by_family`). `find` and `sample` no longer offer the catalogue's
`instrument/<name>` rows, which `sample` can't load; their errors say the command that works.

## Layer tracks and the arpeggiator

`layer.rs` (model) reads and checks the two track keys; they stay plain tables on the track, so
the Python twin reads and writes them untouched. `Track.layer` is a list of tables (`track`, `db`,
`low`, `high`, `vel_low`, `vel_high`) and `Track.arp` a table (`mode`, `rate`, `gate`, `octaves`,
`seed`). `layer::links` and `layer::arp_of` read them as `Link` and `engine::arp::ArpSpec`;
`check_layer` and the song check refuse unknown keys, a child that is missing, frozen, without an
instrument or a layer itself, and an arpeggiator on a track without an instrument. The track key
order is `instrument, layer, arp, frozen`. Commands are in `commands/layer.rs`
(`docs/guide/layers.md`). A song with neither key is written exactly as before.

The arpeggiator's rules live in the engine crate (`engine/src/arp.rs`) and both paths use them:

- Clips: `songrender/src/mapping.rs` turns the note clips of an arpeggiated track into the run at
  map time (`arpeggiate`). Steps sit on `TempoMap::frame_of_beat(k * rate)`, so tempo steps and
  ramps are exact. A layer's notes go through the child's arpeggiator.
- Live input: `ArpLive` in the node (`process.rs`) takes the live note events of an instrument
  with an arpeggiator and plays the same run. Clip notes bypass it.
- `ArpSpec::pick` chooses the note of a step; `random` uses splitmix64 on the seed and the step
  number, so a seed gives the same order every time.

Layers are mapped, not run: `mapping.rs` copies the layer track's notes into each child's note
clips (key range, velocity range, level as a velocity scale), so live and offline are the same
notes. Live keys (`Player::play_key`, MIDI thru in `core/src/midi.rs`) do the same fan-out through
`Live::layer_targets`. The render cache key adds layer and arp data only when present.

Tests: `engine/tests/arp_live.rs` (3), `songrender/tests/layer_arp.rs` (12: beats and pitches
through a tempo change and a ramp, every mode, seeded repeat, split keys, velocity range and level,
a layer null test against the same clip on the child, the live arpeggiator equal to the mapped
one), `core/tests/live_layer_arp.rs` (3: live equals offline, 30 dB down) and the thru fan-out
test in `core/tests/midi.rs`.

## The crate

| Module | Holds |
|---|---|
| `song` | The song file types, their checks (unknown keys are errors) and the TOML reader and writer. The writer keeps `song.py`'s key order and number format, so a save gives the same bytes as Python. |
| `fx`, `edit`, `theory` | The effect list and value ranges, the edit names, keys and note names. |
| `roll` | Note text as notes: reading it (velocity, pan, fine-pitch, mute and slide marks, voices, steps down to 1/48 beat), pitches in the song key, and writing notes back as the shortest text that keeps them. The `roll` command (`commands/roll.rs`) and the piano roll use it. |
| `commands` | `Session` (one song and the commands run on it), the tokenizer, the parsers, batches, and the 30 commands in `commands/cmds.rs`. |
| `changes`, `sidefiles` | `changes.jsonl` (what each command changed), the notes file and the options file. |
| `layout` | Where a song's undo steps, logs, renders and player output go: in a project folder or beside a flat song. |
| `lock`, `git`, `settings`, `paths` | The song lock, the song commit for `done` and `pick`, the settings file and path rules. |
| `py` | Python's text rules where output depends on them: number formats, rounding, `repr`, `str.split`. |
| `seams` | The traits the audio side implements (below). |
| `pybridge` | The seams backed by the Python tools, for `daw-rs` until the engine implements them. |
| `cli` | The command line as a function: `run(argv, default_engine, make_backends)`. `daw-rs` and `daw-rs-rust` are two binaries that call it with different seams. |

The `Session` keeps these rules from `commands.py`:

- A song name is looked up as a project (`<projects>/<name>/<name>.song.toml`) first, then in
  each song folder.
- Each command takes the song lock and reads the song again if the file changed.
- A changing command runs on a copy. When the song changed, it is saved and the old text is kept
  for undo (the last 500). A new change clears the redo steps.
- Each command is appended to `commands.log` as `time <tab> who <tab> result <tab> command`.
  Changes go to `changes.jsonl`.
- Errors carry the command's usage. A Python bug that `commands.py` reports as an internal
  error is reported with the same text.

Where the files go (`layout`, the same rules as `layout.py` and `editor/core/src/project.rs`):

| | Project (`x/x.song.toml`) | Flat song (`songs/x.song.toml`) |
|---|---|---|
| Undo and redo | `x/.history/` | `.history/x/` beside the song |
| `commands.log`, `changes.jsonl` | `x/` beside the song | `<reports>/x/` |
| Renders and auditions | `x/renders/` | `<reports>/x/` |
| Player output | `%LOCALAPPDATA%/music-editor/cache/x-<hash>/` | `<reports>/x/outputs/` |
| `samples/...` paths | Kept relative to `x/`, so the project plays after it moves | Full path |

A command for a project that moved fails at the lock and makes no folder at the old place.

A song can start with only a name and a length. Genre, BPM and key stay out of the file until
they are set. Until the BPM is set, timing uses 120 BPM, and a song with clips can't render
(`the song has no BPM yet`). Note clips need the key. With no genre, `render` masters to -14
LUFS and `measure` skips the genre checks.

### Tempo and time signatures

A song can change tempo and time signature at the start of a bar. The song file lists the
changes after `[song]`; a song without them has neither table and reads and writes as before:

```toml
[[tempo]]
bar = 17
bpm = 150.0

[[signature]]
bar = 9
num = 7
den = 8
```

- `[[tempo]]`: the tempo from bar `bar` on. Bar 1 plays at `song.bpm`, so a change is at bar 2
  or later, needs the song BPM, and is 40 to 300 BPM. In bar order, one per bar.
- `ramp = true` on a `[[tempo]]` (written only when set): the tempo ramps to `bpm` from the start
  of the previous change's bar (bar 1 for the first change), linear in BPM over beats, and is
  `bpm` from `bar` on. Seconds are the exact integral: on a ramp from `b0` with slope `k` BPM a
  beat, `d` beats take `60 / k * ln(1 + k d / b0)` seconds, and `t` seconds are
  `b0 / k * (exp(k t / 60) - 1)` beats (`engine::time::TempoMap`).
- `[[signature]]`: `num` beats of `1/den` notes a bar from bar `bar` on (`num` 1 to 64, `den`
  1, 2, 4, 8, 16 or 32); 4/4 until the first. In bar order, one per bar.
- Clips, notes and automation keep their bars and beats. A beat is a quarter note everywhere,
  so a 7/8 bar is 3.5 beats long and a clip's `beat` counts quarter notes from its bar start.
  Each bar of a note clip's text (`|` bars) spans the song bar it lands on, at that bar's length
  (`roll::Meter`): it takes the step counts that divide the bar at 48 ticks a beat, and a repeat
  lands each pass on the bars after the pass before. A saved text with a 4/4 count in a bar it
  doesn't divide still loads, each step on the nearest tick (`roll::Fit::Loaded`). The note parts
  of a named pattern stay 4 beats a bar.
- A sample with a tempo edit (`stretch`, `chop beats`, a beat time in `trim`, the resample
  edits) builds at the tempo where its clip starts. A clip that plays across a tempo
  change keeps the tempo of its start.

### Clip stretch

An audio clip's `stretch` (default 1, 0.25 to 4) plays its sample that many times as long, pitch
kept: the sample as its edits build it (at the tempo where the clip starts), then the engine's
stretcher (Signalsmith, `songrender::edits::ops::shift`). It is a clip key, not a sample edit, so
one sample serves clips at several stretches. The clip's `start` counts seconds of the stretched
sample, so a split or slip keeps working as for any clip.

The clip builds its sample under `<sample>~<stretch in millionths>` (`Clip::build_name`,
`song::stretch_parts`); the live player keeps it as `<build name>@<bpm>` after a tempo change, as
for any sample, and the offline render builds the same name, so the two play the same audio.

`clip stretch <track> <bar[:beat]> to <bar[:beat]>` moves the clip's end, `from` its start; the
new stretch is the old one times the new length over the old, in seconds, so it follows tempo
changes and signatures, and `start` scales with it so the clip starts on the same sound. One
command, one undo step. The playlist's Shift-drag on an edge sends it. Python `daw/song.py` reads,
checks and writes the key; its renderer refuses a song with a stretched clip
(`Song.plugin_refusal`).

### Clip warp

Three audio clip keys change how a clip follows pitch and tempo. They stay out of the file at their
defaults, so a song that doesn't use them saves and plays as before.

| Key | Values | Meaning |
|---|---|---|
| `transpose` | -24 to 24 semitones, default 0 | Shifts the pitch and keeps the length. 0.25 is 25 cents. |
| `warp` | true or false, default false | The clip keeps its length in beats through tempo changes and ramps. |
| `warp_bpm` | 20 to 999, 0 until the clip is first warped | The tempo of the sample. Kept while warp is off. |
| `warp_markers` | `[[sample seconds, beat], ...]`, both strictly rising | Pins a place in the sample to a beat. |

`pitch` and `transpose` differ. `pitch` changes speed and pitch together, as a tape does, so the
clip's content runs shorter or longer. `transpose` changes the pitch and leaves the timing alone.

A warped clip reads the sample through a map of (sample seconds, beat) points. Beat 0 is the
sample's first frame and is an implied point. The map is linear between points, and after the last
marker it runs at `60 / warp_bpm` seconds a beat. On a warped clip, `start` is in seconds of the
sample, and the clip starts at the map's beat for that time. Moving, trimming or splitting a clip
changes `start` and leaves the markers alone. `clip stretch` scales `warp_bpm` and the marker beats.
Each stretch of the map must run within 1/16 to 16 times `warp_bpm`. A warped clip can't also have
`stretch` or `pitch`: `clip warp on` converts them, with `warp_bpm = tempo * stretch / f`,
`start * f / stretch`, and `transpose + pitch`, where `f` is `2^(pitch / 12)`.

The render builds a transposed or warped clip off the audio thread as one piece of audio, the same
way it builds a stretched clip. The build's name carries what makes it different:
`<sample>%<millionths of a semitone>` for transpose, and `<sample>#<16 hex digits>` for a warped
clip, a hash of the sample, `start`, `warp_bpm`, `transpose`, loop, reverse, markers, length, and
the tempo data the clip plays through. The live player and the offline render read the same built
audio, so they match to the sample and the audio thread does no extra work.

The stretch engine is Signalsmith Stretch (MIT, `engine/vendor/signalsmith`). One instance runs
through the whole clip in 256-frame blocks. The library randomizes phases above a 2x time factor
with `std::random_device`, so `wrapper.cpp` seeds it with a fixed value; two builds of the same clip
are identical.

`clip warp` sets all of this (`docs/guide/audio_clips.md`). `clip set ... transpose=` sets the pitch
shift. Python `daw/song.py` reads, checks and writes the keys byte for byte; its renderer refuses a
transposed or warped clip (`Song.plugin_refusal`).

### Clip filter and row swing (channel rack)

Two audio clip keys give one clip its own low-pass. They stay out of the file at their defaults, so
a song that doesn't use them saves and renders as before.

| Key | Values | Meaning |
|---|---|---|
| `filter_hz` | 20 to 20000, default 0 | The cutoff of a low-pass on this clip alone. 0 is no filter. |
| `filter_q` | 0.5 to 12, default 0.7 | The resonance of that low-pass. A `filter_q` other than 0.7 needs a `filter_hz`. |

The design is the same as for `pitch` and `transpose`: the filter is not a stage on the audio
thread. A filtered clip's sample is built once, off the audio thread, as one piece of audio: the
sample the clip would play (sliced, stretched, pitched, warped) through a 2nd-order low-pass (RBJ
cookbook, `dsp::biquad`, f64, from rest, left and right alike). The build's name gets
`!<millihertz>:<Q in thousandths>` on the end, after the pitch, so clips with the same cutoff and
resonance share one build and a clip with no filter keeps its old name and key. The live player and
the offline render read the same built audio (`Editor::filtered` in `songrender/src/edits/mod.rs`),
so they match to the sample and a filtered clip costs the audio thread nothing more than any other
clip. Only that clip's hit changes: every step of a rack row is its own clip, so a filter on one
step does not touch the next. A build that rings past the end of the sample is cut at the sample's
end. The Python renderer refuses a clip with a `filter_hz`; `daw/song.py` reads and writes the keys.

The rack sets them with step marks `f<Hz>` (20 to 19999) and `q<0.5..12>` (one decimal; needs an
`f`) after the pan and pitch marks: `x@80p-40t7f800q4`. `f20000` is as open as none and reads as
none; `q0.7` reads as the default.

A pattern row may have its own `swing` (50 to 80) in its `rows` table. It replaces the pattern's
swing for that row alone (`pattern::hits` computes the row's step times with it). A row with no
`swing` follows the pattern, so a file without it is unchanged. Hits in a note part don't read it.
`pattern row <name> <track> swing=<n>` sets it and `swing=none` takes it away. Pattern clips and
`pattern place` both go through `pattern::hits`, so both play it.

### Fade curve and crossfades

An audio clip's `fade_curve` is `"linear"` (the default, left out of the file) or `"equal_power"`.
With `equal_power` both of the clip's fades follow a quarter sine, measured from the middle of each
frame, so a fade out and a fade in over the same frames add to a power of 1 (`engine::clip`). A
crossfade is the earlier clip's `fade_out_ms` and the later clip's `fade_in_ms` set to the overlap,
both clips `equal_power`; no other key. `clip crossfade` sets them as one change, and the playlist
sends it after a move that overlaps two audio clips. The live player and the render read the same
clip, so they play the same audio. Python `daw/song.py` reads, checks and writes the key; its
renderer refuses a song with an equal-power fade (`Song.plugin_refusal`).

### MIDI export

`export midi <file> [<bars>]` and the export dialog's **MIDI file** write `model::midifile::export`:
note clips and pattern hits as a format 1 file at 480 ticks to a quarter note, tempo ramps as a
tempo event on each beat. `core/tests/midi_export.rs` reads the file back with MIDI import.

Commands: `tempo <bar> <bpm> [ramp]`, `tempo <bar> off`, `tempo move <bar> to <bar>` (keeps a
ramp) and `tempo` (the list; a ramp reads `bar 17 160 BPM (ramp from bar 9)`); `signature <bar> <n>/<d>`, `signature <bar> off`, `signature move <bar> to <bar>`
and `signature`. Each is one undo step. `clip` placement, `clip move`, `clip copy` and
`clip split` count bar lengths from the signatures.

The time math is `music_model::timing` (`Timing`, and `engine_map` for the engine's
`TempoMap`). A song with no changes keeps the plain formulas, so its renders are the same to the
bit. The offline render and the live player both play the full tempo map: clip and note
placement, automation, the metronome and the next-bar switch. Under a ramp the transport's BPM
(delay and LFO tempo sync) is the ramp's BPM at each block's first frame. `time insert` and
`time delete` keep a ramp's start and end BPM and stretch or shrink it ("Song time"). Python
`daw/song.py` reads, checks and writes both tables and the `ramp` key; the Python renderer
refuses a song that has them (`Song.plugin_refusal`), naming a ramp first.

### Markers

A marker names a bar of the song. The song file lists them after the `[[signature]]` tables; a
song without markers has no table and reads and writes as before:

```toml
[[marker]]
bar = 9
name = "Drop"
```

- `[[marker]]`: `bar` is 1 or later, `name` is any non-empty text. In bar order, one per bar.
- A marker only marks a place. It changes nothing in the sound or the timing, and the Python
  renderer plays a song that has markers.

Commands: `marker <bar> <name>` (adds the marker, or renames the one at that bar),
`marker <bar> off`, `marker move <bar> to <bar>` (refused when the target bar has a marker) and
`marker` (the list). Each is one undo step. Python `daw/song.py` reads, checks and writes the
table.

### Slice points

`slice <sample> ...` keeps where a sample's slices start as a `chop at <seconds> ...` edit in the
sample's `edits`, so the points are part of the edit chain: Python's `edit.py` reads, caches and
plays them like any edit, and songs without one read and write as before. Times are seconds with
up to 6 decimals (a frame at 48 kHz comes back as itself). The command replaces the sample's
last `chop` edit in its place, so the edits before it shape the audio the points refer to.
`onsets` and `equal` build the sample through the `SampleBuilder` seam to find the hits or the
length. Rust only (`commands/slice.rs`; `daw/parity/additions.py` lists it,
`parity/rust_only/slices.txt` checks it). The commands are in `docs/guide/slices.md`.

### Sends

`send <track> <return or group> <dB | off> [pre|post]` and `send <track> <target> pre|post`. A
pre-fader send is written `sends = { verb = { db = -12.0, pre = true } }`; a post-fader send is a
plain number, and nothing else in the file changes. `pre` or `post` alone changes the mode of the
send there is; a level alone keeps the mode. A group takes sends too, unless the group feeds the
sending track (through its output or its own sends): that send is refused as a loop. A lookahead
of `comp` and `gate` is an effect value (`lookahead=4ms`, whole milliseconds 0 to 10, default 1 and
not written). Rust only; `daw/parity/additions.py` lists the help text and
`parity/rust_only/sends.txt` checks it. Python's `song.py` reads and writes the keys and its
renderer refuses such a song (`Song.plugin_refusal`).

### The eq's bands

One `eq` effect has up to 8 bands. Band 1 uses the bare names and bands 2 to 8 repeat them as `b2_`
to `b8_`: `mode` (lowcut, highcut, bell, lowshelf, highshelf, notch), `freq` (20 Hz to 20 kHz),
`gain` (-24 to +18 dB; the Python twin reads and writes it and plays at most +3 dB), `q` (0.1 to 10), `slope` (12 to 48 dB/oct, a cut only) and `on` (0 or 1).
Defaults: band 1 a bell at 1 kHz, on; bands 2 to 8 off, at 80 Hz (low shelf), 250 Hz, 600 Hz,
1.5 kHz, 3.5 kHz, 8 kHz (bells) and 12 kHz (high shelf). The song writes only the values that
differ from the default, so an `eq` string written before the bands existed reads and writes
back unchanged and renders to the same bits (`editor/core/tests/live_eq.rs` pins four hashes taken
before the change).

`freq`, `gain`, `q` and `on` of every band can be automated (`automate <track> b3_gain ... fx=<n>`;
band 1: `freq`); `mode` and `slope` cannot. The values are smoothed in the engine like the other
effects' (15 ms; `on` 10 ms), so a change is sample-accurate and has no click.

`eq <track> add|set|on|off|remove` work on a band by number; a band is in use when it is on or
its mode, freq, gain, q or slope is not the default. `add` takes the first band not in use,
`remove` puts a band back to its defaults (band 1 is then off). The command is Rust only
(`commands/cmds.rs`; `daw/parity/additions.py` lists its help text, `parity/rust_only/eq_bands.txt`
checks it). Python's `fx.py` reads and writes every key, and its renderer refuses an eq with a
notch, band 1 off, any value of bands 2 to 8, or automation other than `freq` and `gain`
(`Song.plugin_refusal`). There is no command that returns the response curve; the page computes
it (`docs/editor.md`, "The eq graph").

### Controller lanes

A note clip can hold controller data that plays with it. Bend stays in its own key (`bend`,
`bend_range`) and goes through the same paths.

```toml
[[clips]]
track = "lead"
bars = [1, 4]
sample = ""
notes = "1 3 5 - | 1 . 4 7"
bend_loop = true
controllers = [
  { lane = "cc1", points = [[0.0, 0.0], [2.0, 127.0, -0.5], [4.0, 30.0, "hold"]] },
  { lane = "pressure:60", points = [[0.0, 10.0], [1.0, 90.0]] },
]
```

**Lanes.** A lane's name says what it drives: `cc0` to `cc127`, `pressure` (channel pressure), and
per key `pressure:<key>`, `expression:<key>`, `brightness:<key>` and `vibrato:<key>` (key: MIDI
note 0 to 127). A clip has at most one lane of each name. A lane has at least one point.

**Points.** `[beat, value]` or `[beat, value, shape]`: beats from the clip start, a value 0 to
127, and the shape of the segment to the next point. No shape is a line, a number from -1 to 1 is
a curve (the same maths as bend), `"hold"` is a step. A lane holds its first point's value before
that point and its last point's value after it. Points are in the clip, so they move, copy and
split with it.

**Looping.** A clip longer than its note text repeats the text. A lane repeats with it, with a
period of the text length, or the smallest multiple of it that holds the lane's last point
(`lane_period`). Each pass starts on the lane's value at beat 0. If a later pass starts on the
same frame as an earlier point, the later pass wins.

`bend_loop = true` does the same for the clip's bend. A clip bent before this key existed has no
`bend_loop`, so it plays and saves as before. A curve made now, on a clip with no bend, sets it.

**Splitting.** `clip split` cuts the bend and every lane for each piece (`Clip::cut_lanes`), so each
piece plays what that part of the clip played. Before this, the pieces kept an unshifted copy of
the bend.

**Sending.** `controller_lanes` in `songrender/src/mapping.rs` writes a clip's lanes out as engine
`Control` points when the song is built, off the audio thread. Live playback and offline renders
read the same list and send it with exact block offsets, so they match at any block size.

- Values go out as whole MIDI steps, `value / 127` on the event, and only when the step changes.
- Along a moving segment, sends are no closer than `BEND_STEP` frames times the number of lanes on
  the clip, so a clip's lanes add at most one event every 32 frames between them, however many
  lanes there are or however steep they are.
- A point that changes the step goes out at its exact frame.
- At the end of a clip, `cc1`, `cc64` and `pressure` go back to 0 on the clip's last frame if they
  are not at 0. Other CCs hold, as they do on hardware.
- Per-note lanes send, for each note on their key, the lane's value on the note's first frame (after
  its note-on), then the changes inside the note. Nothing goes out while no note of the key sounds.
- Seeking uses the existing `chase_controls`, which sends each lane's last value before the seek
  point.

**Plugins.** The events reach plugins through the path `plugdev` already had: CC, pitch bend and
pressure as MIDI on CLAP and through `IMidiMapping` on VST3; per-note pressure as CLAP polyphonic
pressure and VST3 `PolyPressureEvent`; per-note expression as CLAP note expression and VST3
`NoteExpressionValueEvent`. A plugin that doesn't implement one of these ignores it.

**Built-in instruments.** The synth and sampler get the same events. Their response was already
there: bend, mod wheel, pressure and brightness (`instruments/src/expr.rs`). The mod wheel's effect
is set on the instrument (the synth's mod slots, the sampler's "Mod wheel to cutoff") and is 0 by
default, so existing songs don't change.

**Recording.** A MIDI take's CC and pressure messages become lanes of the take's clip, one
`roll ... lane <name> points ...` line each, thinned to within one MIDI step (`take_lanes` in
`core/src/midi.rs`). Pitch wheel moves go to the clip's bend as before. The sustain pedal is not
written: it already lengthens the notes when the take is made.

**The Python renderer** reads and writes both keys byte for byte and refuses to render a song with
a lane on an unmuted clip: "render with --engine rust (daw-rs-rust) or the editor".

**What is left out, and why:**

- Per-note curves for tuning, pan and volume. The note marks `c`, `p` and the note's velocity already
  set these per note. A curve inside a note would need a second point model on notes.
- Per-note lanes are by key, not by note: a note moved in time stays in its lane, a note moved to
  another key (transpose, octave edits) doesn't take its lane with it. This matches polyphonic
  aftertouch, and it means a lane doesn't need note ids in the song file.
- Under a track arpeggiator the notes that play aren't the clip's notes, so per-note lanes are
  skipped. Channel lanes still play.
- MIDI file import and export don't carry the lanes.
- Note clips played from a sample (`NotePlayer`) react only to bend. CC and pressure are not sent to
  them, because `NotePlayer` uses CC 65 for slide.

### Automation clips

An automation clip is a piece of automation placed on the playlist, the way FL Studio places one.
It is a `[[automation_clips]]` table:

```toml
[[automation_clips]]
track = "lead"
param = "volume_db"
fx = 2                     # optional, as on an [[automation]] lane
start = 5.0                # the bar position the clip starts at
len = 4.0                  # how long it plays, in bars
offset = 1.0               # optional: bars into the points where it starts playing
points = [[0.0, -20.0], [2.0, -50.0, 0.5]]   # [bars from the clip's point 0, value, shape]
```

Design decisions:

- A clip keeps its points relative to itself, so moving it changes only `start`. Stretching it
  multiplies `len`, `offset`, and each point's bar by the same factor, so the points move with it.
  Trimming changes only `start`, `len`, and `offset`, so the points outside the clip stay: pulling
  an edge back out brings them back. Past the last point (or before the first) a clip holds the
  value.
- Clips play by replacing what the lane plays: `Song::play_lanes` (in `editor/model/src/autoclip.rs`)
  gives the lanes with the clips merged in, and the render and the live player play only those
  lanes. So live equals offline for clips, as for any lane, and a song with no clips plays what it
  played before.
- **Clip and lane:** as in FL Studio, inside its range the clip wins. The lane keeps its points
  under the clip and plays outside the range; at a clip's edges the value jumps between the lane and
  the clip. If a lane is an LFO, the LFO plays outside the clip.
- **No lane on the target:** the clips are the whole automation. Before the first clip the value is
  the first clip's first value; between clips and after the last it holds the value the last clip
  ended on.
- **Two clips on one target that overlap:** the one that starts later wins inside its range (if two
  start together, the later one in the file). Outside it the earlier one plays.
- `automate clip new` with no points turns a range of a lane into a clip: the points in the range go
  to the clip and the lane keeps its shape on both sides, with a point added at each edge. An LFO
  lane can't be turned into a clip, because it has no points. Points are copied, not linked: `copy`
  makes an independent clip. Linked copies need shared point storage and a window on each copy,
  and edits that reach through to every copy, which is much larger.
- `automate clip points` replaces a clip's whole point list, as `automate` does a lane's, and the
  page sends one such line for each point edit. Its positions are the file's own numbers, bars from
  the clip's point 0, so a clip's points stay relative to it when it moves and the points past a
  trimmed edge survive the edit.
- A clip targets one parameter of one track. `move` and `copy` take `track=`, `param=`, and `to_fx=`
  to change the target (the values must fit the new parameter's range).
- Recording automation writes to the lane, so a recorded pass under a clip is heard only outside
  the clip. `time delete` and `time insert` cut and shift clips as they do lane points.
  `track rename`, `track remove`, and the `fx` commands treat clips as they treat lanes.
- A curve keeps its tension when cut at its end. A curve cut at its start can't be written as one
  tension, so the merged lane plays it as 64 straight pieces (8 in the file when a lane is cut by
  `automate clip new`). Straight lines and holds are cut exactly.

### Song time

`time` edits whole bars of song time (the playlist's time selection uses it). A range
`<a> to <b>` runs from the start of bar a to the start of bar b, so `9 to 13` is bars 9-12.
Rust only (`commands/time.rs`; `daw/parity/additions.py` lists it, `parity/rust_only/time.txt`
checks it).

- `time delete <a> to <b>` takes the bars out and pulls everything after them left: clips are cut
  at both edges and the parts inside go; automation points, tempo changes, time signatures,
  markers, section edges and pattern placements after the range move left by the bar count.
  Bar a takes the tempo and signature bar b had (from bar 1, the song BPM changes). A lane gets a
  point at bar a with its old value there and one with its old value at bar b. A section inside
  the range goes; one across an edge gets shorter. A pattern placement that overlaps the range
  stops being a placement (its clips stay as plain clips). A tempo ramp keeps its start and end
  BPM and spans fewer bars: cut inside it or across its start, what is left ramps from its start
  BPM to its end BPM (from bar a when it started in the cut); cut across its end, it ends at bar a
  and reaches the tempo bar b had (its end BPM unless another change was in the cut); a ramp wholly
  in the cut goes. When the range runs to the end of the song, changes in it go, and a ramp cut at
  its end ends on the new last bar (it goes when only its first bar is left).
- `time insert <a> bars=<n>` puts n empty bars in before bar a and pushes everything from bar a on
  right (clips across bar a are cut there). The new bars take the tempo and signature that play
  before bar a, and each lane holds its value at bar a through them. Inside a tempo ramp (bar a
  after its first bar, up to its end bar), the ramp keeps its start and end BPM and stretches over
  the new bars. Before bar 1, a ramp from bar 1 keeps its bars: the new bars play at the song BPM.
- `time split <a> to <b>` cuts every clip that plays across either edge.
- `time clear <a> to <b>` takes out the clips in the range (cut at the edges) and keeps the bars.
- `time clips <a> to <b>` prints the range's clips, cut at the edges, as one JSON line
  (`{"len": beats, "clips": [{"at", "beats", "clip"}]}`, `at` in beats from bar a). It changes
  nothing; the playlist copies a time selection with it.

Each change is one undo step. Bend shapes are kept for the segments that go on past an edge. A
curved segment cut by `delete` or `insert` keeps its tension for the part before the cut (a power
curve cut short is the same curve); the part after the cut starts part way up the curve, so its
tension is refitted to pass through the original value half way along the bars left. Lane values
at the cut are worked out in bars, not seconds (they differ a little when a tempo change falls
inside the segment).

## The `daw-rs` command line

`daw-rs` runs like `daw.py`, so the same scripts run on both:

```
daw-rs [--who <name>] [--engine python|rust] <song> <command ...>     one command
daw-rs [--who <name>] [--engine python|rust] <song> -                 commands from stdin, one per line
daw-rs help [<command>]
```

Build it with `cargo build --release -p music-model` in `editor/`. It reads the same settings
file (`MUSIC_SETTINGS`, else `%APPDATA%\music-editor\settings.toml`).

`--engine` picks who renders and measures. `python` is the default: the Python tools behind the
bridge. `rust` runs `daw-rs-rust` (build it with `cargo build --release -p music-songrender`),
which `daw-rs` finds next to itself, or at the path in `DAW_RS_RUST`. It gets the same arguments
and the same stdin. `daw-rs-rust` takes the same commands and options and defaults to `rust`;
`daw-rs-rust --engine python` is `daw-rs`. With `rust`, `render`, `measure`, `show ... sound`
and `show sections` run in `editor/songrender`, and samples are built and analysed by its sample
editor (`edits::Editor`). Only the sample library still goes through the Python bridge, which
starts on the first library call (see `docs/songrender.md`). The model crate does not
depend on `songrender`; the second binary exists so it doesn't have to.

## The seams

The model never touches audio. Commands that need audio or the library call one of three traits
in `src/seams.rs`. `editor/songrender` implements `Renderer` (`songrender::seam::RustRenderer`).
The sample editor and the library implement the other two in wave 2; until then `PyBridge` implements them through the Python bridge.

| Trait | Methods | Used by |
|---|---|---|
| `SampleBuilder` | `build` (run a sample's edit chain: frames, rate, peak, slices), `root_midi`, `chroma_key`, `write_wav` | `sample`, `synth`, `clip` add, `clip set sample=`, `pattern` slices, `audition`, `clip split` of a looped clip |
| `Renderer` | `render` (WAV, MP3, stems and the master figures), `sounding` (per track, per bar: audible or not), `measure` (the report lines) | `render`, `measure`, `show ... sound`, `show sections` |
| `Library` | `parse_query`, `find`, `table`, `get`, `ids` | `find`, `audition <library id>`, `sample <name> <library id>` |

A seam error is `User` (shown with the command's usage, like a bad edit or a slice past the end)
or `Internal` (shown as an internal error; the song is unchanged). `NoAudio` implements all three
and fails every audio call, for tools that only edit the song.

`daw-rs` backs all three with one Python process (`daw-rs-rust` only the library),
`tools/music/daw/rs_bridge.py`, which runs the same Python code `commands.py` calls and shares one
memory cache between requests. The Python used is `DAW_RS_PYTHON`, else the music venv, else
`python`.

## Undo steps and the block list

**Step files.** An undo snapshot is the whole song text, gzip-packed: `.history/000123.toml.gz`,
written through a temp file (`durable::write_beside`). A plain `000123.toml` from an older version
reads the same; `pack_steps` packs plain steps a few at a time and `trim_steps` keeps the newest
steps (`docs/app_shell.md`, "Working files"). A step with both files (a pack that was cut off)
counts once. `tools/music/daw` reads both kinds and writes plain files.

**Step names.** Each undo snapshot in `.history` (and each file in `.history/redo`) can have a
name: one line in `.history/labels/<number>.txt` (`.history/redo/labels/` for the redo list) with
`who`, the time and the command line, separated by tabs. The folder has no dot in its name, so
the step listing and `tools/music/daw` (`glob("*.*")`) don't see it, and the Python twin and the
parity check are unaffected. A step with no name shows as "A change". A name belongs to the
change: `undo` moves it to the redo list and `redo` moves it back, a new change drops the redo
names, and a pruned step loses its name. A gesture merged with `merge_history_since` is named
after its first command: `track add lead and 2 more`.

`Session::undo_list()` (also `undo_list(history_dir)`) returns an `UndoList`: `steps`, oldest
first, where step 0 is the oldest state kept and has no change before it, then the changes that
`redo` can reach; and `current`, the state the song is in. `UndoList::line_to(n)` is the one
command that takes the song from `current` to state `n`: `undo k`, `redo k`, or nothing when it is
there already. It reaches the song that `undo 1` or `redo 1` repeated reaches, because `undo k`
and `redo k` are those steps in a row. Code: `src/commands/steps.rs`. Tests:
`tests/undo_steps.rs`.

**Blocked plugins.** The `Plugins` seam has `blocked()`: the installed plugins the user blocked
in Settings (`blocked_plugins`, a list of ids such as `vst3:<class id>` or `clap:<plugin id>`;
`music_model::settings::blocked_plugins`). The default is an empty list. `list()` leaves them
out, so the `plugins` command and `find plugin` don't show them, and `resolve` refuses one by
name or id with `plugin '<name>' is blocked; the user can unblock it in Settings > Plugins`
instead of "no plugin". The song file has no key for it. A song that uses a blocked plugin loads,
and the renderer plays that track silent with the note `is blocked (blocked in Settings >
Plugins); it plays silence` (`songrender::plugins`). The agent has no command and no tool that
changes `blocked_plugins` or `plugin_folders`. Tests: `tests/plugin_block.rs`,
`songrender/tests/plugin_block.rs`.

## Tests

`cargo test -p music-model` runs 89 tests (count of 2026-11-07):

- `tests/commands.rs` (43): the command tests of `test_commands.py` and the song tests of
  `test_daw.py`, six for the named patterns of the channel rack (`pattern.rs`; commands in
  `docs/guide/named_patterns.md`), and `clip_index_picks`, `track_move` and `clip_mute_and_track_color`
  for the playlist's commands. Audio goes through a fake `SampleBuilder` and `Renderer` that know four generated
  sources by length and root note and follow the edits that change them. What only a real engine
  can check (measure flags, rendered levels, a split playing the same, a resample following its
  track, Surge builds) stays with the Python tests and the parity check. Four are for `roll`:
  every action and its errors, the text growing and `clip split` on edited text, the new
  marks writing back byte for byte, and `pan=` / `fine=` (set, add, the list, errors, undo,
  split).
- `tests/plugins.rs` (9): the plugin commands and the plugin parts of the song file.
- `tests/plugin_block.rs` (2): `plugins` leaves out a blocked plugin, and adding one is refused.
- `tests/undo_steps.rs` (8): step names, authors, the position, and going to a step.
- `tests/builtin.rs` (4): the built-in instruments: `track set ... instrument=synth|drums|sampler`,
  presets, values, pads, samples, automation, undo and redo, errors, and the song file checks.
- `tests/named_instruments.rs` (7): instruments with a name: loading by name, by a start of it
  and in any case; the errors for an unclear or unknown name; values, automation, save and
  reload; a kit's keys; a song whose instrument isn't installed; the search rows; `sample`'s
  error for an instrument. It writes its own instrument files.
- `tests/layer_arp.rs` (6): `track layer` and `track arp`: every form, the errors, undo and redo,
  rename, removing a child or a track that is in a layer, and the file round trip.
- `tests/song_files.rs` (1): every song in `tools/music/songs` reads and writes back
  byte for byte as `song.py` writes it.
- Unit tests (26): Python number formats, path rules, keys and notes, effect specs, edit names,
  song checks and round trips, close-match hints, project layouts and cache folder names, the
  step lines, swing, velocity and restamping of named patterns, five for `roll` (old text
  reads as before, the new marks (velocity, pan, fine pitch, mute, slide) and voices, pitches and spelling, write round trips, plain
  text and unrolling), and the `--who` / `--engine` options.

## Parity check

`tools/music/daw/parity/parity.py` runs the same command scripts through `daw.py` and `daw-rs`
on two scratch folders that start the same (a `songs/` git repository, `projects/`, `reports/`
and a settings file), then compares them. The file comparison leaves out the undo step names
(`.history/labels/`, `.history/redo/labels/`): only the Rust side writes them, and the snapshots
and the song are still compared.

**Rust is the reference.** New commands are added to the Rust model only. The Python command
code (`daw/commands.py`) is frozen and will retire; `song.py` and the Python renderer stay and
read every song field. So the check has two parts:

1. the shared scripts (`parity/scripts`) run through both sides and must match, except for a
   written list of Rust-only additions (below);
2. the Rust-only scripts (`parity/rust_only`) run through `daw-rs` only, against saved results,
   and then Python reads and renders what they wrote.

```
python tools/music/daw/parity/parity.py              both parts
python tools/music/daw/parity/parity.py --only 02    scripts whose name has 02 (both parts)
python tools/music/daw/parity/parity.py --no-rust-only    only the shared scripts
python tools/music/daw/parity/parity.py --rust-only       only the Rust-only scripts
python tools/music/daw/parity/parity.py --bless           run the Rust-only scripts and save their results
python tools/music/daw/parity/parity.py --log <commands.log> --log-name riddim_01
```

Lines run as stdin batches. When a line fails, the batch stops and the runner starts a new batch
at the next line, so every line runs on both sides. A script sets the song with `#song` (a name,
or a path with `{root}` for the scratch folder) and who runs with `#who`. It can set up files on
both sides at its place among the lines: `#tone` (a test WAV), `#write`, `#sub` (a hand edit),
`#move` and `#git` (a git repository for a project). `#argv` lines are one-command runs.

**Compared**, after taking out the scratch folder path, clock times, timings and git hashes:

- the output of every batch and every one-command run, line for line, with exit codes;
- every file in the scratch folder: songs, notes, options, undo and redo steps, `commands.log`,
  `changes.jsonl`, WAV, MP3, auditions and stems, in `songs/`, `projects/`, `reports/` and any
  folder a script moves a project to; text after the normalizing above, other files byte for
  byte; line endings too;
- the subjects and files of the commits in every git repository in the scratch folder.

**Not compared:** the audio itself on its own terms. Both sides build and render audio with the
same Python code (`daw-rs` through the bridge), so matching audio says the commands asked for
the same audio, not that a Rust engine sounds right. The engine has its own tests
(`docs/engine.md`).

### Rust-only additions

`parity/additions.py` lists what the Rust model has and `daw.py` does not. `parity.py` applies
the list to the `daw-rs` side before the compare; every other line still has to match exactly.
There are four kinds of rule, each for one named command and one place (the `help` list, the
`help <command>` block, or any line):

- **drop**: a whole line that belongs to a Rust-only command, subcommand or example is left out
  (exact text);
- **rewrite**: a whole line that is Python's plus a Rust-only option becomes Python's (both
  written out);
- **desc**: a help description is Python's with Rust-only passages added; the passages are
  written out, and the line must equal Python's with them put in;
- **replace**: a Rust-only part inside a line (an error's list of subcommands or options) is
  swapped for Python's.

The report prints how many lines each rule skipped. A rule that skips 0 lines did not run in
that run (the scripts it covers were not in it). When Rust-only text changes, the compare fails
until `additions.py` says so; that is the point of the list.

| Command | Rust only | Rules |
|---|---|---|
| `roll` | the whole command | `help-list-roll` |
| `pattern` | named patterns (`new`, `clone`, `rename`, `set`, `row`, `notes`, `clip`, `trim`, `unique`, `place`, `unplace`, `remove`, `list`) and the reworded description | `help-pattern-text`, `help-pattern-usage`, `help-pattern-examples`, `error-usage-help-suffix` |
| `fx` | `bypass`, `enable`, `move`; `add plugin` and `set` on a plugin (commit `fc1b9cc`); `limiter`, `flanger`, `phaser` and `pitch` in the effect list of `help fx` (Python reads and writes them and refuses to render them) | `help-fx-text`, `help-fx-usage`, `help-fx-examples`, `error-fx-subcommands` |
| `clip` | `mute`, `unmute`, `clip=<index,...>` on `remove`, `move`, `copy`, `split`; note clips on a plugin track take no sample (`fc1b9cc`) | `help-list-clip`, `help-clip-text`, `help-clip-usage`, `help-clip-examples`, `error-clip-options`, `error-clip-usage` |
| `track` | `color=`, `track move`; `instrument=plugin:` and `format=` (`fc1b9cc`); `track layer`, `track arp` | `help-track-text`, `help-track-usage`, `help-track-usage-move`, `help-track-examples`, `error-track-options` |
| `plugins` | the whole command (`fc1b9cc`) | `help-list-plugins` |
| `find` | `find plugin <words>` (`fc1b9cc`) | `help-find-text` |
| `automate` | `fx=<n>\|instrument` and plugin parameters (`fc1b9cc`); `~<curve>` and `~hold` on a point; `automate clip ...` | `help-list-automate`, `help-automate-text`, `help-automate-usage`, `help-automate-examples`, `help-automate-clip-usage`, `help-automate-clip-examples`, `error-automate-usage` |

Each plugin rule covers the new help text only. One rule can hold several passages when they
sit in the same line (`help-fx-text` has the bypass/enable/move passage, the engine effects
in the effect list and the plugin passage);
a rule matches nothing but the passages written in it.

Each run keeps its scratch folders in `daw_parity/<process id>` in the system temp folder (or under
`PARITY_SCRATCH` when set), so runs at once never share them. Before this, two runs at once wiped
each other's folders and failed with "no song file" or "already exists" errors that were not real
differences. Matching scripts' folders are removed at the end; a failing script's folder stays.

`error-usage-help-suffix`: an error's usage line ends in `  (help <command>)` when the command has
more than one usage. Rust has several for `pattern`, Python one, so that one line loses the
suffix. `fx` and the others have several on both sides, so they have no rule.

Add a row and its rules here and in `additions.py` when a command or option comes only to Rust.
`07_help.daw` runs `help` for the overview and every command `daw.py` has, so changed help text
shows up.

### Rust-only scripts

`parity/rust_only/*.txt` use the script format of `parity/scripts` and run through `daw-rs` only.
Each has a saved result, `rust_only/expected/<script>.expected`: the output of every batch, and
every file in `songs/` and `reports/` (undo and redo steps as one hash each). `--bless` writes
them; read the diff in git before committing it. After each script, every song it left is opened
with Python:

- `song.py` reads it, passes its checks, and writes it back byte for byte;
- the Python renderer renders bars 1-2 in memory (change it with `#pyrender <bars> [silent]` in
  the script); the result must be finite and not silent. Nothing is played.

| Script | Covers |
|---|---|
| `roll.txt` | `roll`: list, `add` (names, degrees, chords), `move`, `copy`, `set`, `slice`, `remove`, `quantize`, `bars`, `clip=` and `bar:beat` to pick a clip, every error; `clip split` on rolled text; undo and redo; `help roll` |
| `patterns.txt` | named patterns: `new` (and `from=`), `clone`, `rename`, `set` (swing, step, bars, with placements), `row` (new, change, remove, velocities), `place`, `unplace`, `remove` (with `clips`), `list`; a hand-moved clip; `track rename|remove` and `sample remove` with rows; undo and redo; `help pattern` |
| `pattern_clips.txt` | `pattern notes`, `clip`, `trim`, `unique`; `clip move`, `copy`, `split` and `remove` on pattern clips; `roll <track> pattern:<name>`; `set`, `rename`, `clone`, `remove` with notes and clips; every error; undo and redo; `help pattern`. Python reads the song back byte for byte and refuses to render it |
| `fx.txt` | `fx bypass`, `enable`, `move` by number and by name, the errors, automation that follows a moved effect, undo and redo; `help fx` |
| `playlist.txt` | `clip set ... mute|unmute`, `clip ... mute`, `track set ... color=`, `track move`, `clip=<index,...>` on `clip move`, `copy`, `remove` and `split`, every error; undo and redo; `help clip`, `help track` |
| `layer_arp.txt` | `track layer` (add, set, remove, off, list) and `track arp` (every mode, rate, gate, octaves, seed, off), every error, undo and redo, a rename, `help track`. Python reads the song back byte for byte and refuses to render it |
| `instruments.txt` | `track set ... instrument=synth|drums|sampler` with `preset=`, `sample=`, `pads=`; `fx ... set instrument` values, presets and pads; `automate ... fx=instrument`; the errors; undo and redo; `help track`. Python reads the song back byte for byte and refuses to render it (`#pyrender 1-2 refused`) |
| `note_marks.txt` | `roll ... add|set` with `pan=` and `fine=`, the `p` (pan) and `c` (fine pitch) marks in note text, their errors, move, slice and `clip split` keeping them; undo and redo; `help roll`. Python reads the song back byte for byte and renders it with the marks |
| `slices.txt` | `slice`: list, `onsets`, `equal`, `add`, `move` (seconds and beats), `remove`, `clear`, clips on slices, every error; undo and redo; `help slice`. Python reads the song back byte for byte and renders the slice clips from the stored points |
| `bend.txt` | `roll ... bend`: list, `add` (curve=, hold, a point at the same place replaced), `set` (at=, to=, curve=, line), `remove`, `points`, `clear`, `range=`, every error, `clip=<index>`; undo; `help roll`. Python reads the song back byte for byte and refuses to render it (`#pyrender 1-2 refused`: the Python renderer doesn't play pitch bend). A curve made here sets `bend_loop` |
| `lanes.txt` | `roll ... lanes` and `roll ... lane <name>`: list, `add`, `set`, `remove`, `points`, `clear`, every lane kind, every error, `clip=<index>`, `clip split` and `clip copy` with lanes; undo and redo; `help roll`. Python reads the song back byte for byte and refuses to render it (`#pyrender 1-2 refused`) |
| `band_fx.txt` | `multiband`, `splitter` and `pitchfix`: `fx list` for each, `add`, `set`, the range and whole-number errors, automation of their numeric values, `bypass` and `enable`. Python reads and writes the song byte for byte and refuses to render it. |
| `engine_fx.txt` | `limiter`, `flanger`, `phaser` and `pitch`: `fx list` for each, `add`, `set` (by name and by place), the range and whole-number errors, automation of their automatable values (and the refusal for `stages`), `bypass` and `enable`, a `set` that replaces an effect. Python reads the song back byte for byte and refuses to render it (`#pyrender 1-2 refused`) |
| `mod_fx.txt` | `tremolo`, `autopan`, `midside`, `stepgate` and `tape`: `fx list` for each, `add`, `set` (note values, choices, the step pattern), the range, choice and pattern errors, automation of their numbers (and the refusal for `pattern`, `sync` and `shape`), `bypass`, undo. Python reads the song back byte for byte and refuses to render it (`#pyrender 1-2 refused`) |
| `automation_clips.txt` | `automate clip`: every form, the errors, a clip's effect after `fx move` and `remove`, `track rename`, undo and redo, `help automate`. Python reads the song back byte for byte and refuses to render it (`#pyrender 1-2 refused`) |
| `curves.txt` | `automate` points with `~<curve>` and `~hold` on volume, a filter cutoff and pan, a straight `~0`, every error; undo and redo; `help automate`. Python reads the song back byte for byte and renders it with the curves |
| `eq_bands.txt` | `eq`: list, `add`, `set`, `on`, `off`, `remove`, `fx=` to pick an eq, all 8 bands in use, `b2_` to `b8_` in `fx` strings, automation of band values (and the refusals), every range and type error, undo and redo, bypass, `help eq`. Python reads the song back byte for byte and refuses to render it. |

### Results

Run on 2026-11-07 with the Rust-only additions list (the table below has the older counts of
files and lines; `07_help` is 33 lines, `help` for the overview and 30 commands, 2 files).
All seven shared scripts matched, 0 differences. The skip counts, summed over the seven runs:

| Rule | Lines skipped |
|---|---|
| `help-list-roll`, `help-list-plugins`, `help-list-automate`, `help-list-clip` | 3, 3, 3, 3 |
| `help-pattern-text`, `help-pattern-usage`, `help-pattern-examples` | 4, 36, 20 |
| `help-fx-text`, `help-fx-usage`, `help-fx-examples` | 1, 5, 5 |
| `help-automate-text`, `help-automate-usage`, `help-automate-examples` | 1, 1, 3 |
| `help-find-text` | 1 |
| `help-clip-text`, `help-clip-usage`, `help-clip-examples` | 3, 18, 3 |
| `help-track-text`, `help-track-usage`, `help-track-usage-move`, `help-track-examples` | 1, 1, 2, 3 |
| `error-automate-usage` | 9 |
| `help-automate-clip-usage`, `help-automate-clip-examples` | 6, 6 |
| `error-fx-subcommands` (output and `commands.log`) | 2 |
| `error-usage-help-suffix` | 9 |
| `error-track-options` | 4 |
| `error-clip-options` | 2 |
| `error-clip-usage` | 44 |

The five Rust-only scripts pass: output and files equal the saved results, Python reads each
song and writes it back byte for byte, and renders bars 1-2. `fx.expected` and
`playlist.expected` were saved again on 2026-11-07: the only changes in them are the
`help fx`, `help clip` and `help track` lines that the plugin commit added.

The older run, after the project folders and songs without genre, BPM or key came to
`commands.py`: every script matched.

| Script | Lines | Files compared | Result |
|---|---|---|---|
| `01_mix`: song, sections, tracks, groups, returns, sends, sidechain, fx, automate, show, help, one-command runs | 153 and 9 one-command runs | 64 | Match |
| `02_clips`: find, sample, synth, audition, every clip form, pattern | 126 | 54 | Match |
| `03_undo`: undo and redo, including undo of `new` | 32 | 9 | Match |
| `04_turns`: changes, notes, note, offer, option, pick, picks, done, with commits | 106 | 18 | Match |
| `05_render`: render, stems, measure, show sound, show sections, resample | 30 | 31 | Match |
| `06_projects`: project folders, `samples/...` paths, a moved project, lookup by name, songs with no genre, BPM or key, a hand edit that removes the BPM | 76, 7 set-up actions and 3 one-command runs | 40 | Match |
| `riddim_01` replay: the command column of `reports/daw/riddim_01/commands.log` on a new song | 537 (553 less 16 render and measure lines) | 502 | Match |

After the command line moved into the `cli` module, scripts `01_mix` to `06_projects` ran again
with `daw-rs` and all six matched (64, 54, 9, 18, 31 and 40 files). With `--rs daw-rs-rust.exe`
(`--engine rust`) `01_mix` to `04_turns` match and `05_render` and `06_projects` differ only in
numbers that come from the audio; see `docs/songrender.md`.

The scripts run all 30 commands and several aliases, with lines that fail on purpose to compare
the errors: 182 in `01_mix` to `05_render` when first counted, and 20 in `06_projects`. The `riddim_01` replay made by `daw-rs` is byte for byte the
`tools/music/songs/riddim_01.song.toml` in the repository, with the same four failing lines as
the original log.

Two differences were found and fixed on the way: `commands.log` now has Windows line endings, as
Python writes it, and the timing in `measure`'s first line is now left out of the compare.

### Known differences

These are left as they are on purpose. None of them changes a song file.

- `roll` is in `daw-rs` only, and `daw.py roll` is an unknown command. `daw.py` reads and renders
  the note marks `roll` writes (velocity, pan, fine pitch, mute, slide; `framework/plan.py` reads
  them and `daw/edit.py play_notes` plays pan as a balance and fine pitch in cents); its `clip split` refuses text with voices (`;`) or with 32, 64, 96
  or 192 steps in a bar, and says to use the editor or `daw-rs`. The shared scripts don't use
  `roll` or the new marks; `rust_only/roll.txt` does.
- `daw.py help <unknown>` crashes with a Python traceback. `daw-rs` prints
  `error: no command '<unknown>'`. Both exit with 1.
- A song file broken by hand reads with a different TOML error text (the `toml` crate and
  `tomllib` word errors differently).
- A number written with digits from another script (for example Arabic-Indic digits) reads in
  Python and is an error in Rust, which reads ASCII digits only.
- In a library record, NaN travels through the bridge as a marker and comes back as NaN.
- `clip move|copy|remove|split` take `clip=<index,...>`, and `track move` exists, for the
  playlist's hand edits (editor.md part 11). `daw.py` has neither, so their usage and help
  text differ from Python's; the "Rust-only additions" list above covers those lines.
- `clip set ... mute|unmute`, `clip ... mute` and `track set ... color=` exist in `daw-rs`
  only. `song.py` reads, checks and writes clip `mute` and track `color` the same way, and both
  renderers leave muted clips out; `tools/music/daw/parity/mute_color.py` checks that, and
  `rust_only/playlist.txt` runs the commands.

## Notes in patterns and pattern clips

Design for the channel rack's melodic patterns and for patterns placed as one block. The code is
in `editor/model/src/pattern.rs` (`flat`, `expand`), `song.rs` (`Pattern`, `Clip`) and
`commands/patterns.rs`.

**Notes in a pattern.** A `[[patterns]]` entry can have `notes`, one part per track:

```toml
[[patterns]]
name = "verse"
bars = 2
rows = [ { track = "kick", sample = "kick", steps = "x - - - | x - - -" } ]
notes = [
  { track = "bass", sample = "bass", notes = "1 . - 5, | 1 - 3 .", octave = 2 },
  { track = "lead", notes = "1 3 5 3 | - - - -" },
]
```

- `notes` is the usual note text (`roll.rs`). The text has as many 4/4 bars as it takes to hold the
  pattern, `ceil(length / 4)`; notes at or past the pattern's length don't play.
- `sample` follows the note clip rule: empty on a track with an instrument or a layer, otherwise
  the sample the notes play. `octave` is 1 when left out. A track has one part per pattern.
- No `notes` key means none, so old files write back byte for byte.

**Pattern clips.** A `[[clips]]` entry with `pattern` is one block that plays the pattern:

```toml
[[clips]]
track = "lane"
bars = [9, 12]
pattern = "verse"
loop = true
```

- The keys are `track`, `bars`, `pattern`, `beat`, `beats`, `pattern_start`, `loop` and `mute`. A
  pattern clip has no sample, and no other clip key is allowed.
- `track` is only the playlist lane the clip is drawn on. The hits play on the tracks of the
  pattern's rows and the notes on the tracks of its parts, with those tracks' instruments, mixer
  and effects, as a channel does in FL Studio. Muting the lane track does not mute the clip; the
  clip's own `mute` does.
- `pattern_start` is the beat of the pattern the clip starts at (0 or more, less than the pattern's
  length). Trimming the left edge moves the clip's start and adds to it.
- `loop` repeats the pattern to fill the clip, from `pattern_start` on and round the end of the
  pattern. Without `loop` the clip plays one pass and stays silent for any time left.
- A hit that starts before `pattern_start` doesn't play in that pass, because a sample has to start
  at its start. A note held across the left edge starts there, like a split note clip.
- The clip's beats run straight through the song's bars, so a pattern clip plays right across a
  tempo change or a signature change; the signature check of `placed` doesn't apply to it.

**One expansion.** `pattern::flat(&song)` returns the song with each pattern clip replaced by the
plain audio and note clips it plays: one audio clip per hit (`clips_at` writes the same ones for
`placed`) and one note clip per part. Everything that makes sound takes the flat song: `map_song`,
`render_song_ctl`, the live player, the sample builder, track bounce and freeze, MIDI export. A song
with no pattern clips is borrowed as it is, so existing songs take the same code path as before.
Live equals offline because both play the same plain clips. The file keeps only the pattern clip;
editing the pattern changes every clip of it because nothing is copied.

`pattern place` and its `placed` list stay as they are for existing songs: they still write plain
clips. Make unique (`pattern unique`) clones the pattern under a new name and points that one clip
at the clone.

## Band and pitch effects

Status: Rust only (`daw-rs`, `daw-rs-rust`, the editor). The Python twin reads and writes these
effect strings byte for byte and refuses to render them. They live in `editor/dsp/src/bandcomp.rs`,
`splitter.rs`, `pitchfix.rs` and the shared `crossover.rs`.

`multiband` and `splitter` use Linkwitz-Riley 4th-order crossovers in a tree. The bands sum to the
input through allpasses, so the magnitude is flat within 0.001 dB when compression is off. Crossover
frequencies are kept rising and glide over 15 ms when they change. A crossover that is out of use
parks at the top of the audio range, so changing the band count does not click. Solo, bypass,
makeup, level and mute go through a 2 to 3 ms gain ramp.

`splitter` is an insert. Sending a band to another track would need effect outputs the song can
name; `output_of` only names a plugin's key, so a built-in effect has no address to send from.

`pitchfix` runs YIN on the mono sum, decimated to about 12 kHz and refined at the full rate, every
5 ms. The shifter is pitch-synchronous overlap-add on Hann grains of two periods. Grain analysis
positions stay one period apart, which keeps the spectral envelope where the input had it.
`latency()` reports `sr / 65 * 2.5 + 16` frames, the same at every setting.

Solo, bypass, mute and the twelve `note_*` switches of `pitchfix` are numbers, 0 or 1, so they
take whole values only and can be automated; `bands` likewise.

## Mixer routing, polarity, keyed dynamics and plugin outputs

Status: Rust only (`daw-rs`, `daw-rs-rust`, the editor). Python reads and writes the keys byte for
byte and refuses to render them. A song that uses none of them saves and renders as before.

### Song keys

| Key | Where | Meaning |
|---|---|---|
| `sends = { <track> = <dB> }` | track | The target can now be any other track. A return can send too. Plain-track targets, and sends from a return, are Rust only. |
| `polarity = true` | track | Flips the track's polarity. Left out when off. |
| `stereo_sep = <percent>` | track | -100 is mono, 0 leaves the signal alone, 100 doubles the side signal. Left out at 0. |
| `key=<track>` in a `comp` or `gate` string | effect | The detector reads that track's chain output. `key=none` or no word: the effect's own input. |
| `key_from = "<track>"` | `[plugins.<key>]` | The plugin's first aux input bus receives that track's chain output. A plugin with no aux input ignores it and the render warns. |
| `multi_out = true` | `[plugins.<key>]` | Turns on the plugin's extra output buses. Off by default. |
| `output_of = { plugin = "<key>", bus = <n> }` | track | This strip plays extra output `n` (1 is the first bus after the main one) of that plugin. |

Automation of a track adds two parameters. `polarity` is 0 (normal) to 1 (flipped); the gain is
`1 - 2 * value`, so a straight line between the two passes through silence and a held step
switches at once. `stereo_sep` is -100 to 100. The command takes any value between 0 and 1 on `polarity`; the page's lane
writes only 0 or 1 for a point it places or moves.

### Signal flow in a node

Inputs + instrument + clips -> inserts -> polarity and stereo separation -> pre-fader tap -> fader
-> post-fader tap -> main output and sends. Polarity and separation sit before the tap, so
pre-fader sends and sidechain keys carry them. The stage runs only on a node that sets a value or
has a lane, so a song without them runs the same code as before.

Stereo separation in mid and side: `m = (L + R) / 2`, `s = (L - R) / 2`, `w = 1 + sep / 100`,
`L = m + s * w`, `R = m - s * w`.

### Routing rules

- The edges are a track's group, its sends, `sidechain.from`, `key=`, `key_from` and `output_of`.
  The graph must have no cycle. A song or a command that makes one is refused with the path:
  `send to 'a' would make a loop (a -> b -> a)`.
- The existing check keeps its place and its text for group and send edges. The check over all
  edges runs only when a song uses one of the new edges, so a song that loaded before still loads.

### Delay compensation

`GraphSpec` carries `NodeSpec.bus_input` for a strip fed by a plugin's extra output. The strip's
required input latency is the source node's input latency plus the latency of the chain up to and
including that plugin. Everything downstream follows the existing longest-path rule. A strip's
feed has its own delay line. Sends and keys use the existing delay-compensated edges.

### Multi-output plugins

`Device` gains two methods with defaults: `extra_outputs()` (0) and `extra_output(bus, out)`. The
engine gives a slot one stereo buffer per extra output and copies them after `process`, without
allocating. `ActiveBuses::new` takes `multi_out`: every output bus in index order, up to 16 flat
channels (the host assigns flat channels in that order). Extra output buses are numbered 1 to 7. The protocol version is 5. A mono bus plays on both sides.
A strip whose plugin is missing, bypassed or frozen is silent. A track with a multi-output plugin
can't be frozen or bounced: the strips need the plugin running.

The `outputs` command makes one plain track per extra bus and removes them when turned off. A strip
is named `<track>_<bus name>`: each run of characters a track name can't hold (spaces, `/`, `(`, ...)
in the bus name becomes one `_`, none are left at the ends, and a bus with no usable character is
`out<n>` (`n` is the bus number). A name that a track or an earlier strip already has gets `_2`,
`_3` ... after it. The strip is tied to the plugin by `output_of` (the plugin key and the bus
number), not by its name, so renaming a strip changes nothing, and off removes exactly the tracks
with that plugin's `output_of` (it is refused, changing nothing, while a send, group or key uses one).
The strips have plain names, so they are valid `key=` tracks for `comp` and `gate`, and the mixer
lists them as keys.

### Render cache

Polarity and separation count as part of the fader in a node's faded key, and a sidechain key adds
them only when set. `key=` and `key_from` hash the key track's key. A plugin source with
`multi_out` and its `output_of` strips are never replayed, because a replay doesn't run the plugin.
