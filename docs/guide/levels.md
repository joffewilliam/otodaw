# The levels tool, problems in a render, and the transport tools

These are tools like `run`, not commands. Call them as tools.

## levels

You can't hear, so you check a render with numbers. After `render`, call `levels`:

- `levels` reads the last render: the master and each track (when the render had stems), with peak
  (dBFS), true peak (dBTP), loudness (LUFS, whole file and loudest 3 s), RMS, the share of energy in
  sub, bass, low mid, mid, upper mid, presence and air, the stereo width and the clipped places.
  Width 0 is mono; 50 is two unrelated channels; correlation below 0 means the channels fight.
- `levels render="9-16"` (or a section name, or `all`) renders those bars with stems first. Use it
  after each section. It is the same render as the `render` command, as you.
- `levels source=live seconds=3` listens to the meters while the song plays. It reports silence if
  nothing plays.
- After the figures, `levels` lists problems in the render, one line each: bars, the worst track
  when the render has stems, and the cause. If there are none it prints `no problems found`. See
  "Problems in a render" in this topic.
- Then come the key lines of the render and, under `key problems`, each sound that is out of key
  or out of tune. A render with no stems prints `key: not checked on this render`. See topic `key`.
- Use it with `measure`, which says what to change. `levels` says how much: a track that peaks near
  0 dBFS or clips needs `track set <t> vol=`; a bass with little energy in `sub` and `bass` has lost
  its low end; a master with a low correlation may not hold in mono.

## Problems in a render

`levels` prints a line for each of these, and `done` says when the last render has any. The last
two rows stop `done` for a turn that built the song (topic `done`). The line names the bars and, with stems, the worst track. Fix the track it names,
render the bars again with `levels render=<bars>`, and repeat until the line goes.

| Line | What it means | What to do |
|---|---|---|
| `harsh` | 2-6 kHz carries more than 200 Hz-2 kHz and most of the energy. | Cut 2-6 kHz on that track: `eq <track> add bell 3.5kHz -4dB q=1` (a track with no eq needs `fx <track> add eq lowcut 30Hz` first), or turn it down with `track set <t> vol=`. |
| `resonance` | One narrow peak at the same frequency stays far above the frequencies around it. | Cut that frequency: `eq <track> add notch <Hz>` or `eq <track> add bell <Hz> -6dB q=8`. |
| `clipping` | Samples sit flat at the top of the wave. | Turn down what makes the mix too hot with `track set <t> vol=`. Don't leave it to the master. |
| `low crest` | Peaks are close to the average level for a long stretch, as in a square wave. | Turn the track down, or take off its distortion or limiter with `fx <track> remove <n>`. `fx <track>` lists its chain. |
| `phase` | Left and right barely match in a loud part. | Narrow the track: `track set <t> stereo=-50`, or `fx <track> add midside side=-6dB`. |
| `pushed loud` | Few tracks play, and the master raised this render 8 dB or more to full loudness, so every level in the report reads that much high. It needs stems. | In a render of part of the song, judge loudness from `levels render=all`. In a render of the whole song, raise the faders by the dB the line says, or add the parts that are missing. |
| `silent`, `no change`, `build doesn't rise`, `drop not bigger`, `rumble` | What the render shows over its bars. | The line says the change. Topic `done` lists the limits. |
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
