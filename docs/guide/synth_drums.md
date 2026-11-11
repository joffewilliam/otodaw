# Synth drums, 808 bass, risers and sweeps

Synth drums fit electronic styles where the drums are tuned and shaped for the song. For sampled
drum hits, use `find` and patterns (topics `samples`, `patterns`).

<!-- test-setup: track add b808 -->
<!-- test-setup: track set b808 instrument=synth -->
<!-- test-setup: track add riser -->
<!-- test-setup: track set riser instrument=synth -->
<!-- test-setup: track add down -->
<!-- test-setup: track add tom -->

## Drum presets

Each drum preset is one sound on every key, so each gets its own track. Write the hits as notes;
the degree doesn't matter (`Synth tom` follows the key).

```
track set kick instrument="Synth kick"
track set snare instrument="Synth snare"
track set clap instrument="Synth clap"
track set hat instrument="Synth closed hat"
track set ohat instrument="Synth open hat"
track set tom instrument="Synth tom"
clip kick 1-4 notes "1 - - - 1 - - - 1 - - - 1 - - -" octave=3
clip snare 1-4 notes "- - - - 1 - - - - - - - 1 - - -" octave=3
clip hat 1-4 notes "1v110 1v50 1v80 1v50" octave=3
```

Shape them for the song:

| Drum | Control | Does |
|---|---|---|
| Kick | `"A semitones"` (-5 as loaded) | The pitch the kick lands on. Tune it to the song key's root or fifth: each step is a semitone. |
| Kick | `"Amp decay"` (380 ms) | Length. 150 to 250 is tight for fast styles; 400 to 700 is a long boom. A long kick needs a short bass, and the other way round. |
| Kick | `"Envelope 2 decay"` (60 ms) | How long the pitch drop takes: shorter is a click, longer is a "pew". |
| Kick | `"Shaper drive"` (6 dB) | More is harder and louder in the mids, so it is heard on small speakers. |
| Snare | `"A semitones"` (-6) | The pitch of the body. |
| Snare | `"Noise level"` (0.75), `"Filter 2 cutoff"` (8000 Hz) | The amount and brightness of the noise. |
| Snare | `"Amp decay"` (330 ms) | Length. |
| Hats | `"Amp decay"` (90 ms closed, 480 ms open) | Length. |
| Hats | `"Filter 1 cutoff"` (7000 Hz) | Higher is thinner and brighter. |
| Hats | `"Velocity to level"` | Set 0.8 and write velocities (`1v110 1v50`), so the hats have a pulse. |

```
fx kick set instrument "A semitones"=-3 "Amp decay"=220 "Envelope 2 decay"=40 "Shaper drive"=10
fx snare set instrument "A semitones"=-2 "Amp decay"=200 "Filter 2 cutoff"=6000
fx hat set instrument "Amp decay"=50 "Filter 1 cutoff"=9000 "Velocity to level"=0.8
```

## Gated snare

The 1980s snare: a big reverb that is cut off instead of fading. Put the reverb on a return and
a gate after it that opens only while the snare itself sounds:

```
return gverb reverb size=80% wet=100%
fx gverb add gate threshold=-30dB hold=120ms release=30ms
fx gverb key gate snare
send snare gverb -3
```

`hold` is how long the reverb lasts after each hit.

## 808 bass

A long sine with a pitch drop at the hit: kick and bass in one. Write it in octave 1; `~` slides
between notes. `"Amp decay"` is how long it rings; `"Shaper drive"` adds harmonics so it is heard
on small speakers. Don't play a long kick under it.

```
fx b808 set instrument "A shape"=sine "A level"=0.9 "A random phase"=off "Filter 1 type"=off "Shaper"=soft "Shaper drive"=8 "Shaper mix"=0.7 "Envelope 2 decay"=70 "Mod 1 source"="envelope 2" "Mod 1 target"=pitch "Mod 1 amount"=0.3 "Amp decay"=4200 "Amp sustain"=0 "Amp release"=180 "Mono"=on "Glide"=60 "Gain"=-14
clip b808 11-12 notes "1 . . . . . 1 . . . ~b3 . . . . . | 1 . . . . . . . 5, . . . ~b7, . . ." octave=1
```

## Riser

Noise through a band-pass filter that opens while the note is held. One note as long as the
build; the two attack times are the length of the rise in ms (a bar at 120 BPM is 2000 ms).

```
fx riser set instrument "A on"=off "Noise level"=1 "Noise color"=0.3 "Filter 1 type"="band 12" "Filter 1 cutoff"=300 "Filter 1 resonance"=0.5 "Filter 1 envelope"=60 "Envelope 2 attack"=7500 "Envelope 2 sustain"=1 "Amp attack"=7000 "Amp release"=50 "Gain"=-10
clip riser 29-32 notes "1 . . . | . . . . | . . . . | . . . ." octave=4
```

End the note where the next section starts, so the riser stops on the downbeat. The presets
`Noise riser` (4 s, with pitched saws), `Noise downlifter` (the fall after a drop starts),
`White noise sweep` (up and down while held) and `Laser zap` are ready made:

```
track set down instrument="Noise downlifter"
clip down 33-34 notes "1 . . . | . . . ." octave=4
```

Other ways to build tension are in topic `arranging`.
