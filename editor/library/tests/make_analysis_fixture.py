"""Writes quiet synthetic audio (peak <= 0.1, -20 dBFS) and the Python measurements of it.

Run with the reference interpreter:  python tests/make_analysis_fixture.py
Outputs tests/analysis_fixtures/*.wav and tests/analysis_expected.json (sample_analysis.measure_file).
Tolerances: docs/library.md, "Measurement tolerances".
"""
import json
import sys
from pathlib import Path

import numpy as np
import soundfile as sf

root = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(root / "tools/music/daw"))
sys.path.insert(0, str(root / "tools/music"))
import sample_analysis as a  # noqa: E402

out = Path(__file__).resolve().parent / "analysis_fixtures"
out.mkdir(parents=True, exist_ok=True)
rng = np.random.RandomState(7)
PEAK = 0.1


def t_of(sr, secs):
    return np.arange(int(sr * secs)) / sr


def norm(x, peak=PEAK):
    return (x / np.abs(x).max() * peak).astype(np.float64)


def add(buf, at, sig, sr):
    i = int(at * sr)
    n = min(len(sig), len(buf) - i)
    buf[i:i + n] += sig[:n]


def kick(sr, secs=0.35):
    t = t_of(sr, secs)
    f = 50 + 100 * np.exp(-t * 30)
    return np.sin(2 * np.pi * np.cumsum(f) / sr) * np.exp(-t * 9)


def hat(sr, secs=0.06):
    t = t_of(sr, secs)
    n = np.diff(rng.randn(len(t) + 1)) * np.exp(-t * 90)
    return n


def note(sr, midi, secs, decay=3.0):
    t = t_of(sr, secs)
    f = 440 * 2 ** ((midi - 69) / 12)
    return (np.sin(2 * np.pi * f * t) + 0.4 * np.sin(2 * np.pi * 2 * f * t) + 0.2 * np.sin(2 * np.pi * 3 * f * t)) * np.exp(-t * decay)


cases = {}
sr = 44100
cases["kick_44k_mono"] = (sr, norm(kick(sr, 0.6)))
sr = 48000
t = t_of(sr, 1.5)
cases["808_48k_mono"] = (sr, norm(np.sin(2 * np.pi * 55 * t) * np.exp(-t * 2.2)))
sr = 44100
chord = sum(note(sr, m, 3.0, 1.2) for m in (60, 64, 67))
cases["chord_cmaj_44k_stereo"] = (sr, np.stack([norm(chord), norm(chord * 0.8 + 0.01 * np.roll(chord, 40))], axis=1))
sr = 48000
cases["hat_48k_mono"] = (sr, norm(hat(sr, 0.15)))
sr = 44100
loop = np.zeros(int(sr * 4.0))
for bar in range(2):
    for beat in range(4):
        add(loop, (bar * 4 + beat) * 0.5, kick(sr), sr)
    for e in range(8):
        add(loop, (bar * 4 + e * 0.5) * 0.5 + 0.25 * 0.5, hat(sr, 0.05) * 0.4, sr)
cases["drum_loop_120_44k_mono"] = (sr, norm(loop))
sr = 48000
bpm = 128.0
secs = 4 * 4 * 60 / bpm / 2 * 2   # 4 bars at 128 bpm = 7.5 s
secs = 4 * 240.0 / bpm
music = np.zeros(int(sr * secs))
scale = [57, 60, 64, 67, 64, 60, 69, 67]
for i in range(int(secs / (60 / bpm / 2))):
    add(music, i * 60 / bpm / 2, note(sr, scale[i % 8], 0.3, 6.0), sr)
cases["music_loop_128_48k_mono"] = (sr, norm(music[: sr * 4]))
sr = 44100
t = t_of(sr, 3.0)
cases["riser_44k_mono"] = (sr, norm(rng.randn(len(t)) * (t / 3.0) ** 2))
cases["silence_44k_mono"] = (44100, np.zeros(22050))
cases["click_short_44k_mono"] = (44100, norm(np.concatenate([[1, -0.6, 0.3, -0.1], np.zeros(396)])))
cases["tiny_1000_44k_mono"] = (44100, norm(np.sin(2 * np.pi * 440 * t_of(44100, 1000 / 44100))))
w = rng.randn(44100)
cases["wide_noise_44k_stereo"] = (44100, np.stack([norm(w), norm(rng.randn(44100))], axis=1))
sr = 44100
t = t_of(sr, 1.0)
cases["bass_e1_44k_mono"] = (sr, norm(np.sin(2 * np.pi * 41.2 * t) * np.exp(-t * 1.5)))
cases["lead_a4_22k_mono"] = (22050, norm(note(22050, 69, 1.2, 1.5)))

expected = {}
for name, (sr, x) in cases.items():
    x = np.asarray(x)
    assert np.abs(x).max() <= 0.1 + 1e-9
    p = out / f"{name}.wav"
    sf.write(p, x, sr, subtype="PCM_16")
    expected[name] = a.measure_file(str(p))
(Path(__file__).resolve().parent / "analysis_expected.json").write_text(json.dumps(expected, indent=1) + "\n")
print(len(expected), "cases")
