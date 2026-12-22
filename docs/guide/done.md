# done: what it checks, repeats, and the summary

<!-- test-skip: notes outside the key :: a line of the report, not a command -->

| Command | Example | Does |
|---|---|---|
| `done "<summary>"` | `done "drop: hats down 3 dB"` | Ends your turn and commits the song's files with the summary as the message. It checks the turn first and refuses with a numbered list, the worst first. |
| `repeats [<bars>\|<section>\|all]` | `repeats all`, `repeats drop` | Lists the bars that play what an earlier section played, without rendering. |

## What a passing `done` means

`done` going through is the least a song must be, not the goal. The checks read numbers: level,
spectrum, width, repetition, the parts the user named. They can't tell whether the hook is worth
hearing or the sounds fit the request. The user hears the song, not the checks.

So work to the request and the plan, and use the checks as your ears:

- **Fix what a line names; don't work around the check.** A line is the only way you learn what
  the song sounds like. An effect, a lane or a note change added only to make a line go away
  leaves the fault in the song and hides it from you.
- **A loop needs new notes, not only a lane.** For `part never changes`, write the part's
  version for the later sections. Automation alone is the fix only for a part that is meant to
  repeat, such as an ostinato.
- **A stop needs a change.** Each kind of line stops `done` once. A `done` sent with no change to
  the song since the stop is refused again with the same lines. A line that asks for a render
  (`no render of`, `no stems newer`, `key not checked`) goes away once you render.
- **Never explain away a part the user named.** If they asked for an arpeggio and the song has
  none, write the arpeggio.
- **Keep the genre the user asked for.** If it has no file, write the file (topic `genres`).
- **Fix until the lines are gone.** Each batch that changes the sound ends with the problems in
  the bars it changed. Fix them, then run `levels all` again: most songs need three rounds or more.

The summary answers a line only when the line is wrong about this song: `no drums` or `no bass`
for a song the user asked to have without them, and `asked for` an instrument the editor can't
play (name it in the summary). `notes outside the key`, `clashing notes`, `muddy low notes` and
`two grooves` can stay when you mean them: the next `done` goes through (topic `chords`). Every
other line needs a change.

## Getting through `done`

1. `levels all` (a render of the whole song with stems, newer than your last change) and
   `repeats all`. Fix what they list. Check the song against your plan (topic `plan`).
2. `done "<summary>"`. If it refuses, fix each numbered line: they stop it until they are gone.
   Change the song for each `-` line.
3. `levels all` again: a turn that built the song needs a render newer than its last change.
4. `done "<summary>"`. A `-` line it stopped for before that is still there doesn't stop it
   again; it is listed as unresolved.

## What `done` checks

A turn that only changed some tracks is checked for those tracks: `too loud` and
`same frequencies` on them, and their key. A turn that built at least half of the tracks answers
for the whole song.

These lines keep `done` from going through until they are gone:

| Line | It means | Fix |
|---|---|---|
| `only repeats` | Every track plays the same 1, 2, 4 or 8 bars for more than 16 bars, or under 20% of the bars are new. A bar the render plays 1.5 dB louder or softer, or 12% brighter or darker, than the bar it repeats counts as changed. | Write the bars as variations (topic `writing`): a new ending, a track that leaves, an octave, a fill, a ramp. |
| `silent` | More than 2 bars in a row with nothing in them. | Write something into them, or cut them: `song bars=<n>`. |
| `too much low end`, `dull top end`, `thin mids`, `too bright`, `too much mid`, `thin low end` | A band is 3 dB or more outside what the genre's reference tracks measured. | The line names the tracks that hold the band and the dB to move (topic `mixing`). |
| `mono` | Left and right are the same with three or more tracks beside kick and bass. | Topic `mixing`, "Width". |
| `no drums`, `no bass` | The genre file has them and no track plays them. | Add them. Only when the user asked for a song without them: write `no drums` or `no bass` and why in the summary. |
| `asked for` | The user's first message names an instrument no track plays, or a length the song is more than 15% away from. | Add the part; set the length. If the editor can't play the instrument, name it in the summary. |

Lines marked `-` stop `done` once each: `no change` (more than 16 bars with the same
level, brightness and tracks), `build doesn't rise`, `drop not bigger`, `rumble`,
`part never changes` (a track that isn't drums plays its bars six times over or more with nothing
automated on it), the band lines when 1 to 3 dB outside, and `asked for` when a named instrument
plays in under a third of the bars. Fixes are in topics `arranging`, `writing`, `automation` and
`mixing`.

These `-` lines name tracks and bars. The two drum level lines read the stems; the rest need
no render:

| Line | It means | Topic |
|---|---|---|
| `same rhythm` | 6 or more pitched tracks start their notes at the same places for 16 bars in a row, or for half the song: one block of chords. | `orchestration` |
| `drums on top`, `drums too quiet` | Where both play, the drums measure more than 9 dB over all the pitched tracks together (mostly orchestral: 0 dB), or more than 6 dB under in the usual bar (orchestral: not judged). A genre file sets its own. | `mixing` |
| `repeating drums` | The drums play the same 1 or 2 bars for more than 8 bars: no fill, no change. | `writing`, "Drums" |
| `restarts every bar` | A sound that holds plays one long note a bar that stops at each bar line, for 8 bars or more, with no lane on its level. | `performance` |
| `flat velocity` | 16 notes or more over 8 bars at one velocity, or one velocity a bar; or every pitched track at one velocity, synths too. | `performance` |
| `slow attack` | 8 notes in a row or more are shorter than 1.25 times the sound's attack. | `performance` |
| `no space` | 3 or more pitched tracks play 16 bars or more and none reaches a reverb or delay. Whole song only; not judged when a track plays a plugin. | `mixing`, "Space" |

A `done` that goes through still lists what is left, and notes: fix them first when the
user comes back.

## The summary

The user reads the summary instead of your work log. Write it so they know what they got, with
these four parts, each true of the song as it is:

1. **Parts**: each part the user named, the track that plays it and the bars it plays in.
2. **Shape**: the sections and what changes from one to the next.
3. **Sounds**: which sounds you shaped and how (controls changed, effects, automation), and which
   are presets or samples as loaded.
4. **Unresolved**: every line still listed, and anything you know is weak, with the reason you
   could not fix it. If you know the fix, make it before `done`: this is not a list of work you
   skipped. Write "none" only when that is so.

```text
done "Synthwave, 100 BPM, A minor, 64 bars. Parts: arpeggio = arp (9-56), gated snare = snare (17-56), analog bass = bass (9-64), lead = lead (25-56). Shape: intro pad and arp; verse adds bass and drums; build opens the pad filter with a riser; chorus adds lead an octave up and open hats; break is pad and arp only; outro drops drums. Sounds: bass is Synth bass 1 with cutoff 700 and velocity to cutoff 18; pad filter automated 25-32; lead glide 80 ms with mod wheel vibrato; snare has reverb then gate. Unresolved: too bright by 1.2 dB in the chorus (hats); kept because lowering them lost the drive."
```

## Finding repeats

`repeats` compares what each track plays, bar by bar, with every earlier part of the song.
Run it on any song that has `clip copy` in it.

```text
chase (33-48): 16 of 16 bars repeat trail + ruins (9-24) on 8 of 8 tracks: marimba, kalimba, bass, pizz, flute, chops, shaker, kick
clearing (49-56): 8 of 8 bars repeat trail (9-16) on 3 of 3 tracks: marimba, kalimba, bass
ruins (17-24): nothing repeats an earlier section
32 of 56 bars repeat an earlier section on most tracks
```

- Each line names the earlier place and how many of the section's tracks repeat it.
  `on 1 of 10 tracks: shaker` is a shaker pattern coming back, not a copied section.
- Notes count as the pitch, place and length they play; a velocity change alone doesn't make a
  part different. Audio clips and step hits count as the sample and where in it they start.
- A song or stretch with no section is cut in 8-bar blocks.
- A section where every track loops gets `verse (9-16): every track loops every 2 bars`.

A hook, an ostinato or a groove that comes back on purpose is fine. A whole section that comes
back unchanged is a copy: change something the listener hears (topics `arranging`, `writing`).
Zero repeats isn't a goal, and passing doesn't make a melody good.
