# Synth recipes: bass, lead, pad, pluck, bell and keys

Each recipe starts from the synth with no preset and sets only what differs from it:

```
track add reese
track set reese instrument=synth
```

Use your own track name. Every line here was loaded and measured. They are starting points:
change cutoff, envelope times and detune for the song, then check with `levels <bars>`. Topic
`synth` explains each control. Riser and drum sounds are in topic `synth_drums`.

<!-- test-setup: track add sub -->
<!-- test-setup: track set sub instrument=synth -->
<!-- test-setup: track add acid -->
<!-- test-setup: track set acid instrument=synth -->
<!-- test-setup: track add saws -->
<!-- test-setup: track set saws instrument=synth -->
<!-- test-setup: track add pluck -->
<!-- test-setup: track set pluck instrument=synth -->
<!-- test-setup: track add bell -->
<!-- test-setup: track set bell instrument=synth -->
<!-- test-setup: track add fmkeys -->
<!-- test-setup: track set fmkeys instrument=synth -->
<!-- test-setup: track add pwm -->
<!-- test-setup: track set pwm instrument=synth -->
<!-- test-setup: track set lead instrument=synth -->
<!-- test-setup: track set pad instrument=synth -->

## Bass

**Sub**: a sine under another bass or alone. Write it in octave 1.

```
fx sub set instrument "A shape"=sine "Mono"=on "Glide"=40 "Amp release"=80 "Gain"=-10
```

**Reese**: two detuned saws that beat against each other, a dark moving bass for drum and bass,
garage and dark house. More `"A detune"` is more movement; cutoff 400 to 1500 sets how dark.

```
fx reese set instrument "A unison"=2 "A detune"=24 "A spread"=0.4 "B on"=on "B shape"=saw "B octave"=-1 "B fine"=7 "B level"=0.5 "Sub level"=0.5 "Filter 1 cutoff"=900 "Filter 1 resonance"=0.25 "Filter 1 drive"=6 "LFO 1 rate"=0.2 "Mod 1 source"="LFO 1" "Mod 1 target"="filter 1 cutoff" "Mod 1 amount"=0.06 "Mono"=on "Glide"=60 "Amp release"=120 "Gain"=-10
clip reese 1-2 notes "1 . . . . . ~b3 . | 1 . . . ~5, . ~b7, ." octave=2
```

**Acid**: one saw through a resonant filter that snaps shut. Loud notes (`v120`) open the filter,
`~` slides. The pattern of accents and slides is the part.

```
fx acid set instrument "A level"=0.9 "Filter 1 cutoff"=420 "Filter 1 resonance"=0.8 "Filter 1 envelope"=44 "Filter 1 key tracking"=0.4 "Filter 1 drive"=8 "Envelope 2 decay"=240 "Envelope 2 sustain"=0.15 "Velocity to cutoff"=24 "Amp decay"=600 "Amp sustain"=0.6 "Amp release"=60 "Mono"=on "Glide"=70 "Glide only when legato"=on "Shaper"=soft "Shaper drive"=6 "Shaper mix"=0.6 "Gain"=-11
clip acid 3-4 notes "1v70 1v120 - 1'v70 ~1v70 - b3v120 - 1v70 - 1v120 5v70 ~b7v70 - 1'v120 -" octave=2
```

Automate `"Filter 1 cutoff"` from 300 to 2000 over a build (topic `automation`).

## Chords and pads

**Supersaw**: 14 detuned saws for trance, future bass and big chorus chords. Add a chorus and a
reverb send, and cut below 150 Hz.

```
fx saws set instrument "A level"=0.7 "A unison"=7 "A detune"=30 "A spread"=0.9 "B on"=on "B shape"=saw "B octave"=1 "B level"=0.35 "B unison"=7 "B detune"=42 "B spread"=1 "Filter 1 type"="low 12" "Filter 1 cutoff"=5200 "Filter 1 key tracking"=0.4 "Amp attack"=5 "Amp release"=320 "Gain"=-14.5
```

**Pad with movement**: slow attack and release, and an LFO that opens and closes the filter every
2 bars so held chords don't stand still.

```
fx pad set instrument "A level"=0.6 "A unison"=7 "A detune"=22 "A spread"=0.9 "B on"=on "B shape"=square "B level"=0.35 "B unison"=4 "B detune"=15 "B spread"=0.7 "Filter 1 type"="low 12" "Filter 1 cutoff"=1200 "Filter 1 resonance"=0.15 "Filter 1 key tracking"=0.3 "LFO 1 shape"=triangle "LFO 1 sync"="2 bars" "Mod 1 source"="LFO 1" "Mod 1 target"="filter 1 cutoff" "Mod 1 amount"=0.2 "LFO 2 rate"=0.6 "Mod 2 source"="LFO 2" "Mod 2 target"="pulse width" "Mod 2 amount"=0.25 "Amp attack"=600 "Amp decay"=1000 "Amp sustain"=0.85 "Amp release"=1500 "Voices"=12 "Gain"=-14
```

**Pulse width strings**: a square whose width an LFO moves, the string-machine sound of the
1980s. Faster `"LFO 1 rate"` shimmers more.

```
fx pwm set instrument "A shape"=square "A unison"=2 "A detune"=8 "LFO 1 shape"=triangle "LFO 1 rate"=0.35 "Mod 1 source"="LFO 1" "Mod 1 target"="pulse width" "Mod 1 amount"=0.35 "Filter 1 type"="low 12" "Filter 1 cutoff"=2600 "Filter 1 key tracking"=0.5 "Amp attack"=20 "Amp release"=400 "Gain"=-18
```

## Pluck, bell, keys

**Pluck**: the filter snaps shut after each note. For arpeggios and short melodic figures; add a
delay send. `"Envelope 2 decay"` 120 is tight, 400 is soft.

```
fx pluck set instrument "A unison"=3 "A detune"=10 "B on"=on "B shape"=square "B octave"=1 "B level"=0.4 "Filter 1 cutoff"=300 "Filter 1 resonance"=0.3 "Filter 1 key tracking"=0.5 "Filter 1 envelope"=60 "Envelope 2 decay"=220 "Envelope 2 sustain"=0 "Amp decay"=400 "Amp sustain"=0 "Amp release"=250 "Velocity to cutoff"=12 "Gain"=-10
```

**FM bell**: sine A bent by sine B at a ratio that isn't a whole number, with the FM fading as
the note rings. Write it in octave 5. `"B semitones"` changes the bell's colour.

```
fx bell set instrument "A shape"=sine "A FM from"=B "A FM amount"=0.05 "B on"=on "B shape"=sine "B level"=0 "B octave"=1 "B semitones"=10 "B fine"=-31 "Filter 1 type"=off "Envelope 2 decay"=1800 "Envelope 2 release"=1800 "Mod 1 source"="envelope 2" "Mod 1 target"="A FM" "Mod 1 amount"=0.2 "Mod 2 source"=velocity "Mod 2 target"="A FM" "Mod 2 amount"=0.1 "Amp decay"=3500 "Amp sustain"=0 "Amp release"=2500 "Gain"=-16
```

**FM keys**: the FM wavetable, brighter at the start of each note and on loud notes, like an FM
electric piano.

```
fx fmkeys set instrument "A mode"=wavetable "A table"=FM "A position"=0.25 "Filter 1 type"="low 12" "Filter 1 cutoff"=3000 "Filter 1 key tracking"=0.5 "Envelope 2 decay"=500 "Mod 1 source"="envelope 2" "Mod 1 target"="A position" "Mod 1 amount"=0.3 "Mod 2 source"=velocity "Mod 2 target"="A position" "Mod 2 amount"=0.2 "Amp decay"=2500 "Amp sustain"=0.2 "Amp release"=300 "Gain"=-10
```

## Lead

**Glide lead**: mono, slides between notes joined with `~`, the filter answers velocity, and
the mod wheel brings in vibrato on long notes.

```
fx lead set instrument "A unison"=3 "A detune"=12 "B on"=on "B shape"=square "B octave"=-1 "B level"=0.4 "Filter 1 cutoff"=2200 "Filter 1 resonance"=0.2 "Filter 1 key tracking"=0.6 "Filter 1 envelope"=18 "Envelope 2 decay"=350 "Envelope 2 sustain"=0.3 "Velocity to cutoff"=12 "Mono"=on "Glide"=80 "Glide only when legato"=on "LFO 1 rate"=5.5 "Mod 1 source"="LFO 1 x mod wheel" "Mod 1 target"=pitch "Mod 1 amount"=0.015 "Amp attack"=5 "Amp release"=180 "Gain"=-12
clip lead 5-6 notes "1 . ~3 . 5 . . . ~7 . 5 . ~3 . . . | 1' . . . . . . . ~7 . 5 . . . . ." octave=4
roll lead 5 lane cc1 points 0,0 4,0 6,100 8,100
```

## From a preset

A preset close to the sound is quicker than a recipe. Load it, read it, change it:

```
track set bass instrument="Acid bass"
fx bass show instrument filter 1
fx bass set instrument "Filter 1 cutoff"=600 "Envelope 2 decay"=180 "Velocity to cutoff"=30
```

`instruments synth bass`, `instruments synth lead`, `instruments synth pad`,
`instruments synth keys` and `instruments synth effects` list the presets.
