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
- Audio samples carry the intro and builds: a choir loop that runs the whole song, an FX bed that
  runs the whole song, an ambience loop, an Amen break, vocal chops, a clap build roll, zaps, a
  snare tail.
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
