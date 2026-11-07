"""Compare two folders of WAV renders sample by sample (a null test).

For every file name in both folders it prints the peak and RMS of each render, the null depth
(RMS of the difference against the RMS of the first render, in dB), the largest sample
difference, and the largest level difference in octave bands from 31 Hz to 16 kHz.

Usage: python null_compare.py <folder a> <folder b>
Renders come from `cargo run -p music-instruments --release --example null_check -- <folder>`.
"""

import sys
from pathlib import Path

import numpy as np
import soundfile as sf


def db(x):
    return 20.0 * np.log10(max(float(x), 1e-30))


def band_levels(x, sr):
    """Energy per octave band (dB) of a mono signal, from one FFT over the whole file."""
    spec = np.abs(np.fft.rfft(x)) ** 2
    freqs = np.fft.rfftfreq(len(x), 1.0 / sr)
    out = []
    centre = 31.25
    while centre <= 16000.0:
        sel = (freqs >= centre / np.sqrt(2)) & (freqs < centre * np.sqrt(2))
        out.append((centre, 10.0 * np.log10(max(float(spec[sel].sum()), 1e-30))))
        centre *= 2.0
    return out


def main():
    a_dir, b_dir = Path(sys.argv[1]), Path(sys.argv[2])
    worst_null = -np.inf
    for fa in sorted(a_dir.glob("*.wav")):
        fb = b_dir / fa.name
        if not fb.exists():
            print(f"{fa.name}: missing in {b_dir}")
            continue
        a, sr = sf.read(fa, dtype="float64", always_2d=True)
        b, sr_b = sf.read(fb, dtype="float64", always_2d=True)
        assert sr == sr_b and a.shape == b.shape, f"{fa.name}: different rate or length"
        d = a - b
        rms_a, rms_b, rms_d = (float(np.sqrt(np.mean(v**2))) for v in (a, b, d))
        null = db(rms_d) - db(rms_a) if rms_d > 0 else -np.inf
        worst_null = max(worst_null, null)
        band = 0.0
        for c in range(a.shape[1]):
            for (_, la), (_, lb) in zip(band_levels(a[:, c], sr), band_levels(b[:, c], sr)):
                if la > -200:
                    band = max(band, abs(la - lb))
        same = int(np.sum(d == 0.0))
        print(
            f"{fa.name:<30} peak {db(np.abs(a).max()):6.2f} / {db(np.abs(b).max()):6.2f} dBFS"
            f"  RMS {db(rms_a):6.2f} / {db(rms_b):6.2f} dBFS"
            f"  null {'identical' if rms_d == 0 else f'{null:7.1f} dB'}"
            f"  max diff {db(np.abs(d).max()) if rms_d > 0 else -np.inf:7.1f} dBFS"
            f"  worst band diff {band:.6f} dB  equal samples {100.0 * same / d.size:.2f}%"
        )
    print(f"worst null depth: {'identical' if worst_null == -np.inf else f'{worst_null:.1f} dB'}")


if __name__ == "__main__":
    main()
