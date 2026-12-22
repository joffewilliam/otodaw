# Chords: write them by name, and check what the tracks play together

<!-- test-setup: clip remove lead 9-16 -->
<!-- test-setup: clip lead 9-12 notes "5 . 6 5 | 3 . 4 5 | 2 . 3 . | 7, . 1 ." octave=4 -->
<!-- test-skip: notes closer than a 4th are held below C3 :: a line of the report, not a command -->

`chords` writes a row of chords as one part. It picks all the voices together: notes two chords
share are held, the others go to the nearest note, a 7th falls, a leading note rises, and low
notes are spread. `harmony` reads the whole song back: the chord of every bar and where two
tracks rub. Why a progression works is in topic `theory`.

## Write chords

```
chords pad 9-16 "Am9 | Fmaj7 | C/E . . G | E7b9"      names; a short text repeats over the bars
chords keys 9-16 "i7 | iv7 | bVII9 | V7/iv" style=shell rhythm="- x . - x . - x"
```

| In the text | Means |
|---|---|
| `\|` | The next bar. The chords in a bar share it evenly. |
| `.` | Hold the chord before it: `C/E . . G` is three beats and one. |
| `-` | Silence. |
| `Am7`, `F#m7b5`, `Bbmaj9`, `E7#9`, `Dsus4`, `C6/9`, `G7alt`, `G5`, `C/E` | A chord by name. After `/` is the lowest note. |
| `i`, `IV`, `V7`, `iiø7`, `viio7` | A chord on a step of the key. Capital is major, small is minor. It follows the key of its section. |
| `bVI`, `#IV`, `nVI` | Counted from the major scale, as `b3` is in note text. |
| `V7/iv` | The 5 chord of another chord: it pulls to `iv`. `IV/3` puts the chord's 3rd lowest. |

| Option | Does |
|---|---|
| `style=close` | All voices within about an octave. This is the default. |
| `style=open` | Spread over more than an octave: strings, pads. |
| `style=root` | The root lowest in every chord: a part with no bass under it. |
| `style=shell` | Root, 3rd and 7th only: leaves room for a busy band. |
| `style=power` | Roots and 5ths: distorted guitar. |
| `voices=5` | 2 to 6 voices. With too few for the chord, the 5th goes first. |
| `range=E3-E5` | Where the voices may go. Give each part a range of its own. |
| `rhythm="x . . x . . x -"` | `x` strikes, `.` holds, `-` rests, `xv70` sets how hard. Bars go between `\|`. |
| `vel=70` | How hard; beat 1 and the top voice are a little louder. |
| `sample=<name>` | On a track with no instrument: the sample that plays the notes. |

The result is an ordinary note clip. Make it yours: move a voice with `roll`, add a passing note
in the top voice, leave a chord out. The bass is a part of its own, with the root or the note
after the `/`.

## Check the harmony

```
harmony                     every bar of the song
harmony 9-16                or bars, or a section
```

The reply names each bar's chord and its place in the key, then what to look at:

| Line | Fix |
|---|---|
| `lead and pad clash in bars 9, 11: at 9:1 lead holds F5 against E4 on pad (chord Am); E5 or A5 fits` | Move the note (`roll lead 9 set 3 note=E5`), let it step on within a beat, or change the chord to one that holds it. |
| `notes closer than a 4th are held below C3` | Spread them to a 5th or an octave, or move the upper one up. |
| `keys swings and bass plays the same steps straight` | Give both the same `swing=`. |

Passing notes, a 7th beside its root and a b9 over its root are not clashes. `harmony` can't read
audio clips: check a loop's key with `measure`.

`levels` and `done` print these as `clashing notes`, `muddy low notes` and `two grooves`. They also
print `same chords all song` when three to five chords of the key go round from start to end: give
a section its own chords, or change one or two (topic `theory`, "Leave the key on purpose"). Each can
be right: a rub that is the point of the bar stays, and the next `done` goes through.

## Fit a line to the chords

```
roll lead 9 fit all               notes on a beat go to the nearest note of the chord under them
roll lead 9 steps all by=1        the same shape one scale step higher, in the key
roll lead 9 stretch all by=0.5    twice as fast
```

`fit` leaves short notes and notes between beats alone, so the line still passes between chords.
Use it to carry a hook over new chords. A tension you want on a beat goes back with `roll ... set`.
