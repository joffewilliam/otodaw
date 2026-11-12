"""grid.py must find the tempo and the start of bar 1 of a pattern built for the test.
Run: python -m pytest tools/music/hearing_test/tests/test_grid.py -q"""
import os
import sys

import numpy as np
import pytest

HEAR = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "hear")
sys.path.insert(0, HEAR)
import grid  # noqa: E402

SR = 44100


def pattern(bpm, lead_in, bars=16, kick_every_beat=False):
    """Half-time drums: kick on 1, snare on 3, hats on eighth notes, a low held tone."""
    beat = 60.0 / bpm
    n = int((lead_in + bars * 4 * beat + 0.5) * SR)
    y = np.zeros(n)
    rng = np.random.default_rng(1)
    t = np.arange(int(0.18 * SR)) / SR
    kick = np.sin(2 * np.pi * (45 * t + (120 - 45) * 0.04 * (1 - np.exp(-t / 0.04)))) * np.exp(-t / 0.07)
    snare = rng.standard_normal(len(t)) * np.exp(-t / 0.05) * 0.5
    snare = snare - np.convolve(snare, np.ones(40) / 40, mode="same")       # no low end in the snare
    hat = np.diff(rng.standard_normal(int(0.03 * SR) + 1)) * np.linspace(1, 0, int(0.03 * SR)) ** 2 * 0.1

    def put(x, at):
        i = int(round(at * SR))
        y[i:i + len(x)] += x[:max(0, n - i)]

    for b in range(bars * 4):
        at = lead_in + b * beat
        if b % 4 == 0 or kick_every_beat:
            put(kick, at)
        if b % 4 == 2:
            put(snare, at)
        put(hat, at); put(hat, at + beat / 2)
    tt = np.arange(n) / SR
    y += 0.1 * np.sin(2 * np.pi * 55 * tt) * (tt >= lead_in)
    return y.astype(np.float32)


@pytest.mark.parametrize("bpm", [128.0, 140.0, 150.0, 174.0])
@pytest.mark.parametrize("lead_in", [0.0, 0.37])
def test_tempo_and_bar_start_of_half_time_drums(bpm, lead_in):
    found, offset = grid.find_grid(pattern(bpm, lead_in), SR)
    bar = 4 * 60.0 / bpm
    assert abs(found - bpm) < 0.05
    miss = (offset - lead_in + bar / 2) % bar - bar / 2
    assert abs(miss) < 0.02


def test_kick_on_every_beat_still_gives_the_tempo_and_the_beat():
    bpm = 128.0
    found, offset = grid.find_grid(pattern(bpm, 0.2, kick_every_beat=True), SR)
    beat = 60.0 / bpm
    assert abs(found - bpm) < 0.05
    miss = (offset - 0.2 + beat / 2) % beat - beat / 2
    assert abs(miss) < 0.02
