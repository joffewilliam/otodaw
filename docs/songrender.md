# Song render in Rust (`editor/songrender`)

`editor/songrender` renders songs of the song model (`editor/model`) with the Rust engine
(`editor/engine`) and the Rust effects (`editor/dsp`), in place of the Python renderer
(`tools/music/daw/render.py`). This page covers what is done: the mapping, the render, the
master stage, and the parity with Python. The sample edits, the `Renderer` seam, measure, MP3 and
`daw-rs --engine rust` are not done yet; see [What is left](#what-is-left).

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
| Mix before the master | +0.02 | +0.05 | +0.06 | -0.4 | -6 |
| Master stage alone, on the Python mix | +0.00 | +0.00 | -0.00 | +0.0 | -142 |
| Sample tracks (kick, hat, choir, vox, impact, and others) | 0.00 | 0.00 | 0.00 | 0.0 | -54 to -139 |
| Tracks with only `eq`, `clip`, `drive`, `sat` | 0.00 to -0.01 | | | 0.0 | -38 to -97 |
| Note-clip tracks (pad, pad3, choirsyn) | 0.00 to +0.29 | 0.00 to +0.01 | 0.00 | +0.3 | -12 to -32 |
| Tracks with `filter` (bsrc_fm, bsrc_sq, bass_lp, growlhold) | -0.05 to +0.05 | | -0.04 to +0.47 | +0.1 | -8 to -25 |
| drums group (`comp`) | +0.09 | +0.12 | -0.10 | +0.2 | -33 |
| bass_a, bass_b, bass_run, bass_hi, bass_br (`ott`, `chorus`, `width`, `delay`, `crush`, `gate`) | -0.39 to +0.24 | -0.29 to +0.35 | up to +1.07 | -1.4 to +0.6 | +2 to -3 |
| verb return (`reverb`) | -0.49 | -0.84 | +0.12 | -1.7 | +3 |
| echo return (`delay`) | +0.20 | +0.25 | -1.00 | -0.6 | -4 |

Master figures, Rust | Python: mix -8.33 | -8.37 LUFS; master gain +1.65 | +1.71 dB; limiter
-1.04 | -1.13 dB; clipped samples 0.19% | 0.31%; final -7.13 | -7.14 LUFS, -1.25 | -1.25 dBTP.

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
| `reverb` | 1 | -0.75 | -1.19 | -1.7 | +3 | Feedback delay network against Freeverb. |

The effects with a waveform that differs by design (`ott`, `chorus`, `width`, `delay`, `reverb`,
`comp`) are within 0.25 dB in level except `reverb` (-0.75 dB). That gap is in `editor/dsp`.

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

`cargo test -p music-songrender`: 16 tests.

| File | Tests | What |
|---|---|---|
| `tests/mapping.rs` | 9 | Graph shape, audio clip frames, note text to frames, note velocity, mutes, voices and slides, no sliver repeat, stable ids and kept devices, rebuild when the engine lacks a device, solo, bad songs. |
| `tests/notes.rs` | 4 | Note player against a port of `play_notes` (restarts, chokes, releases, glides, slide notes) at block sizes 512, 129, 37 and 16. |
| `tests/duck.rs` | 1 | Duck against a port of `render._duck` at three settings and block sizes, grid off the render start. |
| `src/master.rs`, `src/resample.rs` | 4 | Reflecting filters, limiter ceiling, `firwin` against scipy, resampled sine. |

## What is left

- Sample edits in Rust (`SampleBuilder`): every edit in `edit.py`, the analysis it needs (root,
  chroma key, slices), Surge XT recipes through `plugdev`, track and group resamples, the cache by
  edit chain hash. Today the renderer reads the samples the Python editor built.
- The `Renderer` seam: WAV, MP3 and stems files, sounding per track per bar, measure (port of
  `measure.py` and its genre checks). MP3 encoder not chosen yet.
- `daw-rs --engine rust`.
- Parity on the parity scripts' songs (`tools/music/daw/parity`).
- A per-node cache so a one-track change re-renders only what it feeds.
