# Music creator app: commands

This is the guide for the song agent. You make a song the way a producer works in a DAW: find
samples, change them for the song, place clips on tracks, add effects, groups and sidechain, then
render and measure each section and fix it before you move on. You write short commands, never code.

## Run commands

```
python tools/music/daw/daw.py <song> <command ...>     one command
python tools/music/daw/daw.py <song> -                 many commands from stdin, one per line
python tools/music/daw/daw.py help [<command>]         usage and examples
```

Use the venv Python (`D:/New folder/tools/music/venv/Scripts/python.exe`) with `-I`.

- `<song>` is a file path or a name. `night_01` means `tools/music/songs/night_01.song.toml`.
- Put a whole section in one stdin batch. Lines that start with `#` are comments.
- A batch stops at the first line that fails. It says which line and why. The lines before it are
  saved; the song is as it was before the failing line. Fix that line and send the rest again.
- Every change saves the old file in `songs/.history/<song>/` (the last 50). `undo` steps back.
- Quote values with spaces: `key="D# minor"`, `notes "1 . . - | 1 . 5, ."`, file paths.
- Bars are 1-based and inclusive. `9-16` is bar 9 to the end of bar 16. `9` is bar 9. `9:2.5` is
  bar 9, beat 2.5. A section name works anywhere a bar range does.
- Values take units: `-3dB`, `120Hz`, `3kHz`, `120ms`, `35%`, `2b` (beats).

## Commands

Each command prints what changed in a line or two, with numbers where they help.

| Command | Example | Does |
|---|---|---|
| `new key= [bpm=] [bars=] [genre=] [force]` | `new key="D# minor" bpm=140 bars=86` | Starts the song file. bpm defaults to the genre's common tempo. |
| `song [bpm=] [key=] [bars=]` | `song bars=96` | Shows or changes the song. |
| `section <name> <bars> ...` | `section intro 1-8 build 9-24 drop 25-40` | Names the arrangement. `section remove <name>`. |
| `find <words> [key=] [bpm=] [length<] [loop] [n=]` | `find 808` | Lists library samples, best first, in the song key (`key=any` for all). `tune` is the semitones to the key. |
| `audition <sample or id>` | `audition bass.3` | Measures a song sample after its edits and writes a WAV to listen to; or shows a library sample's tags. |
| `sample <name> <id or file> [edits]` | `sample 808 sparky_808_eb tune D#1 fade out 20ms` | Adds or replaces a song sample. |
| `sample <name> + <edits>` | `sample 808 + drive 6dB` | Adds edits to the end. `sample <name> edits ...` replaces them. |
| `sample <new> <song sample> [edits]` | `sample bass_lo bass pitch -12` | Copies a song sample with more edits. |
| `sample <name> resample track\|group <name> <bars>` | `sample bassbus resample group bass 25-26 chop beats 1` | Renders a track or group (after its effects, before its fader) to a new sample. |
| `synth <name> <part> [recipe=] [note=] [seed=] [words]` | `synth growl1 growl seed=3 chop beats 1` | Builds a Surge sound from the genre recipes and keeps it as a sample. `synth` lists parts and recipes. The first build of a sound takes about 2 minutes; then it is cached. |
| `track add <name> [vol=] [pan=] [group=] [mute]` | `track add kick group=drums vol=-4` | Adds a track. |
| `track set <name> ...` | `track set bass vol=-3` | Changes a track: `vol=`, `pan=`, `group=` (or `none`), `mute`, `unmute`. |
| `track remove <name> [clips]` | `track remove fx2 clips` | Removes a track (and its clips). `track rename <old> <new>`. |
| `group <name> <tracks...> [vol=]` | `group bass bass_a bass_b sub` | Makes a group bus and routes tracks into it. |
| `return <name> <effect>` | `return verb reverb size=60% wet=100%` | Makes an effect bus. |
| `send <track> <return> <dB\|off>` | `send clap verb -14` | Sends a track to a return. |
| `sidechain <tracks...> from <key> [depth=] [release=]` | `sidechain bass from kick depth=6dB` | Ducks tracks or groups when the key track hits. `sidechain <track> off`. |
| `fx <track> add <effect>` | `fx bass add clip 6dB trim=-3dB` | Adds an effect at the end (`at=1` puts it first). |
| `fx <track> set <n\|effect> <values>` | `fx bass_a set ott depth=50%` | Changes values, keeps the rest. Starting with an effect name replaces it. |
| `fx <track> remove <n\|effect>` | `fx bass_a remove sat` | Removes an effect. `fx <track>` lists the chain; `fx list` shows every effect and range. |
| `automate <track> <param> <bar:value...>` | `automate bass_a cutoff 23:250Hz 24.9:2kHz 25:3kHz` | Draws a lane. `volume` and `pan` are the track's; any other name is an effect parameter on the track. `automate <track> <param> off`. |
| `clip <track> <bars> <sample> [loop] [beats=] [start=] [gain=]` | `clip choir 1-16 choir_dark` | Places an audio clip. `loop` repeats the sample to fill the clip. |
| `clip <track> <bars> <sample> notes "<text>" [glide=]` | `clip sub 25-40 808 notes "1 . . - \| 1 . 5, ." glide=60ms` | Plays a sample as an instrument. Notes are scale degrees of the song key; `.` holds, `-` rests, `5,` is the 5th an octave down. |
| `clip remove <track> [<bars>] [<sample>]` | `clip remove bass_a 25-32` | Removes the clips that start in those bars. `clip <track> [<bars>]` lists them. |
| `pattern <track> <bars> <sample> "<steps>" [loop] [gain=] [add]` | `pattern bass_a 25-32 bass "0 1 - 2 . - 8 - \| 0 1 - - 12 . - 3" loop` | Places a repeated pattern from one line (below). |
| `show [<bars>] [sound]` | `show 25-40 sound` | The arrangement as a grid with layer counts. `show sections`, `show tracks`, `show samples`. |
| `render [<bars>\|<section>\|all]` | `render drop1` | Writes WAV and MP3 to `reports/daw/<song>/`; prints loudness, master figures and per-bar levels. |
| `measure [<bars>\|<section>\|all]` | `measure drop1` | Renders and checks the bars against the genre and the reference project. Lists plain problems. |
| `undo [<n>]` | `undo 3` | Steps back n changes. |
| `help [<command>]` | `help pattern` | Usage, options and examples. |

### Sample edits

Edits run in order at render time; the source file is never changed.

`tune <note>` (measures the root, then shifts to the note), `pitch <semitones>`,
`stretch <from bpm> [<to bpm>]` (to the song tempo by default), `trim <start> <end>`
(`0.2s`, `200ms`, `2b`, `end`; past the end pads with silence), `fade in|out <time>`, `reverse`,
`chop beats <n>` (slices of n beats: `bass.0`, `bass.1`, ...), `chop onsets [<dB>]`,
`layer <sample> [<dB>]`, `drive <dB>`, `normalize [<peak dB>]`, `resample synth|track|group ...`.

Separate edits with spaces or commas: `tune D#1 trim 0 2b fade out 30ms`.

### Patterns

`pattern <track> <bars> <sample> "<steps>"` places one clip per hit and repeats the steps to fill
the bars. It replaces the track's clips that start in those bars (`add` keeps them).

| Step | Means |
|---|---|
| `x` | the sample |
| `3` | slice 3 of the sample (`bass.3`) |
| `clap2` or `bass_lo.4` | another song sample or slice |
| `.` | hold the last hit one more step |
| `-` | rest |
| `\|` | end of a bar |

A bar has 1, 2, 3, 4, 6, 8, 12, 16, 24 or 48 steps: 4 = quarter notes, 8 = eighths, 16 =
sixteenths, 12 = eighth triplets. With `step=1/8` (or `1/16`, `1/8T`) a pattern can have any
length. `loop` makes a held slice repeat; without it a held slice plays once and then rests.

```
pattern kick 25-40 kick "x - - - - - - - | x - - - - - x -"     kick on 1, extra on bar 2 beat 4
pattern clap 25-40 clap "- - - - x - - -"                        half-time clap on beat 3
pattern hats 25-40 hat "x x x x x x x x" gain=-3                 eighths
pattern growl_a 32 growl "0 1 2 3 4 5 6 7"                       a fill in bar 32 only
```

## Worked example: an 8-bar riddim drop

This batch was run as written (song `guide_drop`, 34 commands, 7 seconds with the samples cached).

```
new key="D# minor" bpm=140 bars=8
section drop 1-8

# find, then change the samples for the song
find 808
sample 808 sparky_808_eb tune D#1 fade out 20ms
find bass loop bpm=140-150
sample growl 3_150_asharp/chorus_saw_bass stretch 150 140 pitch -7 chop beats 1
sample kick kick_56
sample clap drums/clap_1
sample hat casiotone_mt_70/hats

# tracks and buses: one bass sound on several tracks with different chains
group drums vol=-3
track add kick group=drums
track add clap group=drums vol=-3
track add hat group=drums vol=-10
group bass
track add sub group=bass vol=-4
track add growl_a group=bass vol=-6
track add growl_b group=bass vol=-8
fx growl_a add eq lowcut 120Hz
fx growl_a add ott 35%
fx growl_b add eq lowcut 200Hz
fx growl_b add crush 10 mix=40%
fx growl_b add width 1.4
fx sub add eq highcut 120Hz
fx bass add clip 6dB trim=-3dB
fx drums add clip 2dB trim=-2dB
sidechain sub growl_a growl_b from kick depth=6dB release=120ms

# clips
pattern kick 1-8 kick "x - - - - - - - | x - - - - - x -"
pattern clap 1-8 clap "- - - - x - - -"
pattern hat 1-8 hat "x x x x x x x x"
clip sub 1-8 808 notes "1 . . - | 1 . 5, ."
pattern growl_a 1-8 growl "0 - 1 2 | 0 - 3 ."
pattern growl_b 1-8 growl "- 5 - - | - - - 6"
pattern growl_a 8 growl "0 1 2 3 4 5 6 7"        # fill at the phrase end

show
render
measure
```

`measure` answered with these problems (shortened):

```
- the mix peaks +1.2 dBFS before the master (over 0 dBFS): it arrives too hot; loudest is drums ...
- the bus clipper cuts 13.9 dB on 10.6% of samples: the peaks are too high for the loudness ...
- too few layers in drop: median 6 per bar, the reference drop sections have 7.5 to 10
- growl.0 (on growl_a) measures C1 +11c: not in D# minor: pitch -1.11 puts it on B
- clip [84] on sub play 808 at +0.3 dBFS: lower their gain= or add normalize to 808
```

Fix them, then measure again (also run as written):

```
sample 808 + normalize -1
fx kick add clip 4dB
track set drums vol=-6
audition growl.5                       # listen to a slice and read its pitch
sample growl_up growl pitch -1         # shift the whole bass towards the key
pattern growl_a 1-8 growl_up "0 - 1 2 | 0 - 3 ."
pattern growl_a 8 growl_up "0 1 2 3 4 5 6 7"
sample amb 3_150_asharp/chorus_verse_ambiance stretch 150 140 pitch -7
track add texture
clip texture 1-8 amb loop              # a 7th layer
measure drop
```

Two problems were left: the bus clipper still cut 12.9 dB on 10.5 % of samples (the bass group's
peaks, mostly the sub: clip them with `fx bass add clip 4dB` or lower the sub), and slice 3 still
measured G. Keep going until `measure` lists no problems, then move to the next section.

## Producer rules

From the EDMProd riddim project (`docs/music_research/projects/edmprod_riddim.md`).

- Layers: drops have 7 to 10 sounding tracks per bar; intros 5 to 7; builds 6 to 9. `measure`
  counts them.
- The bass is one sound, resampled and chopped into 1-beat slices (a few half beats), placed on
  two to four tracks with different chains (clean low pass, crushed and wide, filtered). About 4
  slice clips per bar in the first drop, up to 6.5 in the second, covering about 75 % of the beats.
  Use 5 or 6 different slices per section, some an octave down (`sample bass_lo bass pitch -12`).
- The sub is its own track, a held note clip under the bass, mono, low passed, ducked by the kick.
- Kick on beat 1, clap or snare on beat 3 (half-time). Sidechain every bass track or the bass group
  from the kick.
- Group the drums and the bass, and clip each group a little (`fx bass add clip 6dB trim=-3dB`).
  The mix must arrive near the target before the master: the master only polishes.
- Every 8-bar phrase ends with a fill in its last 1 or 2 bars: a bass FX run, a held growl note, a
  zap, a snare tail, or the drums cut for a beat. Before a drop: four eighth-note kicks, then a gap
  with vocal slices, then the drop on the downbeat.
- Drops change every 8 bars: the second half uses other slices, more slices per bar, more track
  changes, a ride or a new layer. Drop 2 sits higher (0, +1, +12 semitones) than drop 1.
- Levels per section against the loudest: intro about -26 dB, build -18 to -10 dB, false drop
  -5 dB, drop -3 to 0 dB, outro -20 dB.
- Work one section at a time: build it, `render`, `measure`, fix, then the next.
