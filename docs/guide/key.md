# Staying in key

<!-- test-skip: notes outside the key: :: a line of the report, not a command -->
<!-- test-skip: notes outside the key :: a line of the report, not a command -->

Every pitched sound stays in the song's key, or in the key of its section or clip. You can't hear a
wrong note, so read the key lines. `measure` and `levels <bars>` check the key and print
three lines (`render <bars> stems` checks it too and prints only the key problems):

- `key of the samples:` each audio clip's sample as the clip plays it, with its `pitch`, its
  `transpose` and a pattern's `t`. A sound up to 4 seconds shows its root note; a longer one shows
  the notes it holds. `OUT` marks one that is out of key or out of tune. `no pitch read` and
  `no clear pitch` mean it could not be checked. A sample named as a drum or an effect is listed
  only when it holds a clear, steady note (an 808, a tom).
- `notes outside the key:` how many written notes on each track are outside the key. The replies of
  `clip ... notes`, `clip set`, `roll` and `pattern notes` list such notes when you write them. The
  commands still write them. A drum track's notes choose the drum, so they are not listed.
- `key of the stems:` each track's rendered sound: `in key`, `OUT (bars)`, `no clear pitch`
  (drums, noise, risers) or `SILENT` (it has notes and the render has no sound). It is read from
  the sound, after the instrument and the effects.

Each `OUT` has a line under `problems` in `measure` and under `key problems` in `levels` and
`render ... stems`. The line names the bars and the track:

| Line | What it means | What to do |
|---|---|---|
| `notes outside the key` | Notes you wrote are not in the scale. The line lists them with their place in the clip. | Change them with `roll` or `clip set <track> <bar> notes=`. If the key changes there, say so with `section <name> key=<key>`, or `key=` on the clip, and write the notes in that key: the same note text plays other pitches in another key. Keep a note that is meant (a passing note, a borrowed chord) and say so in `done`. |
| `out of key`, with a sample name | A short sample's root is not in the scale, or 20% or more of a longer sample's tones are outside it. | Retune it: the line gives the semitones for `clip set <track> <bar> transpose=` or for the sample's `pitch` edit. Or use another sample; `find` lists samples in the key. |
| `out of key`, with `it sounds` | 20% or more of the track's tones are outside the key and are not notes you wrote. | Audio: transpose the clips as the line says, or use another sample. An instrument: choose another preset. |
| `not the notes written` | The track sounds other notes than its clips say. The line lists the notes written and the notes heard. `N semitones higher` or `lower` is a transposed preset, or a sample read at the wrong note. `more notes than written` is a chord, an arpeggio or a sequence in the preset. `other notes than written` is a preset that plays its own notes. A note that sounds below C3 can have overtones (a fifth or a major third above it) louder than itself, as a cello or a tuba does; those count as the note. | Choose another preset, or turn the transpose, chord or sequence off in the plugin. Or write the notes the other way: `roll <track> <bar> transpose all pitch=<n>`. For a sample, use another one. |
| `no sound` | The track has notes in these bars and its render is silent: the plugin's preset is silent, it did not load, or the instrument has no sample on those notes. A track that is muted, or whose fader is automated, is not listed. | Test the preset with `plugins "<name>" test "<preset>"`, or choose another sound with `instruments`. |
| `out of tune` | The sound sits 25 cents or more off concert pitch (35 for a short sample). | Audio: `clip set <track> <bar> transpose=<n>` with the value in the line. A sample that notes play: add `tune <note>` to its edits. A plugin: set its tuning to 440 Hz and its fine tune to 0, or choose another preset. |

Fix every key problem before `done`. The first `done` stops when a track whose notes, sample,
instrument or plugin you changed this turn has a key problem, when one of them has notes outside
the key, or when the key was not checked since those changes. Send `levels all` (or
`measure all`), fix what it lists and check again. A new song key or section key checks every
track again. Notes outside the key that you mean can stay: the next `done` goes through and
lists them as still unresolved. Every other key line needs a change to the song first.

What the check allows, so it doesn't flag a sound that is right:

- A bar may hold the notes and the key of the two bars before it, so a reverb or delay tail over a
  chord change or a key change passes.
- An overtone a fifth or a major third above a note of the key is not a note of its own.
- A glide between notes and vibrato are not notes. A bar under a pitch bend curve is not checked.
- A note that is a whole multiple of a lower note on the same track (an octave and a fifth above it,
  two octaves and a major third) reads as that note's overtone.

What it can't read: notes shorter than about a quarter of a second below C2, and audio made of
short hits with no held tone. Those show as `no clear pitch`.
