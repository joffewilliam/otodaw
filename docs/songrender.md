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
`[mix] loudness_lufs` common value, but never louder than -14 LUFS (`MAX_LUFS`), the bus clipper (8x oversampled hard clip 0.5 dB over the ceiling) and the
true-peak limiter at -1.25 dBTP, repeated until the loudness is within 0.2 LU of the target.
After a peak the limiter holds its gain for 20 ms (`HOLD_MS`), then releases over 60 ms.
Without the hold, the release let the gain come back between the peaks of a bass note. The
master no longer gives Python's waveform: its gain is 0 to 0.7 dB over Python's, in the same
number of steps. `tests/regression.rs` compares it with a stored Rust output.

The master gain stays inside -60 to +24 dB, and nothing else changes while it does. One definition
holds the limit: `engine::loudness::limit_master_gain`, with the same two numbers in
`tools/music/daw/render.py` (`MASTER_GAIN_LIMITS_DB`, checked against the Rust constants by
`daw/test_daw.py`). The offline loudness search and the live player's master both use it, so a song
gets the same gain in both.

When the limit stops the search, the result is the limit, not the target:

- A song that needs more than +24 dB is mastered at +24 dB and comes out quieter than its target.
  It's quiet because of the song, and the limit keeps its noise and tails from coming up with it.
- A sparse song, such as a few short hits and silence, can't reach its target at any gain. The bus
  clipper holds the hits at the ceiling and each step of the search moved the gain further. A
  -43 LUFS song of 2 ms bursts went past +1000 dB in 20 steps. It stops at +24 dB in one step.
- Measured silence stays at 0 dB and passes through the master unchanged. Below -70 LUFS the
  loudness reads as silence, so a song that quiet isn't raised at all. The live player gets 0 dB
  and the default ceiling, not an error.

The -14 LUFS cap is a product rule (2026-11-07). YouTube plays uploads at -14 LUFS, so a louder
master gains nothing there, and pushing a mix to a louder genre level made the bus clipper crackle:
`daw_test_riddim` at riddim's -7 LUFS clipped 21% of its samples, and at -14 none. Genres quieter
than -14 keep their own level.

## Mixer routing

Findings from the routing audit (2026-11-08). The live player (`core/src/playback`) and the
offline render both build their graph with `mapping::map_song` and `engine::graph::build`, so
routing and delay compensation are the same code in both. What differs is the device each one
builds: a fresh device offline, a kept device live.

| Routing | Song format | Model command | Offline | Live | Mixer UI |
|---|---|---|---|---|---|
| Track to group, group to group, group to master | `group = "<group>"` | `track set <t> group=` | Works | Works | Output menu |
| Send to a return or a group | `sends = { <target> = <dB> }`, post-fader | `send <t> <target> <dB>` or `off` | Works | Works | Send rows, **+** (returns, and groups that don't feed back into the track) |
| Pre-fader send | `sends = { <target> = { db = <dB>, pre = true } }` (post is the default and isn't written) | `send <t> <target> <dB> pre`, `send <t> <target> pre` or `post` | `SendSpec::pre_fader`, taken from the node's signal before the fader and the mute; the mapping sets post for a muted or soloed-out track, so mute still silences the send | Same | **Pre** toggle on the send row |
| Look-ahead on `comp` and `gate` | an effect value: `comp lookahead=4ms`, `gate lookahead=0ms` (whole ms, 0 to 10, default 1 and not written) | `fx <t> add comp lookahead=4ms`, `fx <t> set <n> lookahead=` | The device reports it as latency; the graph delays everything else to match | Same | Command line |
| Sidechain | `sidechain = { from, depth_db, attack_ms, release_ms }` | `sidechain <t> from <key> [depth= attack= release=]` or `off` | The duck after the track's effects, keyed on the key's effects output (pre-fader); a track or a group can key | Same | Key menu; depth, attack and release since 2026-11-08 |
| Delay compensation | Not stored | None | Every input, send and sidechain key is delayed to the latest path (`graph.rs`), automation lanes lag by the latency before their point | Same, but see the next row | None |
| A hosted plugin that changes its latency while playing | | | A fresh device reads its latency at build | Before 2026-11-08 the notice was dropped: the graph kept the old compensation and the track played early or late against the rest | |

Of the song's effects, `clip` and `sat` (oversampled) and the sidechain duck (32 frames) have
latency. The engine's `comp` and `gate` have a look-ahead that sets their latency (1 ms, 48 frames
at 48 kHz, unless the effect line says `lookahead=`). A built-in effect keeps its playing
device while only values that can be set as it plays change, or only its `bypass` word: the
player sends the new values to the device (`Mapped::params`), which smooths them, and the engine
fades the bypass. The device's key (`BuiltFx`) is what a playing device can't be given: the
effect, its whole-step parameters (choices and switches), the parameters that change its latency,
a convolution reverb's sample, a step gate's pattern, and the track its sidechain key comes
from. A change to any of those makes a new device, so its latency is read again.

Fixed:

- A live plugin's `LatencyChanged` notice now reaches the player: `plugins::device_as` ties the
  plugin to its engine slot, `plugins::take_latency_changes` lists the changes, and the player
  records each one (`Engine::set_device_latency`) and maps the song again with the device kept.
- The mixer strip shows Depth, Attack and Release under the sidechain key. A drag sends one
  `sidechain` line on release (one undo step); a double-click sets the default (6 dB, 1 ms,
  120 ms).

Tests (each live = offline to the frame, and the clicks on one frame at the master):

| File | Run | What |
|---|---|---|
| `core/tests/live_routing.rs` | `cargo test -p music-editor-core --test live_routing` | A click on two tracks at bar 2, one behind `sat 6dB mix=0` (a pure delay of the oversampler latency): track to master, a latent group inside a group, sends from a latent and a plain track into a return, a latent return against dry tracks. Offline, cached and live renders. A sidechain key behind a latency (and the ducked track's group behind one) ducks bit for bit as without it. |
| `core/tests/live_mix_routes.rs` | `cargo test -p music-editor-core --test live_mix_routes` (build `music-plughost` first) | Sends to plain tracks, polarity, stereo separation, comp and gate keys, plugin aux keys, and plugin output strips, all measured from the render, with a latency on one path, live against offline, and the cached render against the full render. |
| `core/tests/live_plugin.rs` (`a_plugin_latency_change_...`) | `cargo test -p music-editor-core --test live_plugin latency` (`cargo build --release -p music-plughost` first, `MUSIC_PLUGHOST_EXE` pointing at it) | The test delay on one click track goes from 64 to 200 frames on the plugin side while playing: the graph latency follows (+136 frames), the clicks line up offline at 64 and 200, live nulls against offline before and after (0 difference). |

`plugins::add_plugins` now reads and writes the plugin list under one lock: two tests adding
plugins at once could lose one list, and that test's plugin then played silence.

Added 2026-11-08 (Rust only; `daw/song.py` reads and writes the new keys byte for byte, and
`Song.plugin_refusal` stops the Python renderer on a pre-fader send, a send to a group and a
look-ahead other than 1 ms):

- Pre-fader sends: `Track::pre_sends` holds the keys of `sends` that are pre-fader. The file
  writes a pre-fader send as `{ db = -12.0, pre = true }`; a post-fader send stays a plain number,
  so old songs read and write the same bytes. The render cache key marks a pre-fader send; a
  post-fader send keeps its old key.
- Sends to groups: a group takes sends like a return. The model refuses a send that makes a loop
  (`send to 'drums' would make a loop (outer -> drums -> outer)`): the edges are a track's output
  group and its sends, checked when a song is checked, so a hand-edited file is refused the same
  way. A track may send into the group it is in.
- Look-ahead: `lookahead` on `comp` and `gate`, whole milliseconds 0 to 10. The engine reports it
  as the device's latency, so the graph lines it up like the `sat` latency.

Tests: `core/tests/live_routing.rs` has pre-fader sends from a latent and a plain track into a
return, sends into a latent group, look-ahead comp and gate (0, 1, 5, 10 and 7 ms) against a dry
track, a pre-fader send that ignores the fader (the return's stem is the same bit for bit at 0,
-20 and -60 dB) while a post-fader send follows it, and a muted track whose pre-fader send is
silent. `model/tests/commands.rs` has `pre_fader_sends_and_sends_to_groups` and
`comp_and_gate_look_ahead`; `tests/mixer.test.ts` the Pre toggle's command lines and the group
targets; `daw/parity/rust_only/sends.txt` the commands, errors, undo and help.

Still missing: a plugin that changes its latency during an offline render (the render keeps the
compensation it started with).

## The render cache

`render::render_song_cached` takes a `RenderCache` (`cache.rs`). Each track, group and return
keeps its pre-fader signal (the output of its effects and duck) from its last render, every frame
the engine ran, under a key. A node whose key is unchanged is not rendered: a `Replay` insert
plays its kept signal through its own fader, sends and output, and reports the node's whole
latency, so every delay the engine works out is the one of the full render. The nodes that fed
it are cut off from it. Every node stays in the graph, so the stems still come from the engine.
The output is the full render's, bit for bit.

A node's key is a sha256 of:

- the render: cache version, sample rate, block size, BPM, tempo, song key, bar count, the bar
  range and its window (pre-roll start, output start, end, engine start);
- the node: kind, effects, sidechain settings, effect automation, its clips and the content key
  of each clip's sample (the editor's chain key; for other sample sources a hash of the audio);
- the sidechain key track's key, for a duck;
- each input, in the engine's order: the source's faded key (its key plus volume, pan, mute
  after solo, and their automation) and how it arrives (main output, or a send and its level).

So a change renders again the node it is on and what that node feeds, and no more:

| Change | Rendered again |
|---|---|
| A clip, a sample, an effect or effect automation on a track | The track, every group it plays through, the returns it sends to, and every track that ducks from it (and their groups) |
| Volume, pan, mute, or their automation | What the track plays into and the returns it sends to; not the track |
| A send level | That return |
| A group change | The old and the new group (and up) |
| Track order | The groups whose input order changed |
| Tempo, bar range, block size | Everything |

`tests/cache.rs` checks 22 such changes on a 6-track song: each against a full render of the
changed song bit for bit (master, mix, every stem, LUFS), and for the exact set of tracks
rendered again.

Signals are kept in 4096-frame chunks. A chunk of +0.0 samples keeps nothing, and a chunk with
left equal to right keeps one side. On riddim_01 (37 tracks, bars 1-86) the cache holds 562 MB,
against 2152 MB as plain stereo.

`seam::RustRenderer` keeps a cache from one render to the next, so a `daw-rs-rust` session
(`<song> -`) re-renders only what changed. `RustRenderer::without_cache` turns it off.

## The Renderer seam

`seam::RustRenderer` implements the model's `Renderer` trait (`docs/model.md`). It takes the
repository folder (for the genre files and reference maps) and a `SongSamples`: a `SampleSource`
that also gives the chroma key of a sample (`measure::KeySource`). `daw-rs-rust` gives it
`seam::editor::SharedEditor`: the Rust sample editor (`edits::Editor`), shared with the model's
`SampleBuilder` seam, so the samples a command builds and the samples a render plays are the same
objects. The chroma key comes from `analysis` and is kept per chain key.
`seam::bridge::BridgeSamples`, which asks the Python bridge to build a sample, is still there for
comparisons.

The renderer keeps a per-track render cache between renders (see
[The render cache](#the-render-cache)). `RustRenderer::without_cache` turns it off.

What still needs Python in `daw-rs-rust`: the sample library seam (`find`, `audition <library
id>`, `sample <name> <library id>`, and the library table). It goes through the Python bridge,
which starts on the first library call; no other command starts Python. A sample whose `from` is
a library id resolves without Python, through `library_index.json`. The Rust library index in
`editor/core/src/browser/library.rs` (on `feat/browser`, not on main) parses queries and finds
records, but it has no `table` and its records hold only the browser's fields, not the full
records the seam returns. To drop the bridge, that index has to move out of `editor/core` into a
crate the model can use (for example `editor/library`), and gain `table` and the full records.

| Method | What it does |
|---|---|
| `render` | Renders bars `first..=last` and writes the 24-bit WAV at `out`, the MP3 at `out` with the extension `mp3`, and with stems one WAV per track, group and return in `<out stem>_stems/<track>.wav`. It returns the figures `render.py` prints: seconds, before-master loudness and peak, master gain, limiter, clipper, target, final LUFS and true peak, and the level of each bar. |
| `sounding` | Per plain track, per bar: is the track's stem above the floor (mean square, in dB, against `floor_db`)? Groups and returns are left out. Same rule as `rs_bridge.op_sounding`. |
| `measure` | `measure::measure_lines` on a render of the range. |

Errors the user can fix (bars outside the song, no BPM yet, a missing sample) are `User` errors
with the same text as Python; file errors are `Internal`.

WAV files have the plain 44-byte header libsndfile writes for `PCM_24`. Each sample is rounded
to the nearest 24-bit step, a tie to the even one (`samples::quantize`, which FLAC export uses
too). libsndfile rounds to 32 bits and then cuts the low 8 bits off, which rounds down: half a
step of offset, and a sample can be one step lower than Rust writes it. `tests/seam.rs` checks
the bytes.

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

## Export audio

`seam::export` implements `Renderer::export` (`editor/model/src/export.rs` has `ExportSpec`,
`ExportReport`, `ExportCtl` and `ExportError`) for File > Export audio... (`docs/app_shell.md`). One
render of the bars with every stem kept (the measure report needs them), then the mix, the stems and
`<name>_report.txt` (the `render` figures and `measure_lines`).

- Formats: 24-bit PCM WAV (`write_wav`), 32-bit float WAV and MP3 320 kbps (`mp3::encode_with`).
  The float WAV has the plain header libsndfile writes (format tag 3, a `fact` chunk); `write_wav`'s
  float file has the extensible header, which some programs don't read. Stems use the format of the
  mix.
- Stems: `Outputs` are the tracks with kind `return` or no group (groups included), `Tracks` are all.
  They are the post-fader signal before the master and as long as the mix.
- Another rate: the mix and stems go through `resample::Poly::hq` (`resample_hq`), flat to 20 kHz
  and 120 dB down from the lower Nyquist, in f64, with the length and timing of `resample_poly`.
- Dither (16-bit WAV): triangular (TPDF) noise of one step, added before the round to the nearest
  step. Each file gets its own noise, seeded from its name inside the export (`name_seed`, FNV-1a),
  so the same export gives the same bytes again. With dither off, each sample rounds to the
  nearest step.
- True peak of the file (`write_mix`): a change of rate and a lossy encode move the peaks, so the
  mix's true peak is measured again on what the file holds: the resampled audio, or the decoded
  MP3 or Ogg Vorbis file. Over -1 dBTP, the level is lowered by the excess. A lossy file is then
  encoded and checked again, at most 6 times (`LOSSY_TRIES`). The report gets the line
  `file: <rate> Hz, true peak <x> dBTP` (with `, level lowered <n> dB to keep it under -1 dBTP`
  when it was lowered) when the rate is not 48 kHz, the format is lossy, or the level was lowered.
  The report's LUFS and true peak are those of the file.
- Stem lines: the report lists `stem peaks (dBFS): ...`. For 16-bit and 24-bit WAV and FLAC,
  which cut at full scale, each stem 0.05 dB or more over it gets `Stem "<name>" clips by <n> dB.`
  `clip_warnings` picks those lines out for the export dialog.
- Progress and cancel: `engine::render::render_graph_with` calls a hook after every block, and
  `render::render_song_ctl` passes it on; the MP3 encoder asks every 0.8 s of audio. The master,
  measure and file writes are checked between steps. A cancelled render leaves the render cache as it
  was.
- Files are written into `.export-<id>` in the destination and renamed to their names after
  everything was written, so a cancel or an error leaves no file under a final name.
- Tests: `tests/export.rs` renders the same range directly (`render_song`) and compares sample by
  sample (exact for float WAV, within one 24-bit step for 24-bit WAV, the length of the render within
  one MP3 frame for MP3) for the whole song, a section and other bars, stems per output and per track
  (aligned with the mix), the report, replacing files, progress, cancel in the render and in the
  writes (all three formats), an unwritable folder, a file that can't be replaced, bars outside the
  song, no BPM and a missing sample.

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
path) `render`, `measure`, `show ... sound` and `show sections` run in Rust, and the samples are
built by `edits::Editor`. Run on 2026-11-06, after `daw-rs-rust` moved to the Rust editor. The
same scripts were also run with `daw-rs` (Python engine) as a baseline:

| Script | Lines | Files | `daw-rs-rust` |
|---|---|---|---|
| `01_mix` | 153, 9 one-command runs | 64 | Match (with the Rust-only rules in `parity/additions.py`) |
| `02_clips` | 126 | 54 | Match (with the Rust-only rules) |
| `03_undo` | 32 | 9 | Match |
| `04_turns` | 106 | 18 | Match |
| `05_render` | 30 | 31 | 1 place in the output and 9 audio files differ |
| `06_projects` | 76, 7 set-up actions, 3 one-command runs | 40 | 2 lines in the output and 1 audio file differ |

The Rust command line has options and commands that `daw.py` lacks (`clip ... [mute]`, `color=`,
`fx ... bypass, enable, move`, the `pattern` subcommands, `roll`); `parity/additions.py` names each
and compares around it exactly (see `docs/model.md`). They don't come from the renderer or the
samples.

What `daw-rs-rust` adds over the baseline is numbers that come from the audio, and the audio
files:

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
- The render WAV, MP3 and stem files differ byte for byte, as they must: the audio differs by
  the amounts in [Parity with Python](#parity-with-python). `05_render`'s
  `audition/drumbus_2.wav` is a `resample group drums` sample, rendered by the Rust engine.
- Auditions of samples with no edits (`06_projects` `rain.wav`) are byte for byte Python's:
  the PCM WAV writer writes soundfile's plain 44-byte header (it wrote `WAVE_FORMAT_EXTENSIBLE`
  before).

Both sides of a parity run use the real tools folder, so they share the edit cache
(`<tools>/cache/daw_edits`). Python runs first, and the Rust editor reads the samples it built
when the chain key matches (that is why `02_clips`' `808.wav` and `growl_3.wav`, a `tune` and a
`pitch`, match). The parity run checks that the keys and the cache files agree; how samples that
Rust builds itself compare is in [Sample parity](#sample-parity).

All six scripts took 458 s, both sides together (about 11 minutes when the samples came from
the Python bridge). `daw-rs-rust` starts Python only for the library commands (`find`,
`audition <library id>`, `sample <name> <library id>`).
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

These figures were measured before the master's 8x clipper and limiter hold and the changes to
`eq`, `clip`, `sat`, `drive`, `chorus` and the synth (see `docs/dsp.md` and
`docs/instruments.md`). They have not been measured again, and the rows for those parts no
longer hold. The master stage alone no longer nulls against Python's (see "The render").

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

### riddim_01, whole song, with no Python

`examples/song_parity.rs` builds every sample with `edits::Editor` from empty caches, renders the
song in Rust, and compares it with the Python render (`py_dump.py`). It also renders the song in
Rust from Python's samples, so each difference splits into two parts: samples (Rust samples
against Python samples, both in the Rust renderer) and renderer (the Rust renderer against
Python's, both from Python samples).

```
cargo run --release -p music-songrender --example song_parity -- ../tools/music/songs/riddim_01.song.toml <py dump> <empty cache root> --out <folder>
```

Run on 2026-11-06. The 29 samples built cold in 9.65 s. Rust minus Python, total / samples /
renderer:

| Part | Python RMS dB | RMS dB | LUFS | True peak dB |
|---|---|---|---|---|
| Master | -9.5 | +0.45 / +0.47 / -0.02 | -0.06 / -0.07 / +0.01 | +0.00 / +0.00 / +0.00 |
| Mix before the master | -10.8 | +0.01 / -0.02 / +0.02 | -0.46 / -0.51 / +0.05 | +0.06 / +0.01 / +0.06 |
| Drum tracks, sample tracks with no pitch edit, fxbed, zap, amb | | 0.00 to +0.09 | | |
| choir | -27.3 | -4.12 / -4.12 / 0.00 | -4.25 / -4.25 / 0.00 | -4.19 / -4.19 / 0.00 |
| music group (choir) | -40.3 | -4.00 / -4.00 / 0.00 | -4.20 / -4.20 / 0.00 | -4.20 / -4.20 / 0.00 |
| bass_a, bass_b, bass_run, bass_hi, bass_br | -24.9 to -45.7 | -3.28 to -4.01 / -2.89 to -4.25 / -0.39 to +0.24 | -2.46 to -3.80 | -2.21 to -3.83 |
| verb return | -35.5 | -3.56 / -3.07 / -0.49 | -3.47 / -2.63 / -0.84 | -0.02 / -0.14 / +0.12 |
| growlhold | -52.5 | -2.16 / -2.16 / 0.00 | -2.58 | -0.62 |
| drone | -42.2 | -1.54 / -1.54 / 0.00 | -1.49 | -2.04 |
| vox | -39.4 | -1.45 / -1.45 / 0.00 | -0.61 | +0.18 |
| riser | -46.4 | +1.39 / +1.39 / 0.00 | +1.40 | +1.28 |
| impact | -44.0 | +1.23 / +1.23 / 0.00 | +1.05 | +1.00 |
| pad, pad3 | -57.3, -60.9 | +1.10, +1.09 / same / 0.00 | +1.13, +1.08 | +1.07 |
| beds group (riser) | -49.0 | +0.56 / +0.56 / 0.00 | -0.80 | -0.17 |
| echo return | -48.7 | -0.51 / -0.71 / +0.20 | +0.07 | +0.42 |
| bass_lp | -35.2 | +0.22 / +0.22 / +0.01 | +0.42 | +2.82 |
| sub | -19.0 | +0.01 | +0.01 | +0.26 |

Master figures, Rust samples | Python samples in Rust | Python: mix -8.84 | -8.33 | -8.37 LUFS;
master gain +2.34 | +1.65 | +1.71 dB; limiter -1.22 | -1.04 | -1.13 dB; clipped 2.84 | 0.19 |
0.31 %; final -7.20 | -7.13 | -7.14 LUFS, -1.25 dBTP on all three.

Octave bands of the master, total / samples / renderer: 31.5 Hz +1.01 / +1.00 / +0.01, 63 Hz
+0.83 / +0.85 / -0.02, 250 Hz -1.43 / -1.03 / -0.40, 1 kHz -1.46 / -1.65 / +0.19, 2 kHz -0.66 /
-0.93 / +0.27. The other bands are within 0.4 dB.

Every gap over 0.5 dB and its cause:

- choir, music group, verb: choirlib is `pitch -3`. Rubber Band raises the RMS of this source by
  3.7 dB; Signalsmith keeps it (see [Sample parity](#sample-parity)). The choir feeds
  the verb return, which is most of the verb's -3.07 dB from samples. The verb's renderer part
  (-0.49 dB, up to -2.2 dB in single bars of the intro and breaks) is the reverb in `editor/dsp`
  (a feedback delay network against Freeverb). Clap, bass_run, pad, pad3, choirsyn, impact, vox
  and clapbuild send to it too.
- bass_a, bass_b, bass_run, bass_hi, bass_br: their samples are `resample group bdesign`, and
  bdesign has `ott` (causal crossovers against Python's zero-phase split), then `pitch`
  (Rubber Band) and `normalize` to a peak, which sets a different RMS. The renderer part (up to
  0.39 dB) is `ott`, `chorus`, `width` and `delay` on those tracks (see the effect table).
- growlhold, drone, vox, impact: `pitch` or `tune` (Rubber Band level and waveform), then for
  vox `chop` and `normalize`.
- pad, pad3, riser, beds group: Surge XT randomness (pad's oscillator drift, the riser's noise;
  see [Surge XT randomness](#surge-xt-randomness)).
- echo return: zap and vox send to it, and vox is 1.45 dB quieter (above). The renderer part
  (+0.20 dB) is the `delay`.
- bass_lp true peak +2.82 dB: its `filter` on a different sample waveform; RMS is +0.22 dB.
- Master: +0.45 dB RMS at the same LUFS. The mix before the master is 0.51 LU quieter (the
  choir and the bass group), so the master gain is 0.69 dB higher and the loud drops clip more
  (2.84 % against 0.19 % of samples). The quiet intro and breaks (bars 3-14, 75-82) are 2.5 to
  5.9 dB quieter, from choir, verb and music; the drops are 0.5 to 0.8 dB louder from the
  higher master gain.
- Bars 87-89 (the tail after the last bar) are -127 dB in Python and -157 to -180 dB in Rust:
  both are silence.

Per bar and stem, the renderer part also shows a few stems that are silent in one render and
not in the other. Checked on the stems themselves (`song_parity --stems`):

- sub, bars 47 and 75: -43 dB in Python, silent in Rust. Both are the bar after an 8-bar note
  clip at 140 bpm, where Python repeats the pattern for a sliver and plays a release tail
  ([Known differences in the renderer](#known-differences-in-the-renderer)). The bass group
  shows the same in bar 75.
- choirsyn, bar 17: silent in Python, -45.6 dB in Rust (the last note of the clip at bars
  11-17, which plays in Rust as the same note does in bar 19). The cause is not found yet. The
  stem is -53.5 dB RMS over the song, so the master moves by less than 0.01 dB.
- bass group, bar 57: -60.2 dB in Python, -50.6 dB in Rust, a tail after the drop; not traced.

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
| `trim`, `fade`, `reverse`, `chop beats`, `chop onsets`, `chop at`, `layer`, `normalize` | `edits::ops`, float32 arithmetic as NumPy does it | Bit for bit. |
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
48 kHz through `resample_hq` (`resample::Poly::hq`: flat to 20 kHz, 120 dB down from the lower
Nyquist, with `resample_poly`'s length and timing). All 18 MP3 and AIFF files of the library give
Python's frame count. When they were read through `resample_poly`, as Python does, they nulled at
-128 to -140 dB against Python's read (`examples/decode_parity.rs`). Files at another rate now
differ from Python's read by the converter; that null has not been measured again.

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

A catalogue part's key adds a hash of what the sound is made from (below); Python's key has none,
so the two editors do not share a catalogue sample's file.

Recipes draw their values in file order, as Python dicts keep them, so `toml` is built with
`preserve_order`. Without it the tables are sorted, the draws land on other parameters, and the
patch hash (and the sound) differ from Python's.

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

### Catalogue samples

`resample synth <part>` where the genre's recipe file names the part under `[catalogue]` (riddim:
`piano`, `strings`, `choir`, `bells`) or `drums.<piece>` (`kick`, `snare`, `hat_closed`,
`hat_open`, `perc`) builds in `edits::catalogue`, in place of `edit.render_synth`:

- `catalogue::select` draws the instrument with the same `random.Random(seed).choice` calls as
  `framework/sound.py`. Drum pieces draw in recipe order, one choice each, so a seed gives the
  same kit as Python's `drum_specs`. The entry comes from `instruments.json` and
  `instruments.d/*.json`; a name in two files is an error.
- The note is `note=`, else the drum choice's note, else the song key's root in octave 2. It
  plays at velocity 100, plus the entry's `transpose`, for `beats` beats, with one second of
  tail, times `gain_db`, as `render_synth` does.
- A `surge` entry renders through `surge::render_surge`. A `sfizz` entry loads sfizz in the
  plug-in host (`plugdev`, offline) with its SFZ path swapped into the component state, as
  `plugins.load_sfizz` does, and the entry's `fine_tune_cents` through the tuning frequency.
  A repo template has `$VSCO` and `$VCSL` filled in (`<tools>/cache/sfz/<name>_<hash>.sfz`). A
  `libs:` source is the library file itself, or, with `trim_db`, `sfz_overrides` or `keep_keys`,
  a flattened copy in `<tools>/cache/sfz_wrap` (`edits::sfz`, a port of `sfzwrap.py`).
- Plugin renders in one process run one at a time (Python's `plugin_lock`). The stem cache is not
  used: Python keys it by the instrument's source name, so an edited SFZ would play from a stale
  stem. The edit cache below covers it.

The edit cache key is Python's, plus one hash for a catalogue part: the catalogue entry, the
recipe file, the plugin bundle, the SFZ template or library file with its `#include`s, every
sample file the SFZ names (size and modified time), or the Surge patch. A file in a library that
no region names does not change the key (the whole of VCSL and VSCO is 7,500 files; walking it
cost 0.5 s a sample). The plug-in host is not in the key. Python's key has no such hash, so a
Python-built catalogue sample is not read by Rust, and the reverse.

`resample synth drums.<piece>` is an extension. In Python `drums` returns a table of pieces that
`render_synth` cannot play, and `drums.kick` gives "no recipe or catalogue entry for part".
`resample synth drums` in Rust says to use `drums.kick`, `drums.snare`, `drums.hat_closed`,
`drums.hat_open` or `drums.perc`. `recipe=` on a catalogue part is an error in Rust; Python
ignores it. Drum parts need no song key (the note comes from the recipe).

Errors, each with the file or setting to fix:

| Case | Message starts |
|---|---|
| Template missing | `SFZ template <path> cannot be read (...); check the catalogue source '<name>' in instruments.json` |
| `libs:` file missing | `<path> is missing; install library '<lib>' using setup.py --libs` |
| `$VSCO` or `$VCSL` folder missing | `sample library <path> is missing; install it with setup.py before rendering <source>` |
| sfizz or Surge XT missing | `sfizz plugin not found: <path>; install it (setup.py) or add its VST3 folder to plugin_folders in the settings` |
| Surge patch missing | `Surge patch <path> is missing; check the catalogue source ...` |
| Host missing | `plugin host not found: <path> (build music-plughost or set MUSIC_PLUGHOST_EXE)` |
| Note outside 0-127 after transpose, or `beats` not positive | `<name>: MIDI note <n> after transpose is outside 0-127`; `resample synth beats must be positive and finite` |
| Silent render | `<name> rendered silence for MIDI note <n>; check the SFZ, sample files and playable range` |
| Bad `seed=`, `beats=` | Python's `invalid literal for int() with base 10: 'x'`, `could not convert string to float: 'x'` |

**Parity.** `tools/py_catalogue.py` renders every instrument the riddim recipes can pick with the
Python tool (`MUSIC_NO_CACHE`, so each is a fresh Pedalboard render): 25 cases at 120 bpm, each
instrument at its test note held 1 beat, and each pitched one again 7 semitones up held 2 beats.
`examples/catalogue_parity.rs` builds the same cases with `resample synth` in the Rust editor and
compares:

```
python -I editor/songrender/tools/py_catalogue.py <out>
cargo run --release -p music-songrender --example catalogue_parity -- <out> --cache <folder>
```

Columns are Rust minus Python: peak, RMS and loudest 3 s LUFS (dB), pitch (YIN over 0.12 to
0.62 s, cents), the time from note end until a 10 ms RMS falls 60 dB under its peak (s), and the
RMS of the last 0.25 s (dB); `null` is the difference's RMS under Python's RMS, in dB.

| Instruments | Cases | Frames | Peak | RMS, LUFS | Pitch | Tail | Null |
|---|---|---|---|---|---|---|---|
| sfizz: upright and grand piano, cellos, violas, glockenspiel, vibraphone, drumkit, gogodze2, big_rusty, swirly cowbell | 21 | same | 0.00 | 0.00 | 0.0 cents (hits with no pitch: none in both) | 0.00 s | -240 (the same samples) |
| `surge_kick_909` | 1 | same | -0.29 | +0.05 | +1.4 cents | 0.00 s | -23 |
| `surge_snare_tight` | 1 | same | +0.33 | -0.12 | +1.5 cents | 0.00 s | -12 |
| `surge_choir_ooh`, 1 beat and 2 beats | 2 | same | -0.01, +0.22 | -0.01, -0.24 | -1.0, +1.4 cents | 0.00 s | -6, +1 |

Every duration is the same (beats * 60 / bpm + 1 s). The 21 sfizz cases are bit for bit Python's
(null -240, so this is the same plugin given the same SFZ, notes and block grid; the samples of
`gogodze2_kit` and `big_rusty_kit` go through the wrapper SFZ). The 4 Surge cases are not: Surge
XT leaves something random from render to render (see [Surge XT randomness](#surge-xt-randomness)),
so they match in level (within 0.33 dB peak, 0.24 dB RMS and LUFS), pitch (1.5 cents) and tail,
not in waveform. A second Python render of the same four cases, against the first, nulls at -22.7
(kick), -11.7 (snare), -9.7 and +1.6 dB (choir, 1 and 2 beats); Rust against Python is -23.4,
-12.1, -5.9 and +1.0 dB, so the gap is Python's own spread, as for the recipe parts. Rust against a
second Rust render was not measured for these four.

Build times on this machine: 25 cold builds (plugin host start, SFZ load, render) in 74 s, about
3 s each, mostly the plugin load (Python needs 10 to 40 s a plugin load); 25 warm builds from the
edit cache in 5 s, which is mostly reading the keys (the 25 npz files read in well under a second).
Not a deviation, but the Rust sfizz render waits 500 ms after restoring the state for the SFZ to
load in the plugin's thread, then renders a 0.5 s warm-up with no notes, as Pedalboard does. An
SFZ that takes longer than that to load would drop its first notes (Python has the same race); the
silent-render error catches a render with no sound at all.

## Speed

riddim_01 (86 bars, 31 tracks), samples already built, on the development PC while other
builds ran (times vary by about 2x from run to run):

| Render | Rust | Python |
|---|---|---|
| Whole song, stems and master | 18.1 to 33.4 s (engine 14.8 to 27.2 s, master stage 3.2 to 6.0 s) | 84.9 s |
| After one track change (kick -1 dB) | 29.1 to 41.5 s | 27.9 s |

Python re-renders only the changed track and what it feeds, from a memory cache. The table above
is without the Rust render cache.

With the render cache (`examples/cache_speed.rs`, riddim_01 bars 1-86, 37 tracks, stems and
master, samples already built, 8 engine threads, run on 2026-11-06 while other agents' builds
and renders ran, so whole-song times vary from 14.8 to 27.5 s). Every cached render was the
full render of the same song, bit for bit.

| Render | Seconds | Engine s | Tracks rendered |
|---|---|---|---|
| Full, no cache | 14.8 to 27.5 | 12.1 to 21.6 | 37 |
| Cached, first render (records every track) | 18.9 | 15.8 | 37 |
| Cached, nothing changed | 6.1 | 2.6 | 0 |
| kick volume -1 dB (drums, mixbus) | 11.5 (undo 9.2) | 7.2 (6.4) | 2 |
| kick first clip gain -1 dB | 14.4 (undo 14.2) | 11.6 (11.4) | 13 |
| kick effect added | 15.3 (undo 14.2) | 11.7 (11.5) | 13 |
| bass_a volume -1 dB (bass, mixbus) | 21.6 (undo 17.5) | 11.9 (11.0) | 2 |
| bass_a first clip gain -1 dB | 18.1 (undo 13.7) | 11.8 (10.8) | 3 |
| bass_a effect added | 16.3 (undo 15.2) | 13.3 (11.5) | 3 |

Peak memory of the whole run: 9.6 GB (the full render and the cached render each hold 37 stems,
2.2 GB in all, plus the cache).

What sets these times:

- Every render runs the master stage on the whole song (3 to 4 s) and the mapping (all samples
  fetched and devices built), whatever the cache replays. With nothing changed, the engine still
  takes 2.6 s to play 37 kept signals through their faders, sends and groups.
- A kick change reaches 13 tracks: the bass tracks duck from the kick, so they and the bass
  group render again.
- A change under a group renders the group chain, and those chains are slow in `editor/dsp`:
  on 160 s of noise (`examples/fx_speed.rs`, one node, no threads) `clip` takes 1.1 to 1.5 s,
  `ott` 0.95 s, `comp` 0.2 to 0.3 s, `eq` 0.1 to 0.2 s. The bass group (`eq`, `comp`, `clip`)
  and the mixbus (`clip`) run one after the other, so a bass track change costs their 3.4 s
  plus the bass track itself.
- The times on this PC moved by up to 2x from run to run (the full render took 14.8 to 27.5 s
  in the same run), so the cached rows are single runs under the same load, not best cases.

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

`cargo test -p music-songrender`: 72 tests run, 2 more are ignored (they need the plugins).

| File | Tests | What |
|---|---|---|
| `tests/catalogue.rs` | 2 (+2 ignored) | The drum and catalogue choices against Python's `random.Random` picks; the `sfzwrap.py` port (inherited ranges, trims, overrides, kept keys). Ignored, with `MUSIC_PLUGHOST_EXE` and the tools folder: six catalogue samples built cold (right length, sounding), then warm (nothing built); a changed SFZ template builds the sample again and a comment changes no sample. |
| `tests/catalogue_env.rs` | 5 | On a small repo and tools folder with fake plugins: the key changes with the SFZ template or library file, a sample file a region names, the plugin, the Surge patch and the recipe, and not with a library file no region names; missing template, library, sample library folder, plugin, patch and host give their messages; command errors with Python's text; the editor's chain key follows a changed source file. |
| `tests/edits.rs` | 4 | Edit chains against their expected audio, keys and the disk cache read back; a changed source file built again; `layer` and loops between samples; error messages. |
| `src/edits` (`decode`, `npz`, `ops`, `pyrandom`, `recipe`) | 9 | AIFF read, `.npz` round trip, pitch shifts in tune, varispeed pitch and level, `random.Random` against CPython's numbers, recipe note values, Surge parameter values, modulation sources, patch edits. |
| `tests/mapping.rs` | 10 | Graph shape, audio clip frames, clip mutes, note text to frames, note velocity, note mutes, voices and slides, no sliver repeat, stable ids and kept devices, rebuild when the engine lacks a device, solo, bad songs. |
| `tests/notes.rs` | 4 | Note player against a port of `play_notes` (restarts, chokes, releases, glides, slide notes) at block sizes 512, 129, 37 and 16. |
| `tests/duck.rs` | 1 | Duck against a port of `render._duck` at three settings and block sizes, grid off the render start. |
| `tests/cache.rs` | 4 | The render cache: cold and warm cached renders against the full render, bit for bit (master, mix, every stem), for the whole song and a bar range; 22 kinds of change, each checked bit for bit against a full render of the changed song and for the exact set of tracks rendered again; a new bar range; a removed track. |
| `tests/fx_edit_live.rs` | 4 | A built-in effect edited while the song plays, through the real mapping and the engine's real-time path: a changed value goes to the playing device, a reverb tail rings on when a value changes, bypass keeps the device and crossfades, a change the device can't take builds a new one and crossfades. |
| `tests/seam.rs` | 8 | The WAV bytes rounded to the nearest 24-bit step (with the values where libsndfile rounds down); the WAV, MP3 and stem files a render writes; no extra files without `mp3` or `stems`; bars outside the song; `sounding` per plain track per bar and its threshold; the `measure` report; a song with no BPM. |
| `src/cache.rs` | 1 | A kept signal (silent, mono, stereo and short chunks, -0.0) reads back bit for bit at any offset and past its end. |
| `src/master.rs`, `src/resample.rs` | 21 | Reflecting filters, limiter ceiling; the bus clipper (leaves a mix that doesn't clip as it is, aliases stay low, clips at its threshold; `ClipFilter` flat to 20 kHz and 100 dB down from 24 kHz); the limiter's hold (no distortion of a bass tone, gain held on a bass note with harmonics, release after the hold, the follower never over what a step asks for); the master gain limit (sparse, very quiet and silent mixes, a normal mix reaches its target); `firwin` against scipy; `resample_hq` (flat to 20 kHz, no alias or image over 100 dB down, `resample_poly`'s length and timing, rates that share no factor); resampled sine. |
| `src/measure/` | 9 | FFT against a direct DFT and a sine in its bin; rounding and percentiles; the genre check's allowed range; BS.1770 loudness against the engine's (within 0.1 LU: the K-weighting tables differ in the fourth digit); section kinds, drum words, medians, range text. |
| `src/seam/mp3.rs` | 3 | Frame size at 320 kbps and the Info tag; silence and inputs of 0, 1, 1151 and 1153 frames; unequal channels. |

The tests for the model's command line are in `editor/model` (`cargo test -p music-model`, 68).
The parity checks above and the engine comparison below need the Python tools and run by hand.

## What is left

- Catalogue parts beyond the riddim recipes: every instrument the riddim recipes can pick is
  checked (below); the rest of `instruments.json` and `instruments.d` goes through the same code
  but is not rendered by any test.
- The sample library seam without Python: the library index has to move out of `editor/core`
  into a shared crate and gain `table` and the full records (see
  [The Renderer seam](#the-renderer-seam)).
- The render cache keeps everything in memory and keys a whole bar range; a render of another
  range renders every track. The mapping still fetches every track's samples and builds its
  devices before the cache drops the tracks it replays.
- The level gaps from Rubber Band (`pitch`, `tune`), `ott` and the reverb, above.

### Song plugins and the render cache

Song plugin instruments and effects are hosted in separate processes. A failed or missing plugin
is replaced with silence and reported through the render diagnostics; other tracks continue.
In live playback, a plugin device is kept while its plugin, state file and mode stay the same:
changed and added values are sent to it, and a value taken out of the song goes back to the value
the plugin had after its load and state, the value a render uses. A live plugin whose host
process dies goes silent and is started again on its own thread with its state and values
(`PluginHandle::recover`); the status line says it crashed and was restarted. After 3 crashes
within a minute it stays silent and the status line says so. A render's plugin that crashes
plays silence to the end of the render.
Plugin state files are resolved beside the song. A referenced state that cannot be resolved or
loaded is reported rather than silently replaced with defaults. Plugin parameter automation uses
stable parameter IDs. Render diagnostics are collected on the calling thread and must be read on
that same thread after rendering.

Songs containing plugins currently bypass the per-track render cache: plugin availability, state,
and failure can change independently of the song, so cached audio could hide a failure. This is a
correctness tradeoff until the cache can track those changes and diagnostics.

An opt-in Windows integration test scans an installed Surge XT VST3, saves its state, creates a
one-bar plugin-instrument song, and runs the Rust command-line render with an empty `PATH`. It
checks the exported WAV is audible and fails on plugin diagnostics. It leaves the fixture and
render under the temporary directory printed by the test. It does not exercise the app UI or live
playback. Build the host and run from `editor` (set `SURGE_VST3` if installed elsewhere):

```powershell
$env:CARGO_TARGET_DIR = 'D:\New folder\music-terra-target'
cargo build -p music-plughost
$env:MUSIC_PLUGHOST_EXE = "$env:CARGO_TARGET_DIR\debug\music-plughost.exe"
cargo test -p music-songrender --test real_song_plugin -- --ignored --nocapture
```
