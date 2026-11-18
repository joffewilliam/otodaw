# Writing parts that develop

A part that plays the same bars all the way through is a loop. A part develops when a listener
hears something they know come back changed. Note text is in topic `notes`; these examples are in
A minor and show technique, so write your own notes. Which chords and why is in topic `theory`,
which track plays what in topic `orchestration`, and how the notes are played in topic
`performance`.

<!-- test-setup: track set drum_kit instrument="Drum machine kit" -->

## Hook: motif, variation, answer

1. **Motif**: one or two bars with a rhythm of its own. Decide the rhythm first (where it starts,
   where it rests, which note is long), then the pitches. Leave rests: a hook that fills every
   step has no shape.
2. **Variation**: play it again and change the ending, one interval, or the last note's length.
3. **Answer**: a phrase that replies, usually ending on the key note (`1`) or a chord note where
   the motif ended away from it.
4. Later sections change it again: an octave up for the last chorus, a new ending, a second
   voice a third above, half the notes left out in a break.

```
clip lead 9-12 notes "- 5 - 5 3 - 1 - - - 2 . 3 . . . | - 5 - 5 3 - 1 - - - 2 . 1 . . . | - 5 - 5 3 - 1 - - - 2 . 3 . 5 . | 6 . 5 . 3 . 2 . 1 . . . - - - -" octave=4
```

Bars 1 and 2 are motif and variation, bar 3 lifts the ending, bar 4 answers and comes home. Don't
copy this 4-bar clip across 32 bars: write the next 4 bars as a new variation.

- Keep a melody mostly within an octave and move by step, with one or two leaps. After a leap,
  step back the other way.
- Put the highest note once, near the end of the phrase or the section.
- A second voice plays where the lead rests, in another register or on another sound.

## Chords and voice leading

Voices are separated with `;`. Each voice is a line of its own that moves as little as it can
from chord to chord: keep the notes two chords share, move the others by step.

```
clip pad 9-16 notes "1 . . . | 1 . . . | 1 . . . | 7, . . . ; 3 . . . | 4 . . . | 3 . . . | 2 . . . ; 5 . . . | 6 . . . | 5 . . . | 5 . . ." octave=4
```

This is Am, F, Am, G: the top two voices move by one step and the low voice holds. Stacking every
chord from its root (`1 3 5`, then `6, 1 3`) makes all voices jump together and sounds like
blocks.

- Keep chords between C3 and C5. Below C3 close chords are mud; the bass has that register.
- Change how the chords are played between sections: held in the verse, short stabs or an
  arpeggio in the chorus (`roll <track> <bar> arp all`, topic `roll`; or `track arp`, topic
  `layers`).
- A 7th or 9th on one chord (`7` or `2'` as a fourth voice) adds colour without a new progression.

## Bass

- The bass plays the chord's root on the strong beats and moves between roots with the fifth, the
  octave or a step.
- Lock it with the kick: either on the kick's hits, or in the gaps between them. Under a kick on
  every beat, an off-beat bass (`- - 1 -` on each beat) leaves the kick room; so does
  `sidechain bass from kick`.
- One octave only, 1 or 2. No chords in the bass.
- Vary the last bar of each 4 or 8: a run up to the next root, an octave jump, a rest.

```
clip bass 9-12 notes "1 - - 1 - - 1 - - 1 - - 1 - 3 5 | 6, - - 6, - - 6, - - 6, - - 6, - 1 3 | 1 - - 1 - - 1 - - 1 - - 1 - 1' - | 7, - - 7, - - 7, - - 7, - 7, 2 - 5, 7," octave=2
```

## Drums

- **Velocity**: no drummer hits every hat the same. Accent the beat and soften what is between:
  `x@100 x@45 x@70 x@45` in a row of a named pattern (topic `named_patterns`),
  `1v100 1v45 1v70 1v45` in notes. A one-line `pattern` has no velocities.
- **Ghost notes**: quiet snare hits (velocity 25 to 45) just before or after the main ones give
  the groove movement.
- **Swing**: `swing=54` to `62` delays every second step. Use one value for all drum and bass
  parts of a section.
- **Fills**: change the last bar, or the last two beats, before a new section: a snare run, toms
  going down, or the kick left out. Write the fill as its own clip or pattern over those beats.
  Drums that play the same 1 or 2 bars for more than 8 bars get the line `repeating drums`.
- **Change between sections**: add the open hat, move from closed hat to ride, halve or double the
  hat rate, drop the kick for a break.

```
pattern new groove swing=56
pattern row groove kick sample=kick "x - - - x - - - x - - - x - - -"
pattern row groove snare sample=snare "- - - - x - - x@30 - x@35 - - x - - -"
pattern row groove hat sample=hat "(x@100 x@45 x@70 x@45)*4"
pattern place groove 17 times=7
pattern clone groove fill
pattern row fill snare "- - - - x - - x@40 x@60 - x@70 x@80 x@90 x@100 x@110 x"
pattern row fill kick "x - - - x - - - - - - - - - - -"
pattern place fill 24
```

Bars 17 to 23 play the groove; bar 24 plays the fill with the kick left out of its second half.

A drum kit instrument takes the same ideas as notes (topic `notes`, "Drum kit keys").

## Make it less like a machine

- `accent="1 .6 .8 .6"` on a clip or a track scales the velocity step by step.
- `roll <track> <bar> humanize all time=0.02 vel=8 seed=3` moves starts and velocities a little.
  Use it on keys, strings, guitars and hand percussion, not on kick or bass in electronic styles.
- `roll <track> <bar> strum all by=0.03 dir=up` spreads the notes of each chord like a hand does.
- Write velocities into phrases: louder towards the top note, softer on the way down.

## Registers

Give each part its own range, and write it down before the notes:

| Part | Range |
|---|---|
| Sub or bass | octave 1 to 2 (below C3) |
| Chords, pads | octave 3 to 4 |
| Lead, hook | octave 4 to 5 |
| Bells, sparkle, high strings | octave 5 to 6 |

Two parts in one range mask each other: move one up or down an octave, or let them take turns.
