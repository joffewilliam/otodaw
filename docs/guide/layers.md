# Layer tracks, split tracks and the arpeggiator

<!-- test-setup: track add lay -->
<!-- test-setup: track layer lay add pad -->

## Layer and split tracks

A layer track has no sound of its own: its note
clips, and the keys played live while it is armed, go to other instrument tracks (its children).
A split is a layer whose children have key ranges.
Note clips go on a layer track the way they go on an instrument track: `clip lay 1-4 notes "1 3 5"`, with no sample.

| Command | Does |
|---|---|
| `track layer <t> add <child> [db=<dB>] [keys=<low>-<high>] [vel=<low>-<high>]` | Adds a child, a track with a built-in or hosted instrument. `db` is its level, -60 to 12 (the notes' velocity is scaled by it, not the child's output). `keys` and `vel` are ranges; keys are numbers or note names (C4 is 60), `all` is the whole range, velocities are 1 to 127. The note clips of `<t>` lose their samples and play through the layer. |
| `track layer <t> set <child> [db=] [keys=] [vel=]` | Changes a child; what is not given stays. |
| `track layer <t> remove <child>` | Takes a child out. Refused for the last child while `<t>` has note clips (`clip remove` them first). |
| `track layer <t> off` | Ends the layer (same refusal). |
| `track layer <t>` | Lists the children. `track <t>` shows the layer too. |

A child keeps its effects, fader, pan and sends, and plays its own clips as well. Layers don't
nest, a child can't be frozen, and a layer track has no instrument or arpeggiator. A muted layer
track sends nothing; a soloed one lets its children sound. A child with an arpeggiator
arpeggiates what the layer sends. A child can't be removed while a layer uses it. Every command
is one undo step. A song with no layer plays and saves as before. File: `layer = [{ track =
"bass", db = -3.0, low = 0, high = 59, vel_low = 20, vel_high = 100 }]`; keys at their default
(db 0, low 0, high 127, vel_low 1, vel_high 127) are left out.

`track layer <t> add <child> db= keys= vel=` plays the note clips of `<t>` through child tracks, each with its own level, key range and velocity range. Use it for a bass that is a sub below C3 and a growl above. `track layer <t>` lists the children.

## Arpeggiator

An instrument track (built-in or hosted) can play the notes held at each moment as a
run, one at a time, on a grid of note values. It is off by default.

| Command | Does |
|---|---|
| `track arp <t> <mode> [rate=] [gate=] [octaves=] [seed=]` | Turns it on, or changes what is given. Modes: `up`, `down`, `updown`, `random`, `played` (the order the notes were pressed). `rate` is `1/1` to `1/64`, with `t` for triplets and `d` for dotted (`1/8t`, `1/4d`); default `1/16`. `gate` is the length of each step as a share of the step, 0.05 to 1 (or `50%`); default 0.8. `octaves` is 1 to 4 (default 1). `seed` is a whole number for `random`: the same seed plays the same order every time. |
| `track arp <t> <options>` | Changes the options of an arpeggiator that is on. |
| `track arp <t> off` | Turns it off. |
| `track arp <t>` | Shows it. |

The grid is the song's beat grid, so it follows tempo changes and ramps. Each step keeps the
velocity, pan, tune and release of its source note. A run restarts when every note has been
released. It works on notes from clips and on live MIDI input; live input runs on the grid while
the transport plays and free-running when stopped. File: `arp = { mode = "up", rate = "1/16",
gate = 0.8, octaves = 1 }` (`seed` only for `random`). Every command is one undo step.

`track arp <t> up rate=1/16 gate=50% octaves=2` arpeggiates the notes of a track's chords. Modes: up, down, updown, random (with `seed=`), played.
