# Before done: balance rules, repeats and what done checks

| Command | Example | Does |
|---|---|---|
| `done "<summary>"` | `done "drop 1: hats down 3 dB"` | Ends your turn and commits the song's files with the summary as the message. It checks the turn first and refuses with a numbered list, the worst first ("What done checks" in this topic). |
| `repeats [<bars>\|<section>\|all]` | `repeats`, `repeats chase` | Lists which bars play what an earlier section already played, without rendering ("Finding repeats" in this topic). |

## Balance rules

These hold in every genre. `done` and `levels` report the number beside each one. You can't hear,
so read the numbers instead of trusting the mix to be fine.

| Rule | The number that shows it |
| --- | --- |
| One thing owns the low end. | `same frequencies` names two tracks that both fill `sub` or `bass` at the same moments, 25% or more of that band each, for about 9 seconds. Cut one with eq or duck one with `sidechain`. |
| One thing is the loudest at any moment. | `too loud` names a track 3 dB or more over the kick's hits, a hat less than 9 dB under them, a backing sound over the vocal, or anything but kick and bass with half of all the tracks' energy. Turn it down or thin it. |
| The sound gets fuller and thinner between sections. | The `fullness` line in `levels`: how many tracks play and how far the level moves across the bars. The same count all the way through means the song stands still. |
| Only the kick and the bass go under 60 Hz. | `rumble` names any other track with energy down there. Cut it: `eq <track> add lowcut 80Hz`. |

To say what a track does when the sound can't, use `track set <t> job=`: `kick`, `drum`, `hat`,
`bass`, `vocal`, `lead` or `pad` (`none` works it out from the sound; a name with `vocal` or `vox`
in it counts as a vocal). `done` doesn't count effects: an effect that changes none of these
numbers gains nothing, and a track with no effect is fine when the numbers are.

## What done checks

A turn that only changed tracks is checked for those tracks: `too loud` and `same frequencies` on
them, and their key. A turn that built at least half of the tracks the song plays answers for the
whole song. It needs a render of the whole song with stems, newer than your last change:
`levels render=all`.

Lines in the numbered list keep `done` from going through until they are gone:

| Line | It means | Fix |
| --- | --- | --- |
| `only repeats` | Every track plays the same 1, 2, 4 or 8 bars for more than 16 bars, or under 20% of the bars are new. A bar that the render plays 1.5 dB louder or softer, or 12% brighter or darker, than the bar it repeats counts as changed. | The line names bars and commands: a new ending, a track that leaves, an octave, a fill, a ramp. |
| `silent` | More than 2 bars in a row with nothing in them. | Write something into them, or cut them. |
| `too much low end`, `dull top end`, `thin mids`, `too bright`, `too much mid`, `thin low end` | A band is 3 dB or more outside what the genre's reference tracks measured. | The line names the tracks that hold the band and the dB to move. |
| `mono` | Left and right are the same with three or more tracks beside kick and bass. | Pan two apart, give one a chorus or a stereo reverb. |
| `no drums`, `no bass` | The genre file has them and no track plays them. | Add them, or write "no drums" and why in the summary. |
| `asked for` | The user's first message names an instrument no track plays, or a length the song is more than 15% away from. | Add it or set `song bars=`; a missing instrument can be named in the summary instead. |

Lines after "fix these too" stop `done` once each. Fix them, or say why in the summary; the next
`done` goes through unless it finds a new kind of line, and lists them as still unresolved: `no change` (more than 16 bars with the same
level, brightness and tracks), `build doesn't rise`, `drop not bigger`, `rumble`,
`part never changes` (a track that isn't drums plays its bars six times over or more with nothing
automated on it), the same band lines when 1 to 3 dB outside, and `asked for` when a named
instrument plays in under a third of the bars.

A `done` that goes through still lists what is left, what it found of the user's first message
and notes such as a long song with no automation. Read them: going through isn't the same as good.
A genre file can change the limits in `[checks]` (topic `genres`).

## Finding repeats

`repeats` compares what each track plays, bar by bar, against every earlier part of the song. It
reads the song only, so it needs no render. Run it before `done` on a song that has `clip copy` in
it, because a copied section doesn't sound wrong in a report.

This checks repetition inside the current song, not resemblance to other songs. Use it to find
accidental duplication; keep a recurring hook, ostinato or groove when it serves the music.
Zero repeats is not a creative goal. Transposing, changing octaves or deleting notes can develop
a motif, but passing this check does not establish a distinct melodic rhythm or musical identity.

```
chase (33-48): 16 of 16 bars repeat trail + ruins (9-24) on 8 of 8 tracks: marimba, kalimba, bass, pizz, flute, bobobo, chops, shaker
clearing (49-56): 8 of 8 bars repeat trail (9-16) on 3 of 3 tracks: marimba, kalimba, bass
ruins (17-24): nothing repeats an earlier section
32 of 56 bars repeat an earlier section on most tracks
```

- Each line names the earlier place and how many of the tracks that sound in the section repeat
  it. `on 1 of 10 tracks: shaker` is a shaker pattern coming back, not a copied section. A part
  that repeats a different earlier place gets an `also` line.
- Notes count as the pitch, place and length they play; a velocity change alone doesn't make a part
  different. Audio clips and step hits count as the sample and where in it they start.
- A song or stretch of bars with no section is cut in 8-bar blocks.
- One clip that plays over both places doesn't count. A track that plays one sample through most of
  the song in long clips is left out.
- A section where every track loops every 1, 2, 4 or 8 bars gets one extra line, like
  `verse (9-16): every track loops every 2 bars`.
