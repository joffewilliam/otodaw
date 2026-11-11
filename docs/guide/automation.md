# Automation: sweeps, ramps, throws and rides

Automation moves a value over the song. It is a normal tool, like notes: most finished songs
move a filter, a level or an effect somewhere. A song where nothing moves sounds programmed, and
`done` notes it.

<!-- test-setup: fx lead add filter lp cutoff=2kHz -->
<!-- test-setup: fx pad add filter lp cutoff=2kHz -->
<!-- test-setup: track add vocal -->
<!-- test-setup: track add riser -->
<!-- test-setup: return echo delay time=0.75 feedback=40% wet=100% -->
<!-- test-setup: send vocal echo -60 -->
<!-- test-setup: track set riser instrument="Noise riser" -->

## Lanes

| Command | Does |
|---|---|
| `automate <track> <param> <bar:value> ...` | Draws a lane: straight lines between the points. Before the first point the value is the first point's; after the last, the last point's. |
| `automate <track> <param> lfo <shape> <rate> [depth=] [center=] [phase=]` | The lane moves by itself: `sine`, `triangle`, `saw`, `square`, `random` or `smooth`; the rate is bars a cycle (`1/4`, `2`) or a speed (`2Hz`). |
| `automate <track> <param> off` | Removes the lane. |

- `<param>` is the track's `volume` or `pan` (-100 to 100), or a setting of an effect on the
  track: `cutoff`, `wet`, `drive`, `mix`. `fx list` marks the settings that can be automated
  with `auto`.
- A `volume` lane is the fader itself, in dB, and replaces `vol=` while the song plays. Write the
  levels the track should have: a track mixed at `vol=-8` that fades in ends its ramp at -8, not
  at 0.
- `fx=<n>` picks the effect when two on the track have the setting. `fx=instrument` is the
  track's instrument: `automate bass "Filter 1 cutoff" 25:300Hz 32.9:3kHz fx=instrument`. An
  instrument's control takes a number in its own unit, with or without the unit (`300` or
  `300Hz`; `fx <track> show instrument` lists the units).
- Positions are bars: `25` is the start of bar 25, `32.9` just before bar 33, `25.5` the middle
  of bar 25.
- `~` after a point bends the line to the next point, from -1 to 1 (`25:-12~0.5` starts slow and
  ends fast), and `~hold` keeps the value until the next point, then jumps.
- An eq band's values have names like `b2_gain` and `b2_freq` (topic `effects`).
- `send <return>` is the level of the track's send to that return, in dB:
  `automate vocal send echo 1:-60 16.9:-60~hold 17:-6`. The track needs the send first
  (`send vocal echo -60`); removing the send removes its lane.

## Worked examples

**Filter sweep into a drop.** Closed in the build, open on the downbeat:

```
automate pad cutoff 25:400Hz~0.4 32.9:9kHz 33:18kHz
automate bass "Filter 1 cutoff" 25:300 32.9:3000 33:1200 fx=instrument
```

**Build ramp.** A part fades up over 8 bars to its mix level (here -6), and the riser grows
faster towards the end:

```
automate strings volume 25:-24 32.9:-6
automate riser volume 29:-24~0.5 32.9:-8
```

**Volume ride.** One level for each section: lower in the verse, up for the drop, back in the
break. `~hold` makes steps instead of slopes:

```
automate lead volume 9:-9~hold 33:-6~hold 49:-12~hold 57:-9
```

**Delay throw.** One word or note repeats into a gap; the rest stays dry. Keep the send to a
delay return shut and open it only for the note:

```
return throw delay time=0.75 feedback=45% wet=100%
send lead throw -60
automate lead send throw 1:-60~hold 16.5:-6~hold 17:-60
```

The send shuts before the delay, so the echoes of bar 16's last two beats ring on after it.

**Reverb swell.** A return's reverb grows through a break and is cut at the drop:

```
automate verb wet 49:40% 56.9:100% 57:60%
```

**Pan and tremolo that follow the tempo.**

```
automate hat pan lfo sine 2 depth=30
automate pad cutoff lfo triangle 1/2 depth=40% center=1.5kHz
```

**Fade out.** From the group's level down:

```
automate drums volume 57:0 64.9:-40
```

**Wobble or gate rhythm.** An LFO lane on a synth's cutoff at a note rate:

```
automate bass "Filter 1 cutoff" lfo sine 1/8 depth=60% center=900 fx=instrument
```

A bar range for an `lfo` lane isn't set: it runs for the whole song. To move a value in one
section only, draw points or use an automation clip.

Movement inside one synth note (vibrato, a filter that opens on each note) is the synth's own
envelopes and LFOs (topic `synth`). The mod wheel, pressure and pitch bend are lanes on the note
clip (topic `roll`).

## Automation clips

A clip is a piece of automation you can place again: one filter sweep reused before each drop.
Inside its bars it plays instead of the lane.

| Command | Example | Does |
|---|---|---|
| `automate clip new <t> <p> <from> <to> [<bar:value> ...] [fx=]` | `automate clip new lead volume 5 9 5:-20 9:0` | A new clip with these points (song bars). With no points, that range of the lane becomes a clip. |
| `automate clip move <t> <p> <bar> to <bar>` | `automate clip move lead volume 5 to 9` | Moves the clip that plays at `<bar>`. `track=`, `param=` and `to_fx=` give it another parameter. |
| `automate clip copy <t> <p> <bar> to <bar>` | `automate clip copy lead volume 9 to 25 track=pad` | The same, on a copy. |
| `automate clip trim <t> <p> <bar> to\|from <bar>` | `automate clip trim lead volume 9 to 12` | Moves the end (`to`) or the start (`from`); the points stay. |
| `automate clip stretch <t> <p> <bar> to\|from <bar>` | `automate clip stretch lead volume 9 to 15` | Moves an edge and scales the points with it. |
| `automate clip points <t> <p> <bar> [<position:value> ...]` | `automate clip points lead volume 9 0:-20 2:-40~0.5 4:-10` | New points: positions are bars from the clip's start. With no points, shows them. |
| `automate clip delete <t> <p> <bar>` | `automate clip delete lead volume 9` | Removes the clip. |
| `automate clip list [<t>]` | `automate clip list lead` | The clips with their indexes; `clip=<index>` picks one where several play. |
