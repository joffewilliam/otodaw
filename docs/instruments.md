# Built-in instruments

The `editor/instruments` crate (`music-instruments`, library name `instruments`) has three
instruments: a sampler with slice mode, a 16-pad drum sampler and a synth. Each one is an
`engine::Device`, so the engine plays it on a track like any other instrument.

Status: wave 3, 2026-11-06, branch `feat/instruments`. In songs and the app since T08,
2026-11-07, branch `feat/builtin-instruments` (see "In songs").

All the code is our own. The only dependency is the engine. Tests use `hound` (Apache-2.0).

## What every instrument does

- **Real time.** No heap use, locks or system calls in `process`. The `rt_alloc` test proves it
  with a counting allocator, alone and inside an engine graph with worker threads.
- **Parameters.** Every value has a name, a unit and a range (`params()`), and takes set values
  and per-frame automation lanes. Changes are smoothed over 20 ms. Modulation runs every 16
  frames, counted from the device's own frame counter, so the output is the same at any block
  size. In the synth and the sampler, the values worked out at those points (pitch, level, pan,
  filter cutoff, resonance and drive, and in the synth pulse width and the shaper) move a step
  every frame between them, so they leave no 16-frame steps.
- **Denormals.** Filter and envelope states that fall under 1e-20 become 0.
- **State.** `save_state` and `load_state` store every parameter. Samples belong to the host and
  are not in the state.

## Expression

The sampler and the synth take the engine's expression events (see "Expression events" in
`docs/engine.md`). The drum sampler ignores them.

- **Pitch bend.** Each channel's bend moves its notes by `Bend range` semitones (default 2). A note clip's bend curve doesn't use `Bend range`: the clip sends `ClipBend` (semitones as written) and the synth and sampler add it to the pitch, so a clip with `bend_range = 12` plays the same on a synth set to 2. `Bend range` is for live MIDI keyboard input.
- **Mod wheel** (CC 1), **channel pressure**, **poly pressure** and **brightness** (CC 74, or a
  note's brightness expression). The synth has them as mod matrix sources: `mod wheel`,
  `aftertouch` and `brightness`. A note's poly pressure replaces its channel's pressure, and a
  note's brightness expression replaces CC 74. The sampler has `Mod wheel to cutoff`,
  `Aftertouch to cutoff`, `Aftertouch to level` and `Brightness to cutoff`.
- **Sustain pedal** (CC 64). While the pedal is down, note offs wait; they play when it comes
  up. Playing a held note again starts it fresh. All notes off clears the pedal. Up to 128
  note offs can wait; past that, notes end at once.
- **Note expressions.** Tuning, volume and pan move one note. Vibrato and expression are
  accepted and ignored.
- **MPE.** With `MPE` on (lower zone), channel 0 is the master channel: its bend (at `Bend
  range`), mod wheel and pedal apply to every note. Channels 1 to 15 carry one note each, and
  their bend uses `MPE bend range` (default 48). Pressure and CC 74 on a note's channel belong
  to that note.
- **No zipper noise.** Every value glides to its new target with a 3 ms time constant, at the
  16-frame control rate, counted on the device's own frames. The output is the same at any
  block size. A value that holds still lands exactly on its target, so pitch stays accurate.
- **Old states.** The synth's `Pitch bend` and `Mod wheel` parameters and the sampler's `Pitch
  bend` parameter are retired. They keep their ids, are hidden from `params()`, and ignore set
  values and automation. A saved value from an older state becomes every channel's starting
  bend and mod wheel, so old songs sound the same.

## Sampler

`Sampler` plays one sample, or a key map of zones (`Zone`: key range, velocity range, root key,
tune, gain, round-robin group).

- Start, end, reverse, and a forward or ping-pong loop with a crossfade. Loop points are whole
  frames. Where the reading kernel reaches across a loop's ends, it reads the frames the loop
  plays there (the start again after the end; the turned frames of a ping-pong loop), not the
  sample's own neighbours, so a seamless loop stays seamless. The crossfade blends the loop's last
  frames with the frames before its start; a loop with fewer frames before its start than after
  its end (for example one from the sample's start) blends its first frames with the frames after
  its end instead. Either way the loop keeps its length.
- Amp and filter envelopes, a filter (low, band, high, notch, 12 or 24 dB; the 24 dB low pass
  is a ladder with drive), key tracking and velocity.
- Mono or poly, legato, glide, a voice limit and stealing without clicks. Expression: see
  "Expression".
- **Release.** A release of 0 ms plays as 1 ms, so a note off mid-wave doesn't click. A note
  starts where its sample or slice starts, so the attack can stay at 0.
- **Resampling.** Kaiser-windowed sinc with 32 zero crossings each side (beta 10, about -100 dB
  stop band). Its cutoff is 0.475 of the rate at the recorded pitch and below, and 0.455 of the
  output rate when pitching up, so at a 48 kHz output it is flat within 0.01 dB to 20 kHz, and
  when pitching up it is more than 90 dB down from the output's Nyquist frequency on. Pitching
  up reads half-rate copies made when the sample loads, and a halved copy read at its own rate
  takes the pitch-up cutoff, so nothing folds back at whole octaves. The kernel comes from 64
  precomputed tables for read ratios 1 to 2, each made at its ratio's lower cutoff, with 256
  points per zero crossing. The sampler and the drum sampler always read this way: the old linear
  reading setting (`Interpolation`) is retired. It keeps its id, so older states load, and it is
  hidden and changes nothing.
- **Slice mode.** Slices come from markers, from a beat grid, or from transients
  (`detect_slices`). Each slice plays on its own key from `Slice key` up and has its own pitch,
  gain and reverse. Slices get short fades at both ends.

### Instrument files

`Sampler::instrument()` is the player of an instrument file (`docs/instrument_files.md`): the
same sampler with the file's zones and six parameters (`INSTRUMENT_PARAMS`: Volume, Attack,
Release, Cutoff, Tune, Velocity sensitivity). The filter is a 12 dB low pass that is left out
while Cutoff is fully open.

- **Late zones.** A zone can get its audio after it is made (`Zone::later`, `Later`). `Later::set`
  runs off the audio thread, once; the audio code only looks (one atomic read). A note on a zone
  with no audio yet is silent and marks the zone wanted (`Later::want`), or calls the `on_miss`
  hook, which an offline render uses to read the file at once.
- **One-shots.** A zone with `one_shot` plays to its end whatever the note's length.
- **Choke groups.** A note on a zone of group n fades out every sounding voice of group n.
- **Loops per zone.** A zone's `loop_frames` are its loop; a zone without them doesn't loop.
- **Round robin.** Zones with the same ranges play in turn by `rr`, and the turn starts over on
  `reset`, so the same notes pick the same samples in every render.
- A velocity between two layers plays the nearer layer.

## Generated instruments

`generated::percussion_keys` holds instruments that make their sound with no audio files. Five
load by name in songs (`music_model::builtin::GENERATED`; the plugin id is `builtin:gen:<id>`):

| Name | Id | Plays | Parameters |
| --- | --- | --- | --- |
| Marimba (generated) | `marimba` | C2-C7 | Level, Mallet hardness, Strike position, Bar damping, Resonators, Tune, Stereo width, Bend range |
| Xylophone (generated) | `xylophone` | F4-C8 | The marimba's |
| Vibraphone (generated) | `vibraphone` | F3-F6 | The marimba's, and Motor speed, Motor depth |
| Cowbell (generated) | `cowbell` | C3-C5 | Level, Tune, Decay, Stick hardness, Mute on release, Bend range |
| Drawbar organ (generated) | `drawbar_organ` | C2-C7 | Level, Drawbar 16, 5 1/3, 8, 4, 2 2/3, 2, 1 3/5, 1 1/3 and 1, Percussion, Percussion slow, Key click, Rotary speaker, Drive, Tune, Bend range |

The generated drum kit and tine electric piano are in the code and its tests but are not
registered, because the owner hasn't approved their sound.

- **In songs.** They load, search, show in the instrument panel, save, render and play live as
  the other named instruments do (`docs/instrument_files.md`, "Names, and generated
  instruments"). `fx <t> set instrument <param>=<value>` takes a parameter's name, the name with
  underscores (`mallet_hardness`) or a part of the name only one parameter has (`hardness`). A
  name that matches nothing lists the parameters. `automate ... fx=instrument` puts a lane on
  one. `fx <t> show instrument` lists the parameters with their values and ranges.
- **The `instruments` row.** `Marimba (generated) (warm, fades out in 890 ms, attack 0 ms, plays
  C2-C7; set mallet hardness, strike position, resonators, bar damping)`. The description is
  measured from test notes at the default values and kept with the instrument files'
  measurements; it is measured again when the code that makes the sound changes. The words
  after `set` are the entry's `set` text.
- **Values.** The device reads its values every 16 frames (`common::CONTROL`), before the events
  of that frame, so a note that starts on that frame is struck with the lanes' values of that
  frame.
- **Pitch bend.** They follow `PitchBend` and a note clip's bends (`ClipBend`) per channel, with
  the 3 ms glide of `expr::SMOOTH_MS`. `Bend range` is the wheel's range in semitones (0 to 24,
  default 2). The mallets and the cowbell retune each sounding note. The organ's tone wheels are
  shared by all keys, so the organ bends as a whole by the channel with the largest bend.
- Tests: `tests/generated_percussion_keys.rs` (the devices), `editor/model/tests/generated_instruments.rs`
  (names, search rows, parameters, automation, save and reload),
  `editor/songrender/tests/generated_instruments.rs` (the render's pitch, the measured rows),
  `editor/core/tests/live_builtin.rs` (live against offline, a key, a previewed value).

## Drum sampler

`Drums` has 16 pads on keys 36 to 51 (the base key is a parameter). Each pad has one sample and
its own tune, decay, gain, pan, reverse and choke group. Hits are one-shots. A hit in choke
group g fades out every voice of group g over 4 ms, the same pad included. Up to 64 voices.

## Synth

`Synth` is a subtractive and wavetable synth.

- **Oscillators.** Three oscillators. Each one plays a classic shape (sine, triangle, saw,
  square with pulse width) or a wavetable with a position. Unison up to 8 with detune and
  spread. Phase-modulation FM from any oscillator, itself included.
- **Classic shapes.** Each jump of a saw or square, and each corner of a triangle, is corrected
  with a band-limited step or ramp at its exact time. The step is a Kaiser-windowed sinc with 48
  zero crossings each side and its cutoff a little under Nyquist (0.468 of the rate), so it is
  more than 80 dB down from Nyquist on and harmonics above Nyquist are removed, not folded back.
  It is flat to 0.44 of the rate (flat at 20 kHz for 48 kHz, -0.7 dB at 20 kHz for 44.1 kHz). A
  jump that lands exactly on a frame gets the right value on every frame.
- **Latency.** 52 frames: 48 for the band-limited steps and 4 for the path after the
  oscillators (going up to 4 times the rate and back, or the same plain delay). The synth reports
  it for the engine's delay compensation.
- **Wavetables.** Factory tables: Analog, Vowel, Talk, FM, Sync. Each table has band-limited
  copies in half-octave steps. The oscillator reads the copy whose top harmonic stays under the
  alias limit, and fades into the next copy over the last semitone before the change, so no
  harmonic switches on or off at once. Copies hold 45 or more samples per cycle of the top
  harmonic (32, 22 and 16 for the three largest, which play only below 94 Hz at 48 kHz) and are
  read with 4-point Lagrange interpolation.
- Sub oscillator (sine or square, one or two octaves down) and noise with a color control.
- Two filters (any mode, filter 1 with drive), serial or parallel, with a shaper (soft, hard,
  fold, asymmetric) between them.
- **Comb filter.** Filter type `comb` (`filter.rs`, `Comb`) is a feedback comb: the output
  delayed by one period of the cutoff frequency is fed back, so peaks stand at the cutoff and its
  multiples. Resonance 0 to 1 is feedback 0 to 0.97 (0 leaves the sound as it is); the input is
  scaled by sqrt(1 - feedback^2), so a broad sound keeps its level. The delay is read between
  frames (third-order Lagrange) and moves every frame, so envelopes, LFOs and mod slots sweep it
  without steps. Each voice has its own delay lines, emptied when a note starts. The cutoff is
  held at 20 Hz or above and the delay at 2 frames or more. All lines of a synth are one block
  of memory (about 12 MB at 48 kHz) made in `prepare`; lines no note plays through are never
  touched.
- **Oversampling.** Stages that bend the signal run above the sample rate, through half-band
  all-pass filter pairs (`halfband.rs`). When the patch has filter drive, a ladder filter or the
  shaper, each voice's filters and shaper run at 4 times the rate (8 times for the hard and fold
  shapers; half that from 88.2 kHz on). When one oscillator phase-modulates another, the
  oscillators run at 4 times the rate (2 from 88.2 kHz on). A patch with neither runs at the
  sample rate. A change to the path while a note plays (drive coming in, for example) does not
  click.
- Three envelopes (amp, 2, 3), two LFOs (7 shapes, free or synced to the song, retrigger), and
  an 8-slot mod matrix with 14 sources and 27 targets. Two of the sources are an LFO scaled by
  the mod wheel ("LFO 1 x mod wheel", "LFO 2 x mod wheel"), so the wheel can bring in vibrato.
  Envelope attacks and releases of 0 ms play as 1 ms, so a note doesn't start or stop mid-wave in
  one frame.
- Mono or poly up to 32 voices, legato, glide, stealing without clicks. A stolen voice fades over
  4 ms, or over one cycle of its pitch for a note under 250 Hz, up to 20 ms. Expression: see
  "Expression".

### Factory presets

`Synth::preset(name)` for each name in `presets::NAMES`. `presets::LIST` has each preset's group,
search words, General MIDI programs and the key it is made for. "GM n" below is the program
(0 to 127) a preset stands for.

| Group | Preset | Sound | Mod wheel |
| --- | --- | --- | --- |
| Bass | Sub | Clean sine with a little soft drive, mono glide. | More drive |
| Bass | Reese | Detuned saws an octave apart, slow ladder movement, sine sub. | Opens the filter |
| Bass | Growl | Sine carrier with FM at about 5x, synced LFOs on FM depth and cutoff, hard clip. | Opens the filter |
| Bass | Comb growl | Two saws and a sine through the comb filter; an LFO that starts with each note sweeps it. Every note slides up into its pitch. | Stronger comb |
| Bass | Synth bass 1 | Round: a saw over a square an octave down, a ladder closed by a short envelope. GM 38. | Opens the filter |
| Bass | Synth bass 2 | Bright and resonant: a saw and a narrow pulse, the ladder ringing as it closes. GM 39. | Opens the filter |
| Bass | Acid bass | One saw into a ladder close to ringing; a hard hit opens it, overlapping notes slide. | Opens the filter |
| Bass | FM bass | Sine carrier with FM at its own pitch that falls away after the hit, sine sub. | More FM |
| Bass | 808 bass | Long sine with a quick pitch drop at the hit and soft drive. | More drive |
| Lead | Lead | Unison saw and pulse, vibrato, legato glide. | Opens the filter |
| Lead | Choir lead | Vowel wavetables through two parallel band-pass formants. | Brighter vowel |
| Lead | Square lead | Two squares a few cents apart. GM 80. | Vibrato |
| Lead | Saw lead | Two saws a few cents apart. GM 81. | Vibrato |
| Lead | Calliope lead | Triangle with its octave, breath noise and a puff at the start. GM 82. | Vibrato |
| Lead | Chiff lead | Hollow pulse with a burst of noise and a filter blip at the start. GM 83. | Vibrato |
| Lead | Charang lead | Saws and a square an octave down driven into a hard clip. GM 84. | Vibrato |
| Lead | Voice lead | One sung vowel that opens from "oo" to "oh" as the note starts. GM 85. | Vibrato |
| Lead | Fifths lead | Saws on the note and a fifth above it. GM 86. | Vibrato |
| Lead | Bass and lead | Detuned saws, a square an octave down and a sine sub. GM 87. | Opens the filter |
| Lead | Sync lead | The sync wavetable swept by an envelope. | Moves the sweep |
| Lead | Hoover | Wide detuned saws over a pulse with a moving width; the pitch swoops up into each note. | Closes the filter |
| Pad | Pad | 7-voice saw unison and a moving wavetable, slow attack and release. | Opens the filter |
| Pad | Warm pad | Detuned saws and a triangle an octave down behind a low ladder. GM 89. | Opens the filter |
| Pad | New age pad | A soft bell at the start of a glassy pad. GM 88. | Opens the filter |
| Pad | Choir pad | Many voices on "aah", a few an octave down on "oh". GM 91. | Changes the vowel |
| Pad | Bowed pad | A thin glassy tone that swells slowly, with a little bow noise. GM 92. | Opens the filter |
| Pad | Metallic pad | A sine with FM from a sine that is not a harmonic of it, the depth drifting. GM 93. | More FM |
| Pad | Halo pad | Voices on "oo" with air above them and a faint high shimmer. GM 94. | More air |
| Pad | Sweep pad | A resonant ladder that opens slowly and keeps moving. GM 95. | Opens the filter |
| Pad | Synth strings 1 | A bright ensemble of saws. GM 50. | Opens the filter |
| Pad | Synth strings 2 | Softer and slower: pulses with a moving width. GM 51. | Opens the filter |
| Pad | Synth voice | Voices on "ooh" that start quickly. GM 54. | Changes the vowel |
| Keys | Pluck | Saw and square through a ladder closed by a short envelope. | Opens the filter |
| Keys | Arp pluck | Very short and bright: a narrow pulse through a ladder that snaps shut. | Opens the filter |
| Keys | Stab | A short chord hit: wide saws, the ladder closing fast. | Opens the filter |
| Keys | Polysynth | Saws and a pulse with a filter that opens at the hit and settles. GM 90. | Opens the filter |
| Keys | Supersaw | Seven detuned saws and seven more an octave up, wide. | Opens the filter |
| Keys | Synth brass 1 | Saws with a filter that opens just after the note starts. GM 62. | Opens the filter |
| Keys | Synth brass 2 | Softer and slower: a pulse over a saw an octave down. GM 63. | Opens the filter |
| Keys | Bell | A sine with FM at 3.5 times its pitch, the FM dying away slowly. | More FM |
| Keys | Synth electric piano | A sine with FM at its own pitch, more for a harder hit, and a short high tine. GM 5. | More FM |
| Keys | Synth organ | Four sines as drawbars: the note, an octave below, an octave above, the fifth above that. | Vibrato |
| Effects | Rain | A bright glassy pluck over a quiet pad, each note at another place between the speakers. GM 96. | Closes the filter |
| Effects | Soundtrack | Saws on the note and its fifth over a low sine, the filter opening over seconds. GM 97. | Opens the filter |
| Effects | Crystal | A sine with FM far above its pitch and a high ping, both dying away. GM 98. | More FM |
| Effects | Atmosphere | A plucked start that settles into a warm pad. GM 99. | Opens the filter |
| Effects | Brightness | High saws and a glassy wavetable with the low end thinned out. GM 100. | Moves the wavetable |
| Effects | Goblins | A talking wavetable and a low saw behind a ladder that wanders. GM 101. | Opens the filter |
| Effects | Echoes | A pad cut into repeats in time with the song, each quieter and darker. GM 102. | Opens the filter |
| Effects | Sci-fi | A sine with FM from a sine that drifts out of tune, over a slow sync sweep. GM 103. | More FM |
| Effects | Noise riser | Noise and wide saws, band-pass and pitch rising over 4 s. | More resonance |
| Effects | Noise downlifter | The riser backwards: loud and bright at the start, band-pass and pitch falling. | More resonance |
| Effects | White noise sweep | Noise through a band-pass that sweeps up and back down while the note is held. | More resonance |
| Effects | Laser zap | A saw and a square whose pitch falls three octaves in a blink. | Higher pitch |
| Drums | Synth kick | A sine that falls from a click to 49 Hz, with soft drive. | More drive |
| Drums | Synth snare | A short triangle that drops in pitch under a burst of bright noise. | Less noise |
| Drums | Synth clap | Band-passed noise cut into a few bursts, the last one the tail. | Brighter |
| Drums | Synth closed hat | Very short bright noise over two high squares out of tune with each other. | Darker |
| Drums | Synth open hat | The closed hat left to ring. | Darker |
| Drums | Synth tom | A sine an octave under the key that drops in pitch as it rings, with stick noise. GM 118. | More drive |

- Each preset is an instrument with a name: `track set <t> instrument="Warm pad"` loads the synth
  on that preset, and `instruments` lists it in the Instruments section under the family
  `synth bass`, `synth lead`, `synth pad`, `synth keys`, `synth effects` or `synth drums`
  (`music_model::named`).
- The row's description (`dark, sustains, attack 451 ms`) is what the sound test measured. The
  measurements are in `editor/model/src/synth_sounds.txt`. After a preset changes, write the file
  again from `editor/`: `WRITE_SYNTH_SOUNDS=1 cargo test -p music-songrender --test
  synth_preset_sounds`. Without the variable the test fails when a line is out of date.
- Level: a note at velocity 0.7 on the preset's key measures -20 dB (K-weighted, loudest 100 ms),
  within 1 dB. Arp pluck, Stab, Synth clap and the two hats are 3 to 6 dB under that so their
  peaks stay under full scale. Sub, Reese, Growl, Lead, Choir lead, Pad, Pluck and Noise riser
  keep the level they had before the rule, because songs name them.
- The drum presets are one sound on any key. Only Synth tom follows the key.
- `editor/instruments/tests/synth_presets.rs` has a table of what each preset has to measure as:
  pitch within 5 cents, attack, held or fading, brightness, noise, level.

Render examples of each preset with
`cargo run -p music-instruments --release --example render_presets` (from `editor/`). The files
go to `reports/instruments/`. `--example preset_demos -- <folder>` writes one phrase per preset
as `<id>_phrase.wav` and a `demo_list.json` into the folder.

## In songs

A track plays its note clips on a built-in instrument through a `[plugins.<key>]` table with
`format = "builtin"`, the same table a hosted plugin uses. The track's `instrument` names the key.

```toml
[plugins.a1b2c3d4]
name = "Synth"
id = "builtin:synth"
format = "builtin"
preset = "Pad"
params = [
  { id = 60, name = "Filter 1 cutoff", value = 1800.0 },
]
```

| Key | Means |
| --- | --- |
| `id` | `builtin:synth`, `builtin:drums`, `builtin:sampler`, or `builtin:inst:<id>` for an instrument file (`docs/instrument_files.md`, "In a song"). |
| `preset` | The synth's factory preset. Empty: the synth's defaults. |
| `samples` | The sampler's sample (one song sample name, a slice like `loop.3` allowed), or the drum pads in order (up to 16, `""` = empty pad). |
| `params` | The values that differ from the preset, by the instrument's parameter id. |

- A built-in instrument goes only on a plain track's instrument, never in an effect chain.
- Its parameters, ranges and presets come from this crate (`music_model::builtin`), so the song
  checks and the commands can't drift from what plays.
- The sampler slices its sample at the sample's `chop` edit when it has one, else at its
  transients (`detect_slices`). Stored slice points are a `chop at <seconds> ...` edit, which
  the `slice` command and the slice editor write (`docs/guide/slices.md`); slice n plays on the key n above `First slice key`. A sample with no clear pitch plays at its own speed on key 60.
- An instrument with a name (`track set <t> instrument="Grand piano"`) is an instrument file or
  a synth preset; `music_model::named` is the one list of both. A song that names an
  instrument file this computer doesn't have opens, and that track is silent.
- The offline render and the live player build the same device (`songrender::builtins`). It is
  rebuilt only when its preset or samples change (for an instrument file: when its definition
  changes). A changed value goes to the playing device as
  a set value, at once and smoothed, so held notes go on sounding (`Mapped::params`).
- The piano roll's keys play on the track's instrument in the live engine (`audition_key`),
  stopped or playing, through the track's fader.
- `fx <track> set instrument ...` changes it, `automate ... fx=instrument` draws a lane on a
  parameter, and undo works as for every edit (see `docs/guide/synth.md`).
- `fx <track> show instrument [<words>]` lists its parameters under their sections (the synth:
  `Osc A`, `Sub`, `Noise`, `Filter 1`, `Filters`, `Shaper`, `Amp`, `Amp envelope`, `Envelope 2`,
  `LFO 1`, `Mod 1`, `Voice`): the exact name, the value, the range or the choices, and the
  preset's or default value when the value differs. The words keep the parameters with them in
  the name or section. `set` and `automate` take a choice by its name (`"Mod 1 source"="LFO 1 x
  mod wheel"`) and a switch as `on` or `off`. A wrong name lists the closest names.
- Python's `song.py` reads, checks and writes these tables back; the Python renderer refuses a
  song that uses one, as it does for hosted plugins.

Wavetable mode. Each synth oscillator has a wavetable mode with five factory tables (Analog,
Vowel, Talk, FM, Sync) and a position that the mod matrix and automation can move, read from
band-limited copies (see "Synth"). That meets the roadmap's "subtractive and wavetable" synth.
Not yet there: loading your own wavetable from a sample, and drawing or editing tables.

## Measured

All at 48 kHz unless stated.

| Check | Result |
| --- | --- |
| Sampler pitch, keys 21 to 108 | worst 0.055 cents |
| Synth pitch, all shapes and wavetables, keys 24 to 108 | worst 0.017 cents |
| Sampler pitch-up fold-back, +3 to +36 st (`tests/sampler_quality.rs`) | under -100 dB (the kernel before this one: -88 to -92 dB; linear: -27 to -8 dB) |
| Sampler level at 20 kHz against 1 kHz, -0.05 to +24 st | within 0.1 dB (the kernel before this one: 0.7 dB down) |
| Synth classic saw, square and triangle aliasing, 0.99 to 12.5 kHz notes (`tests/synth_quality.rs`) | under -100 dB, anywhere and under 20 kHz (before the 48-crossing step: -18 to -30 dB from 19.5 to 24 kHz) |
| Synth wavetable aliasing, 55 Hz to 5 kHz notes | under -95 dB |
| Synth wavetable copy change under vibrato | under -100 dB off the note's lines (before the fade: -43 dB) |
| Synth with 12 dB of drive or shaper | under 20 kHz, -80 to -120 dB by case (limits in `drive_and_shaper_do_not_fold_back`) |
| Synth saw glide 1 to 12.5 kHz, energy under the fundamental | -109.5 dB |
| Envelope timing (10, 20, 30 ms) | attack peak at frame 480 of 480; silent 1443 frames after the note off (want 1440) |
| Synth FM sidebands vs the formula | within 0.01 dB |
| Stealing, largest frame step | synth 0.047 (three free voices 0.064); sampler 0.027 (two clean voices 0.035), measured before the synth's fade became one cycle long |
| Synth low note stolen at a peak (98 Hz by 24.5 Hz) | largest change under 2 times the tone's own (a 4 ms fade gave 2.8) |
| Loop seam, largest step | 0.219 without crossfade, 0.029 with 30 ms |
| Transients in Lofi Drum Loop 150 | 42 slices, 39 matched to `edit.py onsets` (43) |
| Transients in Chorus Saw Bass 150 A# | the same 8 as `edit.py onsets` |

CPU at 96 kHz in 256-frame blocks, as a share of one core
(`cargo run -p music-instruments --release --example cpu`, optionally followed by words that
pick rows, for example `cpu sinc pad`). Each row is the fastest of 5 runs. "Before" is commit
4a27025 measured with the same `cpu` example. Both columns were measured on 2026-11-06 with
other work loading the machine, so the numbers are higher than on a quiet machine; compare the
columns with each other.

All the CPU tables in this section were measured before the sampler's 32-zero-crossing kernel,
the synth's 48-crossing steps and its oversampling. They have not been measured again since.
Linear reading is gone, so the `cpu` example no longer has the "Sampler, linear" row.

| Instrument | Before, 1 voice | After, 1 voice | Before, 32 voices | After, 32 voices |
| --- | --- | --- | --- | --- |
| Synth, one saw | 0.76% | 1.05% | 29.9% | 28.2% |
| Synth Sub | 0.67% | 0.86% | 23.8% | 24.0% |
| Synth Reese | 1.64% | 1.53% | 46.3% | 46.2% |
| Synth Growl | 1.85% | 1.80% | 52.8% | 54.7% |
| Synth Pad (12 oscillator voices) | 2.64% | 2.18% | 80.9% | 66.9% |
| Synth Pluck | 1.56% | 1.39% | 47.9% | 42.5% |
| Synth Lead | 1.54% | 1.44% | 45.3% | 45.0% |
| Synth Choir lead | 1.92% | 1.83% | 57.3% | 55.4% |
| Synth Noise riser | 1.30% | 1.34% | 41.2% | 37.7% |
| Sampler, sinc, pitched up | 4.14% | 1.07% | 121.8% | 29.7% |
| Sampler, sinc, pitched down | 2.79% | 0.78% | 92.0% | 27.7% |
| Sampler, sinc, stereo, pitched up | 4.25% | 1.19% | 131.7% | 34.1% |
| Sampler, linear | 0.70% | 0.58% | 18.5% | 18.7% |

The sampler rows again after the guard fix (8913bd5), with the machine at about 50% load:

| Instrument | 1 voice | 32 voices |
| --- | --- | --- |
| Sampler, sinc, pitched up | 0.76% | 20.9% |
| Sampler, sinc, pitched down | 0.71% | 18.4% |
| Sampler, sinc, stereo, pitched up | 0.76% | 22.9% |
| Sampler, linear | 0.54% | 14.4% |

What changed:

- **Sampler.** The sinc kernel is read from precomputed tables instead of being computed per
  tap, and the dot product runs 8 taps at a time. The table error is -93 dB against the exact
  kernel (`table_weights_match_the_kernel`). Aliasing and pitch are unchanged: pitch-up
  aliasing -88.1 to -92.4 dB, pitch-down -89.0 to -89.1 dB, worst pitch error 0.055 cents.
  Each copy has 47 zero frames on both sides (`GUARD`), enough for the widest table row (at most 39
  taps before the read point and 43 after it, with the padding to 8 taps), so every read
  inside the sample uses the table. With the 32-zero-crossing kernel the guard is now 78 frames
  (a half width of 71 frames at the lowest cutoff, plus up to 7 frames of padding).
- **Synth.** Cheaper wavetable and oscillator reads, and unison detune and pan are worked out
  only when their controls change. Worst pitch error stays 0.017 cents.
- **Targets.** The sinc sampler at 32 voices is under 30% mono and 34% stereo. Pad (66.9%)
  and Choir lead (55.4%) miss the 35% target. Getting there needs the oscillators of all
  unison voices processed together with SIMD, which is a rewrite of the synth's inner loop.

Pad and Choir lead again on 2026-11-07, with the output unchanged bit for bit. "Before" is
commit 33c5a82. The two builds ran in turn, 4 times each, at high process priority, with the
machine at 100% load from other work; each cell is the fastest of the 4.

| Instrument | Before, 1 voice | After, 1 voice | Before, 32 voices | After, 32 voices |
| --- | --- | --- | --- | --- |
| Synth Pad (12 oscillator voices) | 2.01% | 1.50% | 64.5% | 46.5% |
| Synth Choir lead | 1.51% | 1.40% | 50.4% | 42.4% |

- **What changed.** Wavetable reads use 32-bit conversions; phases wrap with compares
  (`wrap`); the saw has its own unison loop; the slow math of each control point (pitch to Hz,
  copy choice, cutoff, gain, drive, pan, LFO rate) is stored per voice and worked out again only
  when its input bits change; the state variable filter works out its coefficients once for
  both channels. Each change gives the same values as the code it replaces.
- **Sound.** `null_check` renders Pad and Choir lead at 96 kHz (32 notes held, then released),
  48 kHz (the presets as shipped) and 44.1 kHz in 333-frame blocks (stealing, pitch bend, mod
  wheel). Every sample of every file is the same before and after: null depth and band
  differences are zero, peaks -32.3 to -48.8 dBFS. Render with
  `cargo run -p music-instruments --release --example null_check -- <folder>` and compare two
  folders with `python tools/music/null_compare.py <folder a> <folder b>`.
- **Target.** Pad is 28% cheaper and Choir lead 16%, but both still miss 35% at 32 voices on a
  loaded machine. The rest needs the unison voices processed together with SIMD, as above.

Pad and Choir lead again later on 2026-11-07, with the output unchanged bit for bit. "Before" is
commit ef95498. Measured the same way: the two builds in turn, 4 times each, at high process
priority, with the machine at 100% load from other work; each cell is the fastest of the 4.

| Instrument | Before, 1 voice | After, 1 voice | Before, 32 voices | After, 32 voices |
| --- | --- | --- | --- | --- |
| Synth Pad (12 oscillator voices) | 1.52% | 1.26% | 46.0% | 37.3% |
| Synth Choir lead | 1.40% | 1.36% | 42.0% | 40.6% |

- **What changed.** Wavetable and saw unison voices run four at a time with AVX2 when the CPU
  has it (`synth/unison.rs`): phases in 64-bit lanes, table reads in 32-bit lanes, with the
  plain code's operations in the same order and no fused multiply-adds. Each voice adds (value
  times left gain, value times right gain, value) to one 4-lane sum, so the voices are still
  summed one after another. Without FM between oscillators, each oscillator runs over the whole
  control stretch (up to 16 frames) before the rest of the voice; its band-limited steps are
  kept and played into the ring in the original order. Phases of unison voices that are off are
  kept aside (`OscV::parked`) and come back when they are turned on. The filter and envelope
  steps are always inlined. Without AVX2 the plain code runs, with the same samples.
- **Sound.** The same 6 `null_check` files as above are identical to ef95498, with AVX2 and
  with `--plain` (the plain code). `simd_matches_the_plain_code_bit_for_bit` in
  `tests/synth.rs` compares the two paths for every preset, unison counts changed while notes
  sound, and FM.
- **Target.** Pad is 19% cheaper and Choir lead 3%; both still miss 35% at 32 voices on a
  loaded machine. With the frame loop removed, the oscillators of Choir lead cost about 21
  points and those of Pad about 20, so Choir lead's 5 wavetable voices cost more than Pad's 12
  voices (7 saw, 5 wavetable). In one build, `cpu --plain` (no AVX2) against AVX2 is 48.0% to
  38.1% for Pad but only 43.6% to 42.2% for Choir lead, so Choir lead's table reads wait on
  something other than the instruction count. Prefetching the table reads did not help. The
  cause is not found yet; finding it needs a sampling profiler.

Pad and Choir lead a third time on 2026-11-07 (branch `perf/synth-35`), with the output
unchanged bit for bit. "Before" is commit 045fb83. The machine was at 97% load from other work
and the load moved a lot from minute to minute, so the builds ran in turn, at high process
priority, 8 rounds; each round runs every build once (`cpu Pad Choir`, each cell the fastest
of 5 runs as usual). The table gives the median and the range over the rounds, and the median
of each round's after-to-before ratio, which follows the load better than either column alone.

| Instrument, 32 voices | Before, median (range) | After, median (range) | After / before, median (range) |
| --- | --- | --- | --- |
| Synth Pad (12 oscillator voices) | 37.8% (35.9 to 38.2) | 37.0% (35.4 to 38.1) | 0.983 (0.963 to 1.021) |
| Synth Choir lead | 42.2% (39.6 to 43.6) | 34.2% (31.7 to 35.9) | 0.811 (0.781 to 0.848) |

- **What changed.**
  - Wavetable and saw oscillators run the whole stretch with their AVX2 phases and rates in
    registers (`unison::avx2::wavetable_stretch`, `saw_stretch`); a table position that holds
    still reads its two frames once per stretch.
  - The voice writes the ring for the whole stretch (oscillators, band-limited steps, sub,
    noise), then a second loop takes each frame through the late clock, envelopes, filters and
    amp (`late`). Each ring frame gets the same additions in the same order as before, because a
    frame's writes reach at most 16 frames back (`Ring::next`). The filter set-ups of the
    factory presets get their own copies of that loop, and a state variable filter whose g holds
    still works out its coefficients once per stretch.
  - `voice_control` runs compiled with AVX2 when the SIMD path is on. `Params::int` rounds with
    compares (`util::round_i32`) instead of calling `roundf`, and the triangle LFO's fract skips
    `truncf` (`util::fract_f32`). A new oscillator rate keeps its wavetable copy when
    `Wavetable::level_holds` shows `level_for` would pick the same one.
- **Sound.** The 6 `null_check` files are byte-identical to 045fb83, with AVX2 and with
  `--plain`. The new `hash_check` example renders all 8 presets in 4 set-ups (as shipped, poly
  with 32 voices, FM, and a set-up with a triangle oscillator, square sub, noise, shaper, drive
  and a second filter) at 3 rates and block sizes: all 96 hashes are the same as 045fb83, with
  AVX2 and with `--plain`. `round_and_fract_every_value` checks `round_i32` and `fract_f32`
  against the library for every f32 up to 2^24.
- **Target.** Choir lead meets 35% (median 34.2%, 19% cheaper). Most of that comes from its
  second oscillator, whose table position holds still, reading its two frames once per
  stretch. Pad misses it: 37.0%, 2% to 9% cheaper over three such series (round ratios 0.983,
  0.941 and 0.915 for the same or nearly the same code). Prefetching each voice's table
  samples while the voice before it renders was tried again and made both presets slower
  (ratio 1.020 for Pad and 0.844 for Choir lead, against 0.983 and 0.811 without it), so it is
  not in. Pad's LFO moves its cutoff at every control point, so its filter still works out its
  coefficients (one division) at every frame. Further cuts with the same samples would need the
  filter channels in one SIMD register; an FMA or a reordered unison sum would be quicker but
  changes the output by rounding, and was neither made nor measured.

Pad and Choir lead a fourth time on 2026-11-07 (branch `perf/synth-pad-35`), with the output
unchanged bit for bit. "Before" is commit 2544e08. Measured as in the third pass: 8 rounds at
high process priority, each round runs every build once (`cpu Pad Choir`). The machine was at
96% load (70% to 100%) from other work. "Filters only" is the first change below on its own.
"After" here is the build before the rule for 1 to 3 voices (below); Pad runs the same code in
both.

| Instrument, 32 voices | Before, median (range) | Filters only, median | After, median (range) | After / before, median (range) |
| --- | --- | --- | --- | --- |
| Synth Pad (12 oscillator voices) | 36.0% (26.2 to 38.0) | 35.5% | 32.2% (21.4 to 33.9) | 0.885 (0.817 to 1.211) |
| Synth Choir lead | 34.5% (30.1 to 35.2) | 33.9% | 31.8% (25.8 to 32.3) | 0.909 (0.843 to 1.039) |

- **What changed.**
  - With AVX2 on, a state variable filter runs both channels in one SSE register
    (`filter::SvfPair`). The coefficients of every frame of the stretch are worked out together
    first (`filter::CoefRun`, g moved one frame after another as before), so Pad's moving
    cutoff no longer divides at every frame.
  - The wavetable and saw stretch code stores each unison voice's value at each frame, then
    sums the voices eight frames at a time (`unison::avx2::sums`): value times gain, added voice
    after voice onto 0, then times the level, the same operations in the same order as the
    per-frame sum it replaces.
- **Sound.** `hash_check`: all 96 hashes are the same as 2544e08, with AVX2 and with
  `--plain`. The new `simd_filters_match_the_plain_code_bit_for_bit` test compares the SIMD
  filters with the plain code for low, band, high and notch on both filters, serial and
  parallel, with drive, with the cutoffs moving and holding still.
  - Oscillators with 1 to 3 voices keep summing each frame as before: with so few voices the
    transposes cost more than they save (Reese was about 8% slower without this).
- **Every row.** The whole `cpu` example, before and after in turn, 4 rounds at high priority,
  machine at 83% to 100% load. Medians, 32 voices with the range:

| Instrument | Before, 1 voice | Before, 32 voices | After, 1 voice | After, 32 voices |
| --- | --- | --- | --- | --- |
| Synth, one saw | 0.95% | 27.1% (24.2 to 28.8) | 0.78% | 26.9% (23.1 to 27.8) |
| Synth Sub | 0.79% | 24.5% (21.1 to 24.9) | 0.93% | 25.0% (20.0 to 26.8) |
| Synth Reese | 1.38% | 41.2% (37.2 to 44.2) | 1.14% | 39.0% (33.8 to 41.5) |
| Synth Growl | 1.65% | 52.1% (47.7 to 53.2) | 1.53% | 52.6% (47.5 to 54.2) |
| Synth Pad (12 oscillator voices) | 1.25% | 39.0% (38.0 to 40.3) | 1.03% | 34.9% (27.8 to 36.6) |
| Synth Pluck | 1.40% | 40.2% (38.2 to 41.2) | 1.15% | 38.2% (31.8 to 39.8) |
| Synth Lead | 1.36% | 40.2% (38.3 to 41.1) | 1.19% | 38.0% (32.8 to 39.7) |
| Synth Choir lead | 1.25% | 34.1% (31.6 to 35.7) | 0.89% | 31.9% (28.2 to 32.8) |
| Synth Noise riser | 0.66% | 24.2% (19.9 to 25.1) | 0.65% | 23.9% (19.4 to 25.0) |
| Sampler, sinc, pitched up | 1.14% | 33.6% (30.6 to 35.6) | 1.22% | 33.0% (29.1 to 35.8) |
| Sampler, sinc, pitched down | 0.96% | 29.6% (25.7 to 30.7) | 1.01% | 29.2% (24.1 to 30.6) |
| Sampler, sinc, stereo, pitched up | 1.17% | 36.2% (32.4 to 37.1) | 1.18% | 35.6% (31.0 to 37.4) |
| Sampler, linear | 0.69% | 18.8% (16.3 to 19.1) | 0.79% | 19.5% (15.3 to 20.1) |

  The sampler rows do not run the changed code; their differences show the noise.
- **Target.** Pad meets 35%: median 32.2% over the 8 rounds (11% cheaper), 34.9% in the
  whole-example rounds, which ran while the load was higher (before 39.0% there). Choir lead
  stays under it (31.8% and 31.9%).

## Tests

From `editor/`:

```
cargo test -p music-instruments --release
cargo test -p music-instruments --release --features rt-check --test rt_alloc
```

After a change that must not change the sound, compare two builds with
`cargo run -p music-instruments --release --example hash_check > a.txt` (and `-- --plain`); the
lists must be the same. The ignored `round_and_fract_every_value` test (about 30 s) checks the
rounding helpers for every f32 up to 2^24:
`cargo test -p music-instruments --release --lib round_and_fract_every_value -- --ignored`.

| Test file | Covers |
| --- | --- |
| `src/*` unit tests | filters, envelopes, allocation, sinc reading, slices, BLEP tables, wavetables, FFT, rounding helpers (`util.rs`), the half-band filters (`halfband.rs`: pass band and fold-back going down, up then down is the signal delayed) |
| `tests/sampler.rs` | `sampler.rs`, `sample.rs`, `slices.rs` |
| `tests/sampler_quality.rs` | the reading kernel's pass band and fold-back, loops read through the seam, the crossfade of a loop that starts at the sample start, values that move every frame, the 0 ms release, the retired linear setting |
| `tests/synth_quality.rs` | band-limited steps, wavetable reads and copy fades, phase modulation, ladder, drive and shaper above the rate, values that move every frame, the 1 ms attack and release, a note's start through the ladder, drive coming in mid-note, the one-cycle steal fade |
| `tests/instrument.rs` | The instrument file player of `sampler.rs`: zone choice, round robin, one-shots, choke groups, late zones, loops, the parameters. Its audio is sines it makes. |
| `tests/drums.rs` | `drums.rs` |
| `tests/synth.rs` | `synth/` (including the AVX2 unison code and the SIMD filters of `filter.rs` against the plain code), `blep.rs`, `wavetable.rs`, `lfo.rs` |
| `tests/expression.rs` | `expr.rs`, and expression in `sampler.rs` and `synth/` |
| `tests/rt_alloc.rs` | all instruments, alone and in an engine graph, with expression events |

The sampler and drum tests read real samples from the sample library
(`PAPERWING_MUSIC_TOOLS`, default `D:\New folder\tools\music`).

## Limits

- Velocity layers switch hard; there is no crossfade between layers.
- Loop points stored in a WAV file's `smpl` chunk are not read.
- Synth LFOs that are not retriggered ignore the LFO rate targets of the mod matrix.
- The sampler's pressure and brightness move the filter; with the filter off they only move
  the level (`Aftertouch to level`).
