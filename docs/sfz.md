# SFZ files

A track can play an SFZ file directly. The built-in sampler reads the file and its samples, so no
sfizz plugin and no conversion step is needed.

Code:

- `editor/model/src/sfz.rs` reads the file.
- `editor/songrender/src/sfz.rs` makes the player and reads the samples.
- `Sampler::sfz` in `editor/instruments/src/sampler.rs` plays them.

## Load an SFZ file

- In the editor, open a track's instrument panel, click **SFZ**, and pick the `.sfz` file. Click
  **SFZ** again to pick another file.
- As a command, give the file's full path:

  ```
  track set strings instrument=sfz:"D:/Samples/VSCO-2-CE/Strings - Violin Section.sfz"
  ```

The song keeps the path, not a copy: the plugin table has
`id = "builtin:sfz:<path>"`, and the file is read again each time the song opens. Changes to the
file or to a file it includes take effect the next time the track's player is built.

The track has the same six values as an instrument file: Volume, Attack, Release, Cutoff, Tune and
Velocity sensitivity. Attack and Release start at 0 and add to each region's own envelope.
Velocity sensitivity scales each region's `amp_veltrack`.

## What the user is told

- When the file uses something the player leaves out, one line lists it, for example
  `Violin Section uses what isn't supported: cutoff, fil_type`. Those opcodes are skipped; the
  rest of the file plays.
- When samples are missing, one line names how many and the first one. Regions whose sample is
  missing are left out.
- When the file itself is gone, the track list says `<name> (SFZ file not found: <path>)` and the
  track plays silence. The song still opens.

## Supported

| Area | Opcodes and headers |
| --- | --- |
| Headers | `<control>`, `<global>`, `<master>`, `<group>`, `<region>`. A region inherits from its group, master and global, in that order. |
| Directives | `#include "<file>"` (relative to the first file's folder), `#define $NAME value`. Comments `//` and `/* */`. |
| `<control>` | `default_path`, `note_offset`, `octave_offset`, `set_ccN`. |
| Sample | `sample` (WAV, FLAC or Ogg Vorbis, by content), `offset`, `end`, `direction=reverse`. |
| Keys | `key`, `lokey`, `hikey`, `pitch_keycenter`. Note names such as `c#4` work, with C4 = 60. |
| Velocity | `lovel`, `hivel`, `amp_veltrack`. |
| Pitch | `tune` (`pitch`), `transpose`, `pitch_keytrack`. |
| Level | `volume` (`gain`), `amplitude`, `pan`. |
| Envelope | `ampeg_delay`, `ampeg_attack`, `ampeg_hold`, `ampeg_decay`, `ampeg_sustain`, `ampeg_release`, `delay`. |
| Loops | `loop_mode` (`no_loop`, `one_shot`, `loop_continuous`, `loop_sustain`), `loop_start`, `loop_end`. With no `loop_mode`, or a loop mode with no points, a WAV file's own loop (its `smpl` chunk) is used. |
| Triggers | `trigger` (`attack`, `release`, `first`, `legato`), `rt_decay`. A release region plays once, at the velocity of the note it ends. |
| Round robin | `seq_length`, `seq_position`, `lorand`, `hirand`. The random choice is the same every render. |
| Groups | `group`, `off_by`. |
| Keyswitches | `sw_lokey`, `sw_hikey`, `sw_last`, `sw_default`. |
| Conditions | `lochan`/`hichan` (notes come on channel 1), `locc`/`hicc`, `lobend`/`hibend`. |

Several regions that fit one note all play (layers), up to 32 at a time.

## Not supported

- Controllers that move while the song plays. `locc`/`hicc` regions are checked once against
  the controllers at rest (CC 7 = 100, CC 10 = 64, CC 11 = 127, the others 0, or `set_ccN`) and
  are listed as skipped.
- Filters (`cutoff`, `fil_type`, `resonance`, `fileg_*`). The track's Cutoff value filters
  the whole instrument.
- LFOs and the pitch and filter envelopes (`*lfo_*`, `pitcheg_*`).
- Crossfades (`xfin_*`, `xfout_*`), `<curve>`, `<effect>` and effects opcodes.
- Generated samples (`sample=*sine` and others), `pitch_keycenter=sample`, and `loop_mode`
  values other than the four above.
- Loop crossfades (`loop_crossfade`): loops play with no crossfade.
- `off_mode`: a region that `off_by` cuts always fades out fast, as `off_mode=fast` does.

Label and hint opcodes (`*_label`, `label_ccN`, `hint_*`) are read and ignored without a message.
