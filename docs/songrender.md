# Song render in Rust (`editor/songrender`)

`editor/songrender` renders songs of the song model (`editor/model`) with the Rust engine
(`editor/engine`) and the Rust effects (`editor/dsp`), in place of the Python renderer
(`tools/music/daw/render.py`). This page covers what is done: the mapping, the render, the
master stage, the `Renderer` seam (WAV, MP3, stems, `sounding`), `measure`, and the parity with
Python. `daw-rs-rust` (and `daw-rs --engine rust`) runs the `daw-rs` commands with these. The
sample edits are not done yet; see [What is left](#what-is-left).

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

## Speed

riddim_01 (86 bars, 31 tracks), samples already built, on the development PC while other
builds ran (times vary by about 2x from run to run):

| Render | Rust | Python |
|---|---|---|
| Whole song, stems and master | 18.1 to 33.4 s (engine 14.8 to 27.2 s, master stage 3.2 to 6.0 s) | 84.9 s |
| After one track change (kick -1 dB) | 29.1 to 41.5 s | 27.9 s |

Python re-renders only the changed track and what it feeds, from a memory cache. Rust renders
the whole song again; a per-node cache is not done yet.

## Tests

`cargo test -p music-songrender`: 36 tests.

| File | Tests | What |
|---|---|---|
| `tests/mapping.rs` | 9 | Graph shape, audio clip frames, note text to frames, note velocity, mutes, voices and slides, no sliver repeat, stable ids and kept devices, rebuild when the engine lacks a device, solo, bad songs. |
| `tests/notes.rs` | 4 | Note player against a port of `play_notes` (restarts, chokes, releases, glides, slide notes) at block sizes 512, 129, 37 and 16. |
| `tests/duck.rs` | 1 | Duck against a port of `render._duck` at three settings and block sizes, grid off the render start. |
| `tests/seam.rs` | 8 | The WAV bytes against libsndfile's rounding; the WAV, MP3 and stem files a render writes; no extra files without `mp3` or `stems`; bars outside the song; `sounding` per plain track per bar and its threshold; the `measure` report; a song with no BPM. |
| `src/master.rs`, `src/resample.rs` | 4 | Reflecting filters, limiter ceiling, `firwin` against scipy, resampled sine. |
| `src/measure/` | 9 | FFT against a direct DFT and a sine in its bin; rounding and percentiles; the genre check's allowed range; BS.1770 loudness against the engine's (within 0.1 LU: the K-weighting tables differ in the fourth digit); section kinds, drum words, medians, range text. |
| `src/seam/mp3.rs` | 3 | Frame size at 320 kbps and the Info tag; silence and inputs of 0, 1, 1151 and 1153 frames; unequal channels. |

The tests for the model's command line are in `editor/model` (`cargo test -p music-model`, 42).
The parity checks above and the engine comparison below need the Python tools and run by hand.

## What is left

- Sample edits in Rust (`SampleBuilder`): every edit in `edit.py`, the analysis it needs (root,
  chroma key, slices), Surge XT recipes through `plugdev`, track and group resamples, the cache by
  edit chain hash. Today the renderer reads the samples the Python editor built.
- `seam::bridge::BridgeSamples` goes through the Python bridge for every sample and for the
  chroma key until the Rust sample editor exists; each sample is written to a temporary 32-bit
  float WAV and read back.
- A per-node cache so a one-track change re-renders only what it feeds.
