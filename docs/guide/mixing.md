# Mixing: levels, eq by role, space and width

Mix while you write, and again when all sections exist. You can't hear, so after each change run
`levels <section>` and read the track lines (topic `levels`). An effect that changes no number
did nothing; an effect added only to have one makes the mix worse.

<!-- test-setup: fx lead add eq -->

## Levels first

1. Set the faders before any effect: `track set <t> vol=`. Start with the kick around -6, then
   bring each part in under it. The kick or the snare is the loudest hit; a lead or vocal sits a
   few dB under; pads, hats and effects are well under. In orchestral and acoustic music the
   tune is on top and the percussion under it: start with the main line (`drums on top`, topic
   `orchestration`).
2. Leave headroom. If a track's line shows a peak near 0 dBFS or `clipped`, lower the synth's
   `"Gain"` or the track's `vol=`. If `measure` says the mix arrives too hot, lower all faders by
   the same amount; don't fix it with a limiter.
3. Group related tracks (`group drums kick snare hat`) and balance groups against each other
   with the group's `vol=`.

## The four balance rules

They hold in every genre. `levels` and `done` report each with a line.

| Rule | The line that shows a break | Fix |
|---|---|---|
| One thing owns the low end. | `same frequencies`: two tracks both fill `sub` or `bass` at the same moments. | Cut one with eq, move it up an octave, or duck it: `sidechain bass from kick depth=6dB`. |
| One thing is loudest at any moment. | `too loud`: a track over the kick's hits, a hat less than 9 dB under them, a backing sound over the vocal. | Turn it down or thin it. |
| Only kick and bass go under 60 Hz. | `rumble` names the track. | `fx pad add eq lowcut 120Hz`. |
| Sections get fuller and thinner. | The `fullness` line; `no change`. | Topic `arranging`. |

Tell the checks what a track is when its sound doesn't say: `track set <t> job=kick` (or `drum`,
`hat`, `bass`, `vocal`, `lead`, `pad`; `none` works it out from the sound).

## Eq by role

`fx <t> add eq lowcut 120Hz` adds an eq with its first band. `eq <t> add <mode> <freq> [<gain>]`
adds further bands (topic `effects`).

| Track | Usual moves |
|---|---|
| Kick | Keep the low end. A dip at 300 Hz (`bell 300Hz -3dB q=1.5`) if boxy; a lift at 3 to 5 kHz if it isn't heard. |
| Bass | `highcut` only if it hisses. A dip where the kick's body is. Keep it out of the pads' range. |
| Snare, clap | `lowcut 120Hz`. Body at 200 Hz, crack at 2 to 5 kHz. |
| Hats, cymbals, shakers | `lowcut 300Hz` or higher. |
| Pads, chords, strings | `lowcut 120Hz` to `200Hz`. A dip at 2 to 4 kHz leaves room for the lead. |
| Lead, vocal | `lowcut 100Hz` to `150Hz`. A lift at 2 to 4 kHz if it is buried, or a cut there on what covers it. |
| Returns | `lowcut 200Hz` on the reverb's own setting, so reverb adds no mud. |

Cut every track that isn't kick or bass below its own lowest note. Low energy that isn't heard
still eats level and makes the mix `too much low end`.

Cut before you boost: when two parts cover each other, cut the one that matters less.

## Top end

A mix with nothing above 6 kHz measures `dull top end`. Top end comes from sources, not from a
shelf on the master: hats, shakers, rides and cymbals, the noise of a snare or clap, a bright
pluck or bell an octave up, the air of a vocal, a noise layer in a pad. Add such a part before
you boost. If the sources are there but dark, open their filters (`"Filter 1 cutoff"` on a synth)
or add `eq <t> add highshelf 8kHz 3dB`.

## Sidechain

`sidechain <tracks...> from <key> [depth=] [release=]` ducks the tracks each time the key track
hits. Use it where kick and bass share the low end, and for the pumping pad of house and
synthwave.

```
sidechain bass pad from kick depth=6dB release=140ms
```

Depth 2 to 4 dB makes room without being heard; 6 to 10 dB is an audible pump.

## Space: returns and sends

Put reverb and delay on return tracks and send to them, so the parts share one room and each
part's amount is one number:

```
return room reverb size=45% wet=100%
return hall reverb size=75% wet=100% predelay=30ms
return echo2 delay time=0.75 feedback=40% wet=100%
send snare room -12
send pad hall -8
send lead echo2 -14
send lead hall -12
```

- Every song needs a room. Parts with no reverb or delay sound like separate recordings, and
  `done` reports a song with none as `no space`. How much is the genre's choice: a short room
  that is hardly heard still joins the parts.
- A return's effect is `wet=100%`: the dry sound already goes to the master.
- No reverb on kick, sub or bass. Short room on drums, long hall on pads and leads.
- More send puts a part further back. The lead is drier than the pad behind it.
- A delay time of `0.75` is a dotted eighth, `0.5` an eighth, `1` a quarter.
- An effect that is part of one sound (a chorus on a pad, drive on a bass) goes on the track.

## Width

- Kick, snare, bass, sub and lead vocal stay in the centre, and the bass stays mono.
- Pan pairs of supporting parts apart: `track set hat pan=20`, `track set ohat pan=-20`; two
  chord parts at 35 left and right.
- Widen a pad or chord part: unison `"A spread"` on the synth, `fx pad add chorus`, or
  `track set pad stereo=40` (-100 is mono, 100 the widest).
- A `mono` line means three or more tracks beside kick and bass are identical left and right.
  A `phase` line means a track is too wide: `track set <t> stereo=-50`.

## Glue and loudness

- `fx drums add comp threshold=-18dB ratio=3` on a group holds it together. Compress when a
  line or your plan asks for it, not on every track.
- `fx <t> add sat`, `drive` or `tape` add harmonics, so a bass is heard on small speakers.
- The master makes the render loud. Don't put limiters on tracks to be louder.

`track set hat raw="dry on purpose"` notes why a track has no effects, for the user to read
(`raw=none` takes it back). No check counts effects.

## Check

`levels all` after mixing: read the `energy by band` line of the master against the band lines it
prints, each track's peak, and the width. Fix, render again, and repeat until the lines are gone.
