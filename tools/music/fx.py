"""Code-driven effects that Pedalboard lacks: automation curves, swept filters, sidechain ducking,
lo-fi sampler grit, tape saturation and synthetic reverb impulse responses.

Every effect here is a callable ``fx(audio, sr, song) -> audio`` (audio: float32 (2, n)), so it can
sit in Track.fx next to Pedalboard plugins. All randomness is seeded.
"""
from __future__ import annotations

import numpy as np
import soundfile as sf
from scipy.signal import butter, lfilter, sosfilt, resample_poly
from scipy.ndimage import maximum_filter1d

from paths import CACHE


class Curve:
    """Automation in beats: Curve([(0, 200), (16, 8000)], shape="exp"). Holds ends flat."""

    def __init__(self, points, shape="lin"):
        self.points = sorted(points)
        self.shape = shape

    def at_samples(self, n, sr, bpm):
        t_beats = np.arange(n) / sr * bpm / 60.0
        xs = np.array([p[0] for p in self.points], dtype=float)
        ys = np.array([p[1] for p in self.points], dtype=float)
        if self.shape == "exp":
            return np.exp(np.interp(t_beats, xs, np.log(np.maximum(ys, 1e-6))))
        return np.interp(t_beats, xs, ys)


def _biquad(kind, f, q, sr):
    w = 2 * np.pi * min(f, sr * 0.45) / sr
    cw, sw = np.cos(w), np.sin(w)
    a = sw / (2 * q)
    if kind == "lowpass":
        b = [(1 - cw) / 2, 1 - cw, (1 - cw) / 2]
    elif kind == "highpass":
        b = [(1 + cw) / 2, -(1 + cw), (1 + cw) / 2]
    else:  # bandpass, constant peak gain
        b = [a, 0, -a]
    den = [1 + a, -2 * cw, 1 - a]
    return np.array(b) / den[0], np.array(den) / den[0]


def auto_filter(kind="lowpass", cutoff: Curve | float = 1000.0, q: float = 0.707, block=64):
    """Resonant LP/HP/BP whose cutoff follows a Curve (beats). q 0.707 = flat, 4+ = squelchy."""
    def run(x, sr, song):
        n = x.shape[1]
        fc = cutoff.at_samples(n, sr, song.bpm) if isinstance(cutoff, Curve) else np.full(n, float(cutoff))
        y = np.empty_like(x)
        zi = np.zeros((x.shape[0], 2))
        for s in range(0, n, block):
            b, a = _biquad(kind, float(fc[s]), q, sr)
            y[:, s:s + block], zi = lfilter(b, a, x[:, s:s + block], axis=1, zi=zi)
        return y.astype(np.float32)
    return run


def gain_curve(curve: Curve, db=True):
    """Volume automation (dB by default)."""
    def run(x, sr, song):
        g = curve.at_samples(x.shape[1], sr, song.bpm)
        return (x * (10 ** (g / 20) if db else g)).astype(np.float32)
    return run


def lofi(bits=12, rate=26040, drive=0.0, mix=1.0):
    """Sampler grit: sample-and-hold rate reduction with no anti-alias filter, then bit reduction.
    12-bit / 26 kHz is the classic late-80s sampler setting."""
    def run(x, sr, song):
        step = sr / rate
        idx = (np.floor(np.arange(x.shape[1]) / step) * step).astype(np.int64)
        y = x[:, np.minimum(idx, x.shape[1] - 1)]
        if drive:
            y = np.tanh(y * (1 + drive)) / np.tanh(1 + drive)
        q = 2 ** (bits - 1)
        y = np.round(y * q) / q
        return (x * (1 - mix) + y * mix).astype(np.float32)
    return run


def tape(drive=0.4, warmth=0.5, hiss_db=None, seed=0):
    """Tape-style saturation: asymmetric soft clip with pre/de-emphasis and a gentle top roll-off.
    No vinyl crackle. hiss_db adds seeded tape hiss at that level (e.g. -60)."""
    def run(x, sr, song):
        sos_pre = butter(1, 3000, "highpass", fs=sr, output="sos")
        hi = sosfilt(sos_pre, x, axis=1) * warmth
        y = x - hi                                   # de-emphasise highs before the clip
        k = 1 + 4 * drive
        y = (np.tanh(k * y + 0.08 * drive) - np.tanh(0.08 * drive)) / np.tanh(k)
        y = y + hi                                   # restore
        sos_lp = butter(2, 16000 - 6000 * warmth, "lowpass", fs=sr, output="sos")
        y = sosfilt(sos_lp, y, axis=1)
        if hiss_db is not None:
            rng = np.random.default_rng(seed)
            y = y + rng.standard_normal(y.shape) * 10 ** (hiss_db / 20)
        return y.astype(np.float32)
    return run


def duck_envelope(src, sr, depth_db=6.0, attack_ms=5.0, release_ms=120.0, threshold=0.05):
    """Gain curve (n,) that dips when src (2, n) is loud, sidechain style."""
    env = np.max(np.abs(src), axis=0)
    env = maximum_filter1d(env, size=max(1, int(sr * 0.002)))
    a_att = np.exp(-1.0 / (sr * attack_ms / 1000))
    a_rel = np.exp(-1.0 / (sr * release_ms / 1000))
    # block-wise envelope follower (fast enough in Python at 32-sample blocks)
    blk = 32
    e = env[: len(env) // blk * blk].reshape(-1, blk).max(axis=1)
    out = np.empty_like(e)
    v = 0.0
    aa, ar = a_att ** blk, a_rel ** blk
    for i, s in enumerate(e):
        v = aa * v + (1 - aa) * s if s > v else ar * v + (1 - ar) * s
        out[i] = v
    out = np.repeat(out, blk)
    out = np.concatenate([out, np.full(len(env) - len(out), out[-1] if len(out) else 0)])
    amt = np.clip(out / max(threshold, 1e-6), 0, 1)
    return (10 ** (-depth_db * amt / 20)).astype(np.float32)


def pump(beats_every=1.0, depth_db=8.0, release_beats=0.6, offset=0.0):
    """Note-free sidechain pumping: a dip on every `beats_every` beats (four-on-the-floor feel)."""
    def run(x, sr, song):
        n = x.shape[1]
        tb = np.arange(n) / sr * song.bpm / 60.0
        ph = np.mod(tb - offset, beats_every)
        g_db = -depth_db * np.clip(1 - ph / release_beats, 0, 1) ** 2
        att = np.clip(ph / 0.01, 0, 1)
        g_db = g_db * att + (-depth_db) * (1 - att) * (ph < 0.01)
        return (x * 10 ** (g_db / 20)).astype(np.float32)
    return run


# ---------------------------------------------------------------- reverb impulse responses
IR_KINDS = {
    # kind: (low-band decay scale, high-band decay scale, early reflection count, diffusion ms)
    "plate": (1.0, 0.75, 0, 0.0),
    "hall": (1.25, 0.6, 12, 25.0),
    "room": (1.0, 0.5, 16, 8.0),
    "chamber": (1.1, 0.65, 10, 12.0),
}


def make_ir(kind="plate", decay=2.0, predelay_ms=20.0, sr=48000, seed=7, width=1.0):
    """Synthetic stereo impulse response (RT60 = decay seconds). Banded exponential noise with
    faster high-frequency decay, optional early reflections. Cached as WAV in CACHE/ir."""
    path = CACHE / "ir" / f"{kind}_{decay:.2f}_{predelay_ms:.0f}_{sr}_{seed}_{width:.2f}.wav"
    if path.exists():
        return path
    path.parent.mkdir(parents=True, exist_ok=True)
    lo_s, hi_s, n_er, diff_ms = IR_KINDS[kind]
    rng = np.random.default_rng(seed)
    length = int(sr * (decay * 1.3 + predelay_ms / 1000))
    t = np.arange(length) / sr
    ir = np.zeros((2, length))
    bands = [(20, 250, lo_s * 1.1), (250, 1500, lo_s), (1500, 5000, (lo_s + hi_s) / 2), (5000, 20000, hi_s)]
    pd = int(sr * predelay_ms / 1000)
    for ch in range(2):
        noise = rng.standard_normal(length)
        for f1, f2, sc in bands:
            sos = butter(4, [f1, min(f2, sr * 0.45)], "bandpass", fs=sr, output="sos")
            bandn = sosfilt(sos, noise)
            rt = decay * sc
            env = np.exp(-6.91 * t / rt)
            ir[ch] += bandn * env
        if diff_ms:  # soften the onset
            ramp = np.clip(t / (diff_ms / 1000), 0, 1)
            ir[ch] *= ramp
        for _ in range(n_er):
            k = int(rng.uniform(0.002, 0.04 if kind == "room" else 0.08) * sr)
            ir[ch, k] += rng.uniform(0.3, 0.8) * (1 if rng.random() > 0.5 else -1)
    mid, side = (ir[0] + ir[1]) / 2, (ir[0] - ir[1]) / 2 * width
    ir = np.stack([mid + side, mid - side])
    ir = np.concatenate([np.zeros((2, pd)), ir], axis=1)
    ir /= np.sqrt(np.sum(ir ** 2) / 2)
    sf.write(str(path), ir.T.astype(np.float32), sr, subtype="FLOAT")
    return path
