# Built-in instruments

The `editor/instruments` crate (`music-instruments`, library name `instruments`) has three
instruments: a sampler with slice mode, a 16-pad drum sampler and a synth. Each one is an
`engine::Device`, so the engine plays it on a track like any other instrument.

Status: wave 3, 2026-11-06, branch `feat/instruments`. The instruments are not yet in the app.

All the code is our own. The only dependency is the engine. Tests use `hound` (Apache-2.0).

## What every instrument does

- **Real time.** No heap use, locks or system calls in `process`. The `rt_alloc` test proves it
  with a counting allocator, alone and inside an engine graph with worker threads.
- **Parameters.** Every value has a name, a unit and a range (`params()`), and takes set values
  and per-frame automation lanes. Changes are smoothed over 20 ms. Modulation runs every 16
  frames, counted from the device's own frame counter, so the output is the same at any block
  size.
- **Denormals.** Filter and envelope states that fall under 1e-20 become 0.
- **State.** `save_state` and `load_state` store every parameter. Samples belong to the host and
  are not in the state.

## Sampler

`Sampler` plays one sample, or a key map of zones (`Zone`: key range, velocity range, root key,
tune, gain, round-robin group).

- Start, end, reverse, and a forward or ping-pong loop with a crossfade.
- Amp and filter envelopes, a filter (low, band, high, notch, 12 or 24 dB; the 24 dB low pass
  is a ladder with drive), key tracking and velocity.
- Mono or poly, legato, glide, a voice limit and stealing without clicks, pitch bend.
- **Resampling.** Windowed sinc with 16 zero crossings. Pitching up reads half-rate copies made
  when the sample loads, and lowers the cutoff, so nothing folds back. Linear reading is a
  setting for a lo-fi sound.
- **Slice mode.** Slices come from markers, from a beat grid, or from transients
  (`detect_slices`). Each slice plays on its own key from `Slice key` up and has its own pitch,
  gain and reverse. Slices get short fades at both ends.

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
  with a band-limited step or ramp at its exact time. This adds 16 frames of latency, which the
  synth reports for the engine's delay compensation.
- **Wavetables.** Factory tables: Analog, Vowel, Talk, FM, Sync. Each table has band-limited
  copies in half-octave steps. The oscillator reads the copy whose top harmonic stays under the
  alias limit.
- Sub oscillator (sine or square, one or two octaves down) and noise with a color control.
- Two filters (any mode, filter 1 with drive), serial or parallel, with a shaper (soft, hard,
  fold, asymmetric) between them.
- Three envelopes (amp, 2, 3), two LFOs (7 shapes, free or synced to the song, retrigger), and
  an 8-slot mod matrix with 10 sources and 27 targets.
- Mono or poly up to 32 voices, legato, glide, stealing without clicks, pitch bend, mod wheel.

### Factory presets

`Synth::preset(name)` for each name in `presets::NAMES`:

| Preset | Sound |
| --- | --- |
| Sub | Clean sine with a little soft drive, mono glide. |
| Reese | Detuned saws an octave apart, slow ladder movement, sine sub. |
| Growl | Sine carrier with FM at about 5x, synced LFOs on FM depth and cutoff, hard clip. |
| Pad | 7-voice saw unison and a moving wavetable, slow attack and release. |
| Pluck | Saw and square through a ladder closed by a short envelope. |
| Lead | Unison saw and pulse, vibrato, legato glide. |
| Choir lead | Vowel wavetables through two parallel band-pass formants. |
| Noise riser | Noise and wide saws, band-pass and pitch rising over 4 s. |

Render examples of each preset with
`cargo run -p music-instruments --release --example render_presets` (from `editor/`). The files
go to `reports/instruments/`.

## Measured

All at 48 kHz unless stated.

| Check | Result |
| --- | --- |
| Sampler pitch, keys 21 to 108 | worst 0.055 cents |
| Synth pitch, all shapes and wavetables, keys 24 to 108 | worst 0.017 cents |
| Sampler pitch-up aliasing, +3 to +31 st, sinc and linear | sinc -88 to -92 dB; linear -27 to -8 dB |
| Synth saw aliasing under 20 kHz, 2.1 to 10.8 kHz notes | classic -88 to -91 dB; wavetable -72 to -86 dB; plain saw -14 to -5 dB |
| Synth saw glide 1 to 12.5 kHz, energy under the fundamental | -109.5 dB |
| Envelope timing (10, 20, 30 ms) | attack peak at frame 480 of 480; silent 1443 frames after the note off (want 1440) |
| Synth FM sidebands vs the formula | within 0.01 dB |
| Stealing, largest frame step | synth 0.047 (three free voices 0.064); sampler 0.027 (two clean voices 0.035) |
| Loop seam, largest step | 0.219 without crossfade, 0.029 with 30 ms |
| Transients in Lofi Drum Loop 150 | 42 slices, 39 matched to `edit.py onsets` (43) |
| Transients in Chorus Saw Bass 150 A# | the same 8 as `edit.py onsets` |

CPU at 96 kHz in 256-frame blocks, as a share of one core
(`cargo run -p music-instruments --release --example cpu`):

| Instrument | 1 voice | 32 voices |
| --- | --- | --- |
| Synth, one saw | 0.7% | 22.6% |
| Synth Sub | 1.2% | 28.5% |
| Synth Reese | 1.2% | 41.1% |
| Synth Growl | 1.8% | 51.1% |
| Synth Pad (12 oscillator voices) | 2.6% | 69.2% |
| Synth Pluck | 2.2% | 42.9% |
| Synth Lead | 1.6% | 46.5% |
| Synth Choir lead | 2.4% | 60.7% |
| Synth Noise riser | 1.7% | 38.1% |
| Sampler, sinc, pitched up | 3.0% | 77.3% |
| Sampler, sinc, pitched down | 1.9% | 68.3% |
| Sampler, linear | 0.6% | 10.6% |

## Tests

From `editor/`:

```
cargo test -p music-instruments --release
cargo test -p music-instruments --release --features rt-check --test rt_alloc
```

| Test file | Covers |
| --- | --- |
| `src/*` unit tests | filters, envelopes, allocation, sinc reading, slices, BLEP tables, wavetables, FFT |
| `tests/sampler.rs` | `sampler.rs`, `sample.rs`, `slices.rs` |
| `tests/drums.rs` | `drums.rs` |
| `tests/synth.rs` | `synth/`, `blep.rs`, `wavetable.rs`, `lfo.rs` |
| `tests/rt_alloc.rs` | all instruments, alone and in an engine graph |

The sampler and drum tests read real samples from the sample library
(`PAPERWING_MUSIC_TOOLS`, default `D:\New folder\tools\music`).

## Needed in the engine

- **Pitch bend, CC and aftertouch events.** `Event` has notes and parameters only, so pitch bend
  and the mod wheel are parameters for now. An `Event::PitchBend`, `Event::Cc` and per-note
  expression (MPE) would let a MIDI keyboard drive them.

## Limits

- The synth's shaper is not oversampled, so hard clip and fold add some aliasing.
- Velocity layers switch hard; there is no crossfade between layers.
- Loop points stored in a WAV file's `smpl` chunk are not read.
- Synth LFOs that are not retriggered ignore the LFO rate targets of the mod matrix.
- 32 voices of the heavier presets, or of sinc sampler voices, take most of a core at 96 kHz.
  The sinc reader is the first thing to speed up.
