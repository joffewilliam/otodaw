"""Write the stored inputs and Python references for the T09 regression tests.

    python -I editor/dsp/tools/regression_refs.py          (venv Python; from the repo root)

Files are raw little-endian float32, planar (all of the left channel, then all of the right), at
48 kHz. Each input peaks at -20 dBFS. Settings files (`*.json`) hold what the tests need besides
the audio.

editor/dsp/tests/refs/
  hits.f32              input: four 0.15 s hits (chord plus noise, decaying), loud, quiet,
                        loud, quiet (-20 and -40 dBFS peak), then 0.4 s of silence; 1 s
  reverb_a.py.f32       fx.py `reverb size=60% wet=25%` on hits.f32
  reverb_b.py.f32       fx.py `reverb size=85% damping=20% width=30% wet=100% lowcut=300Hz highcut=5kHz`
  ott_a.py.f32          fx.py `ott 50%` on hits.f32
  ott_b.py.f32          fx.py `ott 100%` on hits.f32
  <name>.py.f32         fx.py on hits.f32 for the basic effects, one file per entry of BASIC below
                        (eq, comp, clip, sat, drive, width, gate, crush, gain)

editor/songrender/tests/refs/
  mix.f32               input: 2 s drum-like mix (60 Hz kick bursts, noise hats, a bass tone)
  master_<t>.py.f32     render.master_stage(mix, t) for t = -14, -16 and -7. mix.f32 needs more
                        than the +24 dB master gain limit for -7, so that one stops at the limit
  master_7hot.py.f32    render.master_stage(mix * 5, -7): the same clipper path inside the limit
                        (the riddim level that clipped before the -14 cap)
  master.py.json        the info dicts of those runs, under the keys 14, 16, 7 and 7hot
  tone.f32              input: 0.5 s harmonic tone (220 Hz, 12 harmonics) for the pitch edits
  pitch_rubberband.json level change of the Python pitch edit (Rubber Band) at -5, -3, +3 and
                        +0.5 semitones on tone.f32, in dB; the Rust edit is not meant to match it

The Rust tests write their own Rust-only references (pitch, ott, formant) when
MUSIC_WRITE_REFS=1 is set.
"""
from __future__ import annotations

import json
import sys
from pathlib import Path

import numpy as np

REPO = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(REPO / "tools" / "music"))
from daw import fx  # noqa: E402
from daw import render  # noqa: E402
from daw import edit  # noqa: E402

SR = 48000
DSP = REPO / "editor" / "dsp" / "tests" / "refs"
SONG = REPO / "editor" / "songrender" / "tests" / "refs"


def write(path: Path, x: np.ndarray) -> None:
    x = np.ascontiguousarray(np.asarray(x, np.float32))
    assert x.ndim == 2 and x.shape[0] == 2, x.shape
    assert np.isfinite(x).all(), path
    path.write_bytes(x.astype("<f4").tobytes())
    print(f"{path.relative_to(REPO)}: {x.shape[1]} frames, peak {20 * np.log10(np.abs(x).max() + 1e-30):.2f} dBFS")


def peak_to(x: np.ndarray, db: float) -> np.ndarray:
    return (x * (10 ** (db / 20) / np.abs(x).max())).astype(np.float32)


def hits() -> np.ndarray:
    rng = np.random.default_rng(9)
    n_hit = SR * 3 // 20
    t = np.arange(n_hit) / SR
    env = np.exp(-t / 0.06)
    out = np.zeros((2, SR))
    for k, level in enumerate((1.0, 0.1, 1.0, 0.1)):
        chord = sum(np.sin(2 * np.pi * f * t) for f in (220.0, 277.18, 329.63)) / 3
        for c in (0, 1):
            nz = rng.standard_normal(n_hit) * 0.3
            out[c, k * n_hit:(k + 1) * n_hit] = level * env * (chord + nz)
    return peak_to(out, -20.0)


def mix() -> np.ndarray:
    rng = np.random.default_rng(5)
    n = SR * 2
    t = np.arange(n) / SR
    beat = SR // 2
    y = np.zeros((2, n))
    for b in range(0, n, beat):
        m = min(SR // 4, n - b)
        tt = np.arange(m) / SR
        kick = np.sin(2 * np.pi * (60 * tt + 40 * (1 - np.exp(-tt / 0.02)) * 0.02)) * np.exp(-tt / 0.12)
        y[:, b:b + m] += kick
    for h in range(beat // 2, n, beat // 2):
        m = min(SR // 20, n - h)
        env = np.exp(-np.arange(m) / SR / 0.01)
        y[:, h:h + m] += 0.3 * env * rng.standard_normal((2, m))
    y += 0.25 * np.sin(2 * np.pi * 55 * t) * (0.6 + 0.4 * np.sin(2 * np.pi * 0.5 * t))
    return peak_to(y, -20.0)


def tone() -> np.ndarray:
    t = np.arange(SR // 2) / SR
    x = sum(np.sin(2 * np.pi * 220.0 * k * t) / k for k in range(1, 13))
    fade = np.minimum(1.0, np.minimum(t, t[::-1]) / 0.01)
    return peak_to(np.stack([x * fade, x * fade]), -20.0)


def run_fx(spec: str, x: np.ndarray) -> np.ndarray:
    return fx.parse(spec).process(x.copy(), fx.Ctx(SR, 120.0))


def rms_db(x: np.ndarray) -> float:
    return float(10 * np.log10((x.astype(np.float64) ** 2).mean()))


# (file name, fx.py spec): the basic effects of the T10 regression tests. The Rust test
# (tests/regression.rs) names the same files and specs.
BASIC = (
    ("eq_a", "eq lowcut 80Hz slope=24"),
    ("eq_b", "eq bell 3kHz 3dB q=2"),
    ("eq_c", "eq highshelf 8kHz -6dB"),
    ("comp_a", "comp"),
    ("comp_b", "comp threshold=-30dB ratio=10x attack=1ms release=50ms knee=0dB makeup=3dB"),
    ("comp_c", "comp threshold=-30dB ratio=10x attack=10ms release=100ms"),
    ("clip_a", "clip 24dB"),
    ("clip_b", "clip 24dB soft=50%"),
    ("sat_a", "sat 6dB"),
    ("sat_b", "sat 18dB mix=50%"),
    ("drive_a", "drive 12dB"),
    ("width_a", "width 1.3"),
    ("width_b", "width 0"),
    ("gate_a", "gate -35dB"),
    ("gate_b", "gate -25dB"),
    ("crush_a", "crush 8"),
    ("crush_b", "crush 12 rate=12kHz"),
    ("gain_a", "gain 6dB"),
    ("gain_b", "gain -3dB"),
)


def main() -> None:
    DSP.mkdir(parents=True, exist_ok=True)
    SONG.mkdir(parents=True, exist_ok=True)

    h = hits()
    write(DSP / "hits.f32", h)
    for name, spec in (("reverb_a", "reverb size=60% wet=25%"),
                       ("reverb_b", "reverb size=85% damping=20% width=30% wet=100% lowcut=300Hz highcut=5kHz"),
                       ("ott_a", "ott 50%"), ("ott_b", "ott 100%")):
        write(DSP / f"{name}.py.f32", run_fx(spec, h))

    for name, spec in BASIC:
        write(DSP / f"{name}.py.f32", run_fx(spec, h))

    m = mix()
    write(SONG / "mix.f32", m)
    infos = {}
    for target in (-14.0, -16.0, -7.0):
        y, info = render.master_stage(m, target)
        write(SONG / f"master_{int(-target)}.py.f32", y)
        infos[str(int(-target))] = info
    y, info = render.master_stage(m * np.float32(5.0), -7.0)
    write(SONG / "master_7hot.py.f32", y)
    infos["7hot"] = info
    (SONG / "master.py.json").write_text(json.dumps(infos, indent=1) + "\n")

    x = tone()
    write(SONG / "tone.f32", x)
    rb = {}
    for semis in (-5.0, -3.0, 3.0, 0.5):
        y = edit._shift(x, semis, SR)
        rb[f"{semis:g}"] = round(rms_db(y) - rms_db(x), 3)
    (SONG / "pitch_rubberband.json").write_text(json.dumps(rb, indent=1) + "\n")
    print("rubber band level change, dB:", rb)


if __name__ == "__main__":
    main()
