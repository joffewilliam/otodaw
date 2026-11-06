"""Print the numbers `editor/dsp/tests/reverb.rs` checks the Rust reverb against. They come from the Python
reverb in tools/music/daw/fx.py (Pedalboard's Freeverb, with the wet gain fx.py applies).

    python -I editor/dsp/tools/reverb_golden.py

1. impulse: an impulse of 0.5 on the left input; the output samples at fixed indexes, and the energy of the left
   and right output in dB in four windows (0 to 0.25 s, 0.25 to 0.5 s, 0.5 to 1 s, 1 to 3 s), for three settings.
2. decay: the decay time (Schroeder integral, T20 x 3) of the sum of both channels, for five sizes.
3. noise: the power of the wet output relative to the power of white noise input, in dB, from 2 s to 10 s of 10 s of
   noise, for four settings.
"""
from __future__ import annotations

import sys
from pathlib import Path

import numpy as np

REPO = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(REPO / "tools" / "music"))
from daw import fx  # noqa: E402

SR = 48000


def run(spec: str, x: np.ndarray) -> np.ndarray:
    return fx.parse(spec).process(x, fx.Ctx(SR, 120.0))


def impulse(n: int) -> np.ndarray:
    x = np.zeros((2, n), np.float32)
    x[0, 0] = 0.5
    return x


def main() -> None:
    print("// impulse: (spec, [(index, left, right)], [left window dB], [right window dB])")
    idx = [1693, 1700, 2173, 2500, 3000, 4000, 7000, 12000, 20000, 30000]
    win = [(0, 0.25), (0.25, 0.5), (0.5, 1.0), (1.0, 3.0)]
    for spec in ("reverb size=50% damping=50% wet=100%", "reverb size=85% damping=20% width=30% wet=100% lowcut=300Hz highcut=5kHz",
                 "reverb size=10% damping=100% wet=100% predelay=20ms"):
        y = run(spec, impulse(SR * 4))
        pts = ", ".join(f"({i}, {y[0, i]:.6e}, {y[1, i]:.6e})" for i in idx)
        wl = [10 * np.log10(max(float((y[c, int(a * SR):int(b * SR)].astype(np.float64) ** 2).sum()), 1e-30)) for c in (0, 1) for a, b in win]
        fmt = lambda v: "[" + ", ".join(f"{float(u):.2f}" for u in v) + "]"
        print(f'("{spec}", [{pts}], {fmt(wl[:4])}, {fmt(wl[4:])}),')
    print("// decay: (size, seconds), damping 20%, lowcut 80 Hz, highcut 20 kHz")
    for size in (0.05, 0.3, 0.5, 0.7, 0.85):
        y = run(f"reverb size={size * 100:g}% damping=20% wet=100% lowcut=80Hz highcut=20kHz", impulse(SR * 12))
        e = (y.astype(np.float64) ** 2).sum(axis=0)
        s = np.cumsum(e[::-1])[::-1]
        d = 10 * np.log10(np.maximum(s / s[0], 1e-30))
        t = 3.0 * (int(np.argmax(d < -25)) - int(np.argmax(d < -5))) / SR
        print(f"({size}, {t:.3f}),")
    print("// noise: (size, damping, dB)")
    rng = np.random.default_rng(11)
    x = (rng.standard_normal((2, SR * 10)) * 0.1).astype(np.float32)
    for size, damp in ((0.5, 0.5), (0.05, 0.2), (0.85, 1.0), (0.85, 0.2)):
        y = run(f"reverb size={size * 100:g}% damping={damp * 100:g}% wet=100% lowcut=80Hz highcut=20kHz", x)
        a = 2 * SR
        g = 10 * np.log10(float((y[:, a:].astype(np.float64) ** 2).mean()) / float((x[:, a:].astype(np.float64) ** 2).mean()))
        print(f"({size}, {damp}, {g:.2f}),")


if __name__ == "__main__":
    main()
