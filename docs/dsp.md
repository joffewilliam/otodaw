# Built-in effects

The crate `editor/dsp` (library `dsp`) holds the editor's built-in effects. Each one is an
`engine::device::Device`, so the engine's graph, plugin delay compensation, automation and state
saving treat it like any other device.

Where an effect exists in `tools/music/daw/fx.py`, its parameter names, units and ranges are the
same. Ranges can be wider only where the table below says so.

## Effects

`dsp::catalog()` lists all 25. `dsp::make(name, &[(param, value)])` builds one by name.
`dsp::spec::parse("comp threshold=-20dB ratio=4x")` builds one from an fx.py spec string.

| Name | What it does | Parameters (default) | Latency |
| --- | --- | --- | --- |
| `eq` | 8 bands: bell, low shelf, high shelf, notch, low cut, high cut (12, 24, 36, 48 dB/oct). Minimum phase. Matched biquads (`biquad::matched`) that keep the analog shape up to the top of the band (the notch is RBJ), run in state-variable form so `freq`, `gain` and `q` can move at any speed. A `mode` or `slope` change crossfades over 8 ms. | Per band: `mode`, `freq`, `gain`, `q`, `slope`, `on`. Band 1 has the bare names, bands 2 to 8 use `b2_` to `b8_`. | 0 |
| `comp` | Compressor. Peak or RMS detector, soft knee, sidechain input, look-ahead. | `threshold` (-18 dB), `ratio` (4), `attack` (5 ms), `release` (100 ms), `knee` (6 dB), `makeup` (0 dB), `mix` (1), `detect` (peak), `lookahead` (1 ms), `sc_hp` (20 Hz) | `lookahead` |
| `ott` | Three-band up and down compressor. | `depth` (0.35), `time` (1), `low` (120 Hz), `high` (2500 Hz), `up` (3), `down` (4), `up_threshold` (-40 dB), `down_threshold` (-24 dB), `mix` (1) | 0 |
| `limiter` | True-peak limiter with its own code: the engine limiter's 8x peak detector, 1.5 ms look-ahead, a 25 ms hold, then a 60 ms release. | `gain` (0 dB), `ceiling` (-1 dB) | about 3.5 ms (168 frames at 48 kHz) |
| `clip` | Clipper, oversampled 16x at 44.1 and 48 kHz (8x at 88.2 and 96 kHz, 4x at 192 kHz). The clip curve is computed in first-order antiderivative form. With `true_peak` on, a true-peak limiter after the clip holds the ceiling between samples too. | `drive`, `trim`, `soft`, `ceiling` (-0.1 dB), `true_peak` (off) | 217 frames at 48 kHz (49 for the clip, 168 for the limiter; the same with `true_peak` off) |
| `sat` | Saturation, oversampled 16x at 44.1 and 48 kHz (8x at 88.2 and 96 kHz, 4x at 192 kHz), optional level match. A `curve` or `level_match` change crossfades over 8 ms. | `drive` (6 dB), `mix` (1), `curve` (tanh, tape, tube), `level_match` (on), `trim` | 49 frames at 48 kHz |
| `filter` | Two types. `ladder` (default): four-pole Moog-style ladder (zero-delay feedback, saturating) that follows the Pedalboard `LadderFilter` that fx.py uses. `svf`: state variable filter (zero-delay feedback), Butterworth 12 or 24 dB/oct. Both run at twice the sample rate. A `mode` or `type` change crossfades over 8 ms. | `mode` (lp), `cutoff` (1 kHz), `res` (0.1), `type` (ladder) | 39 frames at 48 kHz (13 at 96 kHz), the same for both types |
| `transient` | Attack and sustain shaping, as in fx.py. | `attack` (0 dB), `sustain` (0 dB) | 0 |
| `gate` | Gate with hold, hysteresis, look-ahead and sidechain input. | `threshold` (-40 dB), `attack` (0.5 ms), `hold` (10 ms), `release` (50 ms), `floor` (-80 dB), `hysteresis` (3 dB), `lookahead` (1 ms), `sc_hp` | `lookahead` |
| `chorus` | Modulated delay that follows Pedalboard's Chorus: one sine LFO for both channels starting at phase 0, delay swing of `depth` x 10 ms around the centre (at least 1 ms), negative feedback one frame late. The delay line is read with six-point Lagrange interpolation, not Pedalboard's linear interpolation. | `rate`, `depth`, `delay`, `feedback`, `mix` | 0 |
| `flanger` | Short modulated delay with feedback, read with six-point Lagrange interpolation. | `rate`, `depth`, `delay`, `feedback` (-0.9 to 0.9), `mix` | 0 |
| `phaser` | 2 to 12 all-pass stages (trapezoidal one-poles, so `center` can move at any speed). The feedback signal bends softly above +6 dBFS, so the loop stays bounded. A `stages` change crossfades over 8 ms. | `rate`, `depth`, `center`, `feedback`, `stages`, `mix` | 0 |
| `delay` | Tempo-synced delay with ping-pong. The loop is unfiltered; the wet gets a 6 dB/oct low cut and high cut once, as in the Python effect. A steady delay is a whole number of frames, cut down as Pedalboard does. A jump in the time (more than 64 frames from one frame to the next) crossfades over 30 ms; a slower sweep glides through two 2 ms one-pole stages, read with six-point Lagrange interpolation, and lands on the whole frame when the target holds still. | `time` (beats), `feedback`, `wet`, `lowcut`, `highcut`, `pingpong` | 0 |
| `reverb` | Freeverb (8 combs, 4 allpasses per channel), as in the Python effect, with its 6 dB/oct input filters, pre-delay and wet gain. | `size`, `wet`, `damping`, `predelay`, `lowcut`, `highcut`, `width` | 0 |
| `width` | Stereo width with a mono-low crossover. | `amount`, `above`, `mono_low` | 0 |
| `crush` | Bit depth and sample rate reduction. | `bits`, `rate`, `mix` | 0 |
| `pitch` | Pitch shift with formant control (Signalsmith Stretch, the engine's). | `semitones`, `formant`, `formant_comp`, `mix`, `formant_base` (150 Hz) | 5792 frames at 48 kHz |
| `plate` | Plate reverb (Dattorro tank: four input diffusers, two modulated all-pass loops with damping). Wet level is matched to the input for noise. | `decay` (0.5), `damping` (0.4), `wet` (0.25), `predelay`, `lowcut` (100 Hz), `highcut` (10 kHz), `width` | 0 |
| `convolution` | Convolution reverb: uniform partitioned FFT (512-frame blocks, `rustfft`, MIT or Apache-2.0), the first block directly, so no added latency. Five impulse responses made in code (`room`, `chamber`, `hall`, `cathedral`, `plate`) or a song sample (`sample=<name>`, any WAV, resampled linearly, cut at 10 s, scaled to unit energy). An `ir` change takes effect at the next block start and crossfades over that block (10.7 ms at 48 kHz). | `ir` (hall), `sample`, `wet` (0.3), `predelay` | 0 |
| `vocoder` | Channel vocoder. The track is the carrier; the modulator is the track named by the track's `sidechain` table (with no key the input is its own modulator). 4th-order band-pass bank, equal log widths. | `bands` (16), `low` (100 Hz), `high` (8 kHz), `attack` (3 ms), `release` (40 ms), `sibilance` (0.25), `gain` (18 dB), `mix` (1) | 0 |
| `tremolo` | Gain modulation: `gain = 1 - depth (1 - lfo) / 2`, from `1 - depth` to 1, so it never adds level. The LFO runs at `rate` Hz, or with `sync` on one cycle per `note`, locked to the song position (`beat / note` from the transport at each block, so a seek or a tempo ramp keeps it in time). `shape` sine, triangle or square; `phase` puts the right channel's LFO 0 to 180 degrees ahead. The gain goes through a 0.7 ms one-pole smoother, so a square wave has soft edges and a seek can't click. | `rate` (4 Hz), `sync` (off), `note` (1/8), `depth` (0.5), `shape` (sine), `phase` (0) | 0 |
| `autopan` | Moves the balance with an LFO (same `rate`, `sync`, `note`, `shape`, smoothing and song lock as `tremolo`). Constant-power law: position `x = depth lfo` goes to `gl = sqrt(2) cos((x + 1) pi / 4)`, `gr = sqrt(2) sin((x + 1) pi / 4)`, so `gl^2 + gr^2 = 2` at every position (the power of a centred sound is steady) and both gains are 1 at the centre. | `rate` (1 Hz), `sync` (off), `note` (1/4), `depth` (0.5), `shape` (sine) | 0 |
| `midside` | `mid = (L + R) / 2`, `side = (L - R) / 2`, each with its own gain; `width` scales the side again. Written as changes to the input, so at 0 dB, 0 dB and width 1 the output is the input bit for bit. -60 dB is silence for that part. | `mid` (0 dB), `side` (0 dB), `width` (1) | 0 |
| `stepgate` | A pattern of 1 to 32 steps (`x` plays, `-` is off) opens and closes the sound. Each step is `note` long in beats; the step is `floor(beat / note) mod steps` from the transport, so the pattern stays in time after a seek, a loop or a tempo ramp. Off steps play at `level` (-80 dB is silence). The gain moves in a straight line, the whole 0 to 1 move taking `attack` (up) or `release` (down), so steps never click. The shortest move is 0.5 ms: `attack` and `release` under that (the range goes down to 0.1 ms, for songs saved with it) act as 0.5 ms. The pattern is text (`pattern=x--x-xx-`), set at build time, not a number, so it is not automated and it is not part of the saved device state. | `pattern` (x-x-x-x-), `note` (1/16), `level` (-80 dB), `attack` (1 ms), `release` (10 ms) | 0 |
| `tape` | Per channel: wow and flutter (a delay that moves: `wow` up to 2 ms at about 0.5 Hz, `flutter` up to 0.12 ms at about 6.5 and 11 Hz, around a fixed 2.8 ms, read with six-point Lagrange interpolation) -> drive (`tanh(g x) / g`, `g` from `drive` dB, oversampled 16x at 44.1 and 48 kHz; odd harmonics) -> head bump (peak of `bump` dB at 70 Hz, Q 0.8) -> roll-off (2nd-order low-pass at `rolloff`) -> `mix`. It adds no noise: silence in is silence out. The dry signal in the mix is delayed like the wet one. | `drive` (6 dB), `wow` (0.2), `flutter` (0.2), `bump` (2 dB), `rolloff` (14 kHz), `mix` (1) | 2.8 ms plus the oversampler's (183 frames at 48 kHz); the moving delay swings around this |
| `multiband` | Multiband compressor, 2 to 4 bands. Linkwitz-Riley 4th-order crossovers in a tree; the bands sum flat when compression is off. Feed-forward and stereo-linked per band. | `bands` (3), `cross1` (120 Hz), `cross2` (1 kHz), `cross3` (6 kHz); per band `b<n>_threshold` (-18 dB), `b<n>_ratio` (4), `b<n>_attack` (5 ms), `b<n>_release` (100 ms), `b<n>_makeup` (0 dB), `b<n>_solo`, `b<n>_bypass` (0) | 0 |
| `splitter` | Splits into 2 or 3 bands through the same crossovers, with a level and a mute per band, and adds them back up. An insert only: bands do not feed other tracks. | `bands` (2), `cross1` (250 Hz), `cross2` (2.5 kHz), `b<n>_level` (0 dB), `b<n>_mute` (0) | 0 |
| `pitchfix` | Monophonic pitch corrector. YIN on the mono sum, 65 Hz to 1600 Hz, pulls to the nearest allowed note, shifts with pitch-synchronous overlap-add so the formants stay about where they were. Unvoiced input passes unchanged. | `root` (C), `scale` (chromatic; major, minor, custom), `speed` (30 ms, 0 is instant), `strength` (1), `note_c` to `note_b` (1, the notes of `scale=custom`) | 38.8 ms at 48 kHz (`hmax * 2.5 + 16` frames, `hmax = sr / 65`), never changes |
| `spectrum` | Spectrum analyser. The sound passes unchanged (bit for bit); 64 log bands from 20 Hz to 20 kHz are published through the device `tap` for the editor's display. | `floor` (-90 dB), `fall` (400 ms) | 0 |
| `gain` | Utility. | `db`, `pan`, `mono`, `invert_l`, `invert_r`, `swap` | 0 |

The synced effects (`tremolo`, `autopan`, `stepgate`) read the song position per frame with `Transport::beat_at(frame)`. `Transport` carries the tempo pieces (at most two: a step or a ramp) of the block, so the beat of every frame is the same however the song is cut into blocks; this is what makes live playback equal the offline render on a tempo ramp. While the transport is stopped the position runs free at the block's tempo.

Latency is reported to the engine, does not change with the settings (except `lookahead`), and is
checked against the real delay of the sound in `tests/all.rs`.

## Mapping to fx.py

- Same name, unit and range: every parameter of `eq`, `comp`, `clip`, `ott`, `filter`, `chorus`,
  `width`, `delay`, `reverb`, `gate`, `crush` and `gain` in fx.py. `dsp::spec` reads fx.py spec
  strings (positional values, `Hz`, `kHz`, `dB`, `ms`, `s`, `%`, note values like `1/8`, `1/4T`,
  `1/8D`, choice names). A value outside its range is an error, as in fx.py.
- `drive` in fx.py is `sat` with `level_match` off. The spec parser does this.
- Added parameters (not in fx.py):
  - `eq`: bands 2 to 8, `on`, `notch` mode.
  - `comp`: `detect`, `lookahead`, `sc_hp`. The sidechain key is the graph's sidechain input.
  - `sat`: `curve`, `level_match`, `trim`.
  - `ott`: `mix`.
  - `filter`: `notch12`, `notch24` modes (`svf` type only), `type`.
  - `clip`: `true_peak`.
  - `gate`: `lookahead`, `sc_hp`.
  - `delay`: `pingpong`.
  - `gain`: `pan`, `mono`, `invert_l`, `invert_r`, `swap`.
- Effects that fx.py does not have: `limiter`, `flanger`, `phaser`, `pitch`, `plate`, `convolution`,
  `vocoder`, `spectrum`, `tremolo`, `autopan`, `midside`, `stepgate`, `tape`, `multiband`, `splitter`, `pitchfix`. Song `fx` strings name
  them (`limiter gain=6dB ceiling=-1dB`, `flanger rate=0.5Hz feedback=-40%`, `phaser stages=6`,
  `pitch -5 formant=2 formant_comp=on formant_base=110Hz`). The model (`editor/model/src/fx.rs`)
  checks and writes them, and fx.py reads and writes them byte for byte but refuses to render
  them (render with `--engine rust` or the editor). `stages` and `bands` take whole numbers only, as
  `lookahead` does; the editor's knob snaps to them. `convolution` has a text value, `sample`
  (`sample=none` clears it). A multiband compressor is `ott` (its `low` and `high` set the splits).
- Everything in fx.py is here. `filter` maps to the `ladder` type, so a song that used fx.py's
  `filter` sounds the same; `type=svf` gives the old Butterworth filter. `ladder` takes `lp`,
  `hp`, `bp`, `lp12`, `hp12` and `bp12`. The two notch modes have no ladder form, so they always
  run the SVF filter.
- Ranges that stay narrow on purpose: EQ boost is at most +3 dB, filter `res` is at most 0.4,
  delay `feedback` is at most 0.6. These are the fx.py limits.
- Defaults that differ: `comp` has a 1 ms `lookahead` and `gate` has 1 ms. fx.py reads each
  32-sample block (0.7 ms) before it applies the gain, so it already acts as a look-ahead of that
  size. Set `lookahead` to 0 for zero latency.

## How they are built

- A set value ramps to its target (20 ms by default, per parameter where that sounds wrong, for
  example 250 ms on the chorus and flanger delay). Values that arrive in a stream (a knob being
  dragged) ramp over 1.3 times the gap between them, up to 60 ms, so the ramps join into one
  line.
- An automation lane is followed frame for frame while it moves slower than the parameter's whole
  range in 20 ms. A faster move or a jump is followed with a 1.5 ms one-pole instead. The result
  is the same at any block size.
- Stepped parameters (modes, stages) switch without a ramp. Where a switch would click, the effect
  runs the old and the new setting side by side and crossfades: 8 ms for `eq` `mode` and
  `slope`, `filter` `mode` and `type`, `sat` `curve` and `level_match`, `phaser` `stages`, and a
  `comp` or `gate` `lookahead` change; one 512-frame block for a `convolution` `ir` change.
- Audio code does not allocate. `tests/rt_alloc.rs` counts every heap allocation in `process`,
  including the ones inside the C++ pitch shifter, and asserts zero.
- Denormals: the processor flushes them (flush-to-zero guard around `process`) and the feedback
  paths flush by hand.
- Input is sanitized: NaN and infinity become 0 and values are clamped to plus or minus 10000, so
  one bad sample cannot poison a feedback path or the pitch shifter.
- Output is checked too: a block whose output has a NaN or an infinity is replaced by silence and
  the effect is reset, so it does not stay stuck.
- Nonlinear effects are oversampled: `clip`, `sat` and `tape` run their curve at 16 times 48 kHz
  (16x at 44.1 and 48 kHz, 8x at 88.2 and 96 kHz, 4x at 192 kHz), `filter` at 2x, and `limiter`
  looks at 8 points a frame for the peak. The oversampler's halfband stages are linear-phase
  Kaiser-windowed FIR filters with a 100 dB stop band; up and down together are flat within
  0.01 dB to 20 kHz at 48 kHz. Their delay is a whole number of frames and is reported as
  latency. The `clip` curve is computed in first-order antiderivative form
  (`(F(u1) - F(u0)) / (u1 - u0)`), and the last stage down makes up for the half sample and the
  droop that form adds.
- The moving delay lines of `chorus`, `flanger`, `tape` and a sweeping `delay` are read with
  six-point Lagrange interpolation: at half a frame it loses 0.16 dB at 10 kHz and 1.4 dB at
  15 kHz at 48 kHz (linear interpolation: 2.0 and 5.1 dB). A whole number of frames reads the
  sample itself.
- State: every parameter is saved and loaded through the device's `save_state` and `load_state`,
  tagged with the effect's name. Sound state (filter memory, delay lines) is not saved.
- Filters and the EQ use f64 state, so a 20 Hz cut at 96 kHz stays clean.

### Ladder filter

Four one-pole stages in a feedback loop with a tanh at the input and in the loop, solved without a
delay in the loop (zero-delay feedback, three Newton steps a sample). The code is our own. The
Pedalboard filter was treated as a black box: `tools/fit_ladder.py` measures it and fits a table
of (corner frequency, feedback and output scale) for each cutoff, `res` and mode group (low-pass,
high-pass, band-pass) so that the ladder has the same cutoff and resonance behaviour. The table is
`src/ladder_table.rs` (28 cutoffs by 5 `res` values by 3 groups), and the filter interpolates it
in log cutoff and in `res`. Before it fits, the script checks its closed-form model of the
Pedalboard filter against the live Pedalboard filter (largest difference 0.32 dB) and stops if it
is over 0.5 dB. Run `python -I editor/dsp/tools/fit_ladder.py` to make the table again.

The filter runs at twice the sample rate (the oversampler's halfband stages), so the tanh does not
fold its harmonics back into the band. The table is still read at the base rate's
`cutoff / sample rate`; only the stage gain `g = tan(pi f / rate)` uses the doubled rate.

The cutoff and `res` are smoothed like all parameters. A `mode` or `type` change crossfades over
8 ms: the old filter runs on with its own copy of the state while the new one fades in. Switching
`type` does not change the latency (39 frames at 48 kHz).

### Transient

The peak of both channels over the last 16 samples feeds a fast and a slow level follower. Where
the fast one is 6 dB or more above the slow one (the start of a note), the gain moves by `attack`;
where the slow one is above (the decay), by `sustain`; in between the two blend. The gain in dB
moves with a 1 ms attack and a 5 ms release, so it never steps. `attack` is -12 to +4 dB and
`sustain` -12 to +3 dB, as in fx.py. At 0 and 0 the output is the input. No latency.

### Clip `true_peak`

The oversampled clip holds the ceiling at the high rate, but the filter that brings the signal
back to the normal rate rings on a clipped edge. With `true_peak` on, the signal goes through the
engine's true-peak limiter (`engine::limiter`: 8x detector, 1.5 ms look-ahead, a 20 ms hold,
60 ms release) after the clip. The limiter works 0.25 dB under the ceiling. Clipping the
oversampled signal again does not work: each pass leaves a smaller overshoot of the same kind and
dense clipping needs many passes. When `true_peak` is off, a plain delay of the same length stands
in for the limiter, so the latency is 217 frames at 48 kHz either way. Switching it on fills the
limiter's look-ahead from the signal that just went out, so there is no click.

## Tests

`cargo test -p music-dsp` runs 213 tests (206 in `tests/`, 7 unit tests in `src`).

| File | Tests | What they check |
| --- | --- | --- |
| `tests/eq.rs` | 14 | Response against the analog shape, not the bilinear-warped one (bell within 0.2 dB, cuts at each slope within 0.5 dB), shelves, notch, summing of bands, no click on gain and frequency moves or on a band switched on or off, a band off is the flat EQ to the bit, the response against the page fixture, state. |
| `tests/dynamics.rs` | 21 | Compressor static curve against the formula (4 knees and ratios, 7 levels; 0.6 dB), attack and release at the time constant (10%), RMS detector, sidechain, look-ahead, gate timing, limiter true peak at -6, -1 and -0.3 dB on noise, a sine and an inter-sample test signal, clipper ceiling and aliasing, saturation level match and DC. Clip `true_peak`: 72 cases (3 ceilings, 3 drives, hard and soft, 4 signals) stay under the ceiling in true peak, the level and latency match the plain mode, no click when it is switched on or off. |
| `tests/time_fx.rs` | 18 | Ladder filter against the Pedalboard measurements (1 dB), high-pass passband, saturation, default type, state, old states; `svf` modes against Butterworth, resonance, sweeps (both types); delay grid, feedback, wet filters are first order (0.1 dB, 6 dB/oct), filtered once and not in the loop (repeats keep the 0.5 ratio), whole-frame delay times (133 bpm: 10827 frames; 100 bpm, 3/4 beat: 21599), ping-pong, tail; reverb damping, pre-delay, width, stability. |
| `tests/reverb.rs` | 3 | The reverb against numbers printed from the Python effect by `tools/reverb_golden.py`: impulse response samples (1%) and energy per window (0.1 dB), decay time at 5 sizes (3%), wet level for white noise at 4 settings (0.3 dB). |
| `tests/transient.rs` | 5 | Unity at rest, attack moves the start of a note and not the decay, sustain moves the decay and not the start, gain stays inside the range, state. |
| `tests/misc_fx.rs` | 19 | Chorus delay against 11 delays measured on Pedalboard's Chorus (0.35 frames, up to 8 s in), the 1 ms floor, negative feedback one frame late, one LFO for both channels; modulation sidebands and notches, width, mono-low, utility, bitcrush, OTT, pitch shift latency and block-size independence. |
| `tests/plate.rs` | 7 | Plate: decay time, damping on the tail, wet level against white noise (0 dB), width 0 is mono, pre-delay, silent-safe reset. |
| `tests/convolution.rs` | 10 | Convolution against a direct f64 convolution (2e-5), the impulse returns the IR, no latency, block sizes 1 to 4096 identical, made IR reverb times and level, resampling, 10 s cut, reset and bad IR values. |
| `tests/mod_fx.rs` | 33 | Tremolo, auto-pan, mid/side, step gate and tape, measured: depth and rate of the gain change, shapes, stereo phase, synced rate on a steady tempo and on a ramp, power steadiness of auto-pan, bit-exact null of mid/side at unity, step timing against the song position (also after a seek and on a ramp), step levels and attack/release times, harmonics against drive, pitch spread against wow and flutter, bump and roll-off, no noise from silence, mix against the delayed dry signal, bad values refused, no clicks. |
| `tests/vocoder.rs` | 9 | Vocoder output sits in the modulator's band with the carrier's fine structure, follows the band envelope over time (6 dB in, 6 dB out), band counts, sibilance, `mix=0` bit exact, block sizes, bad input. |
| `tests/bands.rs` | 9 | `multiband` and `splitter`: the bands sum flat within 0.001 dB (impulse response, 2 to 4 bands, 44.1 to 96 kHz), gain reduction lands in the set band (9.1 dB of 9.1 expected, other bands within 0.2 dB), each band's makeup, solo, bypass, splitter level and mute, band and setting changes do not click, an automation lane moves a band value, extreme settings stay finite. |
| `tests/pitchfix.rs` | 11 | `pitchfix`: a detuned sine and a harmonic tone reach the note within 3 cents (measured under 0.1), major, minor, chromatic and custom scales, strength scales the pull, `speed` arrives late, the reported latency is the delay of the sound, level steady while shifting, stereo stays stereo, a shift keeps the formant nearer the dry place than a resample, silence and noise pass unchanged (residual under -140 dB), voiced and unvoiced changes do not click. |
| `tests/spectrum.rs` | 6 | Analyser: sound passes bit for bit, band of a tone, level in dB, fall time, floor, reset. |
| `tests/all.rs` | 14 | Every effect: silence, no NaN or infinity on DC, full-scale noise, impulses and bad values; block-size independence; random parameter jumps; each parameter at its limits; other sample rates; state; latency; reset; tails. |
| `tests/quality_fixes.rs` | 16 | Regression tests for the audio-quality fixes, each on one short fixed signal: `sat`, `clip` and `tape` with 24 dB of drive on a 5 kHz sine fold back less than -80 dBc, and the ladder filter too; dry and wet stay in time through the oversampler; the `eq` stays finite (peak under 8 on 0.3 noise) and the `phaser` bounded with the frequency random every frame; a NaN in the output silences the block and resets the effect, a NaN in the input is read as silence; lane sweeps and jumps do not depend on the block size, a lane jump is smoothed (largest step under 0.07 on a 40 dB drop); set values from a knob drag keep the value moving; stepped parameters crossfade (largest step under 2.5 times the tone's, was 27 to 135 times); the step gate ramps over 0.5 ms at least; the `limiter` does not distort 30 to 100 Hz tones (THD+N under -60 dB at 6 to 24 dB of gain) and holds its ceiling; a `delay` time sweep keeps its level within 0.5 dB and lands on the whole frame; one huge sample does not upset the level match of `sat` and `ott` (within 0.5 dB 1.5 s later); the Lagrange read keeps the treble between samples. |
| `tests/rt_alloc.rs` | 2 | Zero allocations while processing, including C++. The two tests take a lock, because their counters are global. |
| `tests/regression.rs` | 6 | T09 fixtures in `tests/refs`, written by `tools/regression_refs.py` (Python references) or by the test with `MUSIC_WRITE_REFS=1` (Rust references): `reverb` against fx.py at blocks of 32, 256 and 1000 (level 0.005 dB, null -110 dB; -55 dB for `width` 30%), `ott` level against fx.py (0.7 dB) and its stored Rust output, `pitch` stored Rust outputs, and the `formant` shift measured on a one-formant vowel. T10 added the basic effects: `eq`, `comp`, `clip`, `sat`, `drive`, `width`, `gate`, `crush` and `gain` against fx.py on the same input (17 settings, blocks of 32, 256 and 1000, latency taken out); the limits are in the test (`BASIC`). Rows marked "differs" in the inventory also compare to a stored Rust output (`*.rs.f32`, level 0.001 dB, null -100 dB), and `width` checks the mid and side level apart. Since the audio-quality changes `clip`, `sat`, `drive` (16x oversampling) and the `eq` bell and high shelf (matched biquads) are "differs" rows too: they compare to their stored Rust output, and against fx.py they keep looser limits (`clip`, `sat`, `drive` level 0.03 dB, null -33 to -39 dB; bell 0.02 dB and -50 dB; high shelf 0.2 dB and -25 dB). |
| `tests/fx_measure.rs` | 3 | The measurements of `tools/music/daw/test_fx.py` at its settings and with its limits, on the same kinds of signals. Run it with `--release`. |
| unit tests in `src` | 7 | Oversampler: every stage stops 100 dB from its stop band edge, the round trip is a clean delay, the latencies, the antiderivative form comes back whole and flat, the pass band is flat to 20 kHz at 48 kHz, a hard clip in the middle aliases far less than without. The reverb's gain table against the Python gain between its points (0.05 dB). |

## Device inventory

Every effect and instrument the song format offers, against the roadmap device list
(`docs/daw_roadmap.md`). Python reference is the Python renderer's own device; "none" means the
Python renderer never had it. Numbers are Rust minus Python: level in dB, null in dB (lower is
closer; see the comparison section below). Script numbers come from
`tools/compare_pedalboard.py`, which is run by hand and is not a cargo test.

Song effects (`fx` chains, `editor/model/src/fx.rs`):

| Device | Rust | Python reference | Test that matches them | Level / null |
| --- | --- | --- | --- | --- |
| `eq` | `src/eq.rs` | fx.py `EQ` (Pedalboard filters) | `tests/regression.rs` `basic_effects_match_the_python_effects_on_the_fixed_input` (cut 80 Hz, bell, high shelf; the bell and the shelf also against a stored Rust output); `tests/eq.rs` checks the analog design | 0.000 / -100.6 (80 Hz cut, 24 dB/oct). Bell and high shelf differ by design since the matched biquads: the Python RBJ curves squash towards Nyquist, so they differ above about 10 kHz (test limits: bell 0.02 dB / -50 dB, shelf 0.2 dB / -25 dB; before, -307 and -156). Script (before the matched biquads): 0.00 / -91 to -185 |
| `comp` | `src/dynamics.rs` | fx.py `Comp` | `tests/regression.rs` `basic_effects_match_the_python_effects_on_the_fixed_input` (level and null against Python for two 10:1 settings; stored Rust output for the 1 ms one); `tests/dynamics.rs` checks the formula and the start | Defaults -0.000 / -80.1. `threshold=-30dB ratio=10x attack=1ms release=50ms knee=0dB makeup=3dB`: -0.08 / -32.0, and with `attack=10ms release=100ms`: -0.06 / -40.4. The rest is the Python gain moving once per 32 frames, ours every frame. These were +0.84 / -17.8 and +1.55 / -10.3 before the detector became the Python 32-frame peak and the start the Python start (the gain reduction of the first frames, not none). Script: +0.06 to -0.07 / -24 to -46 |
| `clip` | `src/distortion.rs` | fx.py `Clip` | `tests/regression.rs` `basic_effects_match_the_python_effects_on_the_fixed_input` (`24dB` hard and `soft=50%`, so the clip works; also against a stored Rust output) | Differs by design: 16x oversampling with the hard part in antiderivative form against the Python 2x oversampling and other halfband filters. The difference is almost all between 20 and 24 kHz; below 20 kHz each band differs by -53 dB or less. Test limits: level 0.03 dB, null -33 dB. Before (4x): -0.007 / -46.7 hard, -46.5 soft; script (before): 0.00 / -66 to -101 |
| `sat`, `drive` | `src/distortion.rs` | fx.py `Sat`, `Drive` | `tests/regression.rs` `basic_effects_match_the_python_effects_on_the_fixed_input` (`sat 6dB`, `sat 18dB mix=50%`, `drive 12dB`; also against stored Rust outputs) | Differs by design, as `clip` (16x against 2x). Test limits: level 0.03 dB, null -33 dB (`sat 18dB mix=50%`: -39 dB). Before (2x): -0.002 / -49.5, -0.001 / -55.4, -0.006 / -48.9; script (before): 0.00 / -66 to -101 |
| `ott` | `src/multiband.rs` | fx.py `OTT` | `tests/regression.rs` `ott_level_follows_python_and_the_waveform_stays_put` (level against Python; waveform against a stored Rust output) | +0.51 / +0.3 at 50%, +0.63 / +0.2 at 100% (differs by design); stored Rust output -308 |
| `filter` | `src/filter.rs`, `src/ladder_table.rs` | fx.py `Filter` (Pedalboard `LadderFilter`) | `tests/time_fx.rs` (ladder against Pedalboard measurements, 1 dB) | Script: -0.48 to +0.34 / -14 to -41 |
| `chorus` | `src/modfx.rs` | fx.py `Chorus` (Pedalboard) | `tests/misc_fx.rs` (delays against 11 Pedalboard measurements, 0.35 frames) | Differs by design in the top octave of the wet signal: six-point Lagrange reads against Pedalboard's linear ones. Script (before, with linear reads): 0.00 / -117 to -142 |
| `width` | `src/stereo.rs` | fx.py `Width` | `tests/regression.rs` `basic_effects_match_the_python_effects_on_the_fixed_input` (level against Python, waveform against a stored Rust output); `tests/regression.rs` `width_keeps_the_mid_and_side_level_of_the_python_width` | `width 1.3`: -0.006 / +2.8, mid -0.0001 dB, side -0.021 dB; `width 0`: -0.0001 / +4.1 (differs by design: a causal allpass crossover against the Python zero-phase filter, so the waveforms are shifted in phase, not in level) |
| `delay` | `src/delay.rs` | fx.py `Delay` (Pedalboard) | `tests/time_fx.rs` (structure: frame grid, repeat ratio, filters) | Script: 0.00 / -135 to -143 |
| `reverb` | `src/reverb.rs`, `src/reverb_gain.rs` | fx.py `Reverb` (Pedalboard Freeverb) | `tests/reverb.rs` (impulse, decay, noise numbers); `tests/regression.rs` `reverb_matches_the_python_reverb_on_the_fixed_input` | 0.000 / -115.8; with `width` 30% -0.012 / -57.5 (wet gain table) |
| `gate` | `src/dynamics.rs` | fx.py `Gate` | `tests/regression.rs` `basic_effects_match_the_python_effects_on_the_fixed_input` (level against Python, waveform against a stored Rust output) | `-35dB`: +0.039 / -30.1; `-25dB`: -0.056 / -28.8 (differs by design: sample by sample against the Python gate's decision per 32 frames; the fixed input has hits at -20 and -40 dBFS, which sit on both sides of the threshold); script: 0.00 / -49 to -52 |
| `crush` | `src/bitcrush.rs` | fx.py `Crush` | `tests/regression.rs` `basic_effects_match_the_python_effects_on_the_fixed_input` (`crush 8`, `crush 12 rate=12kHz`) | 0.000 / -307 and 0.000 / -159. The 12 kHz hold took its first sample 3 frames in, so every held value was one frame late against Python (null -1.4); fixed in this change, it now holds frames 0, 4, 8 as Python does |
| `transient` | `src/transient.rs` | fx.py `Transient` | `tests/transient.rs` (behaviour); matched by measurement only | Script: -0.02 to +0.01 / -34 to -49 |
| `gain` | `src/stereo.rs` | fx.py `Gain` | `tests/regression.rs` `basic_effects_match_the_python_effects_on_the_fixed_input` (`6dB`, `-3dB`) | 0.000 / -313 and -304 |
| `plugin <key>` | `editor/plughost` | none (Python refuses to render it) | `songrender/tests/plugins.rs`, the opt-in Surge proof test | Rust only |

Sample edits and the master (`editor/songrender`):

| Device | Rust | Python reference | Test that matches them | Level / null |
| --- | --- | --- | --- | --- |
| `pitch`, `tune` edits | `src/edits/ops.rs` `shift` (Signalsmith Stretch, MIT) | edit.py `_shift` (Rubber Band, GPL, not copied) | `songrender/tests/regression.rs` `pitch_and_tune_edits_match_their_stored_output` (stored Rust output) | Level against the input -0.02 to -0.10 (Rubber Band -0.22 to +1.26); stored Rust output -320. Measured before the stretcher's overlap was doubled; the stored outputs (`pitch_*.rs.f32`, `tune_0.5.rs.f32`) were written again after it |
| `stretch` edit | `src/edits/ops.rs` `shift` | edit.py (Rubber Band) | No matching test. `ops::tests` checks length and pitch. | Differs by design |
| Master stage | `src/master.rs` | render.py `master_stage` | `songrender/tests/regression.rs` `master_matches_the_python_master_on_the_fixed_mix` (-14, -16, -7 LUFS) Differs by design since the 8x bus clipper and the 20 ms limiter hold: the waveform is checked against stored Rust outputs (`master_*.rs.f32`), and against Python only the figures: gain 0 to 0.7 dB over Python's, limiter within 0.3 dB, clip over within 0.7 dB, the same clip threshold and steps. Before: 0.0000 / -138.7 to -144.3 |

Instruments:

| Device | Rust | Python reference | Test that matches them | Level / null |
| --- | --- | --- | --- | --- |
| Note clips on a sample | `songrender/src/notes.rs` | edit.py `play_notes` | `songrender/tests/notes.rs` (against a port of `play_notes` in the test) | Same frames except inside a release (see the test) |
| SFZ (sfizz) | `songrender/src/edits/sfz.rs` | sfizz through Python | `songrender/tests/catalogue.rs` | Bit-identical (status ledger, T06) |
| Synth (subtractive and wavetable) | `editor/instruments/src/synth` | none | `instruments/tests/synth.rs` | Rust only |
| Drum sampler | `editor/instruments/src/drums.rs` | none | `instruments/tests/drums.rs` | Rust only |
| Sampler with slices | `editor/instruments/src/sampler.rs`, `slices.rs` | none | `instruments/tests/sampler.rs` | Rust only |

`limiter`, `flanger`, `phaser` and the `pitch` effect (with its `formant`, `formant_comp` and
`formant_base` values) are in song `fx` strings and play only in the Rust engine. Live playback
nulls against the offline render for each, with automation and with `bypass`
(`editor/core/tests/live_engine_fx.rs`). Their other tests are Rust only: `tests/all.rs`, `tests/dynamics.rs`
(limiter), `tests/misc_fx.rs` and `tests/regression.rs` (pitch and formant, stored Rust output,
bit-exact at blocks of 32, 256 and 1000). Vocoder is deferred by the roadmap.

### Formant

The `pitch` effect's `formant` value moves the vowel colour without moving the pitch. Signalsmith
Stretch smooths the spectrum over a rough fundamental before it moves it. Left to its own guess
(`formant_base` 0), a 110 Hz pulse train through a 1 kHz resonance moved +0.60 semitones when +5
were asked: the guess is far too low, so the "envelope" still has the harmonics in it.
`formant_base` sets that fundamental (Hz, default 150). Measured on the same vowel
(`tests/regression.rs`, the centroid of the harmonic amplitudes):

| `formant_base` | Asked -5 st | Asked +5 st |
| --- | --- | --- |
| 0 (the stretcher's guess) | -0.65 | +0.60 |
| 110 Hz (the tone's own pitch) | -4.90 | +4.56 |
| 150 Hz (default) | -4.53 | +4.12 |

The pitch stays on the 110 Hz harmonics in every case. Old states without `formant_base` load
with the default.

## Compared with the Python effects (Pedalboard)

`editor/dsp/tools/compare_pedalboard.py` runs the same settings through the fx.py chain (which uses
Pedalboard) and through the Rust effects. Sources are a drum loop ("Lofi Drum Loop 150") and a bass
note ("big_little_pluck_a2_f_rr1"), both from `tools/music/libs`. Both files are mono, so `width` is
also run on a stereo copy of the loop. Latency is removed and both get a 3 s tail.

Run it:

```
cargo build --release -p music-dsp --example render       (in editor/)
python editor/dsp/tools/compare_pedalboard.py out.md
```

Numbers are ours minus the Python result. Level and loudness in dB, peak in dB, band is the octave
band level error in dB (bands within 50 dB of the loudest), null is the difference signal against
the Python signal in dB (-60 or lower is the same waveform; 0 or higher means the waveform differs,
as expected for filters and modulation with different phase).

The numbers are from a run before the audio-quality changes. Since then `eq` (matched biquads),
`clip`, `sat` and `drive` (16x oversampling) and `chorus` (Lagrange reads) differ from the Python
effects by design, mostly above 10 kHz for `eq` and above 20 kHz for the others; the script's
reasons say so. The script has not been run again.

| Effect (settings) | Level | Loudness | Peak | Band max | Null | Why it differs |
| --- | --- | --- | --- | --- | --- | --- |
| `eq` (6 settings) | 0.00 | 0.00 | 0.00 | 0.00 | -91 to -185 | Same filters (RBJ in both at the time). |
| `comp` default | +0.06 / -0.07 | +0.09 / -0.03 | -0.2 / -1.3 | 0.4 / 0.5 | -32 | Python acts as a 32-sample look-ahead; ours is 1 ms. |
| `comp` 10x, 1 ms attack, bass | -0.04 | -0.03 | -4.1 | 16.9 | -32 | The 16.9 dB band is at -93 dBFS: step noise from the Python block gain, which ours does not have. The peak differs in the first ms. |
| `comp` 10x, drums | -0.04 | -0.10 | -0.7 | 1.1 | -24 | As above. |
| `comp` soft (2x, 12 dB knee) | ±0.03 | ±0.05 | -0.02 / -0.09 | 0.16 | -44 / -46 | Close to the same waveform. |
| `clip`, `sat`, `drive` (4 settings) | 0.00 | 0.00 | 0.00 to -0.01 | 0.02 | -66 to -101 | Same curves; the oversampling filters differ (ours 4x and 2x at the time). |
| `ott` 50% and 100% | +0.07 to +0.62 | +0.01 to +0.34 | +2.1 to +5.8 | 0.9 to 5.1 | +3 to +4 | Causal crossovers and a per-sample follower against the Python zero-phase split in 32-sample blocks. Levels per band agree; the waveform does not. |
| `filter` (14 settings, ladder type) | -0.48 to +0.34 | -0.45 to +0.35 | -0.81 to +0.38 | 0.08 to 2.61 | -14 to -41 | Same ladder behaviour. The target was 1 dB per band; 7 of the 28 runs are over it, see the filter table below. |
| `transient` (4 settings) | -0.02 to +0.01 | -0.02 to +0.01 | 0.00 to +0.50 | 0.03 to 0.32 | -34 to -49 | Same shaping. The difference is in the first milliseconds of a hit. |
| `chorus` (2 settings) | 0.00 | 0.00 | 0.00 | 0.00 | -117 to -142 | Same LFO (shape, start phase, depth, f32 phase), same delay line (linear reads at the time), same feedback. Before (LFO shape and start phase differed): level -2.0 to +2.9, loudness -2.2 to +0.8, peak -0.4 to +4.0, band 1.4 to 3.9, null -8 to +2. |
| `width` 1.3 and 0 | 0.00 | 0.00 to 0.06 | up to +2.0 | 0.03 to 1.0 | -1 to +1.4 | Ours puts the whole signal through the crossover allpass pair; Python uses zero-phase filters. Same levels, shifted phase. |
| `delay` (2 settings) | 0.00 | 0.00 | 0.00 | 0.00 | -135 to -143 | Same structure: unfiltered loop, wet filtered once (6 dB/oct), whole-frame delay. Before (ours filtered each repeat inside the loop, 12 dB/oct): level -0.64 to -0.09, loudness -0.70 to +1.29, peak -0.7 to +0.1, band 0.3 to 1.3, null -10 to -19. |
| `reverb` (2 settings) | 0.00 | 0.00 | 0.00 | 0.00 | -77 to -129 | Same design (Freeverb) and the same wet gain. `tools/compare_reverb.py` has the impulse and noise burst numbers. |
| `gate` | 0.00 | 0.00 | 0.00 | 0.02 | -49 to -52 | Per sample against per 32-sample block. |
| `crush` 8 bits | 0.00 | 0.00 | 0.00 | 0.00 | -178 | Identical. |
| `crush` 12 bits, 12 kHz | 0.00 | -0.01 | +0.04 | 0.17 | -19 / -37 | Same hold; small differences at the first held sample. |
| `gain` | 0.00 | 0.00 | 0.00 | 0.00 | -185 | Identical. |
| chain: `eq lowcut 30Hz`, `comp`, `sat 3dB`, `width 1.2`, `clip 2dB` | -0.02 / -0.07 | 0.00 / -0.02 | -0.2 / -1.7 | 0.4 | +2 / -1 | Sum of the above. |

`filter`, ladder type against Pedalboard, per setting (drums / bass; ours minus Python, dB):

| Setting | Level | Peak | Band max |
| --- | --- | --- | --- |
| lp 1 kHz | +0.12 / +0.08 | +0.15 / +0.14 | 0.12 / 0.13 |
| lp 1 kHz res=0.3 | +0.14 / +0.09 | +0.19 / +0.18 | 0.15 / 0.16 |
| lp 300 Hz res=0.4 | +0.17 / +0.10 | -0.01 / +0.09 | 0.26 / 0.42 |
| lp 4 kHz res=0.2 | +0.15 / +0.11 | 0.00 / +0.21 | 0.16 / 0.17 |
| lp 8 kHz | +0.19 / +0.18 | -0.01 / +0.23 | 0.86 / 0.22 |
| hp 200 Hz | +0.07 / +0.07 | +0.08 / +0.04 | 0.08 / 1.26 |
| hp 800 Hz res=0.3 | +0.34 / +0.02 | +0.38 / -0.09 | 0.39 / 1.06 |
| hp12 150 Hz | -0.05 / -0.06 | -0.03 / -0.03 | 0.08 / 1.46 |
| bp 800 Hz | +0.11 / +0.08 | +0.09 / -0.15 | 0.21 / 1.13 |
| bp 2 kHz res=0.2 | +0.20 / +0.19 | +0.32 / +0.10 | 0.50 / 2.59 |
| bp12 500 Hz | -0.02 / 0.00 | -0.02 / 0.00 | 0.11 / 0.10 |
| lp12 2 kHz res=0.2 | +0.12 / +0.09 | -0.05 / +0.19 | 0.35 / 0.15 |
| lp12 800 Hz res=0.4 | +0.14 / +0.10 | +0.05 / +0.08 | 0.16 / 0.17 |
| hp12 3 kHz res=0.1 | -0.48 / -0.27 | -0.37 / -0.81 | 1.02 / 2.61 |

7 of the 28 runs have a band over 1 dB: the high-pass and band-pass settings on the bass note and
`hp12` 3 kHz on the drums (1.02). In the two cases I looked at (`hp12` 150 Hz and `bp` 2 kHz on
the bass note) the bands over 1 dB are at -97 dBFS and lower, the rest are within 0.3 dB. Level
is within 0.5 dB everywhere and peak within 0.4 dB, apart from `hp12` 3 kHz on the bass note
(-0.81 dB). I did not tune the table further against those bands.

The full table with every setting is written by the script. The `ott` peak difference is likely
from the delay the causal crossover adds to each band; I did not isolate that with a separate
test.

## CPU

`cargo run --release -p music-dsp --example bench` (add an effect name to run only that one). The `reverb` row is from `bench -- reverb` on 2026-11-06 after the reverb became Freeverb; the other rows are from the earlier full run. 96 kHz, blocks of 256 frames, stereo, noise
input, 20 s after a 2 s warm-up, best of 3 runs. Share of one core, as a percentage of the time the
audio lasts. "Heavy" is the most expensive setting (all 8 EQ bands at 48 dB/oct, RMS detector with
5 ms look-ahead, 12 phaser stages, feedback at its limit and so on). The machine was running other
jobs during the measurement, so the numbers move by up to 2x between runs.

| Effect | Default | Heavy |
| --- | --- | --- |
| `eq` | 0.26% | 0.80% |
| `comp` | 0.47% | 0.56% |
| `ott` | 1.72% | 1.74% |
| `limiter` | 0.58% | 4.60% |
| `clip` | 2.12% | 9.33% |
| `sat` | 1.78% | 3.01% |
| `filter` | 2.15% | 2.25% |
| `filter, type svf` | 0.37% | 0.28% |
| `transient` | 0.68% | 0.64% |
| `gate` | 0.41% | 0.38% |
| `chorus` | 1.04% | 1.06% |
| `flanger` | 0.86% | 0.99% |
| `phaser` | 1.39% | 1.50% |
| `delay` | 0.62% | 0.60% |
| `reverb` | 0.53% | 0.52% |
| `width` | 0.43% | 0.39% |
| `crush` | 0.25% | 0.26% |
| `pitch` | 7.71% | 9.11% |
| `gain` | 0.20% | 0.20% |

Heavy `clip` has `true_peak` on (the limiter is most of its cost). The `filter` rows use the ladder type unless marked. This run was on a loaded machine, so the other rows are higher than before; the slowest is the pitch shifter with 9.1% of one core.

The table is from before the audio-quality changes. Since then `clip`, `sat` and `tape` run at
16x (8x at 96 kHz), `filter` at 2x, `eq` in state-variable form, `limiter` with its own code, and
`chorus`, `flanger`, `tape` and `delay` read with six-point Lagrange interpolation; those rows
have not been measured again. `bench` now also has `tape`, `multiband` and `stepgate` rows, and
`BENCH_SR` sets another sample rate.

## Known limits

- `clip` with `true_peak` off passes its ceiling in true peak between samples: the down-sampling
  filter rings on a clipped edge, by about 2 dB on a clipped sine and by 4 to 5.5 dB on noise that
  is clipped hard (5.3 dB with 24 dB of drive, from the code's notes). Turn `true_peak` on when
  the ceiling must hold. Then the 72 test cases stay under the ceiling plus 0.05 dB in true peak,
  but the limiter turns the level down (the test allows up to 0.5 dB on a three-tone signal and
  6 dB on white noise at 6 dB drive). It adds 168 frames of latency in both modes.
- `limiter`: the limiter has a fixed 0 dBTP ceiling inside and no release setting. The effect
  scales the input and output to make `gain` and `ceiling`.
- `reverb` wet gain is a table measured from the Python effect at 48 kHz (`size` in steps of 0.025, `width` in steps of 0.125, interpolated). It has no `damping` axis (damping moves the Python gain by under 0.05 dB), and at other sample rates the table is the 48 kHz one; Python only runs at 48 kHz. The wet carries the energy of the input only for noise below 40 Hz; white noise comes out 3 to 6.5 dB lower, as in Python.
- `chorus` follows Pedalboard's Chorus, measured and not copied from its code. That includes two
  things you may not expect: both channels share one LFO (no stereo offset, so the chorus does not
  widen a mono signal), and the LFO phase is added up in f32, which makes it run about 0.005% slow
  at 2 Hz, the same as Pedalboard's. One difference is on purpose: the delay line is read with
  six-point Lagrange interpolation, not linear, which dulls the wet signal as the delay moves (5 dB
  lost at 15 kHz half a frame between two samples; Lagrange loses 1.4 dB). So the chorus is
  brighter than Pedalboard's in the top octave, and the outputs no longer null as they did with
  linear reads (-82 to -101 dB on 8 s of white noise at 4 settings). The delays still match
  Pedalboard's within 0.35 frames (`tests/misc_fx.rs`). `flanger` and `phaser` keep the
  quarter-turn offset between channels.
- A steady `delay` time is a whole number of frames, cut down from the time as an f32 times the
  sample rate (what Pedalboard does), so the repeats sit on the same frames as in the Python
  render. Only while the time sweeps does the delay sit between frames. The
  wet low cut and high cut are 6 dB/oct and apply to the wet only; the loop (and so each later
  repeat) is not filtered.
- `flanger` and `phaser` can add up to 1/(1 - |feedback|) of level at high feedback.
- `pitch` can smear up to -40 dB ahead of a sharp onset (the stretcher's window).
- `ott` tail test allows -20 dB residual (relaxed from a tighter limit) because the causal
  crossover has group delay that the zero-phase split in fx.py does not.
- `width` adds a common allpass phase shift to the whole signal.
- `filter` `ladder` is a fitted model of the Pedalboard filter, not a copy of its code. Between
  the table points (28 cutoffs from 20 Hz to 0.45 of the sample rate, about 4.4 semitones apart;
  `res` steps of 0.1 from 0 to 0.4) it is interpolated. The fit is made at 48 kHz and indexed by the
  cutoff as a fraction of the sample rate; I did not compare other sample rates with Pedalboard. The ladder costs about 6 times the CPU of the `svf`
  type (see the CPU table).
- `transient` is matched to the fx.py effect by measurement (level within 0.02 dB, peak within
  0.5 dB), not by sample.
