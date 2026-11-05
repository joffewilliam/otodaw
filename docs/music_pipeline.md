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
   every plugin from the URL in `tools/music/assets.lock.json`, checks its SHA-256, clones the
   sample libraries at their pinned commits, and writes the SFZ mappings. It needs no admin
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
2. Applies track effects, filter automation, level and pan, then sidechain ducks.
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
(`engine.plugin_lock`, a lock on `D:\New folder\tools\music\render.lock`). A second render prints
"waiting for another render to finish its plugin pass" and starts when the first is done. Cache
hits skip the lock, so re-renders with unchanged notes don't wait. Several agents can compose at
once; their fresh renders queue.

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
| `D:\New folder\tools\music\` | venv, plugins, sample libraries, downloads, caches (not in git) |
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
