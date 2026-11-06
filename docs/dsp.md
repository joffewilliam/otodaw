# Built-in effects

The crate `editor/dsp` (library `dsp`) holds the editor's built-in effects. Each one is an
`engine::device::Device`, so the engine's graph, plugin delay compensation, automation and state
saving treat it like any other device.

Where an effect exists in `tools/music/daw/fx.py`, its parameter names, units and ranges are the
same. Ranges can be wider only where the table below says so.

## Effects

`dsp::catalog()` lists all 17. `dsp::make(name, &[(param, value)])` builds one by name.
`dsp::spec::parse("comp threshold=-20dB ratio=4x")` builds one from an fx.py spec string.

| Name | What it does | Parameters (default) | Latency |
| --- | --- | --- | --- |
| `eq` | 8 bands: bell, low shelf, high shelf, notch, low cut, high cut (12, 24, 36, 48 dB/oct). Minimum phase. | Per band: `mode`, `freq`, `gain`, `q`, `slope`, `on`. Band 1 has the bare names, bands 2 to 8 use `b2_` to `b8_`. | 0 |
| `comp` | Compressor. Peak or RMS detector, soft knee, sidechain input, look-ahead. | `threshold` (-18 dB), `ratio` (4), `attack` (5 ms), `release` (100 ms), `knee` (6 dB), `makeup` (0 dB), `mix` (1), `detect` (peak), `lookahead` (1 ms), `sc_hp` (20 Hz) | `lookahead` |
| `ott` | Three-band up and down compressor. | `depth` (0.35), `time` (1), `low` (120 Hz), `high` (2500 Hz), `up` (3), `down` (4), `up_threshold` (-40 dB), `down_threshold` (-24 dB), `mix` (1) | 0 |
| `limiter` | True-peak limiter (the engine's limiter). | `gain` (0 dB), `ceiling` (-1 dB) | about 3.5 ms |
| `clip` | Clipper, 4x oversampled. | `drive`, `trim`, `soft`, `ceiling` (-0.1 dB) | 32 frames at 48 kHz |
| `sat` | Saturation, 2x oversampled, optional level match. | `drive` (6 dB), `mix` (1), `curve` (tanh, tape, tube), `level_match` (on), `trim` | 25 frames at 48 kHz |
| `filter` | State variable filter (zero-delay feedback), 12 or 24 dB/oct. | `mode` (lp), `cutoff` (1 kHz), `res` (0.1) | 0 |
| `gate` | Gate with hold, hysteresis, look-ahead and sidechain input. | `threshold` (-40 dB), `attack` (0.5 ms), `hold` (10 ms), `release` (50 ms), `floor` (-80 dB), `hysteresis` (3 dB), `lookahead` (1 ms), `sc_hp` | `lookahead` |
| `chorus` | Modulated delay. | `rate`, `depth`, `delay`, `feedback`, `mix` | 0 |
| `flanger` | Short modulated delay with feedback. | `rate`, `depth`, `delay`, `feedback` (-0.9 to 0.9), `mix` | 0 |
| `phaser` | 2 to 12 all-pass stages. | `rate`, `depth`, `center`, `feedback`, `stages`, `mix` | 0 |
| `delay` | Tempo-synced delay with ping-pong and low and high cut in the feedback loop. | `time` (beats), `feedback`, `wet`, `lowcut`, `highcut`, `pingpong` | 0 |
| `reverb` | Feedback delay network. | `size`, `wet`, `damping`, `predelay`, `lowcut`, `highcut`, `width` | 0 |
| `width` | Stereo width with a mono-low crossover. | `amount`, `above`, `mono_low` | 0 |
| `crush` | Bit depth and sample rate reduction. | `bits`, `rate`, `mix` | 0 |
| `pitch` | Pitch shift with formant control (Signalsmith Stretch, the engine's). | `semitones`, `formant`, `formant_comp`, `mix` | 5792 frames at 48 kHz |
| `gain` | Utility. | `db`, `pan`, `mono`, `invert_l`, `invert_r`, `swap` | 0 |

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
  - `filter`: `notch12`, `notch24` modes.
  - `gate`: `lookahead`, `sc_hp`.
  - `delay`: `pingpong`.
  - `gain`: `pan`, `mono`, `invert_l`, `invert_r`, `swap`.
- Effects that fx.py does not have: `limiter`, `flanger`, `phaser`, `pitch`.
- In fx.py but not here: `transient`.
- Ranges that stay narrow on purpose: EQ boost is at most +3 dB, filter `res` is at most 0.4,
  delay `feedback` is at most 0.6. These are the fx.py limits.
- Defaults that differ: `comp` has a 1 ms `lookahead` and `gate` has 1 ms. fx.py reads each
  32-sample block (0.7 ms) before it applies the gain, so it already acts as a look-ahead of that
  size. Set `lookahead` to 0 for zero latency.

## How they are built

- Parameter changes are smoothed (10 ms by default, per parameter where that sounds wrong, for
  example 250 ms on the chorus and flanger delay). Stepped parameters (modes, stages) switch
  without a ramp.
- Audio code does not allocate. `tests/rt_alloc.rs` counts every heap allocation in `process`,
  including the ones inside the C++ pitch shifter, and asserts zero.
- Denormals: the processor flushes them (flush-to-zero guard around `process`) and the feedback
  paths flush by hand.
- Input is sanitized: NaN and infinity become 0 and values are clamped to plus or minus 10000, so
  one bad sample cannot poison a feedback path or the pitch shifter.
- Nonlinear effects are oversampled (`clip` 4x, `sat` 2x, `limiter` 8x for the peak detector).
  Their halfband filters are linear phase, and the delay is reported as latency.
- State: every parameter is saved and loaded through the device's `save_state` and `load_state`,
  tagged with the effect's name. Sound state (filter memory, delay lines) is not saved.
- Filters and the EQ use f64 state, so a 20 Hz cut at 96 kHz stays clean.

## Tests

`cargo test -p music-dsp` runs 77 tests. All pass.

| File | Tests | What they check |
| --- | --- | --- |
| `tests/eq.rs` | 10 | Response within 0.5 dB of the analog design (bell, shelves, cuts at each slope, notch), summing of bands, no click on gain and frequency moves, state. |
| `tests/dynamics.rs` | 17 | Compressor static curve against the formula (4 knees and ratios, 7 levels; 0.6 dB), attack and release at the time constant (10%), RMS detector, sidechain, look-ahead, gate timing, limiter true peak at -6, -1 and -0.3 dB on noise, a sine and an inter-sample test signal, clipper ceiling and aliasing, saturation level match and DC. |
| `tests/time_fx.rs` | 14 | Filter modes against Butterworth, resonance, sweeps; delay grid, feedback, loop filters, ping-pong, tail; reverb energy, decay, damping, pre-delay, width, stability. |
| `tests/misc_fx.rs` | 14 | Modulation sidebands and notches, width, mono-low, utility, bitcrush, OTT, pitch shift latency and block-size independence. |
| `tests/all.rs` | 14 | Every effect: silence, no NaN or infinity on DC, full-scale noise, impulses and bad values; block-size independence; random parameter jumps; each parameter at its limits; other sample rates; state; latency; reset; tails. |
| `tests/rt_alloc.rs` | 2 | Zero allocations while processing, including C++. |
| `tests/fx_measure.rs` | 3 | The measurements of `tools/music/daw/test_fx.py` at its settings and with its limits, on the same kinds of signals. Run it with `--release`. |
| unit tests in `src` | 3 | Oversampler. |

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

| Effect (settings) | Level | Loudness | Peak | Band max | Null | Why it differs |
| --- | --- | --- | --- | --- | --- | --- |
| `eq` (6 settings) | 0.00 | 0.00 | 0.00 | 0.00 | -91 to -185 | Same filters. |
| `comp` default | +0.06 / -0.07 | +0.09 / -0.03 | -0.2 / -1.3 | 0.4 / 0.5 | -32 | Python acts as a 32-sample look-ahead; ours is 1 ms. |
| `comp` 10x, 1 ms attack, bass | -0.04 | -0.03 | -4.1 | 16.9 | -32 | The 16.9 dB band is at -93 dBFS: step noise from the Python block gain, which ours does not have. The peak differs in the first ms. |
| `comp` 10x, drums | -0.04 | -0.10 | -0.7 | 1.1 | -24 | As above. |
| `comp` soft (2x, 12 dB knee) | ±0.03 | ±0.05 | -0.02 / -0.09 | 0.16 | -44 / -46 | Close to the same waveform. |
| `clip`, `sat`, `drive` (4 settings) | 0.00 | 0.00 | 0.00 to -0.01 | 0.02 | -66 to -101 | Same curves; the oversampling filters differ. |
| `ott` 50% and 100% | +0.07 to +0.62 | +0.01 to +0.34 | +2.1 to +5.8 | 0.9 to 5.1 | +3 to +4 | Causal crossovers and a per-sample follower against the Python zero-phase split in 32-sample blocks. Levels per band agree; the waveform does not. |
| `filter` (6 settings) | +1.1 to +5.8 | +0.9 to +5.6 | -0.5 to +5.4 | 1.6 to 7.7 | -17 to +1 | The Python filter is JUCE's ladder: its cutoff is the corner of four poles (about -8 dB at the cutoff) and resonance lowers the passband. Ours is a Butterworth filter, -3 dB at the cutoff, flat passband. Design choice. |
| `chorus` (2 settings) | -2.0 to +2.9 | -2.2 to +0.8 | -0.4 to +4.0 | 1.4 to 3.9 | -8 to +2 | Different LFO shape and start phase. On a single note the level depends on where the LFO is. |
| `width` 1.3 and 0 | 0.00 | 0.00 to 0.06 | up to +2.0 | 0.03 to 1.0 | -1 to +1.4 | Ours puts the whole signal through the crossover allpass pair; Python uses zero-phase filters. Same levels, shifted phase. |
| `delay` (2 settings) | -0.64 to -0.09 | -0.70 to +1.29 | -0.7 to +0.1 | 0.3 to 1.3 | -10 to -19 | Python filters the wet once outside the loop (6 dB/oct); ours filters each repeat (12 dB/oct), so later repeats are darker. |
| `reverb` (2 settings) | -0.27 to -0.01 | -0.19 to +0.14 | -0.0 to +0.4 | 0.1 to 0.9 | -7 to -20 | Freeverb against a feedback delay network; both are scaled to carry the energy of the input. |
| `gate` | 0.00 | 0.00 | 0.00 | 0.02 | -49 to -52 | Per sample against per 32-sample block. |
| `crush` 8 bits | 0.00 | 0.00 | 0.00 | 0.00 | -178 | Identical. |
| `crush` 12 bits, 12 kHz | 0.00 | -0.01 | +0.04 | 0.17 | -19 / -37 | Same hold; small differences at the first held sample. |
| `gain` | 0.00 | 0.00 | 0.00 | 0.00 | -185 | Identical. |
| chain: `eq lowcut 30Hz`, `comp`, `sat 3dB`, `width 1.2`, `clip 2dB` | -0.02 / -0.07 | 0.00 / -0.02 | -0.2 / -1.7 | 0.4 | +2 / -1 | Sum of the above. |

The full table with every setting is written by the script. The `ott` peak difference is likely
from the delay the causal crossover adds to each band; I did not isolate that with a separate
test.

## CPU

`cargo run --release -p music-dsp --example bench`. 96 kHz, blocks of 256 frames, stereo, noise
input, 20 s after a 2 s warm-up, best of 3 runs. Share of one core, as a percentage of the time the
audio lasts. "Heavy" is the most expensive setting (all 8 EQ bands at 48 dB/oct, RMS detector with
5 ms look-ahead, 12 phaser stages, feedback at its limit and so on). The machine was running other
jobs during the measurement, so the numbers move by up to 2x between runs.

| Effect | Default | Heavy |
| --- | --- | --- |
| `eq` | 0.28% | 0.78% |
| `comp` | 0.37% | 0.49% |
| `ott` | 1.53% | 1.81% |
| `limiter` | 0.70% | 4.18% |
| `clip` | 2.61% | 2.88% |
| `sat` | 1.47% | 2.45% |
| `filter` | 0.19% | 0.21% |
| `gate` | 0.18% | 0.29% |
| `chorus` | 0.50% | 0.58% |
| `flanger` | 0.82% | 0.88% |
| `phaser` | 1.08% | 1.66% |
| `delay` | 0.72% | 0.58% |
| `reverb` | 3.16% | 3.25% |
| `width` | 0.38% | 0.40% |
| `crush` | 0.24% | 0.27% |
| `pitch` | 5.75% | 6.08% |
| `gain` | 0.15% | 0.16% |

The slowest is the pitch shifter with 6.1% of one core.

## Known limits

- `clip` can pass up to about 1.1 dB over its ceiling in true peak between samples. Put the
  limiter after it when the ceiling must hold.
- `limiter`: the engine's limiter has a fixed 0 dBTP ceiling, no release setting and no reset. The
  effect scales the input and output to make `gain` and `ceiling`, and resets by pushing silence
  through. A ceiling setter, release and reset in the engine would remove this.
- `reverb` wet energy is 1.6 to 8.5 dB below the input energy, depending on `size` and `damping`.
- `flanger` and `phaser` can add up to 1/(1 - |feedback|) of level at high feedback.
- `pitch` can smear up to -40 dB ahead of a sharp onset (the stretcher's window).
- `ott` tail test allows -20 dB residual (relaxed from a tighter limit) because the causal
  crossover has group delay that the zero-phase split in fx.py does not.
- `width` adds a common allpass phase shift to the whole signal.
- `filter` is a different design from the Python filter (see the table).
- `transient` from fx.py is not implemented.
