# Patterns: step lines, notes in patterns and pattern clips

<!-- test-setup: track add chops -->
<!-- test-setup: track add lane -->
<!-- test-setup: pattern new verse -->

| Command | Example | Does |
|---|---|---|
| `pattern <track> <bars> <sample> "<steps>" [loop] [gain=] [swing=] [add]` | `pattern chops 25-32 bass "0 1 - 2 . - 8 - \| 0 1 - - 12 . - 3" loop` | Places a repeated pattern from one line ("One line of steps" in this topic). `swing=<50-80>` plays every second step of each bar later. |
| `pattern notes <name> <track> ["<notes>"] [sample=] [octave=1] [remove]` | `pattern notes verse bass "1 . - 5," octave=2` | Gives a track notes in the pattern, or changes them. `remove` takes them out. |
| `pattern clip <name> <track> <bar[-bar]> [loop] [mute] [start=] [beats=]` | `pattern clip verse lane 9-16 loop` | Puts the pattern on the playlist as one block. See "Pattern clips" in this topic. |
| `pattern trim <track> <bar[:beat]> [clip=] [left=] [beats=] [start=] [loop=on\|off]` | `pattern trim lane 9 left=2` | Moves the edges of a pattern clip. |
| `pattern unique <track> <bar[:beat]> [clip=] [name=]` | `pattern unique lane 9` | Gives one pattern clip its own copy of the pattern. |

Named patterns (`pattern new`, `row`, `set`, `place`) are in topic `named_patterns`.

## One line of steps

`pattern <track> <bars> <sample> "<steps>"` places one clip per hit and repeats the steps to fill
the bars. It replaces the track's clips that start in those bars (`add` keeps them).

| Step | Means |
|---|---|
| `x` | the sample |
| `3` | slice 3 of the sample (`bass.3`) |
| `clap2` or `bass_lo.4` | another song sample or slice |
| `x@80`, `3@60p-40`, `clap2@90t7` | a hit with a velocity and marks, as in a named pattern's row (topic `named_patterns`); `x` takes marks with no velocity too (`xp-40`). The velocity adds to `gain=`. |
| `.` | hold the last hit one more step |
| `-` | rest |
| `\|` | end of a bar |

Repeats save counting: `(x - - -)*4` is a bar of 16 steps, `x*4` is `x x x x`, and
`(x - - - | - - x -)*2` is four bars.

A bar has 1, 2, 3, 4, 6, 8, 12, 16, 24 or 48 steps: 4 = quarter notes, 8 = eighths, 16 =
sixteenths, 12 = eighth triplets. With `step=1/8` (or `1/16`, `1/8T`) a pattern can have any
length. `loop` makes a held slice repeat; without it a held slice plays once and then rests.

```
pattern kick 25-40 kick "x - - - - - - - | x - - - - - x -"     kick on 1, extra on bar 2 beat 4
pattern clap 25-40 clap "- - - - x - - -"                        half-time clap on beat 3
pattern hat 25-40 hat "x x x x x x x x" gain=-3                  eighths
pattern hat 41-48 hat "x@110 x@50 x@80p-30 x@50p30"              accents, panned off-beats
pattern chops 32 bass "0 1 2 3 4 5 6 7"                        a fill in bar 32 only
```

The one-shot `pattern <track> <bars> <sample> "<steps>"` spreads each bar of the line over the song bar it lands on, so it follows 3/4, 6/8, 7/8 and signature changes; in a bar that isn't 4 beats long the line may also have as many steps as the signature's top number (7 in 7/8). `step=` is a fixed length in beats and ignores bars.

## Notes in patterns

`pattern notes <name> <track>` gives a track a part in the pattern: note text, as in `notes` on a
clip, one pattern long. A pattern has one part per track. A track with an instrument or a layer
plays its notes on that; any other plain track needs `sample=`, the song sample the notes play.
Without text, the part starts with rests. `octave=` is the octave of degree 1. The notes follow the
pattern's length: `pattern set <name> bars=` cuts them or adds rests.

## Pattern clips

`pattern clip <name> <track> <bar[-bar]>` puts the pattern on the playlist as one block. `<track>`
is only the lane the block sits on: the hits and notes play on the tracks of the pattern's rows and
parts, with those tracks' effects and volume. `mute` on the track of the lane does not mute the
block; `clip set ... mute` does.

```
pattern clip verse lane 17                   one pass of the pattern, at bar 17
pattern clip verse lane 25-32 loop           repeats the pattern to fill bars 25-32
pattern clip verse lane 41 beats=6 start=1   six beats long, from beat 1 of the pattern
pattern trim lane 25 left=2                  the left edge 2 beats later (less than 0: earlier)
pattern trim lane 25:3 beats=3               the right edge: 3 beats long
pattern trim lane 25:3 loop=off              one pass
pattern unique lane 17 name=verse_b          this clip gets its own copy of the pattern
```

An edit of the pattern changes every clip of it. `clip move`, `copy`, `split` and `remove` work on
pattern clips. `clip set ... mute|unmute` works too; other clip keys are refused. Without `loop`, a
clip plays one pass from `start` to the end of the pattern. With `loop`, it starts again at the
start of the pattern. A hit before the left edge does not play; a note held across the left edge
starts there. `pattern remove` refuses a pattern with clips unless you add `clips`.
