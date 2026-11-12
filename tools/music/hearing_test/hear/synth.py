"""Small bass synth for the sound-matching test. Deterministic: the same
parameters always give the same audio."""
import numpy as np
from numba import njit
from scipy.signal import resample_poly, lfilter

SR = 44100
OS = 4
BPM = 140.0
BEATS = 8  # two bars of 4/4

NOTE_VALUES = {  # LFO cycle length in beats
    "1/2": 2.0, "1/4": 1.0, "1/4T": 2 / 3, "1/8": 0.5, "1/8T": 1 / 3,
    "1/16": 0.25, "1/16T": 1 / 6, "1/32": 0.125,
}
LFO_SHAPES = ["sine", "tri", "saw_up", "saw_down", "square"]
OSCS = ["saw", "square", "fm"]
VOWELS = {  # first three formants in Hz
    "a": (730, 1090, 2440), "e": (530, 1840, 2480), "i": (270, 2290, 3010),
    "o": (570, 840, 2410), "u": (300, 870, 2240),
}

# name: (kind, choices or (lo, hi), default, help)
SCHEMA = {
    "osc": ("choice", OSCS, "saw", "oscillator waveform"),
    "note": ("int", (28, 45), 36, "MIDI note (28 = E1, 33 = A1, 45 = A2)"),
    "fm_ratio": ("choice", [0.5, 1.0, 2.0, 3.0], 1.0, "FM modulator frequency / carrier frequency (osc=fm only)"),
    "fm_index": ("float", (0.0, 8.0), 2.0, "FM modulation index (osc=fm only)"),
    "fm_index_lfo": ("float", (0.0, 1.0), 0.0, "how much the LFO moves the FM index (0 = fixed, 1 = from 0 to fm_index)"),
    "unison": ("choice", [1, 3, 5], 1, "number of detuned voices"),
    "detune_cents": ("float", (0.0, 40.0), 0.0, "detune spread of the unison voices"),
    "sub": ("float", (0.0, 1.0), 0.0, "level of an added sine at the note's fundamental"),
    "cutoff_lo": ("float", (80.0, 8000.0), 300.0, "low-pass cutoff in Hz when the LFO is at its minimum"),
    "cutoff_hi": ("float", (80.0, 8000.0), 300.0, "low-pass cutoff in Hz when the LFO is at its maximum"),
    "resonance": ("float", (0.0, 0.95), 0.0, "low-pass filter resonance"),
    "lfo_rate": ("choice", list(NOTE_VALUES), "1/4", "LFO cycle length as a note value at 140 BPM (T = triplet)"),
    "lfo_shape": ("choice", LFO_SHAPES, "sine", "LFO shape; each cycle starts at the minimum except saw_down and square, which start at the maximum"),
    "vowel_a": ("choice", list(VOWELS), "a", "formant filter vowel when the LFO is at its minimum"),
    "vowel_b": ("choice", list(VOWELS), "a", "formant filter vowel when the LFO is at its maximum"),
    "vowel_amount": ("float", (0.0, 1.0), 0.0, "formant filter wet/dry mix (0 = off)"),
    "drive_db": ("float", (0.0, 30.0), 0.0, "gain into a tanh distortion after the filter"),
}


def default_params():
    return {k: v[2] for k, v in SCHEMA.items()}


def validate(params):
    out = {}
    for k, (kind, dom, default, _) in SCHEMA.items():
        v = params.get(k, default)
        if kind == "choice":
            if isinstance(dom[0], (int, float)):
                v = float(v) if isinstance(dom[0], float) else int(float(v))
            if v not in dom:
                raise ValueError(f"{k}={v!r} is not one of {dom}")
        elif kind == "int":
            v = int(round(float(v)))
            if not dom[0] <= v <= dom[1]:
                raise ValueError(f"{k}={v} is outside {dom[0]}..{dom[1]}")
        else:
            v = float(v)
            if not dom[0] <= v <= dom[1]:
                raise ValueError(f"{k}={v} is outside {dom[0]}..{dom[1]}")
        out[k] = v
    unknown = set(params) - set(SCHEMA)
    if unknown:
        raise ValueError(f"unknown parameters: {sorted(unknown)}")
    return out


@njit(cache=True)
def _svf_lp(x, fc, q, sr):
    y = np.empty_like(x)
    ic1 = 0.0
    ic2 = 0.0
    k = 1.0 / q
    for n in range(len(x)):
        g = np.tan(np.pi * fc[n] / sr)
        a1 = 1.0 / (1.0 + g * (g + k))
        a2 = g * a1
        a3 = g * a2
        v3 = x[n] - ic2
        v1 = a1 * ic1 + a2 * v3
        v2 = ic2 + a2 * ic1 + a3 * v3
        ic1 = 2.0 * v1 - ic1
        ic2 = 2.0 * v2 - ic2
        y[n] = v2
    return y


def _bandpass(x, f, q, sr):
    w = 2 * np.pi * f / sr
    alpha = np.sin(w) / (2 * q)
    b = np.array([alpha, 0.0, -alpha])
    a = np.array([1 + alpha, -2 * np.cos(w), 1 - alpha])
    return lfilter(b / a[0], a / a[0], x)


def _vowel(x, name, sr):
    gains = (1.0, 0.6, 0.3)
    return sum(g * _bandpass(x, f, 9.0, sr) for g, f in zip(gains, VOWELS[name])) * 4.0


def _lfo(t, rate, shape):
    cycle_s = NOTE_VALUES[rate] * 60.0 / BPM
    p = (t / cycle_s) % 1.0
    if shape == "sine":
        v = 0.5 - 0.5 * np.cos(2 * np.pi * p)
    elif shape == "tri":
        v = 1.0 - np.abs(2 * p - 1.0)
    elif shape == "saw_up":
        v = p
    elif shape == "saw_down":
        v = 1.0 - p
    else:
        v = (p < 0.5).astype(float)
    # 3 ms smoothing so jumps don't click
    a = np.exp(-1.0 / (0.003 * SR * OS))
    return lfilter([1 - a], [1, -a], v, zi=[v[0] * a])[0]


def render(params):
    p = validate(params)
    sr = SR * OS
    n = int(round(BEATS * 60.0 / BPM * sr))
    t = np.arange(n) / sr
    f0 = 440.0 * 2 ** ((p["note"] - 69) / 12)
    lfo = _lfo(t, p["lfo_rate"], p["lfo_shape"])

    voices = p["unison"]
    spread = np.linspace(-1, 1, voices) if voices > 1 else np.zeros(1)
    start = [0.0, 0.37, 0.71, 0.13, 0.59]
    x = np.zeros(n)
    for i in range(voices):
        f = f0 * 2 ** (spread[i] * p["detune_cents"] / 1200)
        ph = (f * t + start[i]) % 1.0
        if p["osc"] == "saw":
            x += 2 * ph - 1
        elif p["osc"] == "square":
            x += np.where(ph < 0.5, 1.0, -1.0)
        else:
            idx = p["fm_index"] * (1 - p["fm_index_lfo"] + p["fm_index_lfo"] * lfo)
            x += np.sin(2 * np.pi * ph + idx * np.sin(2 * np.pi * ph * p["fm_ratio"]))
    x /= voices
    x += p["sub"] * np.sin(2 * np.pi * f0 * t)

    lo, hi = p["cutoff_lo"], p["cutoff_hi"]
    fc = lo * (hi / lo) ** lfo
    q = 0.707 + 9.0 * p["resonance"]
    x = _svf_lp(x, fc, q, float(sr))

    if p["drive_db"] > 0:
        g = 10 ** (p["drive_db"] / 20)
        x = np.tanh(x * g)

    if p["vowel_amount"] > 0:
        va = _vowel(x, p["vowel_a"], sr)
        vb = va if p["vowel_b"] == p["vowel_a"] else _vowel(x, p["vowel_b"], sr)
        wet = (1 - lfo) * va + lfo * vb
        x = (1 - p["vowel_amount"]) * x + p["vowel_amount"] * wet

    y = resample_poly(x, 1, OS)
    fade = int(0.005 * SR)
    y[:fade] *= np.linspace(0, 1, fade)
    y[-fade:] *= np.linspace(1, 0, fade)
    rms = np.sqrt(np.mean(y ** 2)) + 1e-12
    y = y * (10 ** (-18 / 20) / rms)
    peak = np.max(np.abs(y))
    if peak > 0.98:
        y *= 0.98 / peak
    return y.astype(np.float32)


def schema_text():
    lines = []
    for k, (kind, dom, default, help_) in SCHEMA.items():
        if kind == "choice":
            d = " | ".join(str(c) for c in dom)
        else:
            d = f"{dom[0]} to {dom[1]}"
        lines.append(f"  {k:<14} {d:<52} default {default!s:<6} {help_}")
    return "\n".join(lines)
