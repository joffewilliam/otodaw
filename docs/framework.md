# Framework design

Status: approved 2026-11-05 (picks on `D:\New folder\pages\music_framework`). Building riddim first.

The model writes a short song plan. The framework holds the music knowledge (the genre files in
`docs/music_research/`) and turns the plan into a `compose.Song`, which the existing engine renders.
No audio model is used anywhere: every sound is played by Surge XT, sfizz with the downloaded sample
libraries, or our sampler, and mixed by the existing engine.

Proof of concept: it stays local, and licences are not checked yet. Anything hosted later gets a
full licence review and rebuild first.

## Decisions

| Question | Pick |
|---|---|
| What the model writes | The plan, plus any part it chooses to write as notes. The framework writes the rest. |
| How sounds are built | Surge XT settings set from code, from the genre's recipes. Sample libraries through sfizz for drums and acoustic parts. |
| A song too close to an earlier one | Flagged for the user. Nothing is re-rolled automatically. |
| First subgenre | Riddim. |
| Where it lives | This repo. |

## Steps

Paths below are relative to `tools/music/`.

1. **Plan.** The model writes `songs/<name>.plan.toml` (format below).
2. **Roll.** `framework/roll.py` reads the genre file and fills everything the plan leaves as
   `"roll"` or leaves out, from the genre's ranges and weighted lists. One seed per song; every
   roll is logged in the render folder so a song can be explained and repeated.
3. **Part writers.** `framework/parts/<part>.py` turn the plan and rolls into notes using
   `compose.py` helpers. Parts the plan writes by hand (`[parts.<name>] notes = ...`) are used as
   written. Writers honour the genre's `required` rules and break the `common` rules the plan names.
4. **Sound design.** `framework/sound.py` builds each part's instrument from a genre recipe:
   Surge XT parameters drawn inside the recipe's ranges, or a sample-library instrument from the
   catalogue. The result goes into `Song.instruments` under the track's instrument name.
   Recipes: `framework/recipes/<genre>.toml`. `drums` returns `{piece: spec}` (kick, snare,
   hat_closed, hat_open, perc), each with `note`, the key that plays it; `song_instruments` names
   them `drums_<piece>`. Check: `framework/test_sound.py`.
   This is the Python tool only. The app's `synth` command (`resample synth`) uses its own synth
   and instruments, with the recipes converted in `sound_recipes/<genre>.toml`
   (see `docs/songrender.md`, "Synth sounds").
5. **Mix stage.** `framework/mix.py` reads `framework/mix/<genre>.toml` `[mix_stage]` and adds a
   chain to each named track: high-pass, parallel 3-band compression, a clipper that shaves
   `clip_db` off the track's measured peak (4x oversampled), presence EQ and 2-6 kHz band
   compression after the clipper, mono below `mono_below_hz`, mid/side width above
   `width_above_hz` (chorus or short delay in the side signal), then the track's peak level. It
   also sets sends, the kick sidechain (`Track.duck` from `drums_kick`), the reverb buses and the
   master: `bus_clip_db` turns on the engine's bus clipper before the limiter (off by default,
   so game songs render as before), with a loudness loop that converges through the clipper.
   Each number in the mix file has a comment saying where it comes from.
6. **Render.** The existing engine and mix layer, with master loudness from the genre's
   `[mix]` and `[measured]` sections instead of the fixed -16 LUFS game target. make.py sets
   `Song.check_skip`: check.py prints SKIP with the reason for "band balance vs reference" when
   the genre check measures the bands, and for "sudden entrances" when the plan puts silence
   before its drops.
7. **Checks.** The existing checks, plus:
   - **Genre check** (`framework/genre_check.py`): the render's tempo, loudness, band balance, stereo
     width per band and, for basses, brightness-to-level correlation and timbre change, against
     the genre's `[measured]` ranges. Out of range is a WARN with the number and the range.
   - **Sameness check** (`framework/sameness.py`): a fingerprint per song (tempo, key, chord
     sequence, hook interval and rhythm shape, drum grid, each sound's parameter set, lead register)
     stored in `songs/fingerprints.json`. A song too close to an earlier one is flagged in the
     report with what matched. Nothing is re-rolled.

## Plan format

TOML. Anything left out is rolled. Unknown keys are an error, so typos don't pass silently.

```toml
genre = "riddim"
blend = { with = "melodic_dubstep", amount = 0.2 }   # optional
mood = "night, tense, playful"
seconds = 30
tempo = "roll"            # or a number
key = "roll"              # or "F minor"
break_rules = []          # rule ids from the genre file's [rules]
avoid = ["high bright pluck hook"]

sections = [               # bars and energy 0-1; parts that play
  { bars = 4, energy = 0.4, parts = ["pad", "lead"] },
  { bars = 8, energy = 1.0, parts = ["drums", "sub", "growl", "lead"] },
  { bars = 2, energy = 0.3, parts = ["pad"] },
]

[hook]                    # optional; the framework writes one if missing
part = "lead"
register = "mid"          # low | mid | high
notes = "1 . b3 . | 4 . . b3 | 1 . . . | . . . ."   # scale degrees per step, '.' = hold or rest
chords = "i i VI VII"

[sounds]                  # plain words; the sound designer picks and tunes a recipe to match
growl = "metallic, talking, moves on half notes"
sub = "clean sine sub"

[parts.growl]             # optional: the model writes a part itself
notes = "..."             # same note text as the hook, or a compose.py-style list
```

Note text: one bar per `|`, steps on the genre's grid (16 per bar by default), scale degrees with
`b`/`#` and octave marks (`1'` up, `1,` down), `.` continues the previous note, `-` is a rest.

## Module boundaries

| Module | Reads | Gives |
|---|---|---|
| `framework/plan.py` | plan file | validated plan dict |
| `framework/genre.py` | `docs/music_research/genres/*.toml` | genre data with parent and blend merged |
| `framework/roll.py` | plan, genre, seed | rolls dict + roll log |
| `framework/parts/*.py` | plan, genre, rolls | `Track` notes per part |
| `framework/sound.py` | genre recipe, plan sound words, seed | instrument spec (instruments.json fields) |
| `framework/genre_check.py` | render folder, genre | report lines |
| `framework/sameness.py` | song fingerprint, `songs/fingerprints.json` | report lines |
| `framework/make.py` | plan file, seed | `compose.Song`, then render + all checks |

A broken part writer or sound fails its own track with a clear error; the others still render.

## Checks (as built)

- **Loudness** (`check.py`): the loop is checked against `song.master["target_lufs"]` when the song
  sets one, else -16, both +-0.5 LUFS. A mix file's `master.target_lufs` is not read here.
- **Genre check**: the numbers are ported from `measure.js` (same bands, gates and frame sizes,
  scaled to the sample rate). Each is allowed the reference min-max extended by range / (tracks - 1)
  per side, with a small floor per number. The bar-based numbers (bass and mid movement) need the
  song's tempo: bars are cut from that tempo, not found in the audio. The reference peak-to-loudness
  (9 to 12.7 dB) was measured on lossy decodes with sample peaks above 0 dBFS; a master limited to
  -1 dBTP at -7 LUFS reaches about 6 dB, so that line can WARN on a correct render.
- **Sameness check**: a weight per field (hook 3, sounds 3, drums 2, chords 2, tempo, key and
  register 1 each); flagged at 6 or more. The rules are in the `framework/sameness.py` docstring. A
  song with the same name as a stored one replaces its entry.

## Surge XT parameters

How `framework/sound.py` sets Surge XT from code (Surge XT 1.3 in Pedalboard, checked 2026-11-05).

- **Two layers of names.** Pedalboard exposes 775 VST parameters (`a_osc_1_type`, `a_filter_1_cutoff`,
  `a_lfo_1_rate`, `fx_a1_param_3`, ...). They cover scene A/B, the FX slots and the macros, but not
  modulation routing (which LFO moves which knob), so `load_surge(patch, params)` alone can't build a
  moving sound. `sound.py` edits the patch XML instead and writes a `.fxp` under
  `<tools>/cache/framework_patches/`; the spec's `source` is that absolute path.
- **Patch layout.** `.fxp` = 60-byte header, then `sub3`, uint32 XML size, six uint32 wavetable sizes,
  the XML, then wavetable data. Base patch: `Templates/Init Saw` (CC0, no wavetables).
- **XML names differ from the VST names:** `a_osc1_type`, `a_osc1_param0`-`param6` (meaning depends on the
  oscillator type), `a_filter1_cutoff`, `a_fb_config` (filter configuration), `a_ws_type`/`a_ws_drive`
  (waveshaper), `a_env1_*` (amp env), `a_env2_*` (filter env), `a_lfo0_*`-`a_lfo5_*` (voice LFO 1-6),
  `a_lfo6_*`-`a_lfo11_*` (scene LFO 1-6), `a_level_o1`/`a_mute_o1` (mixer), `a_polymode` (play mode).
- **Discrete values** are stored as the index into the list Surge shows (Pedalboard's `valid_values`
  gives the same order): oscillator type (`Classic` 0, `Sine` 1, `Wavetable` 2, `FM3` 5, `FM2` 6,
  `Modern` 8, `Twist` 10), filter type (34 types: `LP 24 dB` 2, `BP 12 dB` 6, `FX Comb +` 8,
  `FX Allpass` 26, ...), waveshaper type (43 types: `Soft` 1, `Hard` 2, `Single Fold` 14,
  `West Coast Fold` 16, ...), LFO shape (`Sine` 0, `Triangle` 1, `Square` 2, `Sawtooth` 3,
  `Sample & Hold` 5), LFO trigger (`Freerun`, `Keytrigger`, `Random`), play mode (`Poly` 0, `Mono` 1),
  filter configuration (`Serial 1` 0 ... `Dual 1` 3 ... `Wide` 7). The full lists are in `sound.py`
  (`OSC_TYPES`, `FILTER_TYPES`, `WS_TYPES`, ...). There is no vowel filter type: formants are two
  band-pass filters in `Dual 1` moved in opposite directions.
- **Oscillator params change type with the oscillator.** Each `<a_oscN_paramK type="0|2">` must carry
  the oscillator's own type (0 = whole number): Classic param6 (unison voices), FM2 param1 and param3
  (ratios), Sine param0/2/6, and others (`OSC_INT_PARAMS`). A float where Surge wants a whole number
  loads as a wrong value.
- **Stored units:** cutoff in semitones from 440 Hz; envelope and LFO times in log2 seconds; LFO rate
  in log2 Hz; volume as amplitude^(1/3); waveshaper drive and FM depth in dB; percent knobs 0-1.
  `sound.to_surge` converts from the recipe units (Hz, ms, note values, dB).
- **Modulation:** `<a_filter1_cutoff ...><modrouting source="17" depth="12" muted="0" source_index="0" /></a_filter1_cutoff>`.
  Sources: 1 velocity, 2 keytrack, 6 mod wheel, 7-14 macros, 15 amp env, 16 filter env, 17-22 voice
  LFO 1-6, 23-28 scene LFO 1-6. Depth is in the target's stored unit (cutoff depth 12 = ±12 semitones
  for a bipolar LFO, measured).
- **Tempo sync.** Pedalboard gives the plugin no host tempo, so `temposync` LFOs would run at 120 BPM.
  `sound.py` sets free LFO rates from the song bpm (1/8 at 150 BPM = 5 Hz) with `Keytrigger`, so each
  note restarts the LFO on the grid.
- **Loading.** Surge applies a new state on the next audio block, and the VST parameter readback lags
  by a patch. Render a short silent block after setting `raw_state` (engine.py already does).
- **Calibration.** `gain_db` comes from one velocity-100 test note held past the attack, or from the
  recipe's `test_chord` for pads. `tune_cents` is measured on oscillator 1 alone (filters, waveshaper,
  other oscillators and noise switched off, `sound.dry_patch`), because comb, allpass, band-pass and
  fold sounds hide the pitch from YIN or push it onto an octave harmonic.
- **Checks.** `framework/test_sound.py` fails when a growl seed is outside the genre's mid-band ranges
  or a sub summed with the riddim kick is outside the sub-band ranges (the reference sub band is a
  full mix, kick included). `framework/test_engine_path.py` renders a growl and the kick through the
  engine's per-track path from `Song.instruments` and compares them with the test renders.

## Test

One riddim plan written by Opus 5.5 (medium effort), three seeds, three 30 s songs, on a local
listen page beside the measured reference numbers. The user keeps or rejects each. Riddim passes
when the user keeps at least two and the genre check passes. Cost and time per song are recorded
against the first dubstep test (Opus: $2.34, 17.5 min, 60 s).
