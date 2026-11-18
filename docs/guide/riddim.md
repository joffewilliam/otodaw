# Riddim: rules and a worked example

<!-- test-song: empty -->
<!-- test-skip: fx bass add clip 6dB trim=-3dB :: the group is made later in the topic -->

## Riddim rules

Use these only for a song in the riddim genre.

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
- A growl from the synth instead of a sample: `track set <t> instrument="Comb growl"`. Every note
  starts its sweep and its slide up again. Leave a gap between notes: a note that overlaps the one
  before glides to it and does not start again.

## Worked example: an 8-bar riddim drop

This batch was run on one computer with ids its `find` listed (song `guide_drop`, 7 seconds with
the samples cached). Each `<... id from find>` stands for one of those ids: put in an id from
your own `find`, chosen for this song.

```
new key="D# minor" bpm=140 bars=8
section drop 1-8

# find, then change the samples for the song
find 808 long tail
sample 808 <808 id from find> tune D#1 fade out 20ms
find bass loop bpm=140-150
sample growl <bass loop id from find> stretch 150 140 pitch -7 chop beats 1
find punchy kick
sample kick <kick id from find>
find tight clap
sample clap <clap id from find>
find short bright hat
sample hat <hat id from find>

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

```text
- the mix peaks +1.2 dBFS before the master (over 0 dBFS): it arrives too hot; loudest is drums ...
- the bus clipper cuts 13.9 dB on 10.6% of samples: the peaks are too high for the loudness ...
- too few layers in drop: median 6 per bar, the reference drop sections have 7.5 to 10
- out of key: bar 25: growl_a: growl.0 measures C1 +11c: not in D# minor: pitch -1.11 puts it on B ...
- clip [84] on sub play 808 at +0.3 dBFS: lower their gain= or add normalize to 808
```

Fix them, then measure again (run the same way):

```
sample 808 + normalize -1
fx kick add clip 4dB
track set drums vol=-6
audition growl.5                       # listen to a slice and read its pitch
sample growl_up growl pitch -1         # shift the whole bass towards the key
pattern growl_a 1-8 growl_up "0 - 1 2 | 0 - 3 ."
pattern growl_a 8 growl_up "0 1 2 3 4 5 6 7"
find texture loop bpm=140-150            # a quiet layer under the drop
sample amb <texture loop id from find> stretch 150 140 pitch -7
track add texture
clip texture 1-8 amb loop              # a 7th layer
measure drop
```

Two problems were left: the bus clipper still cut 12.9 dB on 10.5 % of samples (the bass group's
peaks, mostly the sub: clip them with `fx bass add clip 4dB` or lower the sub), and slice 3 still
measured G. Keep going until `measure` lists no problems, then move to the next section.
