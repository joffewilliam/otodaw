"""Measures a render of the trailer's song against the bar plan.

    python song_check.py <wav> [bpm=128]

Per bar: RMS and peak in dBFS, the share of energy in five bands, and left/right correlation.
Then the break (bar 24 beat 4), the first beat of the drop, the final hit and the tail.
"""
import sys

import numpy as np
import soundfile as sf

BANDS = [("sub", 20, 60), ("bass", 60, 250), ("lowmid", 250, 1000), ("mid", 1000, 4000), ("high", 4000, 20000)]


def db(x):
    return 20 * np.log10(max(x, 1e-9))


def rms(x):
    return float(np.sqrt(np.mean(x**2))) if len(x) else 0.0


def main():
    path, bpm = sys.argv[1], float(sys.argv[2]) if len(sys.argv) > 2 else 128.0
    x, sr = sf.read(path, always_2d=True)
    beat = 60 / bpm * sr
    print(f"{path}: {len(x) / sr:.3f} s, {sr} Hz, {x.shape[1]} ch, peak {db(np.abs(x).max()):.2f} dBFS")
    print("bar   rms    peak  " + " ".join(f"{n:>6}" for n, _, _ in BANDS) + "   corr")
    for bar in range(1, 33):
        seg = x[int((bar - 1) * 4 * beat) : int(bar * 4 * beat)]
        mono = seg.mean(axis=1)
        spec = np.abs(np.fft.rfft(mono * np.hanning(len(mono)))) ** 2
        freq = np.fft.rfftfreq(len(mono), 1 / sr)
        tot = spec[(freq >= 20)].sum() + 1e-20
        shares = [spec[(freq >= lo) & (freq < hi)].sum() / tot for _, lo, hi in BANDS]
        l, r = seg[:, 0], seg[:, -1]
        corr = float(np.corrcoef(l, r)[0, 1]) if l.std() > 1e-7 and r.std() > 1e-7 else 1.0
        print(f"{bar:3d} {db(rms(mono)):6.1f} {db(np.abs(seg).max()):6.1f}  " + " ".join(f"{100 * s:5.1f}%" for s in shares) + f"  {corr:5.2f}")

    def span(bar, b0, b1):
        return x[int(((bar - 1) * 4 + b0 - 1) * beat) : int(((bar - 1) * 4 + b1 - 1) * beat)].mean(axis=1)

    print(f"bar 24 beats 1-3: {db(rms(span(24, 1, 4))):.1f} dB, beat 4: {db(rms(span(24, 4, 5))):.1f} dB (last half {db(rms(span(24, 4.5, 5))):.1f})")
    print(f"bar 25 beat 1: {db(rms(span(25, 1, 2))):.1f} dB, bar 29 beat 1: {db(rms(span(29, 1, 2))):.1f} dB, bar 30 beat 4: {db(rms(span(30, 4, 5))):.1f} dB")
    for b in (1, 2, 3, 4):
        print(f"bar 31 beat {b}: {db(rms(span(31, b, b + 1))):.1f} dB   bar 32 beat {b}: {db(rms(span(32, b, b + 1))):.1f} dB")
    print(f"after 60 s: {db(rms(x[int(60 * sr):].mean(axis=1))):.1f} dB")
    # onset of the first sound and of the drop, to the millisecond
    env = np.abs(x).max(axis=1)
    first = int(np.argmax(env > 10 ** (-50 / 20)))
    print(f"first sound above -50 dBFS at {first / sr * 1000:.1f} ms")
    d0 = int(24 * 4 * beat)
    w = env[d0 - sr // 10 : d0 + sr // 10]
    print(f"drop: loudest sample within 100 ms of 45.000 s is at {(d0 - sr // 10 + int(np.argmax(w))) / sr:.4f} s; first above -20 dBFS at {(d0 - sr // 10 + int(np.argmax(w > 0.1))) / sr:.4f} s")


if __name__ == "__main__":
    main()
