# Vocals: tuning a recorded take and mixing

Picking and comping recorded takes (`clip take`) is in topic `audio_clips`.

## Tuning a recorded vocal

After the user records, `changes` has a line such as
`new recorded take on track vocals at bar 1, 12.4 s, sample vocals_rec1_take001`. It names the
track to work on. A new take mutes the audio clips it was recorded over on that track, so a second
try plays alone; `clip set ... unmute` brings one back.

1. Check that the song has a key: `song`. If it has none, ask the user or set it with
   `song key="A minor"`.
2. Add the corrector to that track. Leave out `root` and `scale` so it follows the song's key:

   ```
   fx vocals add pitchfix speed=50ms strength=80%
   ```

   That is a natural starting point: the singer's slides and vibrato stay. Use a lower `speed`
   (20 ms) for a tighter hold, or `speed=0ms strength=100%` for the hard, robotic effect the user
   may ask for. Add it before any delay or reverb on the track (`at=1`). A corrector has one
   scale. If the song's sections change key, give `root=` and `scale=` for the section the take
   sings in; if the take crosses a key change, put each part on its own track.
3. Check it. `fx vocals` shows the chain with the root and scale it took from the key.
   `levels render=<bars>` shows the track still sounds at the level it had. To compare, use
   `fx vocals bypass 1` and `fx vocals enable 1`. `measure` reads the sample before the chain, so
   its pitch notes on the take do not show the correction; do not pitch the sample to answer them.
   The user decides how it sounds, so ask them to listen.

The take itself is not changed: `fx vocals remove 1` or Undo gives back the original.

## Mixing vocals

Use this order for any vocal track. The examples use a
vocal track `vox` and a group `music` that holds everything else. You can't hear the result, so
measure each step with `levels render=<bars>`, compare with the numbers before the step, and ask
the user to listen at the end. The target numbers are starting points.

`levels` reports the vocal and the group before the master, so compare them with each other. The
master figures include the master's own gain.

1. Group the music, so one line of `levels` shows the whole backing:

   ```
   group music keys sub
   ```

2. Clean up the low end. Add a low cut:

   ```
   fx vox add eq lowcut 100Hz slope=24
   ```

   Check: `sub` is 0 and `bass` is under 10 on the `vox` line.

3. Control the dynamics. Set the threshold 3 dB below the vocal's loudest 3 s figure:

   ```
   fx vox add comp threshold=-24dB ratio=3 attack=3ms release=120ms
   ```

   Check: the vocal's peak and loudest 3 s each fall by 3 to 7 dB. If they fall by less, lower the
   threshold. Bring the level back in step 6.

4. Control sibilance. The app has no de-esser, so compress only the top band of a multiband:

   ```
   fx vox add multiband bands=4 cross1=200Hz cross2=2kHz cross3=6kHz b1_ratio=1 b2_ratio=1 b3_ratio=1 b4_threshold=-36dB b4_ratio=6 b4_attack=1ms b4_release=60ms
   ```

   Check: `presence` and `air` on the `vox` line each fall by 1 to 3. If they don't move, lower
   `b4_threshold`.

5. Make room in the music. Use a dip, a duck, or both:

   ```
   fx keys add eq bell 3kHz -3dB q=1.5
   sidechain keys sub from vox depth=2dB release=120ms
   ```

   Check: `upper mid` falls on the track with the dip. The loudest 3 s of a ducked track falls by
   about half of `depth`.

6. Set the vocal against the beat:

   ```
   track set vox vol=+2
   ```

   Check: the loudest 3 s of `vox` is 2 to 5 dB below the loudest 3 s of `music`. Use 2 dB for
   rap and pop and 5 dB for dance music. The `vox` peak stays under -3 dBFS.

7. Add reverb and delay on sends, so the vocal itself stays dry:

   ```
   return verb plate decay=0.45 wet=100% predelay=20ms lowcut=300Hz highcut=9kHz
   send vox verb -16
   return echo delay time=1/4 feedback=30% wet=100% lowcut=400Hz highcut=6kHz
   send vox echo -20
   ```

   Check: the loudest 3 s of `verb` is 10 to 15 dB below `vox`, and of `echo` 15 to 22 dB below.
   If `low mid` on `verb` is over 25, raise its `lowcut`.

To compare a step with and without its effect, use `fx vox bypass <n>` and `fx vox enable <n>`.
