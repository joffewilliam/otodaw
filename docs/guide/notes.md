# Note text: degrees, chords, velocity, swing, drum kit keys

`clip <track> <bars> <sample> notes "<text>"` places a note clip (topic `clips`). To change single
notes, use `roll` (topic `roll`).

## Note text

A note clip's `notes` are scale degrees, one token a step, `|` between bars. They read against the clip's `key=`, else the key of the section the clip starts in, else the song key.

| Token | Means |
|---|---|
| `5` | the 5th of the scale in the clip's octave (`octave=`, 1 by default) |
| `5'`, `5,` | an octave up, an octave down (`5''` two up) |
| `b3`, `#4` | a degree of the major scale lowered or raised a semitone |
| `n3` | the major scale's 3rd, as it is (a note outside a minor key) |
| `.` | hold the note one more step |
| `-` | rest |
| `5v90` | velocity 90 (1 to 127; no `v` is 127). The clip's `vel=` scales it: `vel=100`, or a share of full, `vel=50%` or `vel=0.5` |
| `5p-40` | pan: -100 (left) to 100 (right); no `p` is centred. A balance like a track's: the far side keeps its level, the near side drops to 1 - \|pan\| |
| `5c15` | fine pitch in cents: -100 to 100; no `c` is in tune |
| `5r64` | release velocity 1 to 127, the velocity of the note off (MIDI, VST3, CLAP); no `r` is the default, 0, as before the mark existed |
| `5m` | muted: kept in the text, not played |
| `~5` | slide: the note before glides into it without a new attack, even with gaps or no `glide=` (60 ms then) |
| `;` | starts another voice: the voices play at once and have the same number of bars (chords) |

Write a repeated figure as a repeat instead of typing every step: `(#2 -)*8` is `#2 -` eight
times (16 steps), `-*4` is four rests, and a group of whole bars repeats as bars:
`(1 . 3 . | 5 . . .)*2` is four bars. Groups may hold groups. The song keeps the written-out text.

Each bar of the text spans the song bar it lands on, at that bar's length: the text's first bar is
the bar the clip starts in, its second bar the next song bar, and so on (time signatures: topic
`song`). A bar takes any step count that divides its length at 48 a beat, so a note can start and
end on a 1/48 beat:

| Signature | Steps a bar |
|---|---|
| 4/4 | 1, 2, 3, 4, 6, 8, 12, 16, 24, 32, 48, 64, 96 or 192 |
| 3/4 | 1, 2, 3, 4, 6, 8, 9, 12, 16, 18, 24, 36, 48, 72 or 144 |
| 5/4 | 1, 2, 3, 4, 5, 6, 8, 10, 12, 15, 16, 20, 24, 30, 40, 48, 60, 80, 120 or 240 |
| 7/8 | 1, 2, 3, 4, 6, 7, 8, 12, 14, 21, 24, 28, 42, 56, 84 or 168 |

A wrong count is refused with the counts that bar takes and its signature. A clip that starts
after beat 1 keeps that offset: each bar of its text starts that far into its song bar. A text
shorter than the clip repeats, and each pass lands on the song bars after the pass before it. A
pass over bars of another length spreads each bar over the bar it lands on, so a note keeps its
place as a share of its bar. The note parts of a named pattern stay 4 beats a bar.

A song saved before note text followed the signature can have a 4/4 count (such as 32) in a bar it
doesn't divide. It still loads and plays: each step starts on the nearest 1/48 beat. `notes=`
needs a count that fits, and `roll` and the piano roll write such a bar again with one. A
`signature` change or a clip edit that would leave a note clip's bar with a count that neither
divides it nor is a 4/4 count is refused.

Marks combine in this order: `~b3'v90p-40c15r64m`. A `+` may come before a pan or
fine pitch (`p+40`); 0 is the same as no mark and is written without it (`r` has no 0: no mark is
the default). Text written before the
marks existed reads and plays as it always did. A plugin instrument gets pan and
fine pitch as note expressions (pan and tuning). A plugin instrument gets the
release velocity as the velocity of the note off; the built-in instruments ignore it, and
`export midi` writes it as the note off velocity.

`clip split` on a note clip needs a place on its 1/12-beat grid (1/48 for text with marks). A place is kept
to a millionth of a beat, so a third (`1.333333`) or a sixth (`1.166667`) of a beat counts as on the grid.

## Swing, accents and keys on note clips

`swing=` and `accent=` go on a note clip or on its track (`track set <track> swing=58`). A clip's value beats its track's.

- `swing=` is a percent from 50 to 80, as in patterns: 50 is straight, 66.7 is triplet, and every second step of a bar plays later. The step is the bar's own cell: a bar of 16 cells swings 16ths, a bar of 8 cells swings 8ths. A note that ends on a late step ends later too.
- `accent=` is a list of velocity scales from 0 to 2, one a step (`accent="1 .6 .8 .6"`). The list repeats and starts over at each bar. It scales velocities typed on notes too, the result stays in 1 to 127, and the clip's `vel=` applies after it.
- `swing=none` and `accent=none` clear the value. On a clip that means following the track again. To play one clip plain under a swung or accented track, use `swing=50` or `accent=1` on the clip.
- `key="E major"` on a clip, or on a section (`section end 57-64 key="E major"`), sets the key the degrees read against. `key=none` clears it. A clip reads its own key, else the key of the section it starts in, else the song key. A clip plays its whole length in that one key.
- The notes of a pattern (`pattern notes`) stay as the pattern writes them: a track's `swing=` and `accent=` are for its note clips, and a section's `key=` doesn't change them. They read the song key.

## Drum kit keys

A drum kit instrument (`Drum kit`, `Drum machine kit`, `Brush kit`) plays one drum on each key;
`instruments <kit name>` and the line that loads it list them (`C2 Kick, D2 Snare, D#2 Hand clap,
F#2 Closed hi-hat, A#2 Open hi-hat`). Note text is scale degrees, so give the clip
`key="C major" octave=2`: then the degrees are fixed keys in any song key.

The key check skips a track that loads a drum kit, the drum sampler, a percussion instrument or
a synth drum preset (`Synth kick`, `Synth snare`), whatever its name. For a plugin or a synth
sound of your own, give the track a drum name (`drums`, `kick`, `hat`) or put it in a group named
`drums`; under any other name the check reports every clap and hat as a note outside the key.

| Degree | Key | Usual drum |
|---|---|---|
| `1` | C2 | Kick |
| `2` | D2 | Snare |
| `b3` | D#2 | Hand clap |
| `#4` | F#2 | Closed hi-hat |
| `b7` | A#2 | Open hi-hat |
| `#1'` | C#3 | Crash cymbal |
| `b3'` | D#3 | Ride cymbal |

One voice for each drum, `;` between them:

<!-- test-setup: track set drum_kit instrument="Drum machine kit" -->
```
clip drum_kit 9-10 notes "1 - - - 1 - - - 1 - - - 1 - - - ; - - - - 2 - - - - - - - 2 - - 2v40 ; #4v100 #4v45 #4v70 #4v45 #4v100 #4v45 #4v70 #4v45 #4v100 #4v45 #4v70 #4v45 #4v100 #4v45 b7v80 -" key="C major" octave=2
roll drum_kit 9 add 2:4.5 D2 len=0.25 vel=60
```

`roll` takes a key by its name (`D2`), so single hits and fills are easy to add (topic `roll`). A
kit differs from the table: read its own list. A note on a key with no drum is silent.

How to write parts (hooks, chords, bass, drums, swing in use) is in topic `writing`.
