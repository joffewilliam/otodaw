# Instruments: choosing a sound, built-in instruments, blocked plugins

## Choosing an instrument

Choose each part's sound before you write its notes. The genre file's `[layers]` list the parts.
Run `instruments` for each part. Name the instrument and describe the sound this part of this
song needs:

```
instruments bright plucked lead
instruments dark sub bass
instruments warm electric piano with a slow attack
instruments airy pad long tail
```

The search compares the describing words with what a test note of each sound measured, not with
the sounds' names. It reads bright, dark and warm; plucked and held; short and long; noisy and
clean; a slow or fast attack; a long or short tail. So a different description lists different
sounds, and the same instrument name alone lists the same ones every time.

It lists only what this computer has: the instruments that come with the app (the
**Instruments** list, first), plugins and their presets, sampled instruments and the built-in
instruments. Sounds that fit equally come in turn from each plugin and preset folder and
from dark to bright, so the first rows are different sounds. Each list says how many fit
(`Plugins, 1-10 of 44 that fit:`). When the rows shown miss the sound, run the last line's
command for the next rows (`instruments lead page=2`) or describe the sound another way. A word
that matched no name and no measurement is named at the end. Each result is the command that
loads it. Replace `<track>` with the track's name:

| Command | Does |
|---|---|
| `track set <t> instrument="<name>"` | An instrument from the **Instruments** list, by its name. Any case; the start of the name is enough when only one starts that way. |
| `track set <t> instrument=plugin:"<name>" preset="<preset>"` | A plugin instrument with a preset. A sampled instrument loads the same way. |
| `track set <t> instrument=plugin:"<name>"` | A plugin instrument with its own default sound. |
| `plugins "<name>" presets` | Every preset the search can see for a plugin. |
| `plugins "<name>" test "<preset>"` | Plays test notes on one preset or sampled instrument now and shows what it found. `plugins "<name>" test` alone has all the plugin's sounds tested again in the background. |

- Use an instrument from the **Instruments** list first when one fits the part: a piano, strings,
  brass, woodwinds, a choir, a drum kit, or a synth sound (`Acid bass`, `Warm pad`, `Supersaw`,
  `Synth kick`). It needs no plugin, plays on every computer and loads at once.
- A synth sound is the synth on one of its presets. It plays every key, so its row names no
  range. A synth drum sound (`Synth kick`, `Synth snare`, `Synth clap`, the hats, `Synth tom`) is
  one sound on any key; only the tom follows the key.
- Otherwise use a plugin or sampled instrument when one fits.
- Use the synth, drum sampler or sampler (the **Built-in** list) only when nothing else fits, and
  say why in `done`.
- An **Instruments** row says how it sounds and what it plays (`warm, sustains, attack 72 ms,
  plays A#1-F4`); a drum kit's row names its keys (`keys C2 Kick, D2 Snare`). Write notes on
  those keys: a note outside them is silent, and the render says which.
- A name that ends in `(generated)` is an instrument the app makes instead of playing
  recordings: `Marimba (generated)`, `Xylophone (generated)`, `Vibraphone (generated)`,
  `Cowbell (generated)`, `Drawbar organ (generated)`. Its row ends with the sound controls it
  has (`set mallet hardness, strike position, resonators`). Use the recorded instrument when its
  sound fits. Use the generated one when the song needs a version that differs from the
  recording: a harder or softer mallet, a longer or shorter ring, a vibraphone motor, other
  drawbars. Set the controls with `fx <t> set instrument "<control>"=<value>` and automate them
  with `automate ... fx=instrument`; a wrong control name lists the ones it has.
- For one drum or percussion sound, search for it by name (`instruments cowbell`). The row says
  which key of which kit plays it: `track set <track> instrument="Drum kit"   (Cowbell is key
  G#3)`.
- Notes written without `octave=` on an **Instruments** instrument start in the middle octave of
  its range, the same one for every clip of the track; the reply says which (`octave 3`). `'`
  and `,` move from there. With `octave=`, the notes are where you put them.
- For a new lead or signature sound, compare a few suitable candidates with different attacks,
  sustain or textures. Refine the query or inspect a plugin's presets if the results miss the
  intended sound; a generic pad match for an organ request is not enough. Choose a strong default
  without asking the user to do the search. Reuse a known sound when continuity is wanted.
- Judge the actual timbre and role, not the plugin brand or preset name. One synth can make many
  distinct sounds, while several presets can sound alike. Effects can shape a good choice, but
  adding reverb or bitcrushing to a habitual lead doesn't by itself make a new musical identity.
- Stay inside a sampled instrument's MIDI notes.
- Every plugin and sampled result has been played with a test note, and silent ones are left out.
  The note after each result says how it sounds: dark, warm or bright; whether a held note
  sustains or fades; how fast it starts; the lowest and highest test notes that played; and when
  its pitch isn't the written note. Choose by these and by what the part needs. You don't need
  the user to choose a sound. Write notes inside the range it plays.
- The rows shown are one page of what fits, not all of it and not a ranking of taste. If none of
  them is the sound you described, look at the next page or say it another way before you settle.
- A preset that made no sound in the test says so when you load it: `this preset made no sound in
  the sound test`. Choose another sound, or run `plugins "<name>" test "<preset>"` to test it again.
  The test also shows the pitch against the note written, such as `sounds an octave lower than
  written`, `the same pitch on every key` (a drum) or `more than one pitch on a key` (a chord or
  a sequence). When a sound is whole octaves off, write its notes that much higher or lower.

## Built-in instruments

A track's note clips play on a built-in
instrument instead of their samples (`docs/instruments.md`, "In songs"). The instruments with a
name are built in too.

| Command | Does |
|---|---|
| `instruments <the sound the part needs> [page=]` | Finds what can play a part; see "Choosing an instrument" in this topic. |
| `track set <t> instrument="<name>"` | An instrument by name. Its values: Volume, Attack, Release, Cutoff, Tune, Velocity sensitivity; a `(generated)` one has its own sound controls instead. A synth sound has the synth's values. |
| `track set <t> instrument=synth [preset=<name>]` | The synth. A preset is a synth sound of the **Instruments** list, by its name (any case): `preset="Warm pad"` is the same as `instrument="Warm pad"`. `instruments synth bass`, `lead`, `pad`, `keys`, `effects` or `drums` lists them. |
| `track set <t> instrument=drums [pads=<a>,<b>,...] [pad<n>=<sample>]` | The 16-pad drum sampler on keys 36 to 51 (`Base key` moves them). |
| `track set <t> instrument=sampler [sample=<name>]` | The sampler with one song sample; slices from its `chop` edit or its transients. |
| `fx <t> show instrument [<words>]` | Every control: exact name, value, range or choices. Words keep some: `filter`, `lfo 2`, `mod`. |
| `fx <t> set instrument <param>=<value> ...` | A value by name or id: a number in range, `n%`, a choice's name (`"A shape"=square`), `on` or `off`; `<param>=default` goes back to the preset's value. |
| `fx <t> set instrument preset=<name>\|none` | A new preset; the values set before it go. |
| `fx <t> set instrument sample=<name>\|none`, `pad<n>=<name>\|none` | The sampler's sample, a drum pad's sample. |
| `automate <t> "<param>" <bar:value> ... fx=instrument` | A lane on a parameter. |
| `track set <t> instrument=none` | Back to samples; the note clips need a sample first. |

Setting the same kind again keeps its preset, samples and values. Note clips on the track lose
their samples. A sample a pad or the sampler uses can't be removed. Every change is one undo
step.

The sampler's slices are in topic `slices`.

## Blocked plugins

The user can block a plugin in Settings > Plugins. `plugins` and `find plugin` leave a blocked
plugin out, and `fx <track> add plugin <name>` and `track set <track> instrument=plugin:<name>`
refuse it with `plugin '<name>' is blocked; the user can unblock it in Settings > Plugins`. Don't
look for another way to load it. You have no command that changes the block list or the plugin
folders; the user does that in Settings. A song that already uses a blocked plugin loads, and
that track plays silence until the user unblocks the plugin.
