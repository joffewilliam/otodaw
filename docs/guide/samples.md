# Samples: find, add, edit and apply

<!-- test-skip: apply kick kick_final :: the edit before it needs the audio engine -->

| Command | Example | Does |
|---|---|---|
| `find <words> [key=] [bpm=] [length<] [attack<] [tail>] [bright=] [pack=] [loop] [n=] [page=]` | `find punchy kick` | Lists the library samples that fit, in the song key (`key=any` for all). Describe the sound; see "Choosing a sample" in this topic. `tune` is the semitones to the key. |
| `favourite <library id> [off]` | `favourite <id from find>` | Stars a library sample (or a unique end of its id); `off` takes the star off; alone it lists the starred samples. The stars are the user's, kept in `sample-tags.json` beside the settings file, not in the song. They stay across restarts and library rescans. |
| `tag add\|remove <library id> <word> ...` | `tag add <id from find> punchy` | Gives a library sample your own tags (one lower-case word each; spaces in a quoted tag become `-`), or takes them off. `tag show <id>` lists a sample's tags, `tag samples <word>` the samples with a tag, `tag` alone every tag with its count. Kept like the stars. `find` does not read them; the browser's `tag=<word>` does. |
| `audition <sample or id>` | `audition bass.3` | Measures a song sample after its edits and writes a WAV to listen to; or shows a library sample's tags. |
| `sample <name> <id or file> [edits]` | `sample 808 <id from find> tune D#1 fade out 20ms` | Adds or replaces a song sample. |
| `sample <name> + <edits>` | `sample kick + drive 6dB` | Adds edits to the end. `sample <name> edits ...` replaces them. |
| `sample <new> <song sample> [edits]` | `sample bass_lo bass pitch -12` | Copies a song sample with more edits. |
| `sample <name> resample track\|group <name> <bars>` | `sample bassbus resample group bass 25-26 chop beats 1` | Renders a track or group (after its effects, before its fader) to a new sample. |
| `synth <name> <part> [recipe=] [note=] [seed=] [words]` | `synth growl1 growl seed=3 chop beats 1` | Renders one held note of a sound for a part of the genre (only riddim has them) and keeps it as a sample. Synth parts (growl, sub, lead, pad, fx) use the built-in synth with settings drawn from a recipe by `seed=`; a drum piece is `drums.<piece>`, like `drums.kick`; other parts use an instrument that comes with the app. `synth` alone lists the parts. For a part that plays notes, put the synth on a track instead (topic `synth`, which is not this command). |
| `apply <sample> [<new name>]` | `apply kick kick_final` | Writes a song sample's edits into a new 32-bit float WAV file (`samples/applied`, or `<song>.applied` beside a loose song) and adds a song sample that plays it, with no edits. The original sample and its source file are not changed, and a name that is taken is refused. A `chop` edit at the end stays on the new sample, so its slices still work. Playing the same sound twice shares the file. |

Slices of a sample are in topic `slices`.

## Choosing a sample

For one-shot drums and loops, `find` searches the sample library. Say the type and describe the
sound the part needs:

```
find punchy kick
find bright clap length<1
find 808 long tail
find dark snare attack<0.01
find bass loop bpm=140-150
```

- A describing word is compared with what each sample measures, not with its name: bright, dark,
  warm (how bright it is among samples of its type), short, long (its length), punchy, soft (its
  attack), tight (its tail), noisy, clean, and the pairs slow or fast attack, long or short tail.
  Any other word must be in the sample's name or tags.
- The table has the measurements: `len`, `attack` (seconds to the loudest point), `tail` (seconds
  the sound takes to fade), `peak` and `hz` (brightness). Filter by them with `length<2`,
  `attack<0.02`, `tail>1`, `bright=bright` (or `dark`, `mid`, `2000-6000`), and by pack with
  `pack=<part of a pack's name>`.
- With a type, a sample named for the type comes before one that has the type from another word
  (a clap called `clap` before one called `snap`). A sample far longer than is usual for the type
  comes after the rest. To get the long ones, say a length: `long`, `short`, `length>5`.
- The first line says how many samples fit (`1-10 of 93 samples that fit:`). Samples that fit
  equally come in turn from each pack and from dark to bright, short to long, so the first rows
  are different sounds. `page=2` lists the next rows; the last line gives the command.
- A word that fits no sample is left out and named under the table. Say it another way.
- Choose by the measurements and by what the part needs. If none of the rows is the sound you
  described, look at the next page or describe it another way before you settle.

## Sample edits

Edits run in order at render time; the source file is never changed.

`tune <note>` (measures the root, then shifts to the note), `pitch <semitones>`,
`stretch <from bpm> [<to bpm>]` (to the song tempo by default), `trim <start> <end>`
(`0.2s`, `200ms`, `2b`, `end`; past the end pads with silence), `fade in|out <time>`, `reverse`,
`chop beats <n>` (slices of n beats: `bass.0`, `bass.1`, ...), `chop onsets [<dB>]`,
`chop at <time> ...` (slices that start at these times and at 0; `slice` writes it),
`layer <sample> [<dB>]`, `drive <dB>`, `normalize [<peak dB>]`, `resample synth|track|group ...`.

Three edits work on a span: `gain <dB>` (-96 to 24, every frame), `silence <from> <to>` (the frames
between the times become silence), and `part <from> <to> reverse | gain <dB> | normalize [<dB>] |
fade in | fade out` (one edit on those frames only; the rest is untouched). Times are as in
`trim`. A span past the end of the sample is cut to it; one that covers nothing is an error.

Separate edits with spaces or commas: `tune D#1 trim 0 2b fade out 30ms`.
