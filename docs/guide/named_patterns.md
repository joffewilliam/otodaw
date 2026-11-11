# Named patterns: rows, step marks and placing

| Command | Example | Does |
|---|---|---|
| `pattern new <name> [bars=1] [step=1/16] [swing=50] [from=<pattern>]` | `pattern new beat swing=58` | Starts a named step pattern (the channel rack). |
| `pattern clone <name> <new>`, `pattern rename <old> <new>` | `pattern clone beat beat_b` | Copies a pattern (without its placements), or renames it. |
| `pattern set <name> [bars=] [step=] [swing=] [sig=]` | `pattern set beat swing=62` | Changes the length, the step grid, the swing or the time signature. The placed clips follow. |
| `pattern row <name> <track> ["<steps>"] [sample=] [swing=<50-80>\|none] [remove]` | `pattern row beat kick sample=kick "x - - - x - - - x - - - x - - -"` | Sets one row's steps; a new row needs `sample=`. `swing=` gives the row its own swing in place of the pattern's, `swing=none` makes it follow the pattern again; the steps and the swing are kept when you set only the other. `remove` takes the row out. A repeat is written out: `(x - - -)*4`, `x*4` (topic `patterns`). |
| `pattern place <name> <bar> [times=1]`, `pattern unplace <name> <bar>` | `pattern place beat 1 times=8` | Puts the pattern on the playlist as clips, or takes one placement back. |
| `pattern remove <name> [clips]`, `pattern [list]` | `pattern remove beat clips` | Deletes a pattern (with `clips`, its placed clips too), or lists them. |

The channel rack in the editor edits named patterns.

A pattern is a loop of hits on a step grid: `bars` (1 to 64) long, `step` one of `1/4`, `1/8`,
`1/16`, `1/32` or the triplets `1/4T`, `1/8T`, `1/16T`, `1/32T`. It has rows. A row is a plain
track, the song sample its hits play, and a step line with one token per step (`|` between bars
is allowed and ignored):

| Step | Means |
|---|---|
| `x` | a hit at full velocity (127, 0 dB) |
| `x@80` | a hit at velocity 80 (1 to 127). The velocity is the clip's gain: `20*log10(v/127)` dB. |
| `-` | no hit |
| `x@80p-40t7f800q4` | marks after a hit set its pan, pitch and low-pass filter (below) |

Marks follow the velocity, in the order `p`, `t`, `f`, `q`: `p<percent>`, `t<semitones>`, `f<Hz>` and `q<resonance>`. `p-40` pans the hit 40%
left, `p100` is hard right (-100 to 100, whole numbers). `t7` plays the sample 7 semitones up, `t-3.5`
3.5 down (-24 to 24, up to two decimals). Speed and pitch change together, as on a sampler key, so
a hit pitched up is shorter. A `+` may come before the number (`xp+40`). A mark of 0 is the same
as none and is written without it, so a row with no marks is written exactly as before, and a
song file that has none is byte for byte the same. A rest takes no marks. The placed clip gets
`pan` (-1 to 1) and `pitch` (semitones) in the song file, written only when they are not 0; the
hit's velocity is still the clip's gain.

`f800` plays that hit alone through a low-pass at 800 Hz (a whole number, 20 to 19999; `f20000` is
the same as none). `q4` sets its resonance (0.5 to 12, one decimal, default 0.7) and needs an `f`.
The placed clip gets `filter_hz` and `filter_q`, written only when they are not their defaults; the
clip's sample is built once through the filter (docs/model.md, "Clip filter and row swing"). A step
with no `f` is not filtered, and no other step is changed.

`pattern row ... swing=<50-80>` gives one row its own swing, used instead of the pattern's for that
row (pattern clips and `pattern place` both play it). `swing=none` goes back to the pattern's.

A hit plays until the next hit of its row, or the end of the pattern. `swing` is a percent from 50
(straight) to 80: every second step plays later, so that step sits `swing` percent of the way
through its pair (66.7 is triplet swing). A track has one row per pattern.

`pattern place <name> <bar> [times=]` puts the pattern on the playlist at that bar (and again
every `bars` bars). It adds one plain audio clip per hit; it does not remove what is already
there. The pattern keeps the bars it sits at. Every later `pattern row`, `pattern set` or
`pattern row ... remove` takes the clips of each placement out and makes them again, so all
placements follow the pattern.

- A placed clip the user moved or changed by hand no longer matches what the pattern makes, so
  it stays where it is as a plain clip.
- A placement whose clips are all gone (deleted or moved) is dropped when the pattern changes.
- `pattern set <name> step=` or `bars=` keeps the hits. It fails when a hit would fall off the new grid.
- Time signatures: `sig=3/4` (or `sig=3/4,4/4`, one per bar) gives the pattern its own bar length,
  4/4 when left out. A bar has as many steps as fit its beats: at `1/16`, 16 in 4/4, 12 in 3/4 and
  6/8, 14 in 7/8; at `1/8`, 7 in 7/8. A grid that doesn't fit (`1/4` in 7/8) is refused. Every hit
  sits on the beat its step shows. `pattern place` and the song file check that the song's bars
  under each placement have the pattern's lengths; a `signature` command that would break a
  placement is refused until the pattern is unplaced. `[[patterns]]` writes `sig = ["3/4", ...]`
  only when a bar is not 4/4.
- `track remove` and `sample remove` refuse while a pattern row uses the track or sample;
  `track rename` renames the rows' track.

```
pattern new beat bars=1 swing=58
pattern row beat kick sample=kick "x - - - x - - - x - - - x - - -"
pattern row beat hat sample=hat "- - x@70 - - - x@70 - - - x@70 - - - x@70 -"
pattern place beat 1 times=8
pattern set beat swing=62            # the 8 placements follow
```

In the song file:

```toml
[[patterns]]
name = "beat"
bars = 1
step = "1/16"
swing = 58.0                 # left out at 50
placed = [1, 2, 3, 4]        # left out when empty
rows = [
  { track = "kick", sample = "kick", steps = "x - - - x - - - x - - - x - - -" },
]
```

## When to use step marks

A pattern row's steps take marks after a hit: `x@80p-40t7` is a hit at velocity 80, panned 40 percent left, 7 semitones up (pan -100 to 100, pitch -24 to 24). Use `p` for stereo hat patterns and `t` for tuned drum fills. A hit with no `t` plays the sample at its own pitch.
