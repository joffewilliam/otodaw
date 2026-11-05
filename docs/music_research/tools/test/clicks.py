"""Click tracks with known tempo and swing, for checking measure.js.

Writes interleaved stereo float32 at 48 kHz: python clicks.py <out_dir>
"""
import sys
import numpy as np

SR = 48000
rng = np.random.default_rng(1)


def make(out, name, bpm, swing16=0.0, swing8=0.0, half=False, dur=60):
    x = np.zeros(dur * SR)
    step = 60 / bpm / 4

    def hit(t, kind, vel):
        i = int(t * SR)
        if kind == "kick":
            n = int(0.25 * SR); tt = np.arange(n) / SR
            s = np.sin(2 * np.pi * np.cumsum(50 + 100 * np.exp(-tt * 30)) / SR) * np.exp(-tt * 12)
        elif kind == "snare":
            n = int(0.2 * SR); tt = np.arange(n) / SR
            s = (rng.standard_normal(n) * 0.6 + np.sin(2 * np.pi * 190 * tt)) * np.exp(-tt * 25)
        else:
            n = int(0.05 * SR); tt = np.arange(n) / SR
            s = np.diff(rng.standard_normal(n + 1)) * np.exp(-tt * 80) * 0.5
        e = min(len(x), i + len(s)); x[i:e] += vel * s[:e - i]

    x += 0.05 * np.sin(2 * np.pi * 220 * np.arange(len(x)) / SR)
    for n in range(int(dur / step)):
        t, s = n * step, n % 16
        if n % 2 == 1: t += swing16 * step / 3
        if s % 4 == 2: t += swing8 * 2 * step / 3
        if s in ((0,) if half else (0, 10)): hit(t, "kick", 0.9)
        if s in ((8,) if half else (4, 12)): hit(t, "snare", 0.7)
        if s % 2 == 0 or swing16 > 0: hit(t, "hat", 0.3 if s % 4 else 0.4)
    x = x / np.abs(x).max() * 0.8
    np.stack([x, x], 1).astype("float32").tofile(f"{out}/{name}.f32")


if __name__ == "__main__":
    out = sys.argv[1]
    make(out, "straight_90", 90)                       # expect 90 BPM, swing none, backbeat on 2 and 4
    make(out, "swing16_05_90", 90, swing16=0.5)        # expect 16th swing about 0.5
    make(out, "swing16_10_90", 90, swing16=1.0)        # expect 16th swing about 1.0
    make(out, "swing8_06_90", 90, swing8=0.6)          # expect 8th swing about 0.6
    make(out, "half_140", 140, half=True)              # expect 140 BPM, half-time
