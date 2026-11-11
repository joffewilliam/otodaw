# Arranging: entries, builds, drops, fills and transitions

The plan gives each section an energy number (topic `plan`). Arranging makes the listener hear
it: what plays, how full, how bright, and how one section leads into the next.

<!-- test-setup: track add riser -->
<!-- test-setup: track set riser instrument="Noise riser" -->
<!-- test-setup: track add rev -->

## What changes energy

| More energy | Less energy |
|---|---|
| More tracks playing | Tracks leave |
| Kick and bass in | Kick out, bass out or held |
| Faster hats, open hats, rides | Half-time drums or none |
| Lead an octave up, chords higher | Low register, fewer notes |
| Filters open, more top end | Filters closed |
| Wider and louder | Narrow, quiet, dry |

`show sections` prints how many tracks play in each section. `levels all` prints a `fullness`
line: how many tracks play and how far the level moves across the song. A song whose count stays
the same stands still.

## Entries and exits

- Don't bring everything in at bar 1. An intro has two to four tracks; each 4 or 8 bars one
  thing enters or changes.
- Take things out as well. A track that leaves for 4 bars and comes back is heard again; one that
  plays from start to end is wallpaper.
- Keep one or two parts for the biggest section only (a high octave of the lead, a ride, a
  second chord layer), so it has something the others don't.
- A break takes out kick and bass and leaves one or two parts, often the chords or the hook alone.
- An outro takes parts away in turn, or holds the last chord: end on a held note with its tail,
  not on a bar cut off (leave a bar after the last note for the reverb to ring).

Place clips by section and leave the bars a track rests in empty, or cut them out:
`clip remove lead 49-56`, `time clear 49 to 57` (every track, bars 49 to 56).

## Into a new section

The last one or two bars before a change tell the listener it is coming. Use two or three of
these at each main change, not all at every change:

| Device | How |
|---|---|
| Drum fill | Change the last bar of the drums (topic `writing`). |
| Kick out | Leave the kick out of the last bar or half bar: `pattern kick 32 kick "x - - - x - - - - - - - - - - -"`. |
| Riser | A noise riser over the last 2 to 8 bars, ending on the downbeat (topic `synth_drums`). |
| Snare roll | Hits getting faster and louder over the last two bars: quarters, eighths, then sixteenths, as rows of a named pattern with velocities (`x@60`; topic `named_patterns`). |
| Filter sweep | Open a low-pass over the build: `fx pad add filter lp cutoff=400Hz`, `automate pad cutoff 25:400Hz 32.9:8kHz`. |
| Volume ramp | `automate strings volume 25:-12 32.9:0` (topic `automation`). |
| Silence | A half or whole bar of nothing before the drop makes the drop hit harder. |
| Crash, impact | A crash or impact sample on the first beat of the new section: `find crash`, `find impact`. |
| Downlifter | A falling noise in the first bars of the new section (`Noise downlifter`). |
| Reverse tail | A reversed sound that swells into the downbeat (next heading). |
| Pitch rise | `fx riser add pitch`, then `automate riser semitones 29:0 32.9:12`. |

## Reverse tail

Render a sound, reverse it, and place it so it ends on the downbeat:

```
sample rev resample track pad 9-10 reverse fade in 100ms
clip rev 31-32 rev
```

`resample track <track> <bars>` records what the track plays in those bars, with its effects
(topic `samples`).

## Build and drop

A build rises: each bar is louder or brighter than the one before. `done` and `levels` report
`build doesn't rise` and `drop not bigger` when the render doesn't show it.

- Build: add parts, open a filter, raise a volume lane, add the riser and the snare roll, take
  the bass out or high-pass it so the drop's low end is new.
- Last bar before the drop: kick out, a short silence, or only the riser's end.
- Drop: kick and bass come back on beat 1 with the hook, plus the parts kept for it. It measures
  louder and fuller than the build's start and than the verse.

A second drop or last chorus is not a copy of the first (`repeats all` lists copies): add a
layer, move the lead up an octave, change the drum pattern or the bass rhythm, or change key
(`section last 49-64 key="B minor"`).

## Contrast

Each neighbouring pair of sections differs in at least two things from the table at the top. If
the verse is busy and full, make the chorus wide and simple, or the other way round. Sameness is
what the checks `no change` and `only repeats` find; what they can't find is a section that is
different but has no purpose. Each change follows the plan's energy number.

## Tempo, time signature, markers

`tempo 49 100 ramp` slows into bar 49, `signature 33 3/4` changes the bar length, `marker 33 "Drop"`
names a bar (topic `song`).
