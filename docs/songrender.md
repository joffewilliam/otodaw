# Song render in Rust (`editor/songrender`)

`editor/songrender` renders songs of the song model (`editor/model`) with the Rust engine
(`editor/engine`) and the Rust effects (`editor/dsp`), in place of the Python renderer
(`tools/music/daw/render.py`), and builds song samples in place of the Python editor
(`tools/music/daw/edit.py`). This page covers what is done: the mapping, the render, the master
stage, the sample edits, the `Renderer` seam (WAV, MP3, stems, `sounding`), `measure`, and the
parity with Python. `daw-rs-rust` (and `daw-rs --engine rust`) runs the `daw-rs` commands with
these.

## The mapping

`mapping::map_song` turns a song into an engine `GraphSpec`.

| Song | Engine |
|---|---|
| Track, group, return | One node each. A track's output is its group or the master; a return goes to the master. |
| Send | Post-fader `SendSpec` into the return. |
| Effects | `dsp::spec::parse(<fx.py spec>)`, one insert each, in chain order. |
| Sidechain | `duck::Duck` after the effects, keyed on the key track's effects output (`Tap::PreFader`). A port of `render._duck`: 32-frame block peak, attack and release follower, full depth at -6 dBFS, none below -40 dBFS. Blocks count from the render window start, as in Python. |
| Volume, pan, mute | The node fader. Automation of `volume_db` and `pan` goes to the fader lanes. |
| Effect automation | A `Target::Param` lane on the device the automation names (`fx = <index or name>`), by parameter name. |
| Audio clip | `AudioClip`: start and length in frames (`round(seconds * 48000)`), offset from `start`, loop from `start` to the sample end, gain, fade in and out, reverse. |
| Note clip | Notes on `notes::NotePlayer`, the track's instrument: a port of `edit.play_notes` (re-pitch from the measured root by linear interpolation, glide, 3 ms choke, linear release, 0.5 ms attack). The note text repeats over the clip and each note is cut at the clip end. A note plays at the clip's velocity times its own (`v1`-`v127`); muted notes (`m`) don't play. Each voice of the note text (`;`) and each clip that sounds at the same time get their own channel, so they play apart as in Python. A slide note (`~`) slides from the note before it in its voice over the glide time, or 60 ms without glide: the mapping lengthens the note before it to reach it and sends CC 65 on its channel, so slides work on the first 16 channels of a track. |
| Solo | `MapOptions::solo`: every track that is not soloed, inside a soloed group, a group a soloed track plays through, or a return a sounding track sends to, is muted. |
| Master | No limiter in the engine. The master stage runs after the engine (below). |

Node ids stay the same for a track for the life of the song (`Ids`, renames included). Device ids
stay the same while a device's settings stay the same, so a live engine keeps the device and its
state (`DeviceSlot::keep`). Tests: `tests/mapping.rs`.

## The render

`render::render_song` renders bars `first..=last` as `render.py` does: the engine starts 4 bars
before `first` (or at the start of a note clip that still sounds there, because Python works
out note clips whole), output starts at `first`, and the last bar of the song gets a 4 s tail.
It returns the mix, the master, every track's post-fader stem, LUFS, true peak and the level of
each bar.

The master stage (`master.rs`) is a port of `engine._master_clipped`: gain to the genre's
`[mix] loudness_lufs`, the bus clipper (4x oversampled hard clip 0.5 dB over the ceiling) and the
true-peak limiter at -1.25 dBTP, repeated until the loudness is within 0.2 LU of the target.
On the Python mix it gives the Python master to -142 dB.

## The Renderer seam

`seam::RustRenderer` implements the model's `Renderer` trait (`docs/model.md`). It takes the
repository folder (for the genre files and reference maps) and a `SongSamples`: a `SampleSource`
that also gives the chroma key of a sample (`measure::KeySource`). Today that is
`seam::bridge::BridgeSamples`, which asks the Python bridge to build a sample, reads the built
WAV back and keeps it until the sample's definition, the BPM, the key or the bar count changes.

| Method | What it does |
|---|---|
| `render` | Renders bars `first..=last` and writes the 24-bit WAV at `out`, the MP3 at `out` with the extension `mp3`, and with stems one WAV per track, group and return in `<out stem>_stems/<track>.wav`. It returns the figures `render.py` prints: seconds, before-master loudness and peak, master gain, limiter, clipper, target, final LUFS and true peak, and the level of each bar. |
| `sounding` | Per plain track, per bar: is the track's stem above the floor (mean square, in dB, against `floor_db`)? Groups and returns are left out. Same rule as `rs_bridge.op_sounding`. |
| `measure` | `measure::measure_lines` on a render of the range. |

Errors the user can fix (bars outside the song, no BPM yet, a missing sample) are `User` errors
with the same text as Python; file errors are `Internal`.

WAV files are written as libsndfile writes `PCM_24`: the sample times 2^31 rounded to even, then
shifted right 8 bits. A plain round to 24 bits differs from soundfile by one step on about 40% of
the samples, so `samples::write_wav` does the same arithmetic. `tests/seam.rs` checks the bytes.

`seam::report_lines` gives the lines `python -m daw.render` prints for a render, genre check
included.

## Measure

`measure::measure_lines` is a port of `measure.py`: gain staging, the loudest buses, layers,
section levels against the reference project's section map, bass slices in drops, phrases (fills
and repeated drops), key, clipping, the problems list, and the genre check. `measure::genre` is a
port of `framework/genre_check.py`: BS.1770 loudness (K-weighting in f64, gated), loudness range,
Hann-window band energies with a radix-2 FFT of its own (`measure/fft.rs`), side to mid, energy
per bar and movement in the loud bars. The report lines use the model's `py` formats, so a number
rounds and prints as Python's does (Python rounds ties to even).

The reference section map for a genre is the first `*.map.toml` in `docs/music_research/projects`
whose `[project] genre` matches, sorted without regard to case, as Python picks it.

**Parity test.** `tools/py_measure.py` runs the Python `measure` on bar ranges of a song and saves
the render it measured (master, before-master mix, every stem), the built samples (with root,
slices and chroma key) and the report lines. `examples/measure_parity.rs` runs `measure_lines` on
that saved render and compares the lines with Python's, after taking out the render time.
`tools/measure_fixtures.py` makes the song variants that reach the branches riddim_01 does not.

```
python -I editor/songrender/tools/py_measure.py tools/music/songs/riddim_01.song.toml <out> 1-86 31-38
cargo run --release -p music-songrender --example measure_parity -- tools/music/songs/riddim_01.song.toml <out>
python -I editor/songrender/tools/measure_fixtures.py <out>
cargo run --release -p music-songrender --example genre_check -- <file.wav> docs/music_research/genres/riddim.toml 140
```

Result, run on 2026-11-06. Every range gave the same lines as Python (the render time is left
out of the compare):

| Song | Bar ranges | Lines | Result | What it reaches |
|---|---|---|---|---|
| riddim_01 | 13 sections, `9-24`, `1-86` (15 ranges) | 35 for `1-86` | Identical | Everything the full song does: layers, section levels, bass slices, phrases, key, clipping, genre check. |
| Small song, no genre | `1-8` | 13 | Identical | No reference map, genre check skipped. |
| Small song, `deep_house` | `1-8` | 21 | Identical | A genre file with no reference section map; hot hat clip. |
| riddim_01 in C major | `11-26` | 23 | Identical | Samples read out of key; key problems. |
| riddim_01, mixbus +9 dB | `31-46` | 21 | Identical | Hot mix, tracks over 0 dBFS, the clipper and limiter cut. |
| riddim_01, kick, hat and vox only | `27-46`, `47-54` | 30, 16 | Identical | Too few layers, no bass slices, no fills, repeated drops. |

The genre check on its own (`examples/genre_check`) gave the same text as Python on five audio
inputs.

## MP3 export

`seam::mp3` encodes with `rusty_mp3` 1.0.5 (Apache-2.0, pure Rust, no dependencies, no C code),
at 320 kbps constant bit rate, as `render.py` does through ffmpeg's LAME. The Info tag frame is
copied over the first packet so players and ffmpeg skip the encoder delay and padding (a decode
is as long as the source). The crate reads `MP3_*` environment variables; they are cleared before
the first encode.

Candidates: `rusty_mp3` (Apache-2.0) and `audio2mp3-core` 0.2.0 (MIT OR Apache-2.0), both pure
Rust. LAME as a DLL was not needed (LGPL; it would have had to be loaded dynamically). On
files from `audio2mp3-core` ffmpeg's decode is 1536 to 1920 samples longer than the source and
1057 samples late on short files, and 95 samples early on a whole song, so the files do not line
up with the source. `rusty_mp3` decodes to the source length at lag 0 on every input tested
(silence, a square wave, 0.3 s, an odd length, a mono-compatible mix, a whole song).

Measured with `tools/mp3_check.py` (ffmpeg decodes both; LAME is ffmpeg's libmp3lame at 320 kbps):

Inputs: the riddim_01 master (151.4 s), a 20 s excerpt of a riddim master, and a 10 s
mono-compatible mix. Null is the decoded signal minus the source, in dB below the source level
(lower is better). Values are `rusty_mp3` | LAME.

| Measure | riddim_01 master | 20 s excerpt | 10 s mono-compatible |
|---|---|---|---|
| Size, MB | 6.060 \| 6.060 | 0.803 \| 0.803 | 0.402 \| 0.402 |
| Decoded length minus source, samples | 0 \| 0 | 0 \| 0 | 0 \| 0 |
| Null, all bands, dB | -33.81 \| -33.30 | -35.17 \| -34.85 | -35.09 \| -41.28 |
| Null at 500 Hz, 2 kHz, 8 kHz, 16 kHz, dB | -34.9, -27.5, -20.5, -15.1 \| -39.7, -29.6, -19.8, -12.5 | -36.0, -28.2, -19.9, -14.6 \| -39.8, -30.1, -19.7, -12.0 | -35.8, -28.3, -19.7, -14.9 \| -51.5, -41.8, -33.1, -16.7 |
| Null of the side channel (stereo image), dB | -26.3 \| -18.7 | -27.9 \| -20.6 | |
| Band level, decoded minus source, 125 Hz, 2 kHz, 8 kHz, 16 kHz, dB | -0.01, -0.08, -0.18, -0.22 \| 0.00, 0.00, 0.02, -0.04 | -0.01, -0.07, -0.19, -0.23 \| 0.00, 0.00, 0.02, -0.02 | -0.01, -0.06, -0.19, -0.23 \| 0.00, 0.00, 0.00, -0.09 |
| Power 16-18, 18-20, 20-22 kHz (source), dB | -45.2, -46.9, -50.3 (-45.0, -46.6, -50.5) \| -45.0, -46.6, -57.7 | -42.5, -44.0, -48.1 (-42.3, -43.8, -48.2) \| -42.2, -43.8, -54.9 | -40.4, -41.9, -46.6 (-40.2, -41.6, -46.7) \| -40.2, -41.6, -53.8 |
| Loudness, LU against the source | 0.00 \| 0.00 | 0.00 \| 0.00 | 0.00 \| 0.00 |
| True peak of the decode, dB against the source | +1.0 \| +1.2 | +0.8 \| +1.1 | +0.8 \| +0.7 |

What this says:

- Above 16 kHz `rusty_mp3` keeps the source (within 0.3 dB in every band up to 22 kHz). LAME
  low-passes: 20 to 22 kHz is 7 dB under the source. Nothing audible is lost by either.
- Over the whole song the null is 0.5 dB better than LAME's. Between 500 Hz and 4 kHz the error is
  2 to 5 dB higher than LAME's, and above 8 kHz and in the side channel it is lower.
- On a mono-compatible mix (a pure sine and a sparse spectrum) LAME is 6 dB better overall
  (-41.3 against -35.1 dB). It is the case where an encoder's noise shaping shows most.
- The top bands lose 0.2 dB with `rusty_mp3` and nothing with LAME.
- The decoded true peak is over the source's by 0.7 to 1.2 dB with both. A master at -1.2 dBTP
  decodes to about 0 dBTP, as it does with LAME.
- Loudness is the same to 0.01 LU.

The choice: same size, same length, same loudness, a null within 0.5 dB of LAME's on real
masters, and a 6 dB worse null on a sparse sine mix. If that case matters more than a pure-Rust
build with no licence terms to carry, put LAME's DLL (LGPL, loaded dynamically) behind
`seam::mp3::encode`; the callers don't change.

Encoding speed on the whole song: 2.65 s (57x real time) against 3.83 s for LAME through ffmpeg
(which includes starting ffmpeg).

## The commands on both engines

`tools/music/daw/parity/parity.py --rs <exe>` runs each parity script through `daw.py` and
through `<exe>` on scratch folders that start the same, and compares the output of every command
and every file (`docs/model.md`). With `--rs editor/target/release/daw-rs-rust.exe` (give the full
path) `render`, `measure`, `show ... sound` and `show sections` run in Rust, and the samples come
from the Python bridge. Run on 2026-11-06:

| Script | Lines | Files | Result |
|---|---|---|---|
| `01_mix` | 153, 9 one-command runs | 64 | Match |
| `02_clips` | 126 | 54 | Match |
| `03_undo` | 32 | 9 | Match |
| `04_turns` | 106 | 18 | Match |
| `05_render` | 30 | 31 | 1 place in the output and 6 audio files differ |
| `06_projects` | 76, 7 set-up actions, 3 one-command runs | 40 | 2 lines in the output and 1 audio file differ |

Every line of output has the same text and structure in both engines, including the lines of
`render`, `measure`, `show sound` and `show sections`. What differs is a number that comes from
the audio, and the audio files:

- `05_render`, `measure b`: the `mid movement` genre warning has centroid 912 Hz, Python 915 Hz.
  Everything else in `05_render` matches since the reverb in `editor/dsp` became Freeverb with the
  Python wet gain (2026-11-06). Before that the level of bar 3 was -4.1 dB (Python -4.2), the verb
  return -53.5 dB (peak -38.8; Python -50.0, peak -35.8), and the five genre check warnings had
  other numbers (presence 26.6 %, Python 36.0 %; low 21.0 %, Python 11.4 %). The stems of `render b`
  now differ from Python by -64 dB (master) to -124 dB (kick) relative to their own level (hat
  -78 dB, drums -72 dB, verb -77 dB); I did not trace what is left in the hat and drums stems.
- `06_projects`, `render 1-2` and `measure 1-2`: true peak -1.3 dBTP, Python -1.2 dBTP. The song has
  no reverb. The two renders are the same to -141 dB, and both have a true peak of -1.24999 dBTP,
  which is the master's -1.25 dBTP ceiling: the printed value rounds to -1.2 or -1.3 on a difference of
  about 1e-5 dB (float rounding in the two masters).
- The WAV and MP3 files differ byte for byte, as they must: the audio differs by the amounts in
  [Parity with Python](#parity-with-python).

Samples still come from the Python bridge, so a script that builds many samples takes minutes on
either side (all six scripts took about 11 minutes, both sides together). When another process holds the plugin pass, the
bridge waits for it, as `daw.py` does.

## Parity with Python

`tools/py_dump.py` renders a song with the Python renderer and writes the master, the mix, each
stem and every built sample. `examples/parity.rs` renders the same song in Rust from those
samples and compares them. `tools/py_fx.py` records the input and output of every effect in the
song's Python render; `examples/fx_parity.rs` runs each Rust device on the same input.

```
python -I editor/songrender/tools/py_dump.py tools/music/songs/riddim_01.song.toml reports/songrender/py/riddim_01 --retouch kick
python -I editor/songrender/tools/py_fx.py tools/music/songs/riddim_01.song.toml reports/songrender/fx/riddim_01
cargo run --release -p music-songrender --example parity -- ../tools/music/songs/riddim_01.song.toml ../reports/songrender/py/riddim_01 ../reports/songrender/rs/riddim_01 --retouch kick
cargo run --release -p music-songrender --example fx_parity -- ../tools/music/songs/riddim_01.song.toml ../reports/songrender/fx/riddim_01
```

### riddim_01, whole song

Rust minus Python. Level is RMS. Band max is the largest difference over 10 octave bands.
Null is the difference signal against the Python signal (lower is closer).

| Part | Level dB | LUFS | True peak dB | Band max dB | Null dB |
|---|---|---|---|---|---|
| Master | -0.02 | +0.01 | +0.00 | -0.4 | -6 |
| Mix before the master | +0.02 | +0.04 | +0.00 | -0.4 | -6 |
| Master stage alone, on the Python mix | +0.00 | +0.00 | -0.00 | +0.0 | -142 |
| Sample tracks (kick, hat, choir, vox, impact, and others) | 0.00 | 0.00 | 0.00 | 0.0 | -54 to -139 |
| Tracks with only `eq`, `clip`, `drive`, `sat` | 0.00 to -0.01 | | | 0.0 | -38 to -97 |
| Note-clip tracks (pad, pad3, choirsyn) | 0.00 to +0.29 | 0.00 to +0.01 | 0.00 | +0.3 | -12 to -32 |
| Tracks with `filter` (bsrc_fm, bsrc_sq, bass_lp, growlhold) | -0.05 to +0.05 | | -0.04 to +0.47 | +0.1 | -8 to -25 |
| drums group (`comp`) | +0.09 | +0.12 | -0.10 | +0.2 | -33 |
| bass_a, bass_b, bass_run, bass_hi, bass_br (`ott`, `chorus`, `width`, `delay`, `crush`, `gate`) | -0.39 to +0.24 | -0.29 to +0.35 | up to +1.07 | -1.4 to +0.6 | +2 to -3 |
| verb return (`reverb`) | -0.00 | -0.01 | -0.01 | -0.0 | -28 |
| echo return (`delay`) | +0.20 | +0.25 | -1.00 | -0.6 | -4 |

Master figures, Rust | Python: mix -8.33 | -8.37 LUFS; master gain +1.65 | +1.71 dB; limiter
-1.03 | -1.13 dB; clipped samples 0.21% | 0.31%; final -7.13 | -7.14 LUFS, -1.25 | -1.25 dBTP.

### Every effect on its own

Each Rust device gets the input the Python effect got in the song (`fx_parity`). Full table:
`reports/songrender/fx_parity_riddim_01.txt`.

| Effect | Uses | Level dB | True peak dB | Band max dB | Null dB | Why |
|---|---|---|---|---|---|---|
| `eq` (lowcut, highcut, bell) | 21 | 0.00 | 0.00 | 0.0 | -91 to -162 | Same design. |
| `clip`, `drive`, `sat` | 9 | 0.00 to -0.01 | -0.01 | 0.0 | -54 to -119 | Same design. |
| `crush` | 2 | 0.00 | -0.01 | 0.0 | -21, -98 | Same design. |
| `gate` | 2 | +0.01 | 0.00 | 0.0 | -37, -45 | Same design. |
| `filter` (lp, bp) | 5 | -0.05 to +0.05 | -0.04 to +0.47 | +0.1 | -8 to -30 | Ladder fitted to Pedalboard's JUCE ladder (editor/dsp). |
| `comp` | 2 | +0.20, +0.21 | -0.07, -0.17 | +0.4 | -29 | Python works in 32-sample blocks with no look-ahead; ours is per sample with 1 ms look-ahead. |
| `ott` | 3 | +0.01 to +0.03 | +0.32 to +5.18 | -0.2 to +0.1 | -0 to +4 | Causal crossovers against Python's zero-phase split. The +5.18 dB peak is on the bdesign group, which only builds samples. |
| `chorus` | 4 | -0.20 to +0.04 | -0.08 to +0.42 | -0.9 to +0.2 | -1 to -5 | Different LFO shape and phase. |
| `width` | 3 | 0.00 | +0.57 to +1.07 | 0.0 | -1 to +3 | Allpass crossover against zero-phase filters: same level, shifted phase. |
| `delay` | 2 | -0.25, +0.20 | -0.13, -1.00 | -0.5, -0.6 | -4, -19 | Different loop filter. |
| `reverb` | 1 | 0.00 | 0.00 | 0.0 | -105 | Same design (Freeverb) and wet gain (editor/dsp). |

The effects with a waveform that differs by design (`ott`, `chorus`, `width`, `delay`, `comp`) are
within 0.25 dB in level. `reverb` is the same waveform (null -105 dB; the null is the wet gain table,
which is 0.01 dB off between its points).

### Known differences in the renderer

- Python repeats a note pattern for a sliver under one frame when the clip's rounded length is a
  fraction of a frame over the pattern (for example 8 bars at 140 bpm), and `play_notes` then
  glides or restarts the sample in the release tail. Rust does not play that sliver. This is the
  remaining pad, pad3 and choirsyn difference.
- Python's `play_notes` sees the next note ahead: a restart less than the release after a note
  off shortens that release. The engine plays notes as they come, so that release runs to the
  restart. Only these frames differ (`tests/notes.rs`).

## Sample edits

`edits::Editor` builds song samples in place of `tools/music/daw/edit.py`'s `Editor`: it runs a
sample's edit chain on its source and caches the result. It implements the model's
`SampleBuilder` seam (`build`, `root_midi`, `chroma_key`, `write_wav` as 24-bit) and the
renderer's `SampleSource`, so a render needs no Python.

| Edit | Rust | Same as Python |
|---|---|---|
| `trim`, `fade`, `reverse`, `chop beats`, `chop onsets`, `layer`, `normalize` | `edits::ops`, float32 arithmetic as NumPy does it | Bit for bit. |
| `drive` | 2x oversampled `tanh` with `resample_poly`, RMS matched | To float rounding. |
| `tune`, `pitch`, `stretch` | Signalsmith Stretch (`engine::stretch`), output `round(n / speed)` frames as Rubber Band's. A pitch shift is a stretch by the pitch ratio with no transposition, then a band-limited resample back to length (`ops::varispeed`). | No: Python uses Rubber Band, which is GPL. Same length and pitch; a different waveform and level (below). |
| `resample synth` | `edits::recipe` and `edits::surge`: the genre's `framework/recipes` recipe, drawn with a port of Python's `random.Random`, the patch XML and fxp written as `sound.py` writes them, level and octave calibration, then the note through Surge XT in the plug-in host (`plugdev`, offline) | The patch files are byte for byte the same (same file names, which hold the hash). The render differs only where a render is random from run to run (below). |
| `resample track`, `resample group` | `edits::track`: the effects output of the track or group from the Rust engine, over the render window of `render.py` | As the renderer's parity: tracks and groups with effects that differ by design (`ott` on bdesign) differ the same way. |

`edit.py` has no `glide` edit: glide is a note setting, played by `notes::NotePlayer`.

Signalsmith's own transposition (`setTransposeFactor`) lands up to 0.2 semitones off on plain
sines (38 Hz asked +0.15, got +0.125; 55 Hz asked +1, got +1.196), too far for `tune`. Its time
stretch keeps the pitch within 0.001 semitones, which is why a shift stretches and then
resamples. The resample is a Kaiser-windowed sinc (32 zero crossings a side, beta 10, cut off at
0.95 of the lower Nyquist). Tests: `ops::tests` (pitch within 0.01 semitones of the request).

Rubber Band, as Pedalboard runs it, changes the level of what it shifts: on 3 s test signals,
pitch -3 and +3 moved a 440 Hz sine by -2.1 and -3.4 dB, a chord by -1.0 and +1.9 dB, noise by
-1.2 and -1.5 dB, and riddim_01's choir source by +3.0 to +3.4 dB. Signalsmith keeps the level
within 0.3 dB. The Rust editor keeps its level and does not copy Rubber Band's.

Sources are read as `edit.load_audio` reads them: WAV (`hound`), AIFF and AIFF-C (`edits::decode`:
PCM, `sowt`, `fl32`) and MP3 (`nanomp3`, a port of minimp3, MIT or Apache-2.0, with the encoder
delay and padding removed as libsndfile does it), then mono to both sides and other rates to
48 kHz through `resample_poly`. All 18 MP3 and AIFF files of the library give Python's frame
count and null at -128 to -140 dB against Python's read (`examples/decode_parity.rs`).

The analysis the edits need is in `analysis`: the root note (`edit.measure_root` with
`analysis.yin_pitch`), the chroma key (`sample_analysis.chroma_key`), the onsets of `chop onsets`
(`edit.onsets`), peak, RMS and short-term loudness.

`chop onsets` keeps `edit.onsets`. The sampler's transient detection
(`instruments::slices::detect`) is a different detector: 1 ms windows against the 20 ms before
them, on the sample and its first difference, moved back to a zero crossing. On the same audio
it finds other points (see the parity tables), so reusing it would change every chopped sample.

### Sample parity

`tools/py_samples.py` builds every sample of a song with the Python editor from empty caches and
writes them; `examples/sample_parity.rs` builds them in Rust from empty caches and compares.

```
python -I editor/songrender/tools/py_samples.py tools/music/songs/riddim_01.song.toml <py out> --cache <py cache>
python -I editor/songrender/tools/py_samples.py tools/music/songs/riddim_01.song.toml <py out> --onsets
cargo run --release -p music-songrender --example sample_parity -- ../tools/music/songs/riddim_01.song.toml <py out> --cache <rust cache> --py-cache <py cache> --repeat <rust cache 2>
```

riddim_01, Rust | Python. Null is the difference signal against Python's sample (lower is
closer). Band is the largest difference over 10 octave bands. Every chain key is the same as
Python's, and the Rust editor reads every file Python's cache holds and gets the same audio.

| Sample | Edits | Frames | Peak dB | RMS dB | Root | Slices | Null dB | Band dB |
|---|---|---|---|---|---|---|---|---|
| kick, snare, clap, snaretail, hat, hat2, ride, zap, amb, revcrash, downlift | none, or `trim`, `fade`, `reverse`, `layer`, `normalize` | same | same | same | same | | -137 to -240 | 0.00 |
| brk | `stretch 140` (a 140 bpm loop in a 140 bpm song: no change) | same | same | same | same | | -141 | 0.00 |
| growl_fm, growl_sq, sub | `resample synth` | same | same | same | same | | -240 | 0.00 |
| pad | `resample synth` | same | -16.40 / -17.47 | -27.63 / -28.73 | 51.00 / 51.00 | | +5 | +1.10 |
| choir | `resample synth` | same | -11.86 / -11.87 | -28.34 / -28.34 | 51.00 / 51.00 | | +4 | 0.00 |
| riser | `resample synth` | same | -10.42 / -10.37 | -23.43 / -22.93 | none | | +3 | -0.52 |
| fillg | `resample synth`, `pitch -12`, `trim`, `fade` | same | -13.62 / -13.68 | -29.76 / -27.86 | 39.06 / 39.03 | | +2 | -8.48 |
| s808 | `tune D#1`, `drive`, `normalize`, `fade` | same | -2.00 / -2.00 | -15.24 / -15.58 | 26.97 / 27.00 | | -6 | +0.65 |
| vox | `tune D#4`, `chop beats`, `normalize` | same | -2.00 / -2.00 | -17.08 / -14.82 | 63.01 / 63.01 | 15 / 15 same | +3 | -6.15 |
| choirlib | `pitch -3` | same | -4.03 / -0.53 | -18.63 / -14.90 | 39.03 / 39.03 | | +2 | -6.82 |
| drone (MP3 source) | `pitch 4` | same | -9.29 / -7.54 | -17.70 / -16.10 | 63.19 / 63.19 | | -2 | -3.19 |
| impact | `pitch 3` | same | -7.30 / -8.30 | -27.88 / -29.11 | 39.06 / 38.95 | | +5 | +2.12 |
| bass | `resample group bdesign`, `normalize -3`, `chop` | same | -3.00 / -3.00 | -13.80 / -9.58 | 38.98 / 38.98 | 16 / 16 same | +2 | -4.47 |
| blo, bhi, bm3, bhi3 | `resample group bdesign`, `pitch`, `normalize`, `chop` | same | -3.53 to -1.61 / -3.00 to -0.69 | -14.83 to -13.92 / -14.30 to -10.46 | within 0.04 | 16 / 16 same | +1 to +3 | -5.40 to +6.07 |

Why the differences:

- `tune`, `pitch` (s808, vox, choirlib, drone, impact, fillg, blo to bhi3): Signalsmith against
  Rubber Band. Same length; the Rust pitch is the one asked for (impact: asked 39.06, Rust
  39.06, Python 38.95; s808 is 3 cents under at 26.97, measured on an 808 whose pitch falls).
  The waveforms differ, so the null is near 0 dB. The levels differ because Rubber Band moves
  the level by up to 3.4 dB (above); the Rust level stays at the source's (choirlib source
  -18.53 dB RMS, Rust -18.63, Python -14.90). After a `normalize` to a peak, the RMS differs by
  the crest factor each stretcher leaves.
- `resample group bdesign` (bass, blo to bhi3): bdesign has `ott`, whose Rust port has causal
  crossovers against Python's zero-phase split (+5.18 dB true peak on this group, above). The
  `normalize` to a peak that follows then sets a different RMS.
- `resample synth` (pad, choir, riser, fillg): see [Surge XT randomness](#surge-xt-randomness).
  Built from Python's stem cache instead of new Surge renders, growl_fm to riser null at
  -240 dB and no stem is rendered again, so the keys, the calibration and the chain are the
  same; fillg then differs only by its `pitch -12`.

The analysis on the same audio is the same: on each of Python's 29 samples, the Rust root, chroma
key and correlation, and `edit.onsets` points equal Python's. The sampler's detection
(`instruments::slices::detect`) finds 1 to 15 points where `edit.onsets` finds 1 to 42, for
example growl_fm 14 against 1 and bass 8 against 1.

Parity scripts' songs (`tools/music/daw/parity/scripts` 02, 05, 06; `py_samples.py
--parity-songs` writes them):

| Song | Sample | Edits | Peak dB | RMS dB | Root | Slices | Null dB |
|---|---|---|---|---|---|---|---|
| clips | kick | `fade`, `drive 3dB`, `normalize` | same | same | same | | -135 |
| clips | clap, hat | none | same | same | | | -141, -140 |
| clips | 808 | `tune D#1`, `fade`, `normalize` | -1.00 / -1.00 | -17.63 / -18.12 | 26.97 / 26.99 | | -5 |
| clips | growl | `stretch 150 140`, `pitch -7`, `chop beats 1` | -5.49 / -4.51 | -20.33 / -19.65 | 24.13 / 24.10 | 36 / 36 same | +2 |
| clips | amb | `stretch 150 140`, `pitch -7` | -16.72 / -18.16 | -43.03 / -41.46 | none | | +2 |
| clips | bass | `resample synth growl` (recipe drawn by the seed) | -10.99 / -10.81 | -27.61 / -27.41 | none | | -4; -240 from Python's stems |
| rend | kick, hat | none | same | same | same | | -141, -140 |
| rend | 808 | `tune D#1`, `fade` | +0.16 / +0.35 | -16.48 / -16.77 | 26.97 / 26.99 | | -5 |
| rend | drumbus | `resample group drums 1-2`, `normalize -3`, `chop` | -3.00 / -3.00 | -14.74 / -14.75 | 37.56 / 37.56 | 8 / 8 same | -73 |
| lofi | rain, rain2, out, pad | none (a song with no tempo; `out` from outside the project) | same | same | same | | -240 |

Frame counts and chain keys are the same for every sample. The differences are the ones above:
Signalsmith against Rubber Band for `tune`, `pitch` and `stretch`, and Surge for the synth.
`beats` and `bare` have no samples.

### The cache

Built samples go to `<tools>/cache/daw_edits/<name>_<key>.npz`, the file `edit.py` writes (an
`.npz` of `x` float32 (2, n) and `slices` int64 (k, 2)). The key is `edit.py`'s: the sha256 of
the source file's resolved path, size and modified time, the edit strings, and what the chain
depends on (the bpm, the genre and key for `resample synth`, the layered sample's key, the
renderer's chain key of a resampled track). Both editors read each other's files. A source file
that changes gets a new key and is built again; a layered or resampled sample that changes
changes every key that uses it. Built samples also stay in memory by key.

`resample synth` also shares Python's Surge caches: the patches in
`<tools>/cache/framework_patches` and the renders in `<tools>/cache/stems/<key>.npy`, with
`engine.stem_path`'s key. `MUSIC_NO_CACHE` skips reading the renders, as in Python.

Not supported: `resample synth` of the catalogue parts (`drums` and the sfizz instruments),
which gives an error naming the Surge parts.

### Surge XT randomness

Surge XT starts every note's oscillators at phase 0 when "Retrigger" is on, which the render
turns on as `plugins.load_surge` does. What stays random is noise, sample-and-hold LFOs and
the random LFO trigger mode. A Surge sample is then compared four ways: Rust against Python,
Rust against a second Rust render from empty caches, Python against a second Python render from
empty caches (`py_samples.py --repeat`), and Rust built from Python's stem cache (which checks
the keys and that the rest of the chain is the same).

riddim_01, null dB:

| Sample | Rust against Python | Rust against Rust | Python against Python | Rust from Python's stems |
|---|---|---|---|---|
| growl_fm, growl_sq, sub | -240 | -240 | -240 (growl_fm, sub) | -240 |
| pad (`detuned_saw_pad`) | +5 | -240 | +1 | -240 |
| choir (`choir_formant_lead`) | +4 | -240 | +3 | -240 |
| riser (`noise_riser`) | +3 | +3 | +3 | -240 |

The riser is noise, so every render differs. pad and choir differ between two Python renders
as much as between Rust and Python, while two Rust renders are the same: the Python host
(Pedalboard) leaves something random that the Rust host does not. The gap is within Python's
own spread, and from the same stems the two editors give the same sample.

## Speed

riddim_01 (86 bars, 31 tracks), samples already built, on the development PC while other
builds ran (times vary by about 2x from run to run):

| Render | Rust | Python |
|---|---|---|
| Whole song, stems and master | 18.1 to 33.4 s (engine 14.8 to 27.2 s, master stage 3.2 to 6.0 s) | 84.9 s |
| After one track change (kick -1 dB) | 29.1 to 41.5 s | 27.9 s |

Python re-renders only the changed track and what it feeds, from a memory cache. Rust renders
the whole song again; a per-node cache is not done yet.

Building all 29 riddim_01 samples (`sample_parity`, `py_samples.py`):

| Build | Rust | Python |
|---|---|---|
| Cold (empty caches), all samples | 11.9 to 14.1 s | 1288 s |
| Cold, the 7 Surge samples | 6.9 s | 1271 s |
| Cold, the other 22 | 4.9 s | 16.9 s |
| Warm (a new editor reading the edit cache) | 0.06 to 0.09 s | 0.48 s |

Python's Surge time is mostly waiting: each Surge load through Pedalboard takes 10 to 40 s,
and its plug-in lock is shared across processes, so it also waited on another build running at
the time. A Rust Surge sample, plug-in load and calibration included, builds in 0.9 to 1.3 s.

## Tests

`cargo test -p music-songrender`: 52 tests.

| File | Tests | What |
|---|---|---|
| `tests/edits.rs` | 4 | Edit chains against their expected audio, keys and the disk cache read back; a changed source file built again; `layer` and loops between samples; error messages. |
| `src/edits` (`decode`, `npz`, `ops`, `pyrandom`, `recipe`) | 9 | AIFF read, `.npz` round trip, pitch shifts in tune, varispeed pitch and level, `random.Random` against CPython's numbers, recipe note values, Surge parameter values, modulation sources, patch edits. |
| `tests/mapping.rs` | 10 | Graph shape, audio clip frames, clip mutes, note text to frames, note velocity, note mutes, voices and slides, no sliver repeat, stable ids and kept devices, rebuild when the engine lacks a device, solo, bad songs. |
| `tests/notes.rs` | 4 | Note player against a port of `play_notes` (restarts, chokes, releases, glides, slide notes) at block sizes 512, 129, 37 and 16. |
| `tests/duck.rs` | 1 | Duck against a port of `render._duck` at three settings and block sizes, grid off the render start. |
| `tests/seam.rs` | 8 | The WAV bytes against libsndfile's rounding; the WAV, MP3 and stem files a render writes; no extra files without `mp3` or `stems`; bars outside the song; `sounding` per plain track per bar and its threshold; the `measure` report; a song with no BPM. |
| `src/master.rs`, `src/resample.rs` | 4 | Reflecting filters, limiter ceiling, `firwin` against scipy, resampled sine. |
| `src/measure/` | 9 | FFT against a direct DFT and a sine in its bin; rounding and percentiles; the genre check's allowed range; BS.1770 loudness against the engine's (within 0.1 LU: the K-weighting tables differ in the fourth digit); section kinds, drum words, medians, range text. |
| `src/seam/mp3.rs` | 3 | Frame size at 320 kbps and the Info tag; silence and inputs of 0, 1, 1151 and 1153 frames; unequal channels. |

The tests for the model's command line are in `editor/model` (`cargo test -p music-model`, 68).
The parity checks above and the engine comparison below need the Python tools and run by hand.

## What is left

- `resample synth` of the catalogue parts (`drums`, the sfizz instruments).
- A whole-song render from `edits::Editor` samples. `Editor` is a `SampleSource`, so
  `render_song` takes it, but `examples/parity.rs` still reads Python's built samples
  (`DumpSamples`), and no whole-song render from Rust-built samples has been compared yet.
- `daw-rs-rust` still builds samples through `seam::bridge::BridgeSamples` (the Python bridge);
  it should use `edits::Editor`.
- A per-node cache so a one-track change re-renders only what it feeds.
