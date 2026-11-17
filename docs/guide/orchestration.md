# Orchestration: which track plays what, in every genre

Read this when you plan the tracks and before each section. It holds for a band, an electronic
song and an orchestra alike.

<!-- test-setup: track add violins -->
<!-- test-setup: track set violins instrument="Violins" -->
<!-- test-setup: track add cellos -->
<!-- test-setup: track set cellos instrument="Cellos" -->
<!-- test-setup: track add horns -->
<!-- test-setup: track set horns instrument="French horn" -->
<!-- test-setup: track add basses -->
<!-- test-setup: track set basses instrument="Double bass bowed" -->
<!-- test-setup: track add pizz -->
<!-- test-setup: track set pizz instrument="Pizzicato strings" -->
<!-- test-setup: track add timpani -->
<!-- test-setup: track set timpani instrument="Timpani" -->

## Five jobs

At any moment a listener can follow about this much:

| Job | What it is | How many at once |
|---|---|---|
| Main line | The tune, the vocal, the hook | One |
| Answer | A second line that moves where the main line rests or holds | None or one |
| Harmony | The chords: held, or as a pattern | One part, of two to four voices |
| Bass | The lowest note, one at a time | One |
| Rhythm | Drums, percussion, a repeated short figure | One kit, and at most one pitched figure |

Before you write a section, write down which track has which job in it. A track with no job in a
section does not play there. The same track can change jobs: the strings hold the harmony in the
verse and take the main line in the last section.

## More tracks is not a bigger sound

Ten tracks that start their notes at the same places are one part. The sound gets louder and
thicker, no line stands out, and the levels fight. `done` and `levels` report it as `same rhythm`.

A big section is big because of:

- **Contrast**: the section before it was thin. Keep the full band for one or two sections.
- **Range**: something plays in every register, from the bass to a high part, with no hole and
  no pile-up in the middle.
- **Different rhythms**: long notes, a moving line and a short repeated figure at once.
- **Doubling with a purpose**, as the next heading says.

A song rarely needs more than 8 to 14 tracks. Four to six play in a normal section.

## Doubling

| Doubling | Does | Use |
|---|---|---|
| Unison, another tone | One richer sound: flute on violins, piano on a pluck | The main line in a big section |
| Octave above | Brightness and reach | The main line in the last section |
| Octave below | Weight | A bass line, a low tune |
| Third or sixth above or below | A second voice | A few bars of the main line, not all of it |
| Same chords, same rhythm, same register | Level and blur | Don't |

Double one line at a time. When the tune is doubled, the harmony stays single.

## Spacing

- Wide at the bottom, close at the top: an octave or a fifth between the two lowest notes, then
  thirds higher up. The lowest chord note that isn't the bass stays above C3.
- Leave the main line's register free. A harmony part that sits on the tune's notes covers it:
  move the harmony under it.
- Fill the middle with one harmony part, not three. The middle (C3 to C5) is where a mix clouds.

## What each kind of instrument does well

Read the row of each sound for its range and attack (`instruments <words>`, topic `sounds`).

| Sound | Good at | Poor at |
|---|---|---|
| Violins, String section | Long tunes, held harmony, swells | Fast repeated notes: the attack is slow |
| Cellos, Violas | A warm tune in the middle, moving inner lines | The bass alone: add the double basses |
| Pizzicato strings, Harp | Short figures, fast patterns, a light bass | Held notes: they fade |
| French horn, Tuba, Trombone | Held harmony in the middle, a broad slow tune | Fast figures |
| Trumpet, Brass section | A bright tune, short loud chords, fanfares | Quiet backing: they stand out |
| Flute, Oboe, Clarinet, Piccolo | A solo line over quiet backing, an octave on top of the violins | Being heard through loud brass |
| Choir aah, Choir ooh | Slow held chords | Any fast note |
| Piano, guitars, mallets | Rhythm and harmony at once, clear starts | A note that swells |
| Synth pad | Held harmony, movement by filter | A clear rhythm |
| Synth pluck, arp, short bass | Fast patterns | Long phrases |
| Timpani, low drums | The big beats: a few notes | Constant hits: they cover everything |

The app has no short bowed strings. For a fast string figure use `Pizzicato strings`, or write
it for `Cello` or `String section` in notes of an eighth or longer (topic `performance`).

## Percussion and drums

- In dance, hip-hop, pop and rock, the kick and snare are the loudest hits and the song is built
  on them.
- In orchestral, film and acoustic music, percussion marks the big moments and stays under the
  strings and brass. A kit that measures over the whole orchestra gets the line `drums on top`:
  turn the drums down. Don't raise the orchestra, and don't boost the drums' low end.
- A drum part needs room. Under a busy drum part the other parts play longer notes.

## A section, written out

A slow build of 8 bars for an orchestra in A minor. The plan:

```text
main line   violins    a tune in phrases of 4 bars, octave 5
answer      horns      moves in bars 4 and 8, where the tune holds
harmony     cellos     two voices, held, octave 3
bass        basses     roots, one note a bar or two, octave 1 to 2
rhythm      pizz       a short figure on the off-beats, octave 4
            timpani    bars 4 and 8 only
```

```
clip violins 25-32 notes "5 . . 3 5 . 6 . | . . . . 3 . . . | 6 . . 5 6 . 1' . | 7 . . . . . - - | 5 . . 3 5 . 6 . | 1' . . . 7 . . . | 6 . 7 . 1' . 2' . | 3' . . . . . . ." octave=5
clip horns 25-32 notes "- - - - - - - - | - - - - - - - - | - - - - - - - - | - - 2 . 4 . 5 . | - - - - - - - - | - - - - - - - - | - - - - - - - - | - - 5 . 3 . 1 ." octave=3
clip cellos 25-32 notes "1 . . . | . . . . | 1 . . . | 7, . . . | 1 . . . | . . . . | 1 . . . | . . . . ; 3 . . . | . . . . | 4 . . . | 2 . . . | 3 . . . | . . . . | 4 . . . | 3 . . ." octave=3
clip basses 25-32 notes "1 . . . | 6, . . . | 4, . . . | 5, . . . | 1 . . . | 6, . . . | 4, . . . | 1 . . ." octave=2
clip pizz 25-32 notes "- 1 - 3 - 1 - 3 | - 1 - 3 - 1 - 3 | - 1 - 4 - 1 - 4 | - 7, - 2 - 7, - 2 | - 1 - 3 - 1 - 3 | - 1 - 3 - 1 - 3 | - 1 - 4 - 1 - 4 | - 1 - 3 - 5 - 1'" octave=4
clip timpani 28 notes "- - - - - - 1v70 1v90" octave=2
clip timpani 32 notes "1v100 - - - - - - -" octave=2
```

Each track has a rhythm of its own: a tune that holds a note over the bar line into bar 2, two
bars of answer, held notes, slow roots and off-beats. A next section can be bigger by adding the trumpet an octave over the horns, the
violins an octave higher, and the timpani on every second bar.

## Lines

| Line | Fix |
|---|---|
| `same rhythm` | Give each moment one main line, at most one answer, one harmony part, one bass and one rhythm part. Take the other tracks out of those bars (`clip remove <track> <bars>`), or give them a rhythm of their own. |
| `drums on top` | `track set <drums> vol=<lower>`. Then check that the pitched parts under the drums have a job each. |
| `too loud`, `same frequencies` | Topic `mixing`. Two parts in one register: move one an octave or let them take turns. |
