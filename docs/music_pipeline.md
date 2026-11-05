# Music pipeline

Game music is written as Python code and rendered headlessly to loudness-matched, looping OGG
files. No music program window opens. Code lives in `tools/music/`; the large downloads live
outside the repo in `D:\New folder\tools\music\`.

## Rebuild from scratch

1. Install Python 3.11 and Git.
2. From the repo root, run:

   ```
   python tools/music/setup.py
   ```

   The script creates the venv from `tools/music/requirements.txt` (pinned versions), downloads
   every plugin and the audio analyzer from the URL in `tools/music/assets.lock.json`, checks its
   SHA-256, clones the sample libraries at their pinned commits, and writes the SFZ mappings. It needs no admin
   rights and opens no window. The sample libraries are about 15 GB with their git history.
3. Check an existing install without changing it:

   ```
   python tools/music/setup.py --verify
   ```

4. Measure the instruments (level and tuning) and render the catalogue clip:

   ```
   "D:\New folder\tools\music\venv\Scripts\python.exe" tools/music/catalogue.py
   ```

   Add `--recalibrate` after adding or changing an instrument: it measures each one from
   scratch and stores its octave fix (`transpose`) and fine tuning in `instruments.json`.
   The run takes about 5 minutes, because every plugin load waits 10 to 40 seconds.

## Make a new track

1. Copy `tools/music/songs/demo.py` to `tools/music/songs/<name>.py` and set `Song("<name>", ...)`.
2. Write the music in `build()` (see the example below).
3. Render and check it:

   ```
   "D:\New folder\tools\music\venv\Scripts\python.exe" tools/music/render.py <name>
   ```

4. Read `reports/music/<name>/<name>_check.txt`. Fix every `FAIL`; read every `WARN`.
5. Render every song: `render.py --all`. It renders each file in `songs/` that defines `build()` and
   prints the files it skips (helpers such as `theme_a_common.py`).
6. When a track is approved, copy `<name>_loop.ogg` (and `<name>_intro.ogg`, or `<name>_full.ogg`)
   into `assets/music/`. This step is manual on purpose.

## Write a song

Time is in beats from the song start. A song is an optional intro (`intro_bars`) and a loop
(`loop_bars`). Write the intro notes once in `[0, intro_beats)` and the loop notes once from
`intro_beats`; the renderer repeats the loop.

```python
from compose import Song, Note, Scale, progression, bass_line, drum_pattern, fill, swing, humanize, melody, shift
from fx import Curve, lofi, tape, pump
import pedalboard as pb

def build():
    s = Song("menu", bpm=110, intro_bars=1, loop_bars=8, seed=7)
    L0 = s.intro_beats
    chords, s.chords = progression(["Dm9", "G13", "Cmaj9", "A7#9"] * 2, beats_each=4, start=L0,
                                   style="drop2", low=55, high=79)
    s.track("keys", "fm_piano", notes=humanize(chords, seed=1, bpm=s.bpm), role="chords",
            level_db=-8, sends={"plate": 0.2})
    bass = bass_line([("Dm9", 4), ("G13", 4), ("Cmaj9", 4), ("A7#9", 4)] * 2, style="walking", octave=2,
                     start=L0, seed=3)
    s.track("bass", "upright_bass", notes=bass, role="bass", level_db=-4)
    drums = drum_pattern({"kick": "x.....x...x.....", "snare": "....X..g....X..g",
                          "hat": "xgxgxgxgxgxgxgxo"}, bars=8, start=L0)
    s.track("drums", "drumkit", notes=humanize(swing(drums, 0.3, 0.25), seed=2, bpm=s.bpm), role="drums",
            sends={"room": 0.15}, fx=[lofi(12, 26040, mix=0.3)])
    lead = melody("A5:1 C6:0.5 D6:0.5 r:1 F5:1 | ...", start=L0)   # note:beats tokens, r = rest
    s.track("lead", "vibraphone", notes=lead, role="melody", sends={"plate": 0.25})
    return s
```

Main helpers (all in `tools/music/compose.py`):

| Helper | What it does |
|---|---|
| `Scale(root, mode)` | Modes and pentatonics; `degree(d, octave)`, `contains`, `snap` |
| `progression(symbols, style=...)` | Chord symbols to voiced chords with smooth voice leading. Styles: `close`, `drop2`, `spread`, `shell`. Returns notes and the chord map for the lint |
| `voice(symbol, prev, style)` | One voicing, closest to the previous one |
| `bass_line(chords, style)` | `roots`, `root5`, `octaves`, `pumping`, `walking` (chromatic approach) |
| `drum_pattern(grid)` | Text grids: `x` hit, `X` accent, `g` ghost, `o` open hat (hat row). GM keys in `GM` |
| `fill(kind)` | `toms` or `snare` fill ending in a crash |
| `swing(notes, amount, grid)` | 0 straight .. 1 full triplet shuffle on 8ths (0.5) or 16ths (0.25) |
| `humanize(notes, seed, timing_ms, vel)` | Seeded timing and velocity variation |
| `melody(text)` | `"E5:1 G5:0.5 3:1 r:2"`: note name or scale degree, then beats |
| `Song.export_midi(path)` | MIDI of every track (the renderer writes one per track too) |

Effects (`tools/music/fx.py`), usable in any `Track.fx` list next to Pedalboard plugins
(`pb.Compressor`, `pb.Delay`, `pb.Chorus`, `pb.HighpassFilter`, ...):

| Effect | What it does |
|---|---|
| `Track.automation={"lowpass": Curve([(beat, hz), ...], "exp"), "q": 4}` | Filter sweeps (lowpass, highpass, bandpass) with resonance |
| `lofi(bits=12, rate=26040, mix)` | Sampler grit: sample-and-hold rate reduction, bit reduction |
| `tape(drive, warmth, hiss_db)` | Tape-style saturation, no vinyl noise |
| `pump(beats_every, depth_db)` | Note-free sidechain pumping |
| `Track.duck={"source": "drums", "depth_db": 4}` | Sidechain ducking from another track's audio |
| `gain_curve(Curve)` | Volume automation in dB |

Sampler, breaks and scratches (`tools/music/sampler.py`):

- `Sampler(path_or_audio).slice_transients()` / `.slice_grid(n)` / `.slice_beats(bpm, 0.25)`.
  Put it on a track with `instrument="sampler", sampler=...`. Note pitch 36 plays slice 0, 37
  slice 1, and so on. Per-note options in `Note.opts`: `rate` (varispeed), `semitones` (pitch
  shift, same length), `stretch`, `reverse`, `gate` (seconds), `stutter` (retriggers), `gain_db`.
- `render_break(bars, bpm, seed, swing_amt)`: plays a live-feel funk break on the VCSL kit,
  renders it and returns a `Sampler` cut into 16ths, ready to resequence. Use this instead of
  sampled breaks (no Amen, no Funky Drummer, no records).
- `ScratchSampler(audio)`: notes with `opts={"move": "baby" | "chirp" | "transformer"}` play
  turntable scratches; `scratch(sample, speed_points, fader_points)` draws your own.

## How rendering works

`render.py <song>` loads `songs/<song>.py`, then `engine.render`:

1. Renders each track once through its instrument (Surge XT or sfizz in Pedalboard, or the numpy
   sampler). Plugin tracks run in parallel processes and are cached by content hash in
   `D:\New folder\tools\music\cache\stems`, because loading a VST3 in Pedalboard on Windows takes
   10 to 40 seconds (it waits, it doesn't compute). A re-render with unchanged notes is fast.
2. Applies track effects, filter automation, level and pan, then the song's mix file if it has one
   (see Mixing), then sidechain ducks. Tracks are processed 6 at a time on threads; the result is
   bit-identical to one at a time.
3. Sums sends into the reverb buses: `plate` and `room` by default (`Song.sends`; kinds `plate`,
   `hall`, `room`, `chamber`). Reverbs are convolution with seeded synthetic impulse responses.
4. Mix bus: high-pass, shelves, glue compression. Master: true-peak limiter, then gain is
   iterated until the loop measures -16 LUFS integrated with true peak at or below -1 dBTP.
5. Loops: the loop is played 3 times (`Song.passes`) and pass 2 is kept, so the reverb tails
   from the loop end are already inside the loop start.
6. Writes to `reports/music/<song>/`: `_loop`, `_intro`, `_full` as 48 kHz 24-bit WAV and OGG
   Vorbis (quality 0.6), MIDI for the song and for each track, `_render.json`, `_check.txt`,
   `_spikes.json` (every spike-check event), and `stems/` when `MUSIC_STEMS=1` is set.

Worker limit: plugin tracks render in at most 8 worker processes. Set the environment variable
`MUSIC_WORKERS=<n>` (a whole number of 1 or more) to use fewer, for example when several agents
render at the same time. Each worker holds one loaded plugin and its stem. Measured peak RAM of one fresh
render (`theme_a_menu`, `MUSIC_NO_CACHE=1`, `MUSIC_WORKERS=3`, 2026-11-04): 13.4 GB working set,
14.9 GB private memory, summed over the main process and its workers (5 processes at the peak).
Plan for about 15 GB per render at 3 workers.

Render lock: only one render on the PC runs its plugin pass at a time, across every worktree
(`engine.plugin_lock`, in `tools/music/renderlock.py`, a lock on
`D:\New folder\tools\music\render.lock`). A second render prints "waiting for another render to
finish its plugin pass", with the holder's PID, start time and command, and starts when the first
is done. Cache hits skip the lock, so re-renders with unchanged notes don't wait. Several agents
can compose at once; their fresh renders queue.

The OS frees the lock when its holder dies. A holder that hangs without dying is stopped:

- The holder writes `render.lock.owner.json` next to the lock (PID, process create time, command
  line, start time) and deletes it when it lets go.
- A waiting render checks the holder every 30 s. If the holder and all its child processes
  together used less than 0.5 s of CPU time over the last `MUSIC_LOCK_STUCK_S` seconds (default
  300), it prints a line starting "render lock: the holder used no CPU for ..." with the holder's
  PID, start time and command, kills the holder and its children, and takes the lock. Plugin loads
  wait 10 to 40 s with little CPU and real renders always use CPU, so 5 minutes at no CPU means
  stuck. The time counts from when the waiter starts watching, so a holder that hung earlier is
  stopped `MUSIC_LOCK_STUCK_S` seconds after the next render starts waiting.
- The create time in the owner file must match the running process, so a PID that Windows has
  reused for another program is never killed. An owner file whose PID is dead is ignored.
- The holder watches its own plugin workers too. If they make no CPU progress for
  `MUSIC_LOCK_STUCK_S`, `render_plugins_parallel` kills them and stops with `WorkersStuck` ("... made
  no CPU progress ...") instead of hanging with the lock held. Render again; if it hangs again,
  render with `MUSIC_WORKERS=1` to find the instrument that hangs.

| Variable | Default | Use |
|---|---|---|
| `MUSIC_LOCK_STUCK_S` | 300 | Seconds at no CPU before a holder or a worker pool counts as stuck |
| `MUSIC_LOCK_POLL_S` | 30 | Seconds between checks of the holder's CPU time |
| `MUSIC_LOCK_PATH` | `D:\New folder\tools\music\render.lock` | Another lock file. Tests use a temp file so they never block real renders |

Lock tests (about 30 s, headless, temp lock files only):
`"D:\New folder\tools\music\venv\Scripts\python.exe" tools/music/tests/test_renderlock.py`.

Loop start: a note that humanize moved up to 50 ms (`engine.LOOP_WRAP_MS`) before the loop start
belongs to the loop. The renderer plays it once where it is (the first pass keeps its downbeat
hit) and also one loop later, at the end of every pass, just before the seam. The loop file keeps
the hit. Write loop notes at the loop start and humanize freely; songs need no workaround.

Godot options:

- Two files: play `<song>_intro.ogg` once, then `<song>_loop.ogg` with `loop = true`
  (for example with `AudioStreamPlaylist` or `AudioStreamInteractive`).
- One file: `<song>_full.ogg` with `AudioStreamOggVorbis.loop = true` and
  `loop_offset = <intro seconds>` (printed in the check report header). Playback loops back to
  the loop start, not the file start.

## Read the checks

`reports/music/<song>/<song>_check.txt` starts with the toolchain versions. Each line is
`PASS`, `WARN` or `FAIL`:

| Check | Pass rule |
|---|---|
| loudness (loop) | -16 LUFS integrated, within 0.5 |
| true peak | at or below -1.0 dBTP (4x oversampled) |
| clipping | no samples at full scale |
| loop seam (wav / ogg) | the sample step across the wrap is no bigger than 99.9 % of the steps inside the loop, and the spectral change across the wrap is no bigger than 99 % of the changes inside |
| intro -> loop join | same test where the intro meets the loop |
| silence / dropouts | no 50 ms window under -60 dBFS, no digital silence over 10 ms (WARN) |
| stereo / mono | L-R correlation over 0.2 and mono fold-down loses under 3 dB (WARN) |
| band balance | each band within 6 dB of a rough pop/game reference (WARN, a guide only) |
| momentary loudness (400 ms) | loudest 400 ms window at most 4 LU above the integrated loudness (WARN over +4, FAIL over +6) |
| short-term loudness range | 10th to 95th percentile of the 3 s loudness, EBU gating (WARN over 8 LU) |
| presence band 2-6 kHz | every 400 ms window's 2-6 kHz energy within 6 dB of that band's median (WARN over +6 dB, FAIL over +9 dB) |
| sudden entrances | no 400 ms window more than 6 LU louder than the 4 s before it (FAIL) |
| melody vs chords | `role="melody"` notes on beats 1 and 3 that sit a minor 2nd above a chord tone (WARN) |
| parallel 5ths / 8ves | in `role="chords"` tracks (WARN) |
| instrument ranges | notes outside the catalogue range (FAIL) |
| mud | more than 3 non-drum voices under 250 Hz at once (WARN) |
| catalogue tuning | every pitched instrument within 10 cents (from `catalogue.py`) |
| key (analyzer) | the audio analyzer hears `Song.key` or its relative key (WARN). Only when the song sets `key`, for example `Song(..., key="E major")` or `"C# minor"` |

Set `Song.chords` (the chord map `progression` returns) and track roles, or the score checks
have nothing to read.

### Spike checks

Every song is mastered to -16 LUFS integrated, so a part that comes in far too loud only shows up
in short windows. Four checks in `check.check_spikes` look for it, on every render:

- Windows are 400 ms long and step by 100 ms. Loudness is BS.1770 K-weighted (the same meter as the
  integrated loudness). The presence band is a 4th-order 2-6 kHz band-pass, where the ear is most
  sensitive: a high part at the same meter level sounds much louder there.
- The checks read the intro, the loop and the first 5 s of the loop again, so the intro -> loop
  join and the loop wrap are inside the windows. Windows that cross the wrap are listed as "after
  the loop wrap".
- Sudden entrances skip the first 4 s of the file (it starts from silence) and windows quieter
  than integrated - 10 LU (a quiet part rising from silence is not a spike).
- Each flagged run of windows (windows less than 0.5 s apart merge) is listed under its check with
  the loudest window's time in `_loop` and `_full`, its loop bar and beat (bar 1 is the loop's first
  bar; beats in song beats), and its section when the song file has a `SECTIONS` map
  (`{name: (first bar, end bar)}` or `{name: first bar}`, 0-based loop bars).
  The text report lists the 12 worst per check; `<song>_spikes.json` has all of them.

Find the tracks behind each spike: set the environment variable `MUSIC_STEMS=1` and render as
usual. It writes `reports/music/<song>/stems/`: one 32-bit float WAV per track (after its
effects, level, pan and ducking, before the mix bus and master), one per reverb return
(`bus_plate.wav`, ...), and `stems.json` with the master gain. The stems are laid out like
`<song>_full.wav` (intro, then loop pass 2). They take about 70 MB per track for a 3-minute song.
The mastered files are bit-identical with and without stems. A render without `MUSIC_STEMS`
deletes old stems, so they never describe a different render.

With stems, every flagged window names its top 3 tracks:

- momentary loudness: ranked by K-weighted loudness in the window, with each track's share.
- presence band: ranked by 2-6 kHz energy, with each track's share of the band.
- sudden entrances: ranked by how much each track rose against its own previous 4 s.

Track levels are the stem level plus the master gain. The mix-bus compressor and the limiter are
not applied, so they are close, not exact.

### Soft mix rules

Game music plays for a long time under play. Nothing may jump out of it.

- High-register parts (glockenspiel, xylophone, ocarina, recorder, high flute, formant vocal chops,
  scratches, bells) sit at least 6 dB below the lead in the 2-6 kHz band.
- Parts enter with a fade (`gain_curve`, a filter sweep) or at low velocity, never at full level on
  a downbeat after a quiet bar.
- High percussion (hats, shakers, bells, tambourine) is sparse and quiet: ghost notes, not
  every 16th.
- Every new track runs the spike checks with `MUSIC_STEMS=1` and fixes every `FAIL` before review.

## Listening report

Every render (full and `--mix-only`) runs the audio analyzer, audio-analyzer-rs 1.0.0
(`D:\New folder\tools\audio-analyzer\v1.0.0\cli.exe`, pinned in `assets.lock.json`), on the
`_full` WAV (the `_loop` WAV when the song has no intro). It runs while the checks do, so it adds
almost no time. The whole report goes to `reports/music/<song>/analysis.txt`; the render summary
prints the lines below after the checks. If the analyzer is missing, the render prints one line
saying so and carries on. `MUSIC_ANALYZER=<path to cli.exe>` uses another copy.

| Line | What it means |
|---|---|
| key | The key the analyzer hears, with its confidence (0 to 1). Below about 0.5 it is a guess |
| tempo guess | Often double or half the real tempo. Nothing checks it |
| brightness | Spectral centroid: the average frequency, weighted by energy. Higher sounds brighter |
| rolloff | Most of the energy sits below this frequency |
| bands | Energy of 7 bands (sub_bass 20-60 Hz, bass 60-250, low_mid 250-500, mid 500-2k, upper_mid 2k-4k, presence 4k-6k, brilliance 6k-20k), in dB of their sum |
| crest factor | Peak over RMS in dB. Higher is more dynamic, lower is more compressed |
| section boundaries | Times where energy, spectrum, harmony or texture change, with the bar (bar 1 = file start, intro included) and confidence |

Read the numbers against another render, not as targets: compare the same song before and after a
change, or against a theme that sounds right.

- Too dark or muffled: brightness falls (theme_c_lobby measures 2593 Hz), and upper_mid, presence
  and brilliance drop further below bass.
- Too harsh: brightness rises, and upper_mid or presence climbs toward mid. The presence spike
  check catches short harsh moments; the bands show the whole song.
- Boomy: bass or sub_bass rise against the other bands, compared with a reference song.
- Section boundaries that fall on bar lines where the song changes section show the change is
  heard. A section change with no boundary near it may be too subtle.

Compare with an older version: copy `reports/music/<song>/<song>_full.ogg` out of the render
folder, for example to `reports/music/<song>_before.ogg`, then render with `--compare`:

```
"D:\New folder\tools\music\venv\Scripts\python.exe" tools/music/render.py <song> --compare reports/music/<song>_before.ogg
```

The render overwrites the files in its folder, so `--compare` refuses a file from there. The analyzer's A/B compare goes to
`reports/music/<song>/compare.txt` (A is the new render, B the old file); the summary prints only
the rows that changed. Two files without a render:
`... tools/music/listen.py compare <new> <old> [<out.txt>]`. One file:
`... tools/music/listen.py <file>` (prints the summary, saves `<file>.analysis.txt`).

Agents in new Claude sessions also have the analyzer as the MCP server `audio-analyzer`
(`mcp-server.exe`, registered for the user), so they can ask it about any audio file directly.
Sessions that started before it was registered don't have it; use `listen.py` there.

Analyzer tests (about 5 s): `... tools/music/tests/test_listen.py`.

## Mixing

The mix layer changes how a finished song sounds without touching its notes: levels, volume rides,
fades, EQ, a presence tamer, compression, transient softening, warmth, width, sends and the master.
It runs after the instrument render, so a remix loads no plugin.

### The mix file

Each song may have `tools/music/mixes/<song>.json` (`<song>` is the `Song` name). A song without
one renders exactly as before (bit-identical). Every key is optional. Per track, in the order the
engine applies them:

| Key | What it does |
|---|---|
| `eq` | List of bands: `{"type": "highpass" or "lowpass", "hz", "slope": 12}` (6 to 48 dB per octave), `{"type": "low_shelf" or "high_shelf", "hz", "db", "q": 0.707}`, `{"type": "bell", "hz", "db", "q": 1.0}` |
| `tame` | Presence tamer: a dynamic EQ cut on one band that only acts while the band is loud. `low_hz` 2000, `high_hz` 6000, `above_db` 3 (threshold over the part's typical band level) or `threshold_db`, `ratio` 4, `attack_ms` 5, `release_ms` 120, `knee_db` 6, `max_cut_db` 9 |
| `comp` | Compressor (stereo-linked, RMS per 1.3 ms block): `threshold_db` or `above_db` 0, `ratio` 3, `attack_ms` 10, `release_ms` 150, `knee_db` 6, `makeup_db` 0 |
| `limit` | Soft limiter: `ceiling_db` -6, `release_ms` 80 |
| `soften` | Transient softener (turns down the start of each hit, like a slower attack): `attack_ms` 15, `amount_db` 4, `release_ms` 60 |
| `saturation` | Tape warmth, 0 to 1, level-matched |
| `gain_db`, `pan` | Added to the song's level; replaces the song's pan |
| `width` | Stereo width: 0 mono, 1 as is, over 1 wider |
| `volume` | Volume automation (list, below) |
| `mute` | `true` silences the track and its sends |
| `duck` | Replaces the song's duck: `{"source": "kick909", "depth_db": 3, "attack_ms": 5, "release_ms": 120}`; `depth_db` 0 turns it off |
| `sends` | Replaces send levels: `{"plate": 0.4}` |
| `send_volume` | Automation per send: `{"plate": [ ... volume items ... ]}` |

Thresholds in dBFS are on the track before its level and pan. `above_db` measures from the part's
own typical level (the median of the blocks where it plays), so you rarely need dBFS numbers. The
render prints each tamer's and compressor's threshold and how much it cut.

Volume items (they add up, in dB):

| Item | Effect |
|---|---|
| `{"ride": ["17:1", "25:1"], "db": -4, "ramp": "1 beat"}` | -4 dB from bar 17 to bar 25; the ramps sit just outside, so the part is fully down from the first note |
| `{"fade_in": "H2", "len": "2 bars", "from_db": -100}` | Drops to `from_db` within 10 ms at the position, then rises to 0 dB |
| `{"fade_out": "80:1", "len": "1 bar", "until": "81:1"}` | Falls to -100 dB (`to_db`), stays down until `until` (default: the loop end), then comes back |
| `{"points": [["33:1", 0], ["37:1", -6, "db"]]}` | Free breakpoints; ends hold, and loop points wrap around the seam |

Curves: `"curve": "smooth"` (default, S-shaped), `"lin"` (straight in amplitude), `"db"` (straight in
dB). Positions: `"17:2.5"` is loop bar 17, beat 2.5 (both count from 1, like the spike report);
`"intro 1:1"`; a section name from the song's `SECTIONS` (`"H2"` is its first beat, `"H2 end"`
just after its last); `"62.3s"` is seconds in `<song>_full`. Lengths: `"2 bars"`, `"1 beat"`,
`"250 ms"`, `"1.5 s"`, or a number of beats. Loop automation plays on every loop pass and wraps
across the seam, so the loop file stays seamless. Intro positions only act in the intro.

Song-wide keys:

| Key | What it does |
|---|---|
| `preset` | `"soft"`: gentle master glue (-22 dB, 1.5:1, 30 ms / 300 ms), presence tamer on melody, keys, vocal and fx tracks, slower attacks on melody, keys and drums, a 14 kHz low-pass on the master. Everything else in the file overrides it |
| `roles` | Settings for every track of a role: `{"drums": {"soften": {"amount_db": 3}}}`; track settings override them |
| `buses` | Add or change send buses: reverbs (`kind` plate, hall, room, chamber; `decay`, `predelay_ms`, `return_db`) or a tempo delay `{"kind": "delay", "beats": 0.75, "feedback": 0.3}` |
| `bus` | On the summed mix, before the mix-bus chain: `eq`, `comp`, `volume` (section fades for the whole song) |
| `master` | `target_lufs`, `ceiling_dbtp`, any key of `engine.MASTER_DEFAULTS` (`glue_threshold_db`, `glue_ratio`, `high_shelf_db`, ...), and `eq` (after the glue, before the limiter) |

A `"why"` key on any item or setting is a note for people; the engine ignores it. Unknown keys and
track names are errors, so typos don't pass silently.

### Worked example

A calm track where the strings are too loud in the bridge, the pad should fade in, the flute is
harsh and the marimba needs some room:

```json
{
  "tracks": {
    "violins": {
      "volume": [{"ride": ["41:1", "49:1"], "db": -4, "why": "bridge: strings 4 dB down for 8 bars"}]
    },
    "pad": {
      "volume": [{"fade_in": "H2", "len": "2 bars"}]
    },
    "flute": {
      "eq": [{"type": "bell", "hz": 3200, "db": -2, "q": 1.4}],
      "tame": {"above_db": 3, "ratio": 3, "max_cut_db": 6}
    },
    "marimba": {
      "gain_db": -2,
      "soften": {"attack_ms": 15, "amount_db": 3},
      "sends": {"plate": 0.35}
    }
  }
}
```

Then remix and read the checks:

```
"D:\New folder\tools\music\venv\Scripts\python.exe" tools/music/render.py <song> --mix-only
```

### Remix from the cached stems (`--mix-only`)

`render.py <song> --mix-only` builds the song, loads every instrument stem from the stem cache and
runs everything after it: track effects, the mix file, sends, reverbs, mix bus, master, loudness,
the WAV and OGG files and the checks. It loads no plugin and never takes the render lock, so it
never waits for another render. It skips the MIDI files (the notes did not change). If a stem is
not cached (the notes or the instrument changed), it stops and names the tracks: run a normal
render first. A normal render applies the mix file too, and its plugin pass still takes the lock
only for stems that are not cached.

Other options: `--no-mix` renders the song as written, ignoring its mix file; `--out <folder>`
writes somewhere other than `reports/music/<song>/` (one song only).

Measured on `theme_b_lobby` (3:45 loop; 3 passes plus the tail make 11 minutes of audio per track;
20 tracks), 2026-11-05, on a PC shared with other renders:

| Run | Render | Checks | Peak RAM |
|---|---|---|---|
| `--mix-only`, no mix file | 40 to 45 s | 7 to 11 s | about 14 GB |
| `--mix-only`, with its mix file (2 tamers, 8 rides) | 62 s | 11 s | 14.1 GB |
| `--mix-only` with `MUSIC_STEMS=1` (writes stems, checks name culprits) | 65 s | 41 s | 13.8 GB |

The time goes into processing 11 minutes of 48 kHz audio per track (the renderer plays the loop 3
times and keeps pass 2), not into plugins. A full render with every stem cached took 77 to 88 s
before this change. Each render phase's time is printed after the checks and stored in
`<song>_render.json` (`phase_s`).

### Auto-tamer

`tools/music/tamer.py` reads a song's spike report and proposes mix-file changes that fix each
spike. It never touches the song file.

```
"D:\New folder\tools\music\venv\Scripts\python.exe" tools/music/tamer.py <song>              # show
"D:\New folder\tools\music\venv\Scripts\python.exe" tools/music/tamer.py <song> --write      # write the mix file
"D:\New folder\tools\music\venv\Scripts\python.exe" tools/music/tamer.py <song> --rounds 3   # write, remix, check, repeat
```

It needs a spike report with culprit tracks (render with `MUSIC_STEMS=1`). For each flagged
window, for the track carrying it (at least 40 % of the window):

- presence band and momentary loudness: a ride over the bar(s) of the spike, deep enough to bring
  the window 1 dB under the WARN line (worked out from the track's share), at most 6 dB per round;
- presence band: the track's presence tamer (`above_db` 3, ratio 3, at most 6 dB), once. Rides in
  the round that adds it are half depth, because the tamer does part of the work;
- sudden entrances: a fade-in from -9 dB over 2 beats where the track comes in.

Overlapping rides merge. A later round deepens the rides it wrote before (at most -12 dB) instead
of stacking new ones. `--rounds` remixes with `--mix-only` and `MUSIC_STEMS=1` after each round and
stops when nothing is left to fix.

Its proposal for `theme_b_lobby` (the menu track), from the original render:

```
theme_b_lobby: 3 FAIL, 14 WARN spike events in theme_b_lobby_spikes.json
flute
  add presence tamer: 2-6 kHz, 3 dB over the part's typical level, ratio 3, at most 6 dB
  ride -2 dB from 11:1 to 13:1 (1-beat ramps)   (presence WARN +8.5 at loop bar 12 beat 4.0 (section H1) (flute 90%))
  ride -2.5 dB from 16:1 to 17:1 (1-beat ramps)   (presence FAIL +9.6 at loop bar 16 beat 1.9 (section H1) (flute 97%))
  ride -2.5 dB from 59:1 to 61:1 (1-beat ramps)   (presence FAIL +9.3 at loop bar 60 beat 4.0 (section H2) (flute 92%))
  ride -2.5 dB from 64:1 to 65:1 (1-beat ramps)   (presence FAIL +10.0 at loop bar 64 beat 1.9 (section H2) (flute 98%))
  ride -2 dB from 82:1 to 83:1 (1-beat ramps)   (presence WARN +8.8 at loop bar 82 beat 1.9 (section T) (flute 96%))
recorder
  add presence tamer: 2-6 kHz, 3 dB over the part's typical level, ratio 3, at most 6 dB
  ride -1.5 dB from 18:1 to 19:1 (1-beat ramps)   (presence WARN +7.7 at loop bar 18 beat 2.2 (section B) (recorder 91%))
  ride -2 dB from 22:1 to 24:1 (1-beat ramps)   (presence WARN +8.9 at loop bar 22 beat 2.2 (section B) (recorder 94%))
  ride -1.5 dB from 78:1 to 79:1 (1-beat ramps)   (presence WARN +7.5 at loop bar 78 beat 2.2 (section C) (recorder 90%))
```

One round fixed every spike (the second round found nothing to fix). Spike checks before and after:

| Check | Before | After |
|---|---|---|
| a. momentary loudness | WARN, +4.3 LU (recorder, bar 23) | PASS, +3.9 LU (bar 39) |
| b. short-term loudness range | PASS, 3.9 LU | PASS, 3.2 LU |
| c. presence band 2-6 kHz | FAIL, +10.0 dB (flute, bar 64); 3 FAIL, 8 WARN | PASS, +5.7 dB (bar 22) |
| d. sudden entrances | PASS, +4.8 LU | PASS, +4.7 LU |
| loudness, true peak | -16.00 LUFS, -4.06 dBTP | -16.00 LUFS, -3.92 dBTP |
| loop seam, intro -> loop join | PASS | PASS |

The mix is `tools/music/mixes/theme_b_lobby.json`. The approved menu track in `assets/` is
unchanged; the remixed files are in `reports/music/theme_b_lobby/` and the original render is kept
in `reports/music/theme_b_lobby_original/`.

## Instruments

`tools/music/instruments.json` lists every instrument: engine, source, licence, playable range,
use, test note, measured gain and tuning. `catalogue.py` rebuilds it, renders one note per
instrument to `reports/music/catalogue_clip.wav`, and writes `catalogue_report.txt`.

- Surge XT patches are factory `.fxp` files, named `Folder/Patch` under
  `SurgeXTData/patches_factory`. To use another patch, add a catalogue entry and rerun
  `catalogue.py`. A patch stored as a file in the repo works too: give an absolute `.fxp` path.
- SFZ instruments are generated into `tools/music/sfz/` by `make_sfz.py` (VSCO 2 CE) and
  `make_sfz_vcsl.py` (VCSL drum kit and extras). They use `$VSCO` / `$VCSL` for the library
  root; `plugins.resolve_sfz` fills in the real path into the cache.
- VSCO 2 CE names its files with C3 = MIDI 60 (measured), so the mappings shift them up an
  octave. The VCSL shifts are in `make_sfz_vcsl.OCTAVE_SHIFT`, also measured.

How plugin state is set from code (no GUI, no user profile): Pedalboard's `raw_state` for a
VST3 is JUCE's wrapper (`VC2!`, length, XML with the component state in JUCE's own base64).
Surge XT's component state is an `.fxp` patch minus its 60-byte header. sfizz's component state
is a version number, the `.sfz` path as a length-prefixed string, then its settings.
`tools/music/plugins.py` builds both. Surge loads a new patch on its next audio block, so the
engine renders 0.5 s of silence first.

## Sample libraries

The sample libraries found on 2026-11-05 (drums, bass and guitar, keys and orchestra, vocals and
FX) are listed in the `libraries` part of `tools/music/assets.lock.json`: URL, SHA-256 and size of
every file, archive kind, licence, author, credit line, and two flags, `redistribute` and `ai_ok`.
`setup.py` installs each one to `D:\New folder\tools\music\libs\<name>\`. The research reports
and original downloads are in `D:\New folder\tools\music\incoming\<group>\REPORT.md`.

| Command | What it does |
|---|---|
| `setup.py --libs big_rusty_drums,akir` | Installs only these libraries |
| `setup.py --seed "D:/New folder/tools/music/incoming"` | Hard-links files already on disk into the download cache (`dl\`) when their SHA-256 matches, then installs |
| `setup.py --verify` | Checks every cached file's SHA-256 and that each library is unpacked from the locked files |

Some hosts block scripts (Google Drive for BJAM, the Sonniss host, the Sonic Palimpsest page).
For those, `setup.py` stops and prints the source, the file name, the folder to put it in and the
expected SHA-256. A file placed there by hand is accepted when its SHA-256 matches.

Instrument groups have their own catalogue files in `tools/music/instruments.d/`: `drums.json`,
`bass_guitar.json`, `keys_orch.json` and `vox_fx.json`. `catalogue.load_catalogue()` merges them
with `instruments.json` and stops with an error when a name appears twice. Don't change
`instruments.json` entries: old songs must render the same.

### Add a library

1. Add an entry to `libraries` in `assets.lock.json`: `name`, `group`, `kind` (`zip`, `7z`, `rar`,
   `tar` or `files`), `dest` (`libs/<name>`), `files` (each with `url`, `sha256`, `size` and
   `name`, or `path` for `kind: files`), `licence`, `author`, `home`, `credit` (the credit line, for
   CC BY), `redistribute`, `ai_ok`, `use`, and `manual` when the host blocks scripts.
2. Run `setup.py --libs <name>` (add `--seed <folder>` when the file is already on disk).
3. Run `credits.py`. It rewrites `tools/music/CREDITS.md` and the CC BY lines in
   `assets/third_party/CREDITS.md`. `tests/test_samples.py` fails while either is out of date.

### Add an instrument

1. Add an entry to your group's file in `instruments.d/`. Required: `engine` (`sfizz`), `source`
   (`libs:<library>/<path to .sfz>`), `licence`, `use`, `key_range` (or `range`), `test_note`,
   `pitched` and `gain_db` (start at 0). Optional: `library`, `keep_keys`, `vel_range`, `trim_db`,
   `sfz_overrides`, `params`, `transpose`, `fine_tune_cents`.
2. Measure it: `MUSIC_WORKERS=3 venv/Scripts/python.exe tools/music/measure_instrument.py <name>`.
   The table shows level by velocity per key, the largest step and where, the offset from
   neighbouring keys (pitched instruments), the round-robin spread, a suggested `gain_db` and the
   tuning. It ends with the check result.
3. Fix what the check reports, then measure again:
   - A velocity-layer jump: lower the bottom of that layer with an `sfz_overrides` rule, or raise
     `vel_range`'s low end past it.
   - A hot or quiet note: a `trim_db` entry for that key.
   - A dead or broken key: leave it out of `key_range` or `keep_keys`.
4. Copy the suggested `gain_db` and, for pitched instruments, the measured `tune_cents` into the
   entry. `check_tuning` fails a render when a pitched instrument has no `tune_cents`.
5. Render a short pattern with `render.py` and read the check report.

The new fields:

| Field | Meaning |
|---|---|
| `key_range` | `[low, high]` usable keys. Also the playable range that `check.py` checks the score against. |
| `keep_keys` | Only these keys are kept; the wrapper drops every other region (for example a kit without toms). |
| `vel_range` | `[low, high]` usable velocities. The engine clamps every note's velocity into it. |
| `trim_db` | `{"<key>": dB}` per-key level change. The wrapper adds it to each region's inherited `volume`; a region that covers keys with different trims is split per key. |
| `sfz_overrides` | `[{"keys": [lo, hi], "vel": [lo, hi], "opcodes": {...}}]`. Opcodes appended to every region on those keys whose velocity layer overlaps `vel`, so they win over the library's own values. Typical use: `amp_velcurve_<layer bottom>` to lower a layer that comes in too loud. |

How it works: when an instrument has `keep_keys`, `trim_db` or `sfz_overrides`, `sfzwrap.py`
writes a flattened copy of the library's `.sfz` into `D:\New folder\tools\music\cache\sfz_wrap\`,
with includes inlined, defines filled in and `default_path` pointing at the library. Library files
are never edited. The stem cache key includes these fields only when they are set, so existing
instruments keep their cached stems.

### Measuring and the check

`measure_instrument.py` renders hits through the same plugin path as a song (sfizz with the
wrapper, but without `trim_db`). Each grid point is hit 4 times to walk the round robins, 0.4 s
apart, and its level is the RMS of the first 0.25 s. Velocities run 1 to 127 in steps of 2, plus
100 and 127. Instruments with up to 16 keys are swept on every key; wider ones get the sweep on 16
keys across the range and every key at velocities 32, 64, 96 and 120 for the neighbour test.
Renders are cached, so a repeat run with the same settings takes seconds. A 7-key multi-mic kit
takes about 2 minutes with `MUSIC_WORKERS=3`. The results go to
`reports/music/instruments/<name>.json` and `.txt` (ignored by git).

`check.py` runs "instrument levels" on every render. It reads the saved measurements, applies
`vel_range`, `key_range`, `keep_keys` and `trim_db`, and fails when:

- an `instruments.d` instrument has no measurement, or it is out of date (source, overrides or
  `keep_keys` changed since);
- any key steps more than 3 dB between neighbouring measured velocities inside `vel_range`;
- a pitched instrument's key sits more than 3 dB off the median of up to 3 measured keys each side;
- a key is silent inside `vel_range`.

Drum kits skip the neighbour test: their keys are different drums. `instruments.json` entries
(VSCO 2 CE, VCSL, Surge) are exempt unless someone measures them.

sfizz prints "Someone asked for a buffer of size 2048; only 1024 available... exiting callback"
during renders. It does so for the VCSL kit too. A check on 1,500 rendered blocks of the Big
Rusty kit found no silent block, so the message does not drop audio.

### Reverb from recorded impulse responses

A reverb bus (in `Song.sends` or a mix file's `buses`) can use a recorded IR:
`{"kind": "ir", "ir": "palimpsest_slip", "predelay_ms": 10, "low_cut_hz": 200, "high_cut_hz": 9000, "tail_s": 2.5, "return_db": -4}`.
`ir` is a name from `fx.IR_FILES` or a path relative to the libs folder. `fx.load_ir` resamples
the file to 48 kHz, cuts the silence before the direct sound, applies the pre-delay, cuts and
tail (with a 50 ms fade), and normalizes it like the synthetic IRs. The result is cached in
`cache\ir\`. The bus's own `hpf_hz` and `lpf_hz` still apply before the convolution.

| Name | Source |
|---|---|
| `palimpsest_room` | Sonic Palimpsest, Commissioner's House drawing room (small room) |
| `palimpsest_ropery` | Sonic Palimpsest, Ropery (about 0.9 s, medium hall) |
| `palimpsest_slip` | Sonic Palimpsest, Number 3 Covered Slip (3 to 4.6 s, big hall) |
| `voxengo_musikverein` | Voxengo, Musikvereinsaal (1.45 s) |
| `voxengo_church` | Voxengo, St Nicolaes Church (3.4 s) |
| `akir_spring`, `akir_spring_small`, `akir_spring_dual` | Adventure Kid spring IRs |

### Licence rules

- Allowed: CC0, CC BY (with a credit line) and licences that clearly allow commercial music.
- CC BY libraries need their credit line in the game credits. `credits.py` keeps
  `assets/third_party/CREDITS.md` up to date.
- `redistribute: false` (SampleRadar, Sonniss, Voxengo, Philharmonia): use only inside rendered
  music. Never ship their files or loose one-shots in the game, never commit them.
- `ai_ok: false` (Sonniss): never send this audio to ElevenLabs or any other AI tool. The code
  pipeline (Python, Pedalboard, sfizz, Surge XT) is fine.
- Rejected or unclear, not in the lock: Dim Cabasa, FreePats FSS Steel-String (GPL), Splendid
  Grand Piano, and everything in the reports' "Rejected" tables.
- The full list with authors and licences: `tools/music/CREDITS.md`.

## Vocal chops

No CC0 vocal or choir recordings were found in VSCO 2 CE or VCSL. Options now:

- Surge XT choir and formant patches (`surge_choir_ooh`, `surge_choir_oah`, `surge_formant_lead`).
- `tools/music/voice_chops.py` generates wordless chops (shouts, ad-libs, stabs, choir hits)
  with the ElevenLabs sound generation API. The key comes only from the `ELEVENLABS_API_KEY`
  environment variable. Files go to `D:\New folder\tools\music\voice\`; prompts and settings go
  to `tools/music/voice_manifest.json`. Every chop is a non-commercial placeholder (free plan)
  and must be regenerated on a paid plan before shipping.

## Where everything lives

| Path | Contents |
|---|---|
| `tools/music/` | Code, SFZ mappings, catalogue, lock files (committed) |
| `tools/music/songs/` | One Python file per song |
| `tools/music/mixes/` | One mix file per song that has one (JSON) |
| `D:\New folder\tools\music\` | venv, plugins, sample libraries, downloads, caches, `render.lock` (not in git) |
| `D:\New folder\tools\audio-analyzer\v1.0.0\` | Audio analyzer `cli.exe` and `mcp-server.exe` (not in git) |
| `tools/music/tests/` | Lock, analyzer and sample library tests (Python `unittest`, run each file directly) |
| `tools/music/instruments.d/` | Instrument catalogue files per group (drums, bass_guitar, keys_orch, vox_fx) |
| `D:\New folder\tools\music\libs\` | Sample libraries installed by `setup.py` (not in git) |
| `reports/music/` | Renders, check reports, catalogue clip (ignored by git) |

## Licences

| Asset | Licence | Use |
|---|---|---|
| Surge XT 1.3.4 | GPL-3.0 | Synth used as a tool; rendered audio is ours |
| sfizz 1.2.3 | BSD-2-Clause | Sample player used as a tool |
| Pedalboard 0.9.26 | GPL-3.0 | Python host used as a tool; nothing ships in the game |
| VSCO 2 CE | CC0 1.0 | Samples (Versilian asks: don't resell the raw samples, credit welcome) |
| VCSL | CC0 1.0 | Samples |
| innoextract 1.9 | zlib | Unpacks the sfizz installer |
| audio-analyzer-rs 1.0.0 | MIT | Listening reports and the MCP server |
| psutil 7.2.2 | BSD-3-Clause | Render lock: finds and stops a stuck render |
| ElevenLabs chops | Free plan, not for commercial use | Placeholders only |

All are logged in `assets/third_party/CREDITS.md`.

## Known limits

- Plugin loads are slow (10 to 40 s each); the stem cache and parallel loads hide most of it.
- Determinism: sfizz instruments, the sampler, effects, reverbs and mastering are bit-identical
  run to run. Surge XT seeds its random generator from the clock. The plugin loader turns on
  oscillator retrigger for every Surge patch, which makes patches without noise or random
  modulation repeat exactly (measured: `surge_fm_slap`, `surge_sine_lead`). Patches with noise
  oscillators or random modulation (measured: `surge_whistle`, `surge_pad_strings`,
  `surge_pad_warm`, `surge_ep`, `surge_choir_ooh`) differ on every fresh render. The stem cache
  keeps repeat renders on one PC identical; set `MUSIC_NO_CACHE=1` to force fresh plugin renders.
  The demo uses only repeatable instruments: two fresh renders gave bit-identical WAVs.
- OGG files differ byte for byte between renders (the Ogg stream serial number is random), but
  they decode to identical audio.
- Tuning is measured at one test note per instrument. For SFZ instruments with a detune, the
  correction (`fine_tune_cents`, applied through sfizz's A4 reference) comes from that same
  note, so other notes of a sample set with uneven tuning can still be off.
- The reverbs are synthetic impulse responses, not modelled rooms.
- Pitch shift and time stretch in the sampler use Rubber Band through Pedalboard; extreme
  settings smear transients.
- The band-balance reference is rough; treat it as a hint.
- VCSL has no rock kick drum: kit key 36 is a concert bass drum with a short envelope. Layer
  `surge_kick_909` for a tighter kick.
