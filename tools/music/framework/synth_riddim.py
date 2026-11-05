"""Synthetic stereo audio for the check tests: a riddim-shaped signal made from sines, harmonics and
noise, with knobs to move it inside or outside riddim's measured ranges. No plugins, no samples.

    audio, info = riddim_like(sr=48000, bpm=145, bars=22)       # (2, samples) float64, loop of bars

Parts: a gated 52 Hz sub, a kick and snare, hats, and a "growl" (harmonics of 55 Hz under a
resonance that wobbles around 1 kHz). Bars 0-1 are an intro with only the hats and a quiet sub.
"""
from __future__ import annotations

import numpy as np


def _env(n, attack, release, sr):
    e = np.ones(n)
    a, r = max(1, int(attack * sr)), max(1, int(release * sr))
    e[:a] = np.linspace(0, 1, a)
    e[-r:] *= np.linspace(1, 0, r)
    return e


# Knobs that put the signal inside riddim's measured ranges once it is mastered to -7 LUFS with a
# peak at +3 dBFS (float audio; see master()). Found by running genre_check on it and moving them.
INSIDE = dict(hat_level=0.5, snare_level=2.5, snare_decay=10, kick_level=0.12, sub_level=0.55, growl_level=1.8,
              drone=0.014, bed=0.0042, growl_wobble=1.3, growl_q=0.2, low_level=0.1)


def riddim_like(sr=48000, bpm=145.0, bars=22, seed=7, sub_level=1.0, growl_level=1.0, hat_level=1.0,
                snare_level=1.0, growl_wobble=0.4, stereo=0.6, intro_bars=2, noise_level=0.0, low_level=1.0,
                skew_scale=1.0, drone=0.06, growl_floor=0.12, snare_decay=26.0, kick_level=1.0, growl_q=0.55, bed=0.0):
    rng = np.random.default_rng(seed)
    beat = 60.0 / bpm
    bar_s = 4 * beat
    n = int(round(bars * bar_s * sr))
    t = np.arange(n) / sr
    left, right = np.zeros(n), np.zeros(n)

    def put(buf, at, sig):
        a = int(round(at * sr))
        b = min(n, a + len(sig))
        if a < n:
            buf[a:b] += sig[: b - a]

    for bar in range(bars):
        t0 = bar * bar_s
        full = bar >= intro_bars
        # sub: a 52 Hz note on beat 1 (1.2 beats) and one on the "and" of 2 (0.8 beats), quiet in the intro
        for off, dur in ((0.0, 1.2), (1.5, 0.8)):
            m = int(dur * beat * sr)
            tt = np.arange(m) / sr
            sig = np.sin(2 * np.pi * 52.0 * tt) * _env(m, 0.01, 0.06, sr) * 0.9 * sub_level * (1.0 if full else 0.15)
            put(left, t0 + off * beat, sig)
            put(right, t0 + off * beat, sig)
        # hats on the off-beat 8ths; air-band noise (6-14 kHz by differencing), left/right partly shared
        for k in range(8):
            if k % 2 == 0 and full:
                continue
            m = int(0.05 * sr)
            shared = rng.standard_normal(m)
            for buf in (left, right):
                own = rng.standard_normal(m)
                x = np.sqrt(stereo) * shared + np.sqrt(1 - stereo) * own
                x = np.diff(x, 2, prepend=[0, 0]) * 0.07 * hat_level
                put(buf, t0 + k * 0.5 * beat, x * _env(m, 0.0005, 0.04, sr))
        if not full:
            continue
        # kick on beat 1: 55 Hz sine with a short click
        m = int(0.18 * sr)
        tt = np.arange(m) / sr
        kick = np.sin(2 * np.pi * (55 + 120 * np.exp(-tt * 40)) * tt) * np.exp(-tt * 22) * 0.9 * kick_level
        put(left, t0, kick)
        put(right, t0, kick)
        # snare on beat 3: noise 1.5-5 kHz (band by two differences of a smoothed noise) plus a 190 Hz body
        m = int(0.22 * sr)
        tt = np.arange(m) / sr
        shared = rng.standard_normal(m)
        for buf in (left, right):
            own = rng.standard_normal(m)
            x = np.sqrt(stereo) * shared + np.sqrt(1 - stereo) * own
            x = np.convolve(x, np.ones(6) / 6, mode="same")
            x = np.diff(x, 1, prepend=0) * 2.2
            body = np.sin(2 * np.pi * 190 * tt) * 0.4
            put(buf, t0 + 2 * beat, (x + body) * np.exp(-tt * snare_decay) * 0.5 * snare_level)
        # growl: 3 stabs per bar at beats 1.5, 2.5 and 3.5 (each 0.4 beat) -> gated, wobbling
    f0 = 55.0
    phases = rng.uniform(0, 2 * np.pi, 60)
    skew = rng.uniform(-1.0, 1.0, 60) * skew_scale             # per-harmonic phase offset between L and R
    gate = np.zeros(n)
    for bar in range(intro_bars, bars):
        for b in (1.5, 2.5, 3.5):
            a = int((bar * bar_s + b * beat) * sr)
            m = int(0.4 * beat * sr)
            if a + m <= n:
                gate[a:a + m] = _env(m, 0.004, 0.03, sr)
    gate = np.maximum(gate, growl_floor * (t >= intro_bars * bar_s))   # a quiet bed, so the sound never drops out
    wob = np.sin(2 * np.pi * (bpm / 60 / 2) * t)           # one cycle per 2 beats ("1/2" rate)
    fc = 1000.0 * 2 ** (growl_wobble * wob)
    for h in range(1, 56):
        f = h * f0
        if f > 5000:
            break
        amp = np.exp(-0.5 * (np.log2(f / fc) / growl_q) ** 2) / np.sqrt(h) * 0.08 * growl_level
        left += amp * gate * np.sin(2 * np.pi * f * t + phases[h])
        right += amp * gate * np.sin(2 * np.pi * f * t + phases[h] + skew[h])
    # a steady 52 Hz drone under the gated sub, and a 104/156 Hz layer with a phase offset between L and R
    on = (t >= intro_bars * bar_s)
    left += drone * sub_level * np.sin(2 * np.pi * 52.0 * t)
    right += drone * sub_level * np.sin(2 * np.pi * 52.0 * t)
    left += bed * np.sin(2 * np.pi * 95.0 * t)    # constant tone above the sub: brighter bass when the sub is quiet
    right += bed * np.sin(2 * np.pi * 95.0 * t)
    for f, amp, off in ((104.0, 0.05, 1.2), (156.0, 0.03, -1.5)):
        left += low_level * amp * on * np.sin(2 * np.pi * f * t)
        right += low_level * amp * on * np.sin(2 * np.pi * f * t + off)
    if noise_level:
        left += noise_level * rng.standard_normal(n)
        right += noise_level * rng.standard_normal(n)
    audio = np.stack([left, right])
    return audio, {"bpm": bpm, "bars": bars, "sr": sr}


def set_lufs(audio, sr, target):
    """Scale audio so the BS.1770 integrated loudness is target LUFS (uses the genre_check port)."""
    import genre_check as gc
    cur = gc.loudness(audio[0], audio[1], sr)["integrated_lufs"]
    return audio * 10 ** ((target - cur) / 20)


def master(audio, sr, lufs, peak_db):
    """Scale to lufs, then clip at peak_db (dBFS, may be above 0 in float); repeat so both hold."""
    ceiling = 10 ** (peak_db / 20)
    for _ in range(6):
        audio = np.clip(set_lufs(audio, sr, lufs), -ceiling, ceiling)
    return audio
