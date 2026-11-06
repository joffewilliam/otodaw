# EDMProd riddim project against our framework

Source: EDMProd's free "How To Make Riddim" project for Ableton Live 12 (downloaded 2026-11-05 from
edmprod.com/free, email form). Local study only; the project and its samples stay in
`reference_projects/` (git-ignored). Read with `docs/music_research/tools/read_als.py`.

## The project

- 140 BPM, 86 bars (about 2:27), 13 sections: sweep in 2, intro ambience 8, build synths 8,
  build drums 8, false drop 4, drop 1A 8, drop 1B 8, build drums 8, false drop 4, drop 2A 8,
  drop 2B 8, outro ambience 8, final impact 4.
- 32 tracks: 20 audio, 6 MIDI, 2 groups, plus a marker track. Every section has 4 to 11 layers
  playing at once: 6 in the intro, 7 to 11 in the drops.
- **The bass is one sound.** A Serum patch was rendered to one audio file ("Chorus Saw Bass"), then
  cut into about 300 slices of half a beat or one beat. The slices sit on 6 audio tracks; each track
  runs the same slices through its own chain (auto filter, OTT, Roar, gate, Serum FX, EQ, OTT,
  pitch shifter; some add a doubler or a second filter) and has 2 to 7 automation lanes. The
  bass "riff" is which slice plays where and which track it plays on, not MIDI notes into a synth.
- Bass group bus: multiband dynamics, a clipper (KClip Zero), a compressor. Drum group: glue
  compressor.
- Sub: one held note per 2 bars on the root (D#). Growl fills: one note at the end of a phrase.
- Drops change every 8 bars: 1B adds a ride and two more bass tracks; drop 2 uses a different
  bass track set.
- Audio samples carry the intro and builds: a choir loop and an FX bed (each one long clip, with
  silent gaps inside; see "Section maps"), an ambience loop, an Amen break (muted in the
  project), vocal chops, a clap build roll, zaps, a snare tail.
- MIDI parts: sub, pad (4-note chords), lead (16 notes per clip, MIDI 74-80), three bass fill
  tracks. All were frozen to audio (the project ships the frozen WAVs).

## Our seed 3 song

| | EDMProd project | Our seed 3 |
|---|---|---|
| Length | 86 bars, 13 sections | 18 bars, 5 sections (2-bar intro, 2-bar build) |
| Layers playing | 4-11, usually 7-10 | 2-4 |
| Bass | one resampled sound, chopped, 6 processing chains, automation | MIDI notes into a live Surge patch, one chain |
| Intro | 6 layers of ambience, pad, choir, FX | pad, lead and the full growl |
| Build | 8 bars of synths, then 8 of drums; clap roll; amen | 2 bars; noise riser at full level |
| Drop changes | every 8 bars, new tracks join | three 4-bar drops with the same 3 parts |
| Audio loops and one-shots | choir, FX bed, ambience, amen, vox, zaps, fills | none outside the drum kits |
| Groups | drum bus, bass bus with clipper | mix stage per track and master clipper |

## Where we go wrong

1. **We write notes; the producer edits audio.** Riddim bass is designed once, resampled, then
   chopped and re-processed. Our part writers play note patterns into a synth, so the bass has
   no chops, no per-slice processing and no automation.
2. **Too few layers.** The project always has an ambience bed, a choir and an FX bed under
   everything, plus fills, zaps and vocal chops. We have no writer for any of these, and we don't
   use the audio loops in the downloaded packs.
3. **The test length can't hold the genre.** A 30 s test is 17 bars; this project's first drop
   starts at bar 31. A 2-bar intro and a 2-bar build are not an arrangement.
4. **No change across drops.** Real drops add or swap tracks every 8 bars.

## What this means for the framework

The project is a DAW arrangement: tracks of clips (audio and MIDI) with chains, groups and
automation. Our song model is MIDI parts into instruments. The framework should work like the
project: a sound-design step that renders a patch to audio, a chop step, clips on audio tracks,
per-track chains and automation, group buses, and sample-pack loops for beds and fills. That
is the music creator app the user asked for.

## Section maps

Full data: `edmprod_riddim.map.toml`. Key: D# minor (the sub holds D# in 13 of 13 notes; pad,
lead and choir agree). Levels are from a raw render (clips, gain, volume, mute, pan; no effect
chains), in dB under the loudest section. Layer count = tracks sounding per bar (min / median /
max). Roles follow `docs/daw.md`.

| # | Section | Bars | Layers | Level (dB) | Change from the previous section |
|---|---|---|---|---|---|
| 1 | Anacrusis/Sweep In | 1-2 | 0 / 0.5 / 1 | -47.4 | fx_bed fades in |
| 2 | Intro Ambience | 3-10 | 5 / 5.5 / 7 | -26.1 | hats, pad, choir, rhythm choir join |
| 3 | Build Synths | 11-18 | 2 / 6 / 6 | -17.8 | lead and clap-build roll join; hats and rhythm choir leave |
| 4 | Build Drums | 19-26 | 6 / 8 / 9 | -9.8 | kick, hats, pre-drop bass join; pad leaves |
| 5 | False Drop | 27-30 | 1 / 1.5 / 4 | -5.3 | bass and kick only; rest drops out |
| 6 | Drop 1A | 31-38 | 6 / 7.5 / 10 | -2.6 | sub, clap, snare tail, hats, 2nd fill join |
| 7 | Drop 1B | 39-46 | 5 / 10 / 10 | 0.0 | ride, two more bass tracks join |
| 8 | Build Drums | 47-54 | 4 / 8 / 9 | -10.1 | drums, sub, bass leave; clap roll, choir, lead return |
| 9 | False Drop | 55-58 | 2 / 3 / 4 | -5.2 | two bass tracks alternate; vocal stutter |
| 10 | Drop 2A | 59-66 | 7 / 9 / 11 | -1.2 | everything on bar 59, ride included |
| 11 | Drop 2B | 67-74 | 5 / 8.5 / 10 | -2.1 | Bass 1B LP joins; Bass Drop 2 1 thins out |
| 12 | Outro Ambience | 75-82 | 2 / 4 / 6 | -19.6 | drums, bass, sub stop; pad, lead, choir return |
| 13 | Final Impact | 83-86 | 1 / 1 / 1 | -21.9 | fx_bed hit, then fade |

What the map shows:

- **No layer runs through the whole song.** The FX bed, choir and hats loop are each one long
  clip, but the audio inside has gaps. Measured: fx_bed sounds in 62 of 86 bars, choir in 37
  (never in a drop), hats in 56. Only the FX bed sounds in the drops.
- **Second drop vs first.** Same sub, drums, clap, snare tail and fills. The ride starts on the
  first bar of drop 2 (bar 59) instead of the second half of drop 1 (bar 41). The bass moves up:
  drop 1 sits mostly at -12 and -11 semitones, drop 2 at 0 to +24, with 6.5 slices per bar in
  2A against 4.1 in 1A. Drop 2 has no Bass 2 Weird. The false drop before drop 2 adds a vocal
  stutter.
- **Intro and builds against the drops.** 30 bars before drop 1 (1.9 times its 16 bars), 12 bars
  before drop 2 (0.75 times). Drops are 32 of 86 bars (37 percent); intro, builds and false
  drops 42 bars (49 percent); outro and impact 12 bars (14 percent).
- **Bass edits.** One sound cut into mostly 1-beat slices, about 4 clips per bar in 1A and up to
  6.5 in 2A, covering 75 to 78 percent of the beats. 5 to 6 distinct slices per section. Track
  changes in 8 bars: 13 in 1A, 38 in 1B, 51 in 2A.
- **Fills.** Every 8-bar phrase ends with the same fills in its last 1 to 2 bars: Bass FX, 2nd
  fill, fill growl 2, a zap on beat 3.5, a snare tail on beat 3. A change after a build uses
  four 8th-note kick hits, then a gap on beats 3-4 with vocal slices, then the downbeat. Bar 67
  beat 4 is one beat of silence in the whole mix.

Could not read:

- `ZAP 2.wav` and `cw_amen_replay.wav` are not in the download. Zap is counted from its clip
  positions; the Amen track is muted in the project and left out.
- `Chorus Saw Bass 150 B.wav` came from the EDMProd EDM Starter Kit pack, not the project.
- Third-party chains (Serum FX, Roar, Ozone, Valhalla) are stand-ins or skipped, so the level
  column is from the raw render. The full-chain levels are in the TOML for comparison.
