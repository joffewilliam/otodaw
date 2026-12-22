# levels: read a render; the transport tools

## levels

You can't hear, so you check a render with numbers. `levels` renders bars with one stem a track
and reports on them. It is a line of a batch or a tool call; both give the same report.

| Line in a batch | Does |
|---|---|
| `levels verse`, `levels 9-16` | Renders that section or those bars and reports. |
| `levels all` | The whole song. `done` needs this one, newer than your last change. `levels render=all` is the same. |
| `levels` | Reports on the last render again. |

You don't need `levels` after each section. After a batch that changes notes, clips, patterns,
instruments, effects, sends or automation, `run` renders the bars it changed (the first 32 of
them) with stems and ends with their problem lines, the worst first, 8 at most. A batch that ends
with its own `levels` of those bars gets no second check. `levels <bars>` gives the whole report.

As a tool, `levels` takes `render` (bars, a section or `all`), or `source=live` with `seconds`
to read the meters while the song plays.

The report, in order:

```text
master: peak -1.3 dBFS, true peak -1.2 dBTP, -14.0 LUFS (loudest 3 s -7.6), rms -24.0 dB, width 26% (correlation 0.79), no clipping
  energy by band, %: sub 12, bass 4, low mid 32, mid 46, upper mid 3, presence 2, air 2
too bright: bars 1-64: 6-16 kHz holds 15% of the energy, 3.8 dB more than the reference tracks allow; riser holds 38% of it: lower riser about 4 dB
fullness: 1 to 8 tracks play across the bars; the level moves 18 dB between them
notes outside the key: none
key of the stems: bass in key, lead in key, kick no clear pitch
bass: peak -13.7 dBFS, true peak -13.7 dBTP, -21.7 LUFS (loudest 3 s -21.3), rms -35.5 dB, width 0% (correlation 1.00), no clipping
  energy by band, %: sub 84, bass 16, low mid 0, mid 0, upper mid 0, presence 0, air 0
```

- **master**, then one line a track: peak and true peak, loudness (LUFS, whole render and loudest
  3 s), RMS, stereo width, clipped places. Width 0 is mono; 50 is two unrelated channels; a
  correlation below 0 means left and right cancel in mono.
- **energy by band**: the share of energy in sub (under 60 Hz), bass (60 to 250), low mid (250 to
  500), mid (500 Hz to 2 kHz), upper mid (2 to 4 kHz), presence (4 to 8 kHz) and air (above 8 kHz).
  A bass belongs in sub and bass; a pad in low mid and mid; hats in presence and air. A track with
  energy where its role has none needs an eq cut there (topic `mixing`).
- **Problem lines**: one for each problem, with the bars, the track and what to do ("Problems in a
  render" in this topic). `no problems found` when there are none.
- **fullness**: how many tracks play and how far the level moves (topic `arranging`).
- **Key lines** (topic `key`).

What to read first: a track that peaks near 0 dBFS or clips (lower it); the master's bands against
the problem lines; a bass with little in sub and bass (it has lost its low end); width near 0 on
a full mix (topic `mixing`, "Width").

`measure <section>` says what to change against the genre (topic `render`); `levels` says how
much.

## Problems in a render

`levels` prints a line for each of these, and `done` says when the last render has any. The last
two rows can stop `done` (topic `done`). The line names the bars and, with stems, the worst track. Fix the track it names,
render the bars again with `levels <bars>`, and repeat until the line goes.

| Line | What it means | What to do |
|---|---|---|
| `harsh` | 2-6 kHz carries more than 200 Hz-2 kHz and most of the energy. | Cut 2-6 kHz on that track: `eq <track> add bell 3.5kHz -4dB q=1` (a track with no eq needs `fx <track> add eq lowcut 30Hz` first), or turn it down with `track set <t> vol=`. |
| `resonance` | One narrow peak at the same frequency stays far above the frequencies around it. | Cut that frequency: `eq <track> add notch <Hz>` or `eq <track> add bell <Hz> -6dB q=8`. |
| `clipping` | Samples sit flat at the top of the wave, cut off rather than rounded. | Turn down what makes the mix too hot with `track set <t> vol=`. Don't leave it to the master. |
| `low crest` | Peaks are close to the average level for a long stretch, as in a square wave. A pure tone such as a sine sub is not listed. | Turn the track down, or take off its distortion or limiter with `fx <track> remove <n>`. `fx <track>` lists its chain. |
| `phase` | Left and right barely match in a loud part. | Narrow the track: `track set <t> stereo=-50`, or `fx <track> add midside side=-6dB`. |
| `pushed loud` | Few tracks play, and the master raised this render 8 dB or more to full loudness, so every level in the report reads that much high. It needs stems. | In a render of part of the song, judge loudness from `levels all`. In a render of the whole song, raise the faders by the dB the line says, or add the parts that are missing. |
| `silent`, `no change`, `build doesn't rise`, `drop not bigger`, `rumble` | What the render shows over its bars. | The line says the change. Topic `done` lists the limits. |
| `same rhythm`, `restarts every bar`, `flat velocity`, `slow attack`, `repeating drums`, `drums on top`, `drums too quiet` | How the bars are written and played: read from the notes, and for the two drum level lines from the stems. | Topics `orchestration` and `performance`; topic `done` lists the limits. |
| `clashing notes`, `muddy low notes`, `two grooves`, `same chords all song` | Notes of two tracks a semitone apart, close notes held low, one track swung and one straight, one round of plain chords with nothing from outside the key. | Topic `chords`. Keep one you mean. |
| `too much low end`, `dull top end` and the other band lines, `mono` | Only on a render of the whole song: its spectrum and width against the genre's reference tracks. | The line names the tracks and the dB. |

A `harsh` or `resonance` line in quiet bars still counts: the fix is the same cut.

## Transport tools

The transport tools move the editor's playhead:

| Tool | What it does |
|---|---|
| `play` (`from` optional: a bar or section name) | Starts playing. |
| `stop` | Stops playing that you started. |
| `seek` (`to`: a bar or section name) | Moves the play position. |
| `loop` (`section`, or `all`, or `from` and `to`) | Sets the loop range. |
| `record` (`action` start, stop or cancel; `track`, `from`, `count_in`, `punch_from`, `punch_to`, `loop_from`, `loop_to`) | A recording pass on a track, as the record panel does. |

The transport belongs to the user. Rules:

- Use it only in your turn. The user can switch off play and record in Settings, Agent. Record is off
  until they switch it on. When a tool says the user has not allowed it, don't ask again in the same
  turn; say in `done` what you wanted.
- Never fight the user for the transport. If the user is playing, `play`, `stop`, `seek` and `loop`
  are refused. If the user is recording, every tool is refused until they stop.
- Don't play to check your work. Use `levels`. Play only when the user asked to hear something, and
  stop what you started.
- A recording pass you start ends when your turn ends. `record action=stop` keeps the takes in the
  song (a loop pass makes a take group; see `clip take` in topic `audio_clips`). The input, the monitor and the metronome
  are the user's to set; you can't change them.
