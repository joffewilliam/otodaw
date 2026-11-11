# Audio clips: stretch, warp, transpose, crossfade and takes

<!-- test-skip: clip crossfade pad 13:3 :: needs two audio clips that overlap, and the fixture has no audio -->
<!-- test-skip: clip take vox vox_rec1 3 5 to 7 :: needs a recorded take -->
<!-- test-skip: clip take vox vox_rec1 :: needs a recorded take -->
<!-- test-skip: clip vox 2 take beats=8 take=vox_rec1:2 mute :: needs a recorded take -->

| Command | Example | Does |
|---|---|---|
| `clip stretch <track> <bar[:beat]> to\|from <bar[:beat]> [clip=<index>]` | `clip stretch drumloop 33 to 39` | Moves an audio clip's end (`to`) or start (`from`) and stretches its sample to fill the new length, pitch kept (0.25 to 4 times). |
| `clip warp <track> <bar[:beat]> [on [bpm=<n>]\|off\|bpm <n>] [clip=<index>]` | `clip warp drumloop 33 on bpm=128` | Shows or sets warp on an audio clip. A warped clip keeps its length in beats through tempo changes and ramps. `on` keeps what the clip plays now, and turns its `stretch` and `pitch` into the sample's tempo and `transpose`. `bpm=` names the sample's tempo. `off` plays the sample at its own speed and keeps the tempo and markers. |
| `clip warp <track> <bar[:beat]> add <time> <beat>\|move <n> <beat> [sample=<time>]\|remove <n>\|clear [clip=<index>]` | `clip warp drumloop 33 add 1.25s 33:3` | Warp markers pin a place in the sample to a beat. Between markers the sample stretches. `<time>` is seconds of the sample (`1.25s`, `200ms`) or beats at the clip's tempo (`2b`). `<beat>` is a number of beats after the sample's first frame, or `bar:beat`, a place in the song. Each stretch can run 1/16 to 16 times the clip's tempo. One command, one undo step. |
| `clip warp <track> <bar[:beat]> detect [<dB>] [snap=<note>] [clip=<index>]` | `clip warp drumloop 33 detect snap=1/16` | Replaces the markers with one on each transient of the sample. A lower dB finds more (default 9). `snap=` moves each marker to a note value (`1/16`, `1/8T`) or a number of beats (`0.5b`). |
| `clip set <track> <bar[:beat]> transpose=<semitones>` | `clip set drumloop 33 transpose=-3.5` | Shifts an audio clip's pitch and keeps its length, -24 to 24 (0.25 is 25 cents). `clip <track> <bars> <sample> transpose=<n> warp=<bpm> warp_markers=<seconds>:<beat>,...` sets the same on a new clip. |
| `clip set <track> <bar[:beat]> name=<text> color=<#rrggbb>` | `clip set drumloop 33 name="Verse loop" color=#e0a030` | Names an audio clip and colours it on the timeline. The name is one line of up to 64 characters. An empty value (`name=`) takes it off; a clip with no colour takes its track's. They change no sound. |
| `clip crossfade <track> <bar[:beat]> [clip=<index>]` | `clip crossfade pad 13:3` | Two audio clips that overlap on a track get matching fades over the overlap: the earlier one fades out, the later one fades in, each as long as the overlap, on the equal-power curve (`fade_curve=equal_power`, a quarter sine, so the power stays level). The clip at the point is either one of the pair: it pairs with the clip that runs into its start, else with the clip that starts inside it. The fade lengths are milliseconds set from the tempo as it is now. One undo step. Errors: a note clip, no overlap, a clip inside the other. `clip set ... fade_curve=linear` puts the straight fades back. |
| `clip take <track> [<group> [<take> [<bar[:beat]> to <bar[:beat]>]]]` | `clip take vox vox_rec1 3 5 to 7` | The takes of a loop recording. Clips with the same `take_group` on a track are takes of one pass; `take` numbers them. `clip take vox` lists the groups on a track. With a group (`clip take vox vox_rec1`) it lists the takes and where each plays. With a take number it picks that take for the whole range and mutes the others. With a range too it comps: that take plays from the first place to the second (a bar or `bar:beat`; the second is where it stops) and the others mute there; the takes are cut at both places, so a comp is plain clips and mutes and plays the same live and offline. Where pieces of different audio takes meet they get a 5 ms fade, and pieces of one take have none. One undo step. Errors: no such group or take, a range that ends before it starts, a take with nothing in the range. A new clip takes `take=<group>:<number>` (`clip vox 2 take beats=8 take=vox_rec1:2 mute`); a recording writes it for the passes of a loop. |

## Loops that follow the tempo

`clip warp <track> <bar> on bpm=<the sample's tempo>` makes an audio clip keep its beats through tempo changes. `clip warp ... detect snap=1/16` pins a marker on each transient; `add`, `move` and `remove` fix single markers. `clip set ... transpose=<n>` shifts pitch without changing length.

## Recorded takes

After a loop recording, `clip take <track>` lists the passes, `clip take <track> <group> <take>` picks one for the whole range, and `clip take <track> <group> <take> 5 to 7` comps that take into bars 5 to 7. The comp is plain clips, so it plays the same everywhere.
