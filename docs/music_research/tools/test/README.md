# measure.js checks

Runs the analysis part of `../measure.js` in Node on known audio.

```bash
python clicks.py <out_dir>
node harness.js ../measure.js <out_dir>/swing16_05_90.f32 48000
```

`harness.js` reads interleaved stereo float32 (`.f32`). To check a render of our own, write it with
soundfile: `x.astype("float32").tofile("song.f32")` for a `(frames, 2)` array.

Results on 2026-11-05 (version 2): click tracks read 90.00-90.01 BPM, 16th swing 0.55 and 1.03 for
0.5 and 1.0, 8th swing 0.65 for 0.6, none for straight. The Night Shift dubstep test renders read
140.08, 144.02 and 140.09 BPM for 140, 144 and 140.

## Tempo against published BPMs (version 4)

The 15 pilot tracks, downloaded and measured with `../measure_local.py`: all 14 with a published
BPM match it within 2 % (two read half or double). Recorded in the browser with the old
ScriptProcessor recorder, six of the same tracks read wrong and the rest 1-1.4 % fast: the recorder
lost 0.3-1.4 % of its blocks, and the splices hid the beat. Version 4 records with MediaRecorder,
which loses nothing (a 60 s test read 60.1 s, clock_ratio 1.0008, Kerri Chandler's Rain at 125.04).

`tempo.clear` is false when a reading that isn't half or double the winner scores 0.88 or more of
it. On the clean files, right readings had rivals at 0.32-0.78; Hans Zimmer's "Time", which has no
drum pulse, had 0.91 and was flagged, though its reading was still a double of the published tempo.
A 3:2 rival is not counted as a harmonic, because a 3:2 reading is a wrong tempo, not the same one.

## Dropped blocks

```bash
node splice_test.js ../measure.js
```

Drops 2 % of 4096-sample blocks from synthetic signals. A steady 88 BPM pluck still reads 88-89,
and signals with no pulse read near the 115 BPM prior either way. On real songs the same loss gave
wrong tempos (see above), so synthetic signals understate the harm; the test stays as a check that
the tempo finder doesn't lock onto block-length tempos.
