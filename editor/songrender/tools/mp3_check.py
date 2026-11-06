"""Compare the renderer's MP3 encoder (rusty_mp3, examples/encode_mp3) with LAME at 320 kbps CBR
(ffmpeg's libmp3lame, what daw/render.py write_mp3 uses) on one or more WAV files.

    python -I editor/songrender/tools/mp3_check.py <encode_mp3.exe> <work folder> <a.wav> [b.wav ...]

For each file both encoders write an MP3; ffmpeg decodes both (it drops the encoder delay and
padding from the Info tag, so the decode lines up with the source). Printed per file:
  - size and encode time
  - decoded length against the source length
  - null test: decoded minus source, in dB, whole range and per octave band
  - decoded band level minus source band level (does the encoder tilt or lose a band?)
  - power above 16 kHz (16-18, 18-20, 20-22 kHz) and the -30 dB cutoff, source against decodes
  - loudness (ebur128) and true peak, source against decodes
  - side-channel null (is the stereo image kept?)
"""
from __future__ import annotations

import re
import subprocess
import sys
import time
from pathlib import Path

import numpy as np
import soundfile as sf
from scipy import signal

import imageio_ffmpeg

FF = imageio_ffmpeg.get_ffmpeg_exe()
BANDS = [31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000]


def run(*a):
    return subprocess.run([str(x) for x in a], capture_output=True, text=True)


def lame320(wav: Path, mp3: Path) -> float:
    t = time.perf_counter()
    r = run(FF, "-y", "-loglevel", "error", "-i", wav, "-b:a", "320k", mp3)
    assert r.returncode == 0, r.stderr
    return time.perf_counter() - t


def rust320(exe: Path, wav: Path, mp3: Path) -> float:
    t = time.perf_counter()
    r = run(exe, wav, mp3)
    assert r.returncode == 0, r.stderr
    return time.perf_counter() - t


def decode(mp3: Path, out: Path) -> np.ndarray:
    r = run(FF, "-y", "-loglevel", "error", "-i", mp3, "-c:a", "pcm_f32le", out)
    assert r.returncode == 0, r.stderr
    x, sr = sf.read(str(out), dtype="float64")
    assert sr == 48000
    return x


def align(src: np.ndarray, dec: np.ndarray) -> tuple[np.ndarray, int]:
    """The lag (in samples) of dec behind src, from a cross-correlation of the first 10 s of the mid."""
    n = min(len(src), len(dec), 480000)
    a, b = src[:n].mean(1), dec[:n].mean(1)
    c = signal.fftconvolve(b, a[::-1], mode="full")
    lag = int(np.argmax(np.abs(c))) - (n - 1)
    return dec, lag


def db(x: float) -> float:
    return 10 * np.log10(max(float(x), 1e-30))


def band_power(x: np.ndarray, lo: float, hi: float) -> float:
    f, p = signal.welch(x.mean(1), fs=48000, nperseg=8192)
    m = (f >= lo) & (f < hi)
    return db(p[m].sum() * (f[1] - f[0]))


def octave_levels(x: np.ndarray) -> list[float]:
    f, p = signal.welch(x, fs=48000, nperseg=8192, axis=0)
    out = []
    for c in BANDS:
        m = (f >= c / 1.4142) & (f < c * 1.4142)
        out.append(db(p[m].sum() * (f[1] - f[0]) * 1.0))
    return out


def cutoff(x: np.ndarray) -> float:
    """Highest frequency whose smoothed Welch level is within 30 dB of the level at 1 kHz."""
    f, p = signal.welch(x.mean(1), fs=48000, nperseg=8192)
    d = 10 * np.log10(p + 1e-30)
    ref = d[(f > 800) & (f < 1200)].mean()
    k = np.convolve(d, np.ones(9) / 9, mode="same")
    ok = np.where(k > ref - 30 - 40)[0]
    # the last bin above the floor (-70 dB under the 1 kHz level) is where the spectrum ends
    return float(f[ok[-1]]) if len(ok) else 0.0


def ebur(path: Path) -> tuple[float, float]:
    r = run(FF, "-nostats", "-i", path, "-af", "ebur128=peak=true", "-f", "null", "-")
    t = r.stderr
    i = t.rindex("Summary:")
    lufs = float(re.search(r"I:\s+(-?[\d.]+) LUFS", t[i:]).group(1))
    tp = float(re.search(r"Peak:\s+(-?[\d.]+) dBFS", t[i:]).group(1))
    return lufs, tp


def main() -> int:
    if len(sys.argv) < 4:
        print(__doc__)
        return 2
    exe, work = Path(sys.argv[1]), Path(sys.argv[2])
    work.mkdir(parents=True, exist_ok=True)
    for w in map(Path, sys.argv[3:]):
        src, sr = sf.read(str(w), dtype="float64")
        assert sr == 48000 and src.ndim == 2
        print(f"== {w.name}: {len(src) / sr:.2f} s")
        res = {}
        for name in ("lame320", "rust320"):
            mp3 = work / f"{w.stem}.{name}.mp3"
            sec = lame320(w, mp3) if name == "lame320" else rust320(exe, w, mp3)
            dec = decode(mp3, work / f"{w.stem}.{name}.dec.wav")
            res[name] = (mp3, sec, dec)
        print(f"{'':10s} {'MB':>7s} {'kbps':>7s} {'enc s':>7s} {'frames':>9s} {'vs src':>7s} {'lag':>5s}")
        for name, (mp3, sec, dec) in res.items():
            size = mp3.stat().st_size
            _, lag = align(src, dec)
            print(f"{name:10s} {size / 1e6:7.3f} {size * 8 / (len(src) / sr) / 1000:7.1f} {sec:7.2f} {len(dec):9d} {len(dec) - len(src):+7d} {lag:5d}")
        print("null test (decoded - source), dB re source RMS; band = octave centre Hz")
        print(f"{'':10s} {'all':>7s} " + " ".join(f"{b:>6d}" for b in BANDS) + f" {'side':>7s}")
        srms = db((src ** 2).mean())
        for name, (_, _, dec) in res.items():
            n = min(len(src), len(dec))
            d = dec[:n] - src[:n]
            side = (dec[:n, 0] - dec[:n, 1]) / 2 - (src[:n, 0] - src[:n, 1]) / 2
            side_src = (src[:n, 0] - src[:n, 1]) / 2
            lv = octave_levels(d)
            sl = octave_levels(src[:n])
            print(
                f"{name:10s} {db((d ** 2).mean()) - srms:7.2f} "
                + " ".join(f"{a - b:6.1f}" for a, b in zip(lv, sl))
                + f" {db((side ** 2).mean()) - db((side_src ** 2).mean()):7.2f}"
            )
        print("decoded band level minus source band level, dB")
        sl = octave_levels(src)
        for name, (_, _, dec) in res.items():
            print(f"{name:10s} {'':7s} " + " ".join(f"{a - b:6.2f}" for a, b in zip(octave_levels(dec), sl)))
        print("above 16 kHz: power dB (16-18, 18-20, 20-22 kHz) and cutoff Hz")
        for name, x in [("source", src)] + [(n, r[2]) for n, r in res.items()]:
            print(f"{name:10s} {band_power(x, 16000, 18000):7.1f} {band_power(x, 18000, 20000):7.1f} {band_power(x, 20000, 22000):7.1f} {cutoff(x):9.0f}")
        print("loudness LUFS and true peak dBTP")
        l0, p0 = ebur(w)
        print(f"{'source':10s} {l0:7.2f} {p0:7.2f}")
        for name, (mp3, _, dec) in res.items():
            l, p = ebur(work / f"{w.stem}.{name}.dec.wav")
            print(f"{name:10s} {l:7.2f} {p:7.2f}   ({l - l0:+.2f} LU, {p - p0:+.2f} dB peak)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
