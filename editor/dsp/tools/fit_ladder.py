"""Calibrate the ladder filter in editor/dsp/src/filter.rs against the Python filter (Pedalboard's
LadderFilter, which tools/music/daw/fx.py uses) and write editor/dsp/src/ladder_table.rs.

What it does:
  1. `check` measures Pedalboard's filter (small-signal transfer function from white noise) at a
     grid of cutoffs and resonances and compares it with a closed-form description of the Python
     filter's linear response (four one-pole stages in series with feedback from the fourth stage
     back to the input; feedback 4 * (0.1 + 0.9 * res); input gain 1.2 + 0.6 * feedback for the
     low-pass and band-pass modes, 1.2 for the high-pass modes). It prints the largest difference
     (0.13 dB at the time of writing) and stops with an error if it is over 0.5 dB.
  2. For each cutoff and resonance of a grid it fits the three numbers of our zero-delay-feedback
     ladder (stage frequency, feedback, input gain) to that response, over all six modes at once,
     and writes the table. The Rust code interpolates in it. Our ladder is a different digital
     structure (trapezoidal stages with the loop solved in the same sample), so the numbers differ
     a little from the analog ones, more so near Nyquist.

Run from the repo root with the project's Python (it has pedalboard, numpy and scipy):

    python editor/dsp/tools/fit_ladder.py            # fit and write src/ladder_table.rs
    python editor/dsp/tools/fit_ladder.py --check    # only compare with Pedalboard
"""
from __future__ import annotations

import sys
from pathlib import Path

import numpy as np
from scipy.optimize import least_squares

SR = 48000
HERE = Path(__file__).resolve()
OUT = HERE.parents[1] / "src" / "ladder_table.rs"

# (weights on stages 0..4, is a high-pass mode)
GAINS = {
    "LPF24": ([0, 0, 0, 0, 1], False), "HPF24": ([1, -4, 6, -4, 1], True), "BPF24": ([0, 0, 1, -2, 1], False),
    "LPF12": ([0, 0, 1, 0, 0], False), "HPF12": ([1, -2, 1, 0, 0], True), "BPF12": ([0, 0, -1, 1, 0], False),
}
MODES = list(GAINS)
# modes that share one fit: low-pass, high-pass, band-pass, each in 24 and 12 dB
GROUPS = [["LPF24", "LPF12"], ["HPF24", "HPF12"], ["BPF24", "BPF12"]]
RES_GRID = [0.0, 0.1, 0.2, 0.3, 0.4]
N_FC = 28
FC_LO = 20.0 / SR
FC_HI = 0.45


def kref(res):
    return 4 * (0.1 + 0.9 * res)


def mref(res):
    return 1.2 + 0.6 * kref(res)


def ref(mode, fc, res, z1):
    """The Python filter's linear response (analog-matched stages with a half-sample zero)."""
    g, hp = GAINS[mode]
    a1 = np.exp(-2 * np.pi * fc / SR)
    gg = 1 - a1
    p = (gg * 0.76923076923 + gg * 0.23076923077 * z1) / (1 - a1 * z1)
    u = (1.2 if hp else mref(res)) / (1 + kref(res) * z1 * p ** 4)
    return u * sum(gi * p ** i for i, gi in enumerate(g))


def zdf(mode, fp, kz, mz, res, z1):
    g, hp = GAINS[mode]
    gg = np.tan(np.pi * fp / SR)
    p = (gg / (1 + gg)) * (1 + z1) / (1 - ((1 - gg) / (1 + gg)) * z1)
    num = 1.2 * mz / mref(res) if hp else mz
    u = num / (1 + kz * p ** 4)
    return u * sum(gi * p ** i for i, gi in enumerate(g))


def db(x):
    return 20 * np.log10(np.abs(x) + 1e-12)


def check():
    import pedalboard as pb
    from scipy.signal import csd, welch
    rng = np.random.default_rng(1)
    x = 0.01 * rng.standard_normal(SR * 10)
    worst = 0.0
    for mode in MODES:
        for c in (150, 1000, 5000, 10000):
            for r in (0.0, 0.2, 0.4):
                f = pb.LadderFilter(mode=getattr(pb.LadderFilter.Mode, mode), cutoff_hz=c, resonance=r, drive=1.0)
                y = f.process(x.astype(np.float32)[None], SR)[0]
                fr, pxy = csd(x[SR:], y[SR:], SR, nperseg=16384)
                _, pxx = welch(x[SR:], SR, nperseg=16384)
                sel = (fr > 30) & (fr < 18000)
                meas = db((pxy / pxx)[sel])
                mod = db(ref(mode, c, r, np.exp(-2j * np.pi * fr[sel] / SR)))
                ok = meas > -60
                e = float(np.abs(mod - meas)[ok].max())
                worst = max(worst, e)
    print(f"closed form against Pedalboard: largest difference {worst:.3f} dB")
    if worst > 0.5:
        sys.exit("the closed form no longer matches Pedalboard; the table would be wrong")


def fit_point(fcn, res, start, modes):
    fc = fcn * SR
    fmax = min(0.45 * SR, max(5000.0, 2.0 * fc))
    fs = np.geomspace(20, fmax, 300)
    z1 = np.exp(-2j * np.pi * fs / SR)
    targets = {m: db(ref(m, fc, res, z1)) for m in modes}
    k, m = kref(res), mref(res)

    def resid(p):
        out = []
        for md in modes:
            e = db(zdf(md, min(p[0] * fc, 0.49 * SR), p[1] * k, p[2] * m, res, z1)) - targets[md]
            out.append(np.where(targets[md] > -70, e, 0.0))
        return np.concatenate(out)

    best = None
    for s in (start, [1.0, 1.0, 1.0]):
        r = least_squares(resid, s, bounds=([0.6, 0.05, 0.3], [1.5, 2.5, 2.5]))
        if best is None or r.cost < best.cost:
            best = r
    nz = max(1, int((best.fun != 0).sum()))
    return best.x, float(np.abs(best.fun).max()), float(np.sqrt((best.fun ** 2).sum() / nz))


def main():
    check()
    if "--check" in sys.argv:
        return
    fcs = np.geomspace(FC_LO, FC_HI, N_FC)
    tab = np.zeros((len(GROUPS), N_FC, len(RES_GRID), 3))
    for gi, modes in enumerate(GROUPS):
        for j, res in enumerate(RES_GRID):
            start = [1.0, 1.0, 1.0]
            for i, fcn in enumerate(fcs):
                x, mx, rms = fit_point(fcn, res, start, modes)
                tab[gi, i, j] = x
                start = list(x)
                print(f"{modes[0]} fc {fcn * SR:8.1f} res {res:.1f}  fp {x[0]:.4f} k {x[1]:.4f} m {x[2]:.4f}  max {mx:.2f} rms {rms:.2f} dB")
    lines = [
        "// Generated by tools/fit_ladder.py. Do not edit by hand.",
        "// Ladder filter calibration: for each group of modes (low-pass, high-pass, band-pass), cutoff",
        "// (as a fraction of the sample rate, log spaced) and resonance, the stage frequency (relative to",
        "// the cutoff), the feedback and the input gain (both relative to the Python filter's analog",
        "// values) that make the zero-delay-feedback ladder follow the Python filter's response.",
        "",
        f"pub const FC_LO: f64 = {FC_LO!r};",
        f"pub const FC_HI: f64 = {FC_HI!r};",
        f"pub const N_FC: usize = {N_FC};",
        "/// [group: lp, hp, bp][cutoff][resonance 0, 0.1 .. 0.4] -> [stage frequency / cutoff, feedback scale, input gain scale]",
        f"pub static TABLE: [[[[f64; 3]; {len(RES_GRID)}]; {N_FC}]; {len(GROUPS)}] = [",
    ]
    for gi in range(len(GROUPS)):
        lines.append("    [")
        for i in range(N_FC):
            row = ", ".join("[" + ", ".join(f"{v:.5f}" for v in tab[gi, i, j]) + "]" for j in range(len(RES_GRID)))
            lines.append(f"        [{row}],")
        lines.append("    ],")
    lines.append("];")
    OUT.write_text("\n".join(lines) + "\n", encoding="utf-8")
    print("wrote", OUT)


if __name__ == "__main__":
    main()
