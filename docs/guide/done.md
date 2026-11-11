# Before done: balance rules, repeats and what done checks

| Command | Example | Does |
|---|---|---|
| `done "<summary>"` | `done "drop 1: hats down 3 dB"` | Ends your turn and commits the song's files with the summary as the message. When more than 40% of the song's bars repeat an earlier section on most tracks, it says so in one line. When this turn added sound to a track that has no active effect, or the last render shows a track you touched too loud, the first `done` stops and lists them; the next `done` in the turn goes through and says what is still unresolved ("Balance rules" in this topic). The same goes for key problems on tracks whose pitch this turn changed, and for a key that was not checked since those changes (topic `key`). |
| `repeats [<bars>\|<section>\|all]` | `repeats`, `repeats chase` | Lists which bars play what an earlier section already played, without rendering ("Finding repeats" in this topic). |

## Balance rules

These hold in every genre. `done` and `levels` report the number beside each one. You can't hear,
so read the numbers instead of trusting the mix to be fine.

| Rule | The number that shows it |
| --- | --- |
| One thing owns the low end. | `same frequencies` names two tracks that both fill `sub` or `bass` at the same moments, 25% or more of that band each, for about 9 seconds. Cut one with eq or duck one with `sidechain`. |
| One thing is the loudest at any moment. | `too loud` names a track 3 dB or more over the kick's hits, a hat less than 9 dB under them, a backing sound over the vocal, or anything but kick and bass with half of all the tracks' energy. Turn it down or thin it. |
| The sound gets fuller and thinner between sections. | The `fullness` line in `levels`: how many tracks play and how far the level moves across the bars. The same count all the way through means the song stands still. |
| Every sound gets treated. | `done` lists each track you added sound to that has no active effect. A bypassed effect, a level trim, an effect on a group or a send doesn't count. |

To say what a track does when the sound can't, use `track set <t> job=`: `kick`, `drum`, `hat`,
`bass`, `vocal`, `lead` or `pad` (`none` works it out from the sound; a name with `vocal` or `vox`
in it counts as a vocal). To say a track has no effects on purpose, such as a lo-fi sample, use
`track set <t> raw="<why>"`.

`done` only looks at tracks this turn added or gave new clips or an instrument (the raw check) and
tracks this turn changed (the loud check), so a small edit stays small. It needs a render with stems
newer than your last change: `levels render=all` or `render all stems`. When it stops, fix the lines
or say why in the next `done`'s summary; the next `done` goes through.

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
