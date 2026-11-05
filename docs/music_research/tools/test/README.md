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
