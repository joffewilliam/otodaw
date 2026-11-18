# Performance: note length, phrasing, velocity and timing

The same notes sound typed in or played, and the difference is here: how long each note lasts,
how the notes of a phrase join, how loud each one is, and whether the sound can speak that fast.
Read the sound's row first (`instruments <words>`): its attack, and `sustains` or `fades out`.

<!-- test-setup: clip remove strings 25-32 -->
<!-- test-setup: clip remove keys 9-16 -->
<!-- test-setup: track add trumpet -->
<!-- test-setup: track set trumpet instrument="Trumpet" -->
<!-- test-setup: track add pizz -->
<!-- test-setup: track set pizz instrument="Pizzicato strings" -->

## A sound that holds plays phrases

Strings, brass, woodwinds, organ, choir and pads hold a note for as long as it is written. A
player joins the notes of a phrase, and stops only to breathe or to lift the bow.

```text
typed in   "1 . . - | 6, . . - | 3 . . - | 7, . . -"     one note a bar, a gap at every bar line
played     "1 . . . | . . 7, 1 | 3 . . . | 2 . . -"      a 4-bar phrase with one breath at its end
```

- **Hold over the bar line.** A bar that starts with `.` carries the note on. When the next
  chord keeps a note, hold it.
- **Let the notes touch.** Inside a phrase, a note lasts until the next one starts. A rest is a
  breath: put it where the phrase ends, every 2, 4 or 8 bars.
- **Move inside the bar.** A held part that only changes on bar lines sounds like an organ
  stop. Give it a passing note, or a move on beat 3 or 4 that leads into the next bar.
- **Wind and brass players breathe.** A phrase for flute, trumpet or horn lasts 4 to 8 seconds,
  then rests for a beat or more.

```
clip strings 25-28 notes "1 . . . | . . 7, 1 | 3 . . . | 2 . . -" octave=4
roll strings 25 legato all
```

`roll <track> <bar> legato all` makes each note of a clip last until the next one starts.

## Shape the phrase

A phrase grows to its peak and falls back. How to write that depends on the sound:

| Sound | What shapes the phrase |
|---|---|
| Struck or plucked: piano, guitar, harp, mallets, pizzicato, drums | The velocity of each note |
| Held: strings, brass, woodwinds, choir | Velocity sets the start of each note. The swell is a `volume` lane |
| Organ, harpsichord | Velocity does nothing. The lane, and how many notes sound |
| Synth | Velocity, when the sound answers it (`"Velocity to cutoff"`). A filter lane, or a mod wheel lane on a mod slot (topic `synth`) |

```
automate strings volume 25:-11 27:-4 28.9:-10
```

The lane is the fader in dB: write the track's mix level at the peak and 4 to 8 dB less at the
ends. A long note that should grow gets a lane of its own: `automate strings volume 29:-14~0.4 32:-5`.

## Velocity

No player hits two notes alike. Velocity is how hard a note is played; on most sounds it also
changes the tone.

- **Accents follow the beat**: strongest on beat 1, then beat 3, softer between.
- **A phrase rises and falls**: louder towards its top note, softer on the way down.
- **Bars differ**: the second time is never the first again. Change the accents or the peak.
- **Use the range**: 40 to 70 is soft, 70 to 100 normal, 100 to 127 loud. A part that stays
  within 3 steps of one number is flat, and so is one number for a whole bar that rises bar by
  bar.

```
clip keys 9-10 notes "1v74 3v56 5v62 3v54 1'v96 5v60 3v66 5v56 | 6,v78 1v56 3v64 1v52 6v92 3v58 1v62 3v50" octave=4
track set pizz accent="1 .6 .8 .6"
roll keys 9 humanize all time=0.02 vel=8 seed=3
```

- `accent=` on a clip or a track scales the velocities step by step, so a repeated figure gets
  strong and weak notes without a `v` on each.
- `humanize` moves starts and velocities a little. Use it on piano, guitar, strings, winds and
  hand percussion. Leave the kick and the bass of an electronic song on the grid.
- Drum velocities and ghost notes are in topic `writing`.

## Note length against attack

A sound needs its attack time to reach its level. A note shorter than that is over before it is
heard: a run of them is a quiet blur. One step lasts:

| Tempo | Eighth | Sixteenth |
|---|---|---|
| 90 BPM | 333 ms | 167 ms |
| 120 BPM | 250 ms | 125 ms |
| 140 BPM | 214 ms | 107 ms |
| 170 BPM | 176 ms | 88 ms |

Write notes at least twice as long as the attack for a clear start.

| Attack | Sounds (read the row: the numbers are measured) | Can play |
|---|---|---|
| Under 20 ms | Piano, harp, guitars, mallets, trumpet, most synth plucks and basses | Any figure |
| 20 to 60 ms | Pizzicato strings, cello, string section, oboe, bassoon, saxes, brass section | Eighths at any tempo, sixteenths up to about 100 BPM |
| 60 to 150 ms | Violins, violas, cellos, flute, trombone, French horn, tuba, tremolo strings | Quarters and longer, eighths in a slow song |
| Over 150 ms | Clarinet, choirs, slow pads | Long notes only |

- A fast figure goes to a sound with a short attack. Search for one:
  `instruments strings short fast attack`. The app has no short bowed strings: use
  `Pizzicato strings`, or a short synth pluck under the strings.
- To keep a slow sound, write its line in longer notes and give the fast figure to another
  track.
- A recording has an `"Attack"` and a `"Release"` control (`fx <t> show instrument`). A longer
  release lets notes ring into each other; a shorter one separates them.

```
clip pizz 25-26 notes "1v100 1v60 3v80 1v60 5v104 3v62 1v84 3v60 | 6,v100 6,v60 1v80 6,v60 3v104 1v62 6,v84 1v60" octave=3
```

## Short notes

A short note is written with rests after it. `1 - - -` in a bar of 16 steps is a sixteenth;
`1 . - -` is an eighth. A sound that fades (piano, pizzicato) rings past the written end, so the
length matters less than on a sound that holds.

```
clip trumpet 29-30 notes "5v112 - 5v80 5v84 1'v118 . . - | 7v100 - 7v76 7v80 5v110 . . -" octave=4
```

Two short notes and a long one: the long note is the accent, and the rest after it is the breath.

## Timing

- Real players are a little early or late: `humanize ... time=0.02` (beats).
- A chord on guitar, harp or piano can be spread from low to high:
  `roll <track> <bar> strum all by=0.03 dir=up` (topic `roll`).
- `swing=` delays every second step (topic `notes`). Use one value for all parts of a section.

## Lines

`done` and `levels` read the written notes. Each of these stops `done` once:

| Line | It means | Fix |
|---|---|---|
| `restarts every bar` | A sound that holds plays one long note a bar, each stopping at the bar line, for 8 bars or more, with no lane on its level. | Write phrases: hold over bar lines, add moving notes, `roll <t> <bar> legato all`, and a `volume` lane for each phrase. |
| `flat velocity` | A recorded instrument plays 16 notes or more over 8 bars at one velocity, or at one velocity a bar. Or every pitched track of the song, synths too, plays at one velocity. | Velocities by beat and phrase, `accent=`, `humanize`; on a synth also `"Velocity to cutoff"`. |
| `slow attack` | 8 notes in a row, or more, shorter than 1.25 times the sound's attack. | Another sound for the figure, or longer notes. |

Drums, plucked and struck sounds and arpeggiator tracks are not judged for `restarts every bar`.
