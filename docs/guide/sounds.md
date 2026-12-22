# Sounds: choose and load the sound of each part

Choose each part's sound before you write its notes. The sound decides the octave, the note
lengths and how many notes the part can carry.

## Which kind of sound

| The part is | Use | How |
|---|---|---|
| An acoustic or electric instrument: piano, strings, brass, woodwinds, guitar, bass guitar, choir, acoustic drums | A recorded instrument | `instruments <words>`, rows under **Instruments** with a range (`plays A0-A4`) |
| A synth sound: synth bass, lead, pad, pluck, arpeggio, stab, riser, sweep | The synth, from a preset you then shape, or built from nothing | `instruments synth bass` (also `lead`, `pad`, `keys`, `effects`), then topics `synth` and `synth_recipes` |
| Drum machine or electronic drums | One-shot samples in patterns, or the synth drum presets when the drums must be tuned or shaped | `find punchy kick` (topic `samples`); `instruments synth drums` |
| A mallet instrument or drawbar organ that must differ from the recording | A generated instrument | `instruments marimba`: the rows that end in `(generated)` |
| A loop, a vocal phrase, a texture, an impact, a real performance | A sample | `find <words>` (topic `samples`) |
| The hook, when nothing else gives it a character of its own | A sample cut up and played as notes | `sample` with `chop`, or `instrument=sampler` (topic `slices`) |
| A sound a plugin on this computer does better than all of the above | A plugin preset | rows under **Plugins** |

The instruments that come with the app need no plugin and play on every computer. Use a plugin
when its row fits the part better, not because it is a plugin: an orchestral library for a
legato string line, for example.

The user's own sample folders hold sounds no other song has. Before you settle the hook, the drums
and the texture, run `find` for each and compare what it lists with the built-in sounds.

## Compare before you choose

The first row of a search is the first of many that fit, not the best one.

1. Describe the sound this part of this song needs, not only the instrument:
   `instruments dark plucked bass short`, `instruments warm pad slow attack long tail`.
   The search reads bright, dark and warm; plucked and held; short and long; noisy and clean; a
   slow or fast attack; a long or short tail. It compares them with what a test note of each
   sound measured, not with names.
2. Run the search a second time with other words for the same part, or read the next rows
   (`instruments lead page=2`). Different words list different sounds.
3. Compare at least three rows by the note after each one, against the part's job:

| The row says | Matters for |
|---|---|
| `dark`, `warm`, `bright` | Where the sound sits. A bass is dark or warm. A lead needs to be brighter than the pad under it. Two bright sounds in one register fight. |
| `sustains`, `holds 4.6 s` or `fades out in 390 ms` | A held chord needs a sound that sustains. One that holds for a time goes quiet after it, so keep its notes shorter. A fast figure needs one that fades. |
| `attack 150 ms` | A slow attack blurs fast notes: under 20 ms for rhythm parts, slow for pads and swells. |
| `plays A0-A4` | Write the notes inside it. A note outside is silent, and the render says which. |
| `sounds an octave lower than written` | Write the part an octave higher than where it should sound. |
| `the same pitch on every key`, `no clear pitch` | A drum or a noise: it plays rhythm, not notes. |

4. Load the one that fits and say in your notes why. A synth preset is a start: shape it for the
   song (topic `synth`).

When no row fits, say the sound another way before you settle. A word that matched nothing is
named at the end of the list.

## Load a sound

| Command | Does |
|---|---|
| `track set <t> instrument="<name>"` | An instrument or synth preset by its name. Any case; the start of the name is enough when only one starts that way. |
| `track set <t> instrument=synth` | The synth with no preset, to build a sound (topic `synth`). |
| `track set <t> instrument=plugin:"<name>" preset="<preset>"` | A plugin instrument with a preset. Without `preset=`, its own default sound. |
| `track set <t> instrument=sfz:"<full path>"` | An SFZ file the user has, by its full path. The output names opcodes it leaves out and missing samples. |
| `track set <t> instrument=drums pads=<a>,<b>,...` | The 16-pad drum sampler: song samples on keys C2 (36) to D#3 (51). `pad<n>=<sample>` sets one pad. |
| `track set <t> instrument=sampler sample=<name>` | One song sample played across the keys (topic `slices`). |
| `track set <t> instrument=none` | Back to samples; the note clips need a sample first. |
| `plugins "<name>" presets` | Every preset the search knows for a plugin. `plugins` alone lists the plugins. |
| `plugins "<name>" test "<preset>"` | Plays test notes on a preset now and shows what they measured. |

```
track add arp
track set arp instrument="Arp pluck"
track set keys instrument="Grand piano"
track set pad instrument=synth
```

- Notes written without `octave=` on a recorded instrument start in the middle octave of its
  range; the reply says which (`octave 3`). With `octave=`, the notes are where you put them.
- A recorded or generated instrument has a few controls of its own. `fx <t> show instrument`
  lists them: Volume, Attack, Release, Cutoff, Tune and Velocity sensitivity for a recording; the
  sound controls for a generated one (mallet hardness, strike position, resonators, motor speed,
  drawbars, rotary speaker). Set one with `fx <t> set instrument "<control>"=<value>`.
- Use a generated instrument when the song needs what the recording can't do: a harder mallet, a
  shorter ring, a vibraphone motor, other drawbars. Otherwise use the recording.
- A drum kit (`Drum kit`, `Drum machine kit`, `Brush kit`) plays a different drum on each key.
  Its row names the keys (`C2 Kick, D2 Snare`). Topic `notes`, "Drum kit keys", shows how to
  write them. To find one drum, search for it: `instruments cowbell` names the kit and the key.
- A synth drum preset (`Synth kick`, `Synth snare`, `Synth clap`, `Synth closed hat`,
  `Synth open hat`) is one sound on every key, so it gets a track of its own. `Synth tom` follows
  the key.
- A preset that made no sound in the test says so when it loads. Choose another.

After you load and shape a sound, write a short phrase and run `levels <bars>`: its track line
shows the level and where the energy sits (topic `levels`).

## Blocked plugins

The user can block a plugin in Settings > Plugins. Searches leave it out, and loading it fails
with `plugin '<name>' is blocked`. Use another sound. Only the user can unblock it.
