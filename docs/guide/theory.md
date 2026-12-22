# Theory: chords, progressions, voice leading and melody

Read this before you write notes. Note text is in topic `notes`; the examples are in A minor only
because it has no sharps or flats. Choose this song's key and chords for its feel and its lead sound:
A minor with Am, F, C, G is what every song gets when nobody chooses.
`chords <track> <bars> "<chords>"` writes chords by name with the voice leading done (topic
`chords`).

## Chords from the scale

A chord on a degree is that degree, the one two above it and the one four above it: `1 3 5`,
`4 6 1'`. Written as voices, each note is a line of its own (`;` between voices).

| Degree | In a major key | In a minor key |
|---|---|---|
| 1 | major: rest, home | minor: rest, home |
| 2 | minor: moves away, leads to 5 | diminished: tense, leads to 5 |
| 3 | minor: a softer 1 | major: bright, the relative major |
| 4 | major: moves away | minor: moves away |
| 5 | major: pulls back to 1 | minor: a weak pull. With `n7` it is major and pulls hard |
| 6 | minor: a darker 1 | major: lifts, moves away |
| 7 | diminished: pulls to 1 | major: leads to 3, or steps up to 1 |

## Progressions

A progression leaves home, moves away and comes back. Where a phrase ends decides how it feels:

| Ending | Feels |
|---|---|
| 5 to 1 | Closed. Use it at the end of a section. |
| On 5 | Open: the listener waits for more. Use it at the end of a first phrase or a build. |
| 4 to 1 | A soft close. |
| 5 to 6 | A surprise: the close is put off. |

| Mood | Major key | Minor key |
|---|---|---|
| Open, bright | 1 5 6 4 | 3 7 1 6 |
| Wistful | 6 4 1 5 | 1 6 3 7 |
| Driving, heroic | 1 4 5 5 | 1 6 7 1, 1 3 7 4 |
| Dark, dramatic | 6 5 4 5 | 1 7 6 5 (the 5 with `n7`) |
| Smooth | 2 5 1 6 | 4 7 3 6 |

These are the common ones. A song made only of them sounds like many others: change at least one
chord of the hook's progression (see "Leave the key on purpose"), or start from the bass line or the
melody and find the chords that hold it.

- One chord a bar, or one for two bars, is usual. Change faster in the last bar of a phrase.
- One progression looped for the whole song is a loop. Give another section its own: start it
  on 4 or 6 instead of 1, or keep the chords and change the last two.
- Hold one chord through a break, and let the bass stay on 1 while the chords change over it.
- A raised key for the last section lifts it: `section last 49-64 key="B minor"`.

## Voice leading

Each voice goes to the nearest note of the next chord. A note that two chords share is held, and
a held note continues across the bar line with `.`:

```
clip pad 9-12 notes "1 . . . | . . . . | 7, . . . | . . . . ; 3 . . . | . . . . | . . . . | 2 . . . ; 5 . . . | 6 . . . | 5 . . . | 4 . . ." octave=4
clip bass 9-12 notes "1 . . . | 6, . . . | 3 . . . | 7, . . ." octave=2
```

This is Am, F, C, G. The low voice holds A for two bars and G for two, the middle voice holds C
for three bars, and the top voice moves by step. The bass has the roots. Typed as `1 3 5`,
`6, 1 3`, `3 5 7`, `7, 2 4`, the same chords jump as blocks and every note starts again in
every bar.

- Keep the top voice a small tune of its own: steps, and one direction for a while.
- Move the bass against the top voice where the chords allow it: when one rises, the other falls.
- A raised 7th (`n7` in a minor key) goes up to `1`. The 7th of a chord goes down a step.
- Put a chord's 3rd in the bass to turn jumping roots into a line: under 1, 5, 4, 1 in a major
  key the bass can play `1 . 7, . | 6, . 5, .`, where `7,` and `6,` are the 3rds of their chords.
- Below C3, keep to octaves and fifths. Thirds and seconds go above it.

## Colour

| Colour | How | Example |
|---|---|---|
| 7th chord | A fourth voice, the 7th above the root | Am7 is `1 3 5 7`; Fmaj7 is `6, 1 3 5` |
| 9th | The 2nd above the root, an octave up, on top | Am9: add `2'` |
| Suspension | Hold the 4th where the 3rd belongs, then step down to it | `4 . 3 .` in one voice |
| Pedal | The bass holds `1` (or `5`) while the chords change | Intros, builds |
| Raised 7th in minor | The 5 chord becomes major | `5 n7 2'` (E major in A minor) |
| Major 4 in minor | A brighter 4 chord | `4 n6 1'` (D major in A minor) |
| `b7` chord in major | A rock and film colour | `b7 2 4` |

Use colour where it means something: one suspension at the end of a phrase is heard, one in
every bar is not.

## Leave the key on purpose

Each of these takes one or two notes from outside the key and gives them somewhere to go.

| Move | Write | Why it holds |
|---|---|---|
| Borrow from the other mode | `chords pad 9-12 "I | iv | bVI | bVII"` in a major key | The b6 and b7 step down or up to `1` and `5` |
| Pull to a chord that is not home | `V7/iv`, `V7/ii` before that chord | Its raised note rises into the next root |
| Slide in from a semitone above | `bII7` before `i`, or `bII` in a minor key | Every voice falls a step |
| Same shape, new root | `Fm9 | Abm9 | Bm9 | Dm9` | The shape is the thread, not the key: deep house, ambient, film |
| Roots a 3rd apart | `C | Ab | E | C` | Two chords share a note: hold it on top |
| One bass note, changing chords | `Am | F/A | E/A | Am` | The bass is home while the top leaves |

Notes outside the key and clashes are reported once. When you mean them, they stay.

## Scales

The key can be any of these: `song key="D dorian"`, or `section <name> key=` for one section.

| Feel | Scales |
|---|---|
| Bright, floating | `lydian`, `major pentatonic`, `lydian dominant` |
| Rolling, bluesy | `mixolydian`, `blues`, `major blues` |
| Cool, dark but moving | `dorian`, `melodic minor`, `minor pentatonic` |
| Heavy, threatening | `phrygian`, `phrygian dominant`, `locrian`, `neapolitan minor` |
| Dramatic | `harmonic minor`, `hungarian minor`, `double harmonic`, `harmonic major` |
| No home | `whole tone`, `diminished`, `altered` |
| Sparse | `hirajoshi`, `in sen` |

A scale is heard when its own note is heard: the raised 6 of dorian, the b2 of phrygian, the #4 of
lydian. Put that note in the hook or in a chord, or the key sounds like plain major or minor.

## Melody

1. **Rhythm first.** Decide where the idea starts, where it rests and which note is long. An idea
   that fills every step has no shape.
2. **Chord notes on strong beats.** Beats 1 and 3 carry a note of the chord under them. The
   notes between pass by step from one chord note to the next.
3. **Steps, with a few leaps.** After a leap, step back the other way. Keep a phrase inside an
   octave or a little more.
4. **One peak.** The highest note comes once, near the end of the phrase or the section.
5. **Question and answer.** The first phrase ends away from `1` (on `2`, `5` or `7`), the second
   ends on `1`.
6. **Breathe.** A phrase ends with a longer note and a rest.

Ways to develop an idea, instead of copying it:

| Way | What changes |
|---|---|
| Sequence | The same shape, started one step higher or lower |
| New ending | The first half stays, the last notes change |
| Rhythm kept, pitches changed | The listener still knows it |
| Shortened | Only its first three or four notes, repeated |
| Stretched | The same notes at twice the length, for an ending |
| Octave | The whole idea an octave up for the biggest section |

```
clip lead 9-16 notes "5 . 3 5 6 . 5 . | 3 . 1 . - - 1 2 | 3 . 5 . 7 . 5 . | 4 . 2 . . . - - | 5 . 3 5 6 . 5 . | 3 . 1 . - - 6 1' | 2' . 7 . 4 . 2 . | 1 . . . . . - -" octave=4
```

Over Am, F, C, G, then Am, F, G, Am. Bars 1 to 4 ask and end on `2`, away from home. Bars 5 and 6
repeat the start with a new ending that climbs to the only high `2'`, and bar 8 comes home to
`1`. Every bar starts on a note of its chord. How the notes are played (length, velocity, the
swell of the phrase) is in topic `performance`.

## Check

`harmony` names the chord all the tracks make in each bar and lists clashes (topic `chords`).
A line about notes outside the key is in topic `key`. Notes you raise on purpose (`n7`, `n6`)
can stay. No check tells you whether a tune is good: read each phrase against the six points
above before you move on.
