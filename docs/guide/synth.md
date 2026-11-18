# The synth: shape a preset or build a sound

A preset as loaded is the same sound in every song that uses it. Shape each synth sound for this
song: its brightness, its envelope, its movement, how it answers velocity. Topic `synth_recipes`
has complete sounds to start from.

<!-- test-setup: track set lead instrument=synth -->
<!-- test-setup: track set pad instrument=synth -->
<!-- test-setup: clip lead 17-18 notes "1 . . . 3 . . . | 5 . . . . . . ." octave=4 -->

## Read and set the controls

| Command | Does |
|---|---|
| `track set <t> instrument="<preset>"` | The synth on a preset (`Reese`, `Warm pad`, `Supersaw`). |
| `track set <t> instrument=synth` | The synth with no preset: one saw, filter open. |
| `fx <t> show instrument` | Every control: `"Filter 1 cutoff" = 900 Hz [20..20000]` is the exact name, the value now, and the range or the choices. |
| `fx <t> show instrument <words>` | One section or word: `filter 1`, `osc a`, `lfo`, `mod`, `envelope 2`. A value that differs from the preset's shows the preset's value beside it. |
| `fx <t> show instrument changed` | Only the controls that differ from the preset, or from the defaults with no preset: what your sound changed. Words may follow. |
| `fx <t> set instrument "<control>"=<value> ...` | Sets controls: a number in range, a choice (`"A shape"=square`), `on`, `off`, or `default` for the preset's value. Many in one line. |
| `fx <t> set instrument preset="<name>"` | Another preset; the values set before it go. `preset=none` clears it. |
| `automate <t> "<control>" <bar:value> ... fx=instrument` | Moves a control over the song (topic `automation`). |

Read a preset before you change it: `fx bass show instrument filter 1`, then set what the part
needs: `fx bass set instrument "Filter 1 cutoff"=600 "Filter 1 resonance"=0.3`.

## What the controls do

The sound goes: oscillators A, B, C, sub and noise, then filter 1, the shaper, filter 2, the amp.
With `"Filter routing"=parallel` the shaper comes first and both filters get its signal.

| Section | Controls | Use |
|---|---|---|
| Osc A, B, C | `"A on"`, `"A shape"` (sine, triangle, saw, square), `"A octave"`, `"A semitones"`, `"A fine"` (cents), `"A level"` (0 to 1), `"A pan"` | Saw is bright and full, square hollow, triangle soft, sine pure. B and C are off until `"B on"=on`. A second oscillator an octave up or down, or 5 to 15 cents off, thickens the sound. |
| Unison | `"A unison"` (1 to 8 voices), `"A detune"` (cents), `"A spread"` (0 to 1) | Several detuned copies. Detune 10 to 20 is a chorus-like thickness, 30 to 50 a supersaw. Spread puts the copies left and right: 0 for bass, 0.7 to 1 for pads and leads. |
| Pulse width | `"A pulse width"` (0.02 to 0.98) | For square: 0.5 is hollow, towards 0.1 thin and nasal. |
| Wavetable | `"A mode"=wavetable`, `"A table"` (Analog, Vowel, Talk, FM, Sync), `"A position"` (0 to 1) | Position moves through the table's waves. Move it with an envelope or LFO for a changing tone. |
| FM | `"A FM from"` (none, A, B, C), `"A FM amount"` (0 to 1) | Another oscillator bends A's phase: bells, electric pianos, growls. Set the other oscillator's level to 0 when it should only modulate. |
| Sub, noise | `"Sub level"`, `"Sub octave"` (-1, -2), `"Sub shape"`, `"Noise level"`, `"Noise color"` (-1 dark to 1 bright) | Sub adds weight under a bass. Noise adds breath or is the whole sound of a hat, snare or riser. |
| Filter 1 | `"Filter 1 type"` (off, low 12, low 24, band 12, high 12, high 24, notch, comb), `"Filter 1 cutoff"` (Hz), `"Filter 1 resonance"` (0 to 1), `"Filter 1 drive"` (dB), `"Filter 1 key tracking"` (0 to 1), `"Filter 1 envelope"` (semitones, moved by envelope 2) | The main tone control. Low 24 cuts hard above the cutoff. Resonance over 0.6 whistles at the cutoff (acid). Key tracking 0.3 to 1 keeps high notes as bright as low ones. Comb puts peaks at the cutoff and its multiples; move the cutoff with an LFO or envelope for a flanger sweep that restarts with each note. |
| Filter 2 | `"Filter 2 type"`, `"Filter 2 cutoff"`, `"Filter 2 resonance"` | A second filter, for example high 12 at 150 Hz to keep a pad out of the bass. |
| Shaper | `"Shaper"` (off, soft, hard, fold, asymmetric), `"Shaper drive"` (dB), `"Shaper mix"` | Distortion inside the voice: soft for warmth, fold for metallic growl. |
| Amp | `"Gain"` (dB), `"Pan"`, `"Velocity to level"` (0 to 1) | Gain sets the level of the whole sound. |
| Envelopes | `"Amp attack"`, `"Amp decay"`, `"Amp release"` (ms), `"Amp sustain"` (0 to 1); the same four for `"Envelope 2 ..."` and `"Envelope 3 ..."` | Amp is the loudness of each note. Envelope 2 moves the filter by `"Filter 1 envelope"`. Envelope 3 is free for a mod slot. |
| LFO 1, 2 | `"LFO 1 shape"`, `"LFO 1 rate"` (Hz), `"LFO 1 sync"` (off, `1/4`, `1/8`, `1 bar`, `2 bars` ...), `"LFO 1 retrigger"` | A repeating movement. It does nothing until a mod slot uses it. |
| Voice | `"Mono"`, `"Legato"`, `"Glide"` (ms), `"Glide only when legato"`, `"Voices"`, `"Bend range"` (semitones) | Mono with glide slides between notes that overlap: basses and leads. |

Envelope shapes: a pluck has attack 0, decay 150 to 400, sustain 0. A pad has attack 300 to 1500,
sustain 0.7 to 1, release 800 to 3000. A bass or lead has attack 0 to 10, sustain 0.6 to 1,
release 50 to 200.

## Mod slots

Eight slots, each `"Mod <n> source"`, `"Mod <n> target"`, `"Mod <n> amount"` (-1 to 1).

- Sources: `envelope 2`, `envelope 3`, `amp envelope`, `LFO 1`, `LFO 2`, `velocity`, `key`,
  `mod wheel`, `aftertouch`, `pitch bend`, `brightness`, `random`, `LFO 1 x mod wheel`,
  `LFO 2 x mod wheel`.
- Targets: `pitch`, `A pitch`, `A level`, `A position`, `A FM` (and B, C), `pulse width`,
  `filter 1 cutoff`, `filter 1 resonance`, `filter 2 cutoff`, `filter 2 resonance`,
  `filter 1 drive`, `shaper drive`, `amp level`, `pan`, `noise level`, `sub level`,
  `unison detune`, `LFO 1 rate`, `LFO 2 rate`.
- An amount of 1 is: pitch 24 semitones, cutoff 60 semitones, drive 36 dB, detune 100 cents, an
  LFO rate 4 octaves, anything else its whole range. So vibrato is about 0.01 to 0.02 on `pitch`,
  and a slow filter movement 0.1 to 0.3 on `filter 1 cutoff`.

```
fx pad set instrument "LFO 1 shape"=triangle "LFO 1 sync"="2 bars" "Mod 1 source"="LFO 1" "Mod 1 target"="filter 1 cutoff" "Mod 1 amount"=0.2
fx lead set instrument "LFO 2 rate"=5.5 "Mod 2 source"="LFO 2 x mod wheel" "Mod 2 target"=pitch "Mod 2 amount"=0.015
```

## Make the sound answer the playing

- **Velocity**: `"Velocity to cutoff"` (0 to 48 semitones) opens the filter on loud notes, so
  accents are brighter, not only louder. 12 to 24 on a bass or pluck, with velocities written in
  the notes (`1v70 1v120`). `"Velocity to level"` sets how much velocity changes the level.
- **Mod wheel, pressure, pitch bend**: a mod slot with source `mod wheel`, `aftertouch` or
  `pitch bend` does nothing until the clip sends that controller. Write it as a lane on the note
  clip (topic `roll`). Positions are beats from the clip start, values 0 to 127:

```
fx lead set instrument "Mod 3 source"="mod wheel" "Mod 3 target"="filter 1 cutoff" "Mod 3 amount"=0.4
roll lead 17 lane cc1 points 0,0 4,0 6,100 8,100
roll lead 17 lane pressure points 0,0 2,127
```

- **Glide**: `"Mono"=on "Glide"=60`, and `~` before a note in the note text slides into it.

## Finish the sound with track effects

The synth has no effects of its own. Add what the sound needs on its track (topics `effects`,
`effect_types`):

| Sound | Effects |
|---|---|
| Supersaw, pad | `fx pad add chorus`, a reverb send, `fx pad add eq lowcut 150Hz` |
| Pluck, arpeggio | a delay send (`return echo delay time=0.75 feedback=40% wet=100%`, `send lead echo -12`) |
| Bass | `fx bass add sat drive=6dB`; no reverb; keep it mono |
| Lead | delay and reverb sends; `fx lead add drive` for bite |
| Synth drums | `fx kick add clip 3dB`, `fx snare add reverb size=30% wet=15%` |

## Check it

Write a short phrase and run `levels <bars>`. The track's line shows peak, loudness, width and
the energy in each band. A sound that clips needs a lower `"Gain"`; unison and chords add up.
