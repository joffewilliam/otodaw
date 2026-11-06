"""Compare the Rust reverb (editor/dsp) with the Python reverb in tools/music/daw/fx.py (Pedalboard's Freeverb)
on an impulse and on a noise burst, at several settings.

For each setting and input the same spec string goes through `fx.parse(spec).process(...)` and through the Rust
`render` example, with 8 s of tail. Measured, ours minus Python:

  level   RMS difference over the whole output (dB)
  rt60    decay time of the whole output from the Schroeder integral (T20 x 3), both values in s
  band    largest difference over the octave bands from 31 Hz to 16 kHz (energy of the whole output) that are within
          50 dB of the loudest band, and the octave of that difference
  null    RMS of (ours - Python) relative to the Python RMS (dB; -60 or lower is the same waveform)

Run (from the repo root, with the project's Python that has pedalboard installed):

    cargo build --release -p music-dsp --example render          (in editor/)
    python -I editor/dsp/tools/compare_reverb.py [out.txt]
"""
from __future__ import annotations

import os
import subprocess
import sys
import tempfile
from pathlib import Path

import numpy as np
import soundfile as sf
from scipy.signal import welch

HERE = Path(__file__).resolve()
REPO = HERE.parents[3]
sys.path.insert(0, str(REPO / "tools" / "music"))
from daw import fx  # noqa: E402

SR = 48000
RENDER = Path(os.environ.get("RENDER_EXE") or REPO / "editor" / "target" / "release" / "examples" / "render.exe")
TAIL = 8.0

SETTINGS = [
    "reverb wet=100%",
    "reverb size=5% wet=100%",
    "reverb size=30% wet=100% damping=20%",
    "reverb size=60% wet=100% damping=100%",
    "reverb size=85% wet=100% damping=20% predelay=0ms",
    "reverb size=85% wet=100% damping=100% predelay=50ms",
    "reverb size=60% wet=100% width=0%",
    "reverb size=40% wet=100% width=50%",
    "reverb size=30% wet=100% lowcut=500Hz highcut=3kHz",
    "reverb size=37% wet=100% damping=80% width=30%",
    "reverb size=71% wet=100% damping=20% width=90%",
    "reverb size=13% wet=100% damping=60% width=70% predelay=120ms",
    "reverb size=80% wet=40% damping=30%",
    "reverb",
]


def inputs() -> dict[str, np.ndarray]:
    imp = np.zeros((2, SR), np.float32)
    imp[0, 0] = 0.5
    rng = np.random.default_rng(3)
    burst = np.zeros((2, SR), np.float32)
    burst[:, : SR // 2] = (rng.standard_normal((2, SR // 2)) * 0.1).astype(np.float32)
    return {"impulse": imp, "noise burst": burst}


def rms_db(x: np.ndarray) -> float:
    return 10 * np.log10(max(float((x.astype(np.float64) ** 2).mean()), 1e-20))


def octave_levels(x: np.ndarray) -> np.ndarray:
    f, p = welch(x.mean(axis=0), SR, nperseg=16384)
    out = []
    for k in range(10):
        c = 31.5 * 2 ** k
        m = (f >= c / 2 ** 0.5) & (f < c * 2 ** 0.5)
        out.append(10 * np.log10(max(p[m].sum(), 1e-20)))
    return np.array(out)


def rt60(x: np.ndarray) -> float:
    """Schroeder backward integration of the energy, T20 (-5 to -25 dB) times 3, of the whole output."""
    e = (x.astype(np.float64) ** 2).sum(axis=0)
    s = np.cumsum(e[::-1])[::-1]
    d = 10 * np.log10(np.maximum(s / s[0], 1e-30))
    a = int(np.argmax(d < -5))
    b = int(np.argmax(d < -25))
    return 3.0 * (b - a) / SR


def run_python(spec: str, x: np.ndarray) -> np.ndarray:
    xp = np.concatenate([x, np.zeros((2, int(TAIL * SR)), np.float32)], axis=1)
    return fx.parse(spec).process(xp, fx.Ctx(SR, 120.0))


def run_rust(spec: str, x: np.ndarray, tmp: Path) -> np.ndarray:
    a, b = tmp / "in.wav", tmp / "out.wav"
    sf.write(str(a), x.T, SR, subtype="FLOAT")
    r = subprocess.run([str(RENDER), str(a), str(b), "120", str(TAIL), spec], capture_output=True, text=True)
    if r.returncode != 0:
        raise RuntimeError(f"render failed for {spec}: {r.stderr.strip()}")
    y, _ = sf.read(str(b), always_2d=True, dtype="float32")
    return y.T.copy()


def main() -> None:
    out_path = Path(sys.argv[1]) if len(sys.argv) > 1 else None
    if not RENDER.exists():
        sys.exit(f"build the render example first: {RENDER}")
    lines = [f"{'setting':<54} {'input':<12} {'level':>6} {'rt60 py':>8} {'rt60 rs':>8} {'band max':>9} {'at Hz':>6} {'null':>6}"]
    worst = 0.0
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        for spec in SETTINGS:
            for name, x in inputs().items():
                ref = run_python(spec, x)
                ours = run_rust(spec, x, tmp)
                n = min(ref.shape[1], ours.shape[1])
                ref, ours = ref[:, :n], ours[:, :n]
                lvl = rms_db(ours) - rms_db(ref)
                worst = max(worst, abs(lvl))
                br, bo = octave_levels(ref), octave_levels(ours)
                valid = br > br.max() - 50
                d = np.where(valid, bo - br, 0.0)
                k = int(np.argmax(np.abs(d)))
                null = 10 * np.log10(max(float(((ours.astype(np.float64) - ref) ** 2).mean()), 1e-20) / max(float((ref.astype(np.float64) ** 2).mean()), 1e-20))
                lines.append(f"{spec:<54} {name:<12} {lvl:6.2f} {rt60(ref):8.2f} {rt60(ours):8.2f} {d[k]:9.2f} {31.5 * 2 ** k:6.0f} {null:6.1f}")
    lines.append("")
    lines.append(f"largest level difference: {worst:.2f} dB")
    text = "\n".join(lines)
    print(text)
    if out_path:
        out_path.write_text(text + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
