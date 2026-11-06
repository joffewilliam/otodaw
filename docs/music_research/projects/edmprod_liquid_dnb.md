# EDMProd liquid drum and bass project

Source: EDMProd's free "How To Make Liquid DNB" project for Ableton Live 11.2. Local study only;
the project stays in `reference_projects/edmprod_liquid_dnb/` (git-ignored). Read with
`docs/music_research/tools/read_als.py` and `play_als.py`. Full data:
`edmprod_liquid_dnb.map.toml`.

## The project

- 174 BPM, 96 bars (about 2:12), F minor. Six sections of 16 bars: intro, build, drop 1A,
  drop 1B, drop 1C, breakdown/outro.
- The key comes from MIDI (the drone is one F4; the bell plays F, G, Ab, C, Eb; the sub roots are
  Db, Eb, C) and from the samples (the piano riff is played 1 semitone down, the vocal hook
  6 semitones down).
- There is no separate bass. The sub is a Serum MIDI part (frozen to audio), an 8-bar pattern of
  11 notes, repeated. No slices and no track changes.
- The chords are one sample: a 4-bar piano riff cut into 5 slices (6.5, 1.6, 3.9, 2.0 and
  2.0 beats) that play in order, 1 semitone down. In bars 1-12 only slices 1 and 2 are on.
- The kit is a two-step: kick on beat 1 and the and of beat 3, snare on beats 2 and 4, offbeat
  hats, plus three 16-beat loops (hats, break top, shaker).

## Section maps

Levels are from a raw render (clips, gain, volume, mute, pan; no effect chains), in dB under the
loudest section. Layer count = tracks sounding per bar (min / median / max). Roles follow
`docs/daw.md`.

| # | Section | Bars | Layers | Level (dB) | Change from the previous section |
|---|---|---|---|---|---|
| 1 | Intro | 1-16 | 1 / 2 / 3 | -12.6 | chords (piano riff) and ride only |
| 2 | Build | 17-32 | 4 / 8 / 9 | -3.8 | whole kit, drone join; ride leaves |
| 3 | Drop 1A | 33-48 | 9 / 9 / 10 | 0.0 | sub joins; crash on the downbeat |
| 4 | Drop 1B | 49-64 | 1 / 10 / 10 | -1.2 | 4-bar break (bars 49-52), then bell joins; drone leaves |
| 5 | Drop 1C | 65-80 | 5 / 11 / 12 | -0.4 | ride and drone return |
| 6 | Breakdown/Outro | 81-96 | 1 / 1 / 2 | -10.6 | everything stops except the piano riff |

What the map shows:

- **One layer runs through the whole song.** The piano riff plays in 93 of 96 bars (bars 4, 8 and
  12 are empty because 3 of its slices are off). Same 5 slices at the same level from start to
  end. Everything else comes and goes in 16-bar blocks.
- **Drops.** There are three, all 16 bars, with the same drum and sub pattern. 1B opens with a
  4-bar break (drums, loops and sub out; piano and bell only) and adds the bell. 1C adds the
  ride (bars 65-78) and the drone (bars 65-72), and ends with a 2-bar drumless bridge. Relative
  levels: 1A 0.0, 1B -1.2, 1C -0.4.
- **Intro and builds against the drops.** Intro 16 bars plus build 16 bars is 32 bars before the
  first drop, twice the 16 bars of drop 1A. Drops are 48 of 96 bars (50 percent); intro and build
  32 bars (33 percent); outro 16 bars (17 percent). The build already has the full kit and sits
  only 3.8 dB under the drops. The drop adds the sub, a crash and the stripped-back bars before
  it.
- **Bar grid.** Every section is 16 bars and every change lands on a 4-bar boundary. Vocal
  chops sit in the last 3 bars of each 16-bar block (three slices pitched -6, -6 and -2
  semitones). The swell sits at bar 9 of each block (bars 9, 25, 41, 57).
- **Bass edits.** None: the sub is 11 held notes, repeated every 8 bars, silent in bars 49-52 of
  1B, and it ends at the end of bar 78.
- **Fills.** Bar 32: a 16th-note kick roll. Bars 48 and 64: kick at 0, 2.5, 3.5 beats and snare
  at 1, 1.75, 2.25, 3 beats (ghost 16ths). Bars 11-16, 27-32 and 75-80: a 24-beat reverse crash
  that lands on the next section. A forward crash on bars 33, 53, 65 and 81. The bar before
  drop 1A is already as loud as the drop; there is no silence gap. The song ends with no fill:
  the piano loop plays on at a constant level.

Could not read:

- The Bell is an unfrozen MIDI track on a sampler, which `play_als.py` does not render. It is
  counted as a layer from its notes and left out of the levels (velocity 40, so the effect is
  small).
- The Drone clip at bar 49 has no frozen audio and is silent in the render; Live may play it.
- The structure track is named `Structure`, not `STRUCTURE`, so the section list comes from its
  clips, not from `play_als.py`.
