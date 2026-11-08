# Music creator app

Status: approved 2026-11-05 (picks on `D:\New folder\pages\music_daw`). Replaces the plan-to-notes
framework in `docs/framework.md` as the way songs are made; its genre files, checks, sound recipes
and mix measurements are reused.

The agent makes songs the way a producer works in a DAW: it finds samples in the packs, changes
them to fit the song, places clips on tracks, adds effects, groups and sidechain, then renders
and measures each section before moving on. The app does the work; the agent writes short
commands, never code.

Why: EDMProd's riddim project (`docs/music_research/projects/edmprod_riddim.md`) plays well
through our engine (`docs/music_research/tools/play_als.py`), and our framework songs did not.
The difference is how songs are built: real projects are clips of audio on 20+ tracks with
per-track chains, a resampled and chopped bass, pack loops and one-shots, 7-10 layers and a full
arrangement.

## Decisions

| Question | Pick |
|---|---|
| How the agent works | Short commands, step by step. It renders and measures each section and fixes it before the next. |
| Song file | Our own readable text file. Our engine renders it. |
| Bass sounds | The agent chooses per song: pack 808s and bass one-shots changed for the song, or a Surge sound rendered to audio and chopped. |
| Test length | Full length for the genre (about 2.5 minutes for riddim). |
| First genre | Riddim. |

## Parts

Paths are relative to `tools/music/daw/`.

| Module | Does | Gives |
|---|---|---|
| `library.py` | Indexes every sample once: our libraries in `TOOLS/libs` and the EDMProd packs (unzipped to `TOOLS/libs/edmprod/<pack>`). Tags from the folder and file names plus analysis. | `find(type=, key=, bpm=, length=, ...)` -> samples with id, path, tags |
| `song.py` | Reads, checks and writes the song file. Unknown keys are errors. | a `Song` object |
| `edit.py` | Sample edits, applied at render time, never to the source file: tune to a note, pitch, glide, stretch to a tempo, trim, fade, reverse, chop, layer, drive, resample (render a Surge sound, a track or a group to a new sample). | audio arrays, cached by edit chain |
| `fx.py` | The effects a track can use, each with set ranges and a level-safe design: EQ, compressor, clipper, saturation, multiband, filter, chorus, width, delay, reverb, gate, bitcrush. Every effect is measured (level change, tail, distortion) by a test, so none can add level or echo by mistake. | Pedalboard chains |
| `render.py` | Places clips on tracks, runs chains, automation, groups, returns and sidechain, then the master (bus clipper and `tp_limit`). Renders any bar range. Starts from `play_als.py`'s clip and mixer code. | WAV, per-bar levels, stems |
| `commands.py` / `daw.py` | The command line the agent uses (below). Each command edits the song file and prints a short result. | text |
| `measure.py` | Measures any bar range against the genre file's `[measured]` numbers and the section maps of the reference projects. Reuses `framework/genre_check.py`. | report lines |

## Song file

TOML, one file per song in `songs/<name>.song.toml`. Sketch (the build pins the exact keys):

```toml
[song]
name = "night_riddim_01"
genre = "riddim"
bpm = 140
key = "F minor"
bars = 86
sections = [ { name = "intro", bars = [1, 8] }, { name = "build", bars = [9, 24] } ]

[samples.808a]                     # a sample used in this song: a library id plus edits
from = "edmprod_edm_starter/808s/808_punchy_03"
edits = [ "tune F1", "drive 6dB", "trim 0 1.8s", "fade out 40ms" ]

[[tracks]]
name = "808"
group = "bass"
volume_db = -3
sidechain = { from = "kick", depth_db = 6, release_ms = 120 }
fx = [ "eq lowcut 30Hz", "clip 3dB" ]

[[clips]]                          # a note clip plays a sample as an instrument
track = "808"
bars = [33, 40]
sample = "808a"
notes = "F . . F | Ab . F . | ..."
glide_ms = 60

[[clips]]                          # an audio clip plays part of a sample at a place
track = "choir"
bars = [3, 86]
sample = "choir_dark_02"
start = 0.0
loop = true

[[automation]]
track = "choir"
param = "volume_db"
points = [ [3, -30], [9, -12, 0.5], [25, -60] ]  # optional third element: a curve -1..1 or "hold"
```

## Commands

Short, one per line, run by `daw.py <song> <command>`. Each prints what changed and, where it
helps, numbers (length, key, peak, loudness).

- `find <type> [key=] [bpm=] [length<] [bright=] [pack=]` lists matching samples.
- `audition <sample>` prints a sample's tags and measurements.
- `sample <name> <from> [edit ...]` adds or changes a song sample: `tune`, `pitch`, `stretch`,
  `trim`, `fade`, `reverse`, `chop`, `layer`, `drive`, `resample`.
- `synth <name> <recipe or words>` builds a Surge sound (from `framework/sound.py` recipes) and
  resamples it to a song sample.
- `track add|set|remove <name> ...`, `group`, `return`, `sidechain`.
- `clip <track> <bars> <sample> [notes "..."] [start=] [loop] [gain=]`, `clip remove`.
- `fx <track> add|set|remove <effect> ...`.
- `automate <track> <param> <bar:value ...>`.
- `section <name> <bars>` names the arrangement.
- `render <bars>` and `measure <bars>` render and check a range; `render all` makes the song.

## Rules the app enforces

- Effects can't raise a track's level by more than their set range; reverbs and delays have
  wet and feedback limits.
- Clips are tuned to the song key unless marked unpitched; the tuning is measured, not assumed.
- The master does little: the mix must arrive near the target before the limiter.

## Test

One riddim song, full length, made by Opus 5.5 using only commands. Record cost, time and the
number of commands. The user listens beside the EDMProd project render. Riddim passes when the
user says it sounds like real riddim.
