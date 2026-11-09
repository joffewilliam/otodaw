"""The fixed effect list. Each effect has set parameter ranges and a level-safe design; test_fx.py
measures every one (level change, peak change, tail, distortion) and asserts the limits.

An effect is written as a string in a track's fx list:

    <effect> [positional values] [param=value ...]
    "eq lowcut 30Hz"   "eq bell 400Hz -3dB q=2"   "comp threshold=-20dB ratio=4"
    "clip 3dB"         "ott 35%"                  "filter lp 800Hz res=0.3"
    "delay 1/8 feedback=30% wet=20%"              "reverb size=60% wet=25%"

Values take units: Hz, kHz, dB, ms, s, % (a fraction: 35% = 0.35); delay time also takes a note
value (1/8, 1/16T, 1/4D) in beats. A value outside the range is an error, not clamped.

API:
    parse(spec) -> Effect          Effect.process(x, ctx) -> y   (x: (2, n) float32)
                                   "plugin <key>" [bypass] parses to a PluginFx (a hosted plugin from
                                   the song's [plugins] table); it has no parameters here and this
                                   module can't run it: the Rust engine hosts plugins
    Effect.spec() -> str           Effect.check_auto(param, values)
    Ctx(sr, bpm, curves)           curves: {param: per-sample array} from automation
    EFFECTS                        {name: effect class}, each with PARAMS (name, default, lo, hi, auto)
    describe() -> str              one line per effect with its parameters and ranges

Level rules (asserted by test_fx.py): no effect but drive, clip and gain raises the level by more
than 3 dB. sat and ott match their output level to their input level; comp makeup is at most
+3 dB; EQ boosts are at most +3 dB in what Python renders (an eq string may carry up to +18 dB; only
the Rust engine plays a boost over +3 dB); width is at most 150 %; delay feedback is at most 60 %; reverb
wet energy is calibrated to the input energy, so its tail can't exceed wet^2 of the input.
"""
from __future__ import annotations

import math
import re
from dataclasses import dataclass, field

import numpy as np
import pedalboard as pb
from scipy.signal import butter, lfilter, resample_poly, sosfilt, sosfiltfilt

SR = 48000


class FxError(ValueError):
    pass


@dataclass
class Ctx:
    """Render context: sample rate, tempo and automation curves {param: (n,) array}."""
    sr: int = SR
    bpm: float = 140.0
    curves: dict = field(default_factory=dict)


@dataclass
class P:
    name: str
    default: object
    lo: float | None = None
    hi: float | None = None
    unit: str = ""            # Hz, dB, ms, frac, x, beats, deg, choice, text, pattern
    auto: bool = False        # can be automated
    choices: tuple = ()


def db2a(d):
    return 10.0 ** (np.asarray(d, dtype=np.float64) / 20.0)


def a2db(a):
    return 20.0 * np.log10(np.maximum(np.asarray(a, dtype=np.float64), 1e-12))


# ---------------------------------------------------------------- value parsing
_NUM = re.compile(r"([+-]?(?:\d+\.?\d*|\.\d+))\s*(khz|hz|db|ms|s|%|x)?", re.I)
_NOTE = re.compile(r"1/(\d+)([tTdD]?)")


def text_ok(t) -> bool:
    """A text value is a name of 1 to 64 letters, digits, _ and -."""
    return isinstance(t, str) and bool(re.fullmatch(r"[A-Za-z0-9_\-]{1,64}", t))


def pattern_ok(t) -> bool:
    """A step pattern is 1 to 32 of x (a step that plays) and - (a step that is off)."""
    return isinstance(t, str) and bool(re.fullmatch(r"[x\-]{1,32}", t))


def parse_value(text: str, p: P):
    if p.unit == "pattern":
        if not pattern_ok(text):
            raise FxError(f"{p.name} '{text}': use 1 to 32 steps, x for a step that plays and - for one that is off")
        return text
    if p.unit == "text":
        if text == "none":
            return ""
        if not text_ok(text):
            raise FxError(f"{p.name} '{text}': use a name of letters, digits, _ and -, or none")
        return text
    if p.unit == "choice":
        if text not in p.choices:
            raise FxError(f"{p.name} '{text}': use one of {', '.join(p.choices)}")
        return text
    if p.unit == "beats":
        m = _NOTE.fullmatch(text)
        if m:
            b = 4.0 / int(m.group(1))
            b *= {"": 1.0, "t": 2 / 3, "d": 1.5}[m.group(2).lower()]
            return b
    m = _NUM.fullmatch(text.strip())
    if not m:
        raise FxError(f"{p.name}: can't read '{text}'")
    v = float(m.group(1))
    u = (m.group(2) or "").lower()
    if u == "khz":
        v *= 1000.0
    elif u == "%":
        v /= 100.0
    elif u == "s" and p.unit == "ms":
        v *= 1000.0
    want = {"Hz": ("hz", "khz", ""), "dB": ("db", ""), "ms": ("ms", "s", ""), "frac": ("%", ""),
            "x": ("x", "", "%"), "beats": ("",), "": ("",)}.get(p.unit, ("",))
    if u not in want:
        raise FxError(f"{p.name} '{text}': unit should be {p.unit or 'none'}")
    return v


def fmt_value(v, p: P) -> str:
    if p.unit in ("choice", "text", "pattern"):
        return str(v)
    if p.unit == "frac":
        return f"{_g(v * 100)}%"
    if p.unit == "Hz":
        return f"{_g(v / 1000)}kHz" if v >= 1000 and v % 100 == 0 else f"{_g(v)}Hz"
    if p.unit in ("dB", "ms"):
        return f"{_g(v)}{p.unit}"
    return _g(v)


def _g(v):
    return f"{v:.4g}" if not float(v).is_integer() else str(int(v))


# ---------------------------------------------------------------- DSP helpers (from play_als.py)
def biquad(kind, f, g_db, q, sr=SR):
    """RBJ biquad as an sos row."""
    f = float(np.clip(f, 10.0, sr * 0.49))
    q = max(float(q), 0.05)
    A = 10 ** (g_db / 40)
    w = 2 * np.pi * f / sr
    cw, sw = np.cos(w), np.sin(w)
    al = sw / (2 * q)
    if kind == "lp":
        b = [(1 - cw) / 2, 1 - cw, (1 - cw) / 2]; a = [1 + al, -2 * cw, 1 - al]
    elif kind == "hp":
        b = [(1 + cw) / 2, -(1 + cw), (1 + cw) / 2]; a = [1 + al, -2 * cw, 1 - al]
    elif kind == "bell":
        b = [1 + al * A, -2 * cw, 1 - al * A]; a = [1 + al / A, -2 * cw, 1 - al / A]
    elif kind == "lowshelf":
        sq = 2 * np.sqrt(A) * al
        b = [A * ((A + 1) - (A - 1) * cw + sq), 2 * A * ((A - 1) - (A + 1) * cw), A * ((A + 1) - (A - 1) * cw - sq)]
        a = [(A + 1) + (A - 1) * cw + sq, -2 * ((A - 1) + (A + 1) * cw), (A + 1) + (A - 1) * cw - sq]
    elif kind == "highshelf":
        sq = 2 * np.sqrt(A) * al
        b = [A * ((A + 1) + (A - 1) * cw + sq), -2 * A * ((A - 1) + (A + 1) * cw), A * ((A + 1) + (A - 1) * cw - sq)]
        a = [(A + 1) - (A - 1) * cw + sq, 2 * ((A - 1) - (A + 1) * cw), (A + 1) - (A - 1) * cw - sq]
    else:
        raise ValueError(kind)
    return np.array([b[0] / a[0], b[1] / a[0], b[2] / a[0], 1.0, a[1] / a[0], a[2] / a[0]])


BUTTER_Q = {1: [0.7071], 2: [0.5412, 1.3066], 4: [0.5098, 0.6013, 0.9000, 2.5629]}


def filt_tv(x, make, params, blk=256):
    """Filter x with sos from make(*params) where params are per-sample curves; constant params in
    one pass, changing ones per block with the filter state carried over."""
    if all(np.ptp(p) < 1e-6 for p in params):
        sos = make(*[float(p[0]) for p in params])
        return rows(lambda r: sosfilt(sos, r), x).astype(np.float32)
    n = x.shape[1]
    out = np.empty_like(x)
    zi, last, sos = None, None, None
    for s in range(0, n, blk):
        e = min(n, s + blk)
        key = tuple(round(float(p[s]), 3) for p in params)
        if key != last:
            sos = make(*key)
            if zi is None or zi.shape[0] != sos.shape[0]:
                zi = np.zeros((sos.shape[0], 2, 2))
            last = key
        o, zi = sosfilt(sos, x[:, s:e], axis=1, zi=zi)
        out[:, s:e] = o
    return out


def block_peak(x, blk):
    m = np.abs(x).max(axis=0)
    return np.pad(m, (0, (-len(m)) % blk)).reshape(-1, blk).max(axis=1)


def expand(g, n, blk):
    return np.repeat(g, blk)[:n].astype(np.float32)


def gain_of_db(g_db, n, blk):
    """Per-block gains in dB -> per-sample linear float32 gains. The same numbers as
    db2a(expand(g_db, n, blk)).astype(float32), with the power worked out once per block."""
    return np.repeat(db2a(np.asarray(g_db).astype(np.float32)).astype(np.float32), blk)[:n]


def smooth_ar(target, attack_ms, release_ms, blk, sr, down_is_attack=True):
    """Attack/release smoothing of a per-block array. down_is_attack: the attack applies when the
    value falls (gain reduction); else when it rises (level follower)."""
    aa = math.exp(-blk / (sr * max(attack_ms, 0.01) / 1000))
    ar = math.exp(-blk / (sr * max(release_ms, 0.1) / 1000))
    ba, br = 1 - aa, 1 - ar
    out = []
    put = out.append
    g = float(target[0]) if len(target) else 0.0
    if down_is_attack:
        for t in target.tolist():
            g = aa * g + ba * t if t < g else ar * g + br * t
            put(g)
    else:
        for t in target.tolist():
            g = aa * g + ba * t if t > g else ar * g + br * t
            put(g)
    return np.array(out, np.float64)


def env_rms(x, ms, sr):
    """One-pole smoothed power (mono sum of channels) -> per-sample RMS."""
    p = (x.astype(np.float64) ** 2).mean(axis=0)
    a = math.exp(-1.0 / (sr * ms / 1000))
    return np.sqrt(np.maximum(lfilter([1 - a], [1, -a], p), 0))


def level_match(x, y, sr, ms=300.0):
    """Scale y so its slow RMS follows x's (both causal one-pole envelopes). The gain is held while
    the input is near silent, so quiet tails don't get pumped up."""
    ex, ey = run_parallel([lambda: env_rms(x, ms, sr), lambda: env_rms(y, ms, sr)])
    g = np.where(ey > 1e-7, ex / np.maximum(ey, 1e-12), 1.0)
    g = np.clip(g, 0.0, 8.0)
    quiet = ex < 1e-5
    if quiet.any():
        idx = np.where(~quiet, np.arange(len(g)), 0)
        np.maximum.accumulate(idx, out=idx)
        g = np.where(quiet, g[idx], g)
    return (y * g[None]).astype(np.float32)


def split3(x, f1, f2, sr):
    s1, s2 = butter(4, f1, "lowpass", fs=sr, output="sos"), butter(4, f2, "lowpass", fs=sr, output="sos")
    lo = rows(lambda r: sosfiltfilt(s1, r), x)
    rest = x - lo
    mid = rows(lambda r: sosfiltfilt(s2, r), rest)
    return [lo.astype(np.float32), mid.astype(np.float32), (rest - mid).astype(np.float32)]


def split2(x, f, sr):
    lo = sosfiltfilt(butter(4, f, "lowpass", fs=sr, output="sos"), x, axis=-1)
    return lo.astype(np.float32), (x - lo).astype(np.float32)


def pbrun(board, x, sr):
    return np.asarray(pb.Pedalboard(board if isinstance(board, list) else [board])(np.ascontiguousarray(x, np.float32), sr),
                      dtype=np.float32)


# ---------------------------------------------------------------- effect base
class Effect:
    NAME = ""
    PARAMS: list[P] = []
    POSITIONAL: list[str] = []
    ADDS_LEVEL = False           # drive, clip, gain: allowed to raise the level
    TIME_FX = False              # delay, reverb, chorus: allowed a tail
    bypass = False               # a trailing "bypass" word: the effect stays in the chain, the audio passes it by
    plugin = None                # the key of a hosted plugin ("plugin <key>"); None for the built-in effects

    @property
    def is_plugin(self) -> bool:
        return self.plugin is not None

    def __init__(self, **values):
        self.v = {p.name: p.default for p in self.PARAMS}
        for k, val in values.items():
            self._set(k, val)

    @classmethod
    def param(cls, name) -> P:
        for p in cls.PARAMS:
            if p.name == name:
                return p
        raise FxError(f"{cls.NAME} has no parameter '{name}'; it has {', '.join(p.name for p in cls.PARAMS)}")

    def _set(self, k, val):
        p = self.param(k)
        if p.unit == "pattern":
            if not pattern_ok(val):
                raise FxError(f"{self.NAME} {k} '{val}': use 1 to 32 steps, x for a step that plays and - for one that is off")
        elif p.unit == "text":
            if val != "" and not text_ok(val):
                raise FxError(f"{self.NAME} {k} '{val}': use a name of letters, digits, _ and -, or none")
        elif p.unit == "choice":
            if val not in p.choices:
                raise FxError(f"{self.NAME} {k} '{val}': use one of {', '.join(p.choices)}")
        else:
            if isinstance(val, bool) or not isinstance(val, (int, float)) or not math.isfinite(val):
                raise FxError(f"{self.NAME} {k}: {val!r} is not a number")
            if (p.lo is not None and val < p.lo - 1e-9) or (p.hi is not None and val > p.hi + 1e-9):
                raise FxError(f"{self.NAME} {k} {fmt_value(val, p)} is outside {fmt_value(p.lo, p)} .. {fmt_value(p.hi, p)}")
            if k == "lookahead" and val != int(val):
                raise FxError(f"{self.NAME} {k} {fmt_value(val, p)}: use whole milliseconds, 0 to 10")
            if (k in ("stages", "bands") or k.endswith(("_solo", "_bypass", "_mute")) or k.startswith("note_")) and val != int(val):
                raise FxError(f"{self.NAME} {k} {fmt_value(val, p)}: use a whole number, {_g(p.lo)} to {_g(p.hi)}")
            val = float(val)
        self.v[k] = val

    def check_auto(self, param, values):
        p = self.param(param)
        if not p.auto:
            raise FxError(f"{self.NAME} {param} can't be automated; these can: "
                          f"{', '.join(q.name for q in self.PARAMS if q.auto) or 'none'}")
        for val in values:
            if (p.lo is not None and val < p.lo) or (p.hi is not None and val > p.hi):
                raise FxError(f"{self.NAME} {param} automation value {val} is outside {p.lo} .. {p.hi}")

    def curve(self, name, ctx: Ctx, n):
        c = ctx.curves.get(name)
        if c is None:
            return np.full(n, self.v[name], np.float32)
        return np.asarray(c, np.float32)[:n]

    def spec(self) -> str:
        parts = [self.NAME]
        pos = list(self.POSITIONAL)
        for name in pos:
            parts.append(fmt_value(self.v[name], self.param(name)))
        for p in self.PARAMS:
            if p.name in pos or self.v[p.name] == p.default:
                continue
            parts.append(f"{p.name}={fmt_value(self.v[p.name], p)}")
        return " ".join(parts) + (" bypass" if self.bypass else "")

    def process(self, x, ctx: Ctx):
        raise NotImplementedError


# ---------------------------------------------------------------- effects
# The eq has 8 bands. Band 1 has the bare names (mode, freq, gain, q, slope, on); bands 2 to 8 repeat
# them as b2_mode, b2_freq and so on. Band 1 is on and a bell at 1 kHz; bands 2 to 8 start off. The
# Python renderer plays only band 1 with its first five values (EQ.rust_only says when a string needs
# the Rust engine).
EQ_PY_MAX_GAIN = 3.0     # the most the Python renderer plays; the song may hold up to +18 dB
_EQ_MODES = ("lowcut", "highcut", "bell", "lowshelf", "highshelf", "notch")
_EQ_BANDS = [("", 1000.0, "bell", 1.0), ("b2_", 80.0, "lowshelf", 0.0), ("b3_", 250.0, "bell", 0.0),
             ("b4_", 600.0, "bell", 0.0), ("b5_", 1500.0, "bell", 0.0), ("b6_", 3500.0, "bell", 0.0),
             ("b7_", 8000.0, "bell", 0.0), ("b8_", 12000.0, "highshelf", 0.0)]


def _eq_band_params(prefix, freq, mode, on):
    return [P(prefix + "mode", mode, unit="choice", choices=_EQ_MODES),
            P(prefix + "freq", freq, 20, 20000, "Hz", auto=True),
            P(prefix + "gain", 0.0, -24, 18, "dB", auto=True),
            P(prefix + "q", 0.7071, 0.1, 10, "", auto=True),
            P(prefix + "slope", 24.0, 12, 48, ""),
            P(prefix + "on", on, 0, 1, "", auto=True)]


class EQ(Effect):
    NAME = "eq"
    PARAMS = [q for b in _EQ_BANDS for q in _eq_band_params(*b)]
    POSITIONAL = ["mode", "freq", "gain"]

    def rust_only(self) -> bool:
        """The string needs the Rust engine: band 1 is a notch or off, any value of bands 2 to 8 is set, or band 1
        boosts by more than +3 dB (the Python renderer plays at most +3 dB)."""
        band1 = ("mode", "freq", "gain", "q", "slope")
        return self.v["mode"] == "notch" or self.v["gain"] > EQ_PY_MAX_GAIN or any(self.v[p.name] != p.default for p in self.PARAMS if p.name not in band1)

    def spec(self):
        s = super().spec()
        if self.v["mode"] in ("lowcut", "highcut"):
            s = s.replace(f" {fmt_value(self.v['gain'], self.param('gain'))}", "", 1) if self.v["gain"] == 0 else s
        return s

    def process(self, x, ctx):
        n = x.shape[1]
        mode = self.v["mode"]
        f = self.curve("freq", ctx, n)
        if mode in ("lowcut", "highcut"):
            st = {12: 1, 24: 2, 48: 4}.get(int(self.v["slope"]), 2)
            kind = "hp" if mode == "lowcut" else "lp"

            def make(ff):
                return np.stack([biquad(kind, ff, 0, q, ctx.sr) for q in BUTTER_Q[st]])
            return filt_tv(x, make, [f])
        g = self.curve("gain", ctx, n)
        q = self.v["q"]

        def make(ff, gg):
            return biquad(mode, ff, gg, q, ctx.sr)[None]
        return filt_tv(x, make, [f, g])


class Comp(Effect):
    NAME = "comp"
    PARAMS = [P("threshold", -18.0, -60, 0, "dB"), P("ratio", 4.0, 1, 20, "x"),
              P("attack", 5.0, 0.1, 200, "ms"), P("release", 100.0, 5, 2000, "ms"),
              P("knee", 6.0, 0, 24, "dB"), P("makeup", 0.0, -24, 3, "dB"), P("mix", 1.0, 0, 1, "frac"),
              P("lookahead", 1.0, 0, 10, "ms"),       # read and written; only the Rust engine plays a value but the default
              P("key", "", unit="text")]              # read and written; only the Rust engine plays it
    POSITIONAL = []

    def process(self, x, ctx):
        thr, ratio, knee = self.v["threshold"], self.v["ratio"], self.v["knee"]
        slope = 1.0 / ratio - 1.0
        blk = 32
        over = a2db(block_peak(x, blk)) - thr
        k = max(knee, 1e-6)
        gdb = np.where(2 * over < -knee, 0.0,
                       np.where(2 * np.abs(over) <= knee, slope * (over + knee / 2) ** 2 / (2 * k), slope * over))
        sm = smooth_ar(gdb, self.v["attack"], self.v["release"], blk, ctx.sr)
        y = x * gain_of_db(sm, x.shape[1], blk)[None] * float(db2a(self.v["makeup"]))
        w = self.v["mix"]
        return (w * y + (1 - w) * x).astype(np.float32)


_POOL = None
_POOL_NAME = "fx-oversample"


def _pool():
    global _POOL
    if _POOL is None:
        from concurrent.futures import ThreadPoolExecutor
        _POOL = ThreadPoolExecutor(max_workers=min(32, os_cpu_count()), thread_name_prefix=_POOL_NAME)
    return _POOL


def os_cpu_count():
    import os
    return os.cpu_count() or 4


def run_parallel(fns):
    """Call each function on the shared threads (for numpy and scipy work that runs without the GIL)
    and return their results in order."""
    import threading
    if len(fns) == 1 or threading.current_thread().name.startswith(_POOL_NAME):
        return [f() for f in fns]
    futs = [_pool().submit(f) for f in fns]
    return [f.result() for f in futs]


def rows(fn, x):
    """fn on each channel of a (2, n) array, on threads; the same numbers as fn along axis 1."""
    if x.ndim == 1:
        return fn(x)
    return np.stack(run_parallel([(lambda r=r: fn(r)) for r in x]))


def oversampled(fn, x, os=4, parts=8, pad=1024):
    """Run a memoryless shaper fn at os x the rate, in overlapping time slices, on threads (scipy's
    resampling runs without the GIL). The 1024-sample overlap is far past the resampling filter, so
    every output sample is the same whatever the number of slices; slices are at least `parts`
    and at most one per CPU thread (up to 32)."""
    n = x.shape[1]
    out = np.empty_like(x, dtype=np.float32)
    parts = max(parts, min(32, os_cpu_count()))
    step = max(1, -(-n // parts), 4 * pad)

    def one(s0):
        s1 = min(n, s0 + step)
        p0, p1 = max(0, s0 - pad), min(n, s1 + pad)
        up = fn(resample_poly(x[:, p0:p1], os, 1, axis=1))
        dn = resample_poly(up, 1, os, axis=1)[:, :p1 - p0]
        out[:, s0:s1] = dn[:, s0 - p0:s0 - p0 + (s1 - s0)]
    starts = range(0, n, step)
    import threading
    if len(starts) == 1 or threading.current_thread().name.startswith(_POOL_NAME):
        for s0 in starts:
            one(s0)
    else:
        for f in [_pool().submit(one, s0) for s0 in starts]:
            f.result()
    return out


class Clip(Effect):
    NAME = "clip"
    PARAMS = [P("drive", 0.0, 0, 24, "dB"), P("trim", 0.0, -24, 0, "dB"), P("soft", 0.0, 0, 1, "frac"),
              P("ceiling", -0.1, -24, 0, "dB")]
    POSITIONAL = ["drive"]
    ADDS_LEVEL = True

    def process(self, x, ctx):
        g = float(db2a(self.v["drive"]))
        c = float(db2a(self.v["ceiling"]))
        s = self.v["soft"]

        def shape(u):
            u = u * g
            hard = np.clip(u, -c, c)
            if s <= 0:
                return hard
            return (1 - s) * hard + s * c * np.tanh(u / c)
        return (oversampled(shape, x) * float(db2a(self.v["trim"]))).astype(np.float32)


class Sat(Effect):
    NAME = "sat"
    PARAMS = [P("drive", 6.0, 0, 24, "dB"), P("mix", 1.0, 0, 1, "frac")]
    POSITIONAL = ["drive"]

    def process(self, x, ctx):
        g = float(db2a(self.v["drive"]))
        y = oversampled(lambda u: np.tanh(u * g) / g, x, os=2)
        y = level_match(x, y, ctx.sr)
        w = self.v["mix"]
        return (w * y + (1 - w) * x).astype(np.float32)


class Drive(Effect):
    NAME = "drive"
    PARAMS = [P("drive", 6.0, 0, 24, "dB"), P("trim", 0.0, -24, 0, "dB")]
    POSITIONAL = ["drive"]
    ADDS_LEVEL = True

    def process(self, x, ctx):
        g = float(db2a(self.v["drive"]))
        return (oversampled(lambda u: np.tanh(u * g), x, os=2) * float(db2a(self.v["trim"]))).astype(np.float32)


class OTT(Effect):
    """Three-band upward and downward compressor, OTT style. depth scales the gain change; the
    output is level-matched to the input (slow RMS), so it shapes without adding level."""
    NAME = "ott"
    PARAMS = [P("depth", 0.35, 0, 1, "frac"), P("time", 1.0, 0.1, 4, "x"),
              P("low", 120.0, 40, 500, "Hz"), P("high", 2500.0, 1000, 10000, "Hz"),
              P("up", 3.0, 1, 10, "x"), P("down", 4.0, 1, 20, "x"),
              P("up_threshold", -40.0, -70, -10, "dB"), P("down_threshold", -24.0, -40, 0, "dB")]
    POSITIONAL = ["depth"]

    def process(self, x, ctx):
        d = self.v["depth"]
        if d <= 0:
            return x.copy()
        bands = split3(x, self.v["low"], self.v["high"], ctx.sr)
        blk = 32
        y = np.zeros_like(x)
        times = [(10.0, 160.0), (5.0, 100.0), (2.0, 60.0)]
        for b, (att, rel) in zip(bands, times):
            ldb = a2db(np.sqrt(np.pad((b.astype(np.float64) ** 2).mean(axis=0), (0, (-b.shape[1]) % blk))
                               .reshape(-1, blk).mean(axis=1)))
            g = np.zeros_like(ldb)
            dt, ut = self.v["down_threshold"], self.v["up_threshold"]
            hi = ldb > dt
            g[hi] = (ldb[hi] - dt) * (1 / self.v["down"] - 1)
            lo = (ldb < ut) & (ldb > -80)
            g[lo] = np.minimum((ut - ldb[lo]) * (1 - 1 / self.v["up"]), 24.0)
            g *= d
            t = self.v["time"]
            sm = smooth_ar(g, att * t, rel * t, blk, ctx.sr)
            y += b * gain_of_db(sm, b.shape[1], blk)[None]
        return level_match(x, y, ctx.sr, ms=400.0)


class Filter(Effect):
    NAME = "filter"
    PARAMS = [P("mode", "lp", unit="choice", choices=("lp", "hp", "bp", "lp12", "hp12", "bp12")),
              P("cutoff", 1000.0, 20, 20000, "Hz", auto=True), P("res", 0.1, 0, 0.4, "", auto=True)]
    POSITIONAL = ["mode", "cutoff"]

    def process(self, x, ctx):
        # JUCE's ladder filter keeps its state across blocks and smooths the cutoff, so it stays stable
        # under fast modulation (a per-block biquad measured +19.6 dB spikes in play_als).
        mode = {"lp": "LPF24", "hp": "HPF24", "bp": "BPF24", "lp12": "LPF12", "hp12": "HPF12", "bp12": "BPF12"}[self.v["mode"]]
        n = x.shape[1]
        cut = self.curve("cutoff", ctx, n)
        res = self.curve("res", ctx, n)
        flt = pb.LadderFilter(mode=getattr(pb.LadderFilter.Mode, mode), cutoff_hz=float(cut[0]),
                              resonance=float(res[0]), drive=1.0)
        out = np.empty_like(x)
        blk = 128
        moving = np.ptp(cut) > 1e-3 or np.ptp(res) > 1e-6
        if not moving:
            return np.asarray(flt.process(np.ascontiguousarray(x), ctx.sr), np.float32)
        for s in range(0, n, blk):
            flt.cutoff_hz = float(min(cut[s], ctx.sr * 0.45))
            flt.resonance = float(res[s])
            out[:, s:s + blk] = flt.process(np.ascontiguousarray(x[:, s:s + blk]), ctx.sr, reset=False)
        return out


class Chorus(Effect):
    NAME = "chorus"
    PARAMS = [P("rate", 0.8, 0.05, 5, "Hz"), P("depth", 0.25, 0, 1, "frac"), P("delay", 7.0, 1, 30, "ms"),
              P("feedback", 0.0, 0, 0.5, "frac"), P("mix", 0.3, 0, 0.5, "frac", auto=True)]
    TIME_FX = True

    def process(self, x, ctx):
        wet = pbrun(pb.Chorus(rate_hz=self.v["rate"], depth=self.v["depth"], centre_delay_ms=self.v["delay"],
                              feedback=self.v["feedback"], mix=1.0), x, ctx.sr)
        w = self.curve("mix", ctx, x.shape[1])[None]
        return ((1 - w) * x + w * wet).astype(np.float32)


class Width(Effect):
    """M/S width above a cutoff only. Below it the side is removed (mono lows) when mono_low is on."""
    NAME = "width"
    PARAMS = [P("amount", 1.0, 0, 1.5, "x", auto=True), P("above", 200.0, 50, 2000, "Hz"),
              P("mono_low", 1.0, 0, 1, "")]
    POSITIONAL = ["amount"]

    def process(self, x, ctx):
        m, s = (x[0] + x[1]) * 0.5, (x[0] - x[1]) * 0.5
        lo, hi = split2(s, self.v["above"], ctx.sr)
        a = self.curve("amount", ctx, x.shape[1])
        s2 = hi * a + lo * (1.0 - self.v["mono_low"])
        return np.stack([m + s2, m - s2]).astype(np.float32)


class Delay(Effect):
    NAME = "delay"
    PARAMS = [P("time", 0.5, 1 / 16, 8, "beats"), P("feedback", 0.3, 0, 0.6, "frac"),
              P("wet", 0.25, 0, 1, "frac", auto=True), P("lowcut", 200.0, 20, 2000, "Hz"),
              P("highcut", 8000.0, 1000, 20000, "Hz")]
    POSITIONAL = ["time"]
    TIME_FX = True

    def spec(self):
        s = super().spec().split(" ", 2)
        t = self.v["time"]
        for d in (1, 2, 4, 8, 16, 32, 64):
            for suf, mul in (("", 1.0), ("T", 2 / 3), ("D", 1.5)):
                if abs(4.0 / d * mul - t) < 1e-9:
                    s[1] = f"1/{d}{suf}"
                    return " ".join(s)
        return " ".join(s)

    def process(self, x, ctx):
        sec = self.v["time"] * 60.0 / ctx.bpm
        fb = self.v["feedback"]
        wet = np.stack([pbrun(pb.Delay(sec, fb, 1.0), x[c:c + 1], ctx.sr)[0] for c in range(2)])
        wet = pbrun([pb.HighpassFilter(self.v["lowcut"]), pb.LowpassFilter(self.v["highcut"])], wet, ctx.sr)
        w = self.curve("wet", ctx, x.shape[1])[None]
        return ((1 - w) * x + w * wet).astype(np.float32)


_VERB_CAL: dict = {}


def _verb_gain(size, damping, width, sr):
    """Energy gain of Freeverb's wet output for white noise, measured once per setting, so the wet is
    scaled to carry the input's energy (Freeverb's own wet gain is +1.6 to +5.9 dB)."""
    k = (round(size, 3), round(damping, 3), round(width, 3), sr)
    if k not in _VERB_CAL:
        # white noise and low noise (below 150, 60 and 40 Hz), 20 s so long tails are counted: the smaller scale wins, so bass-heavy input
        # (kicks, 808s) can't get more reverb energy than it put in
        rng = np.random.default_rng(7)
        n = sr // 2
        scales = []
        for low in (None, 150.0, 60.0, 40.0):
            x = np.zeros((2, sr * 20), np.float32)
            w = rng.standard_normal((2, n)).astype(np.float32) * 0.1
            if low:
                w = sosfilt(butter(4, low, "lowpass", fs=sr, output="sos"), w, axis=1).astype(np.float32)
            x[:, :n] = w
            y = pbrun(pb.Reverb(room_size=size, damping=damping, wet_level=1.0, dry_level=0.0, width=width), x, sr)
            scales.append(math.sqrt(float((x.astype(np.float64) ** 2).sum()) / max(float((y.astype(np.float64) ** 2).sum()), 1e-20)))
        _VERB_CAL[k] = min(scales)
    return _VERB_CAL[k]


class Reverb(Effect):
    NAME = "reverb"
    PARAMS = [P("size", 0.5, 0.05, 0.85, "frac"), P("wet", 0.2, 0, 1, "frac", auto=True),
              P("damping", 0.5, 0.2, 1, "frac"), P("predelay", 10.0, 0, 200, "ms"),
              P("lowcut", 200.0, 80, 2000, "Hz"), P("highcut", 9000.0, 1000, 20000, "Hz"),
              P("width", 1.0, 0, 1, "frac")]
    TIME_FX = True

    def process(self, x, ctx):
        xin = pbrun([pb.HighpassFilter(self.v["lowcut"]), pb.LowpassFilter(self.v["highcut"])], x, ctx.sr)
        board = []
        if self.v["predelay"] > 0:
            board.append(pb.Delay(self.v["predelay"] / 1000.0, 0.0, 1.0))
        board.append(pb.Reverb(room_size=self.v["size"], damping=self.v["damping"], wet_level=1.0, dry_level=0.0,
                               width=self.v["width"]))
        wet = pbrun(board, xin, ctx.sr) * np.float32(_verb_gain(self.v["size"], self.v["damping"], self.v["width"], ctx.sr))
        w = self.curve("wet", ctx, x.shape[1])[None]
        return ((1 - w) * x + w * wet).astype(np.float32)


class Gate(Effect):
    NAME = "gate"
    PARAMS = [P("threshold", -40.0, -80, 0, "dB"), P("attack", 0.5, 0.1, 50, "ms"), P("hold", 10.0, 0, 500, "ms"),
              P("release", 50.0, 1, 1000, "ms"), P("floor", -80.0, -80, 0, "dB"), P("hysteresis", 3.0, 0, 12, "dB"),
              P("lookahead", 1.0, 0, 10, "ms"),       # read and written; only the Rust engine plays a value but the default
              P("key", "", unit="text")]              # read and written; only the Rust engine plays it
    POSITIONAL = ["threshold"]

    def process(self, x, ctx):
        blk = 32
        ldb = a2db(block_peak(x, blk))
        thr, hyst = self.v["threshold"], self.v["hysteresis"]
        hold_b = int(self.v["hold"] / 1000 * ctx.sr / blk)
        floor = float(db2a(self.v["floor"]))
        target = np.empty_like(ldb)
        open_, h = False, 0
        for i, lv in enumerate(ldb.tolist()):
            if lv > thr:
                open_, h = True, hold_b
            elif open_ and lv < thr - hyst:
                if h > 0:
                    h -= 1
                else:
                    open_ = False
            target[i] = 1.0 if open_ else floor
        g = smooth_ar(target, self.v["attack"], self.v["release"], blk, ctx.sr, down_is_attack=False)
        return (x * expand(g, x.shape[1], blk)[None]).astype(np.float32)


class Crush(Effect):
    NAME = "crush"
    PARAMS = [P("bits", 8.0, 2, 16, ""), P("rate", 48000.0, 1000, 48000, "Hz"), P("mix", 1.0, 0, 1, "frac")]
    POSITIONAL = ["bits"]

    def process(self, x, ctx):
        y = x
        r = self.v["rate"]
        if r < ctx.sr - 1:
            step = ctx.sr / r
            idx = (np.floor(np.arange(x.shape[1]) / step) * step).astype(np.int64)
            y = x[:, np.minimum(idx, x.shape[1] - 1)]
        if self.v["bits"] < 16:
            y = pbrun(pb.Bitcrush(bit_depth=self.v["bits"]), y, ctx.sr)
        w = self.v["mix"]
        return (w * y + (1 - w) * x).astype(np.float32)


class Transient(Effect):
    """Transient shaper: a fast and a slow level follower; where the fast one leads (attacks) the
    gain moves by `attack`, where the slow one leads (sustain) by `sustain`."""
    NAME = "transient"
    PARAMS = [P("attack", 0.0, -12, 4, "dB"), P("sustain", 0.0, -12, 3, "dB")]
    POSITIONAL = ["attack", "sustain"]

    def process(self, x, ctx):
        blk = 16
        lv = block_peak(x, blk)
        fast = smooth_ar(lv, 0.3, 30.0, blk, ctx.sr, down_is_attack=False)
        slow = smooth_ar(lv, 15.0, 120.0, blk, ctx.sr, down_is_attack=False)
        diff = a2db(fast) - a2db(slow)
        g = self.v["attack"] * np.clip(diff / 6.0, 0, 1) + self.v["sustain"] * np.clip(-diff / 6.0, 0, 1)
        g = np.where(lv > 1e-6, g, 0.0)
        g = smooth_ar(g, 1.0, 5.0, blk, ctx.sr)
        return (x * gain_of_db(g, x.shape[1], blk)[None]).astype(np.float32)


class Gain(Effect):
    NAME = "gain"
    PARAMS = [P("db", 0.0, -60, 12, "dB", auto=True)]
    POSITIONAL = ["db"]
    ADDS_LEVEL = True

    def process(self, x, ctx):
        return (x * db2a(self.curve("db", ctx, x.shape[1]))[None].astype(np.float32)).astype(np.float32)


class RustOnly(Effect):
    """An effect only the Rust engine plays: this module reads, checks and writes its line as the Rust model
    does, and the renderer refuses a song that has one (Song.plugin_refusal)."""
    RUST_ONLY = True

    def process(self, x, ctx):
        raise FxError(f"{self.NAME}: the Python renderer has no {self.NAME} effect: "
                      "render with --engine rust (daw-rs-rust) or the editor")


class Limiter(RustOnly):
    NAME = "limiter"
    PARAMS = [P("gain", 0.0, 0, 24, "dB", auto=True), P("ceiling", -1.0, -24, 0, "dB")]


class Flanger(RustOnly):
    NAME = "flanger"
    PARAMS = [P("rate", 0.25, 0.02, 5, "Hz"), P("depth", 0.7, 0, 1, "frac", auto=True), P("delay", 2.0, 0.1, 10, "ms"),
              P("feedback", 0.5, -0.9, 0.9, "frac"), P("mix", 0.5, 0, 1, "frac", auto=True)]
    TIME_FX = True


class Phaser(RustOnly):
    NAME = "phaser"
    PARAMS = [P("rate", 0.4, 0.05, 5, "Hz"), P("depth", 0.6, 0, 1, "frac", auto=True),
              P("center", 1000.0, 100, 8000, "Hz", auto=True), P("feedback", 0.3, -0.9, 0.9, "frac"),
              P("stages", 4.0, 2, 12, ""), P("mix", 0.5, 0, 1, "frac", auto=True)]
    TIME_FX = True


class Pitch(RustOnly):
    NAME = "pitch"
    PARAMS = [P("semitones", 0.0, -24, 24, "st", auto=True), P("formant", 0.0, -12, 12, "st", auto=True),
              P("formant_comp", "off", unit="choice", choices=("off", "on")), P("mix", 1.0, 0, 1, "frac", auto=True),
              P("formant_base", 150.0, 0, 1000, "Hz")]
    POSITIONAL = ["semitones"]


class Convolution(RustOnly):
    NAME = "convolution"
    PARAMS = [P("ir", "hall", unit="choice", choices=("room", "chamber", "hall", "cathedral", "plate")),
              P("sample", "", unit="text"), P("wet", 0.3, 0, 1, "frac", auto=True), P("predelay", 0.0, 0, 200, "ms")]
    TIME_FX = True


class Vocoder(RustOnly):
    NAME = "vocoder"
    PARAMS = [P("bands", 16.0, 4, 32, ""), P("low", 100.0, 50, 500, "Hz"), P("high", 8000.0, 2000, 16000, "Hz"),
              P("attack", 3.0, 0.5, 50, "ms"), P("release", 40.0, 5, 500, "ms"),
              P("sibilance", 0.25, 0, 1, "frac", auto=True), P("gain", 18.0, -12, 30, "dB", auto=True),
              P("mix", 1.0, 0, 1, "frac", auto=True)]
    TIME_FX = True


class Multiband(RustOnly):
    NAME = "multiband"
    PARAMS = [P("bands", 3.0, 2, 4, "", auto=True), P("cross1", 120.0, 20, 20000, "Hz", auto=True),
              P("cross2", 1000.0, 20, 20000, "Hz", auto=True), P("cross3", 6000.0, 20, 20000, "Hz", auto=True)]
    for _b in range(1, 5):
        PARAMS += [P(f"b{_b}_threshold", -18.0, -60, 0, "dB", auto=True), P(f"b{_b}_ratio", 4.0, 1, 20, "x", auto=True),
                   P(f"b{_b}_attack", 5.0, 0.1, 200, "ms", auto=True), P(f"b{_b}_release", 100.0, 5, 2000, "ms", auto=True),
                   P(f"b{_b}_makeup", 0.0, -24, 24, "dB", auto=True), P(f"b{_b}_solo", 0.0, 0, 1, "", auto=True),
                   P(f"b{_b}_bypass", 0.0, 0, 1, "", auto=True)]
    del _b
    TIME_FX = True


class Splitter(RustOnly):
    NAME = "splitter"
    PARAMS = [P("bands", 2.0, 2, 3, "", auto=True), P("cross1", 250.0, 20, 20000, "Hz", auto=True),
              P("cross2", 2500.0, 20, 20000, "Hz", auto=True),
              P("b1_level", 0.0, -60, 12, "dB", auto=True), P("b2_level", 0.0, -60, 12, "dB", auto=True),
              P("b3_level", 0.0, -60, 12, "dB", auto=True), P("b1_mute", 0.0, 0, 1, "", auto=True),
              P("b2_mute", 0.0, 0, 1, "", auto=True), P("b3_mute", 0.0, 0, 1, "", auto=True)]
    TIME_FX = True


class PitchFix(RustOnly):
    NAME = "pitchfix"
    PARAMS = [P("root", "C", unit="choice", choices=("C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B")),
              P("scale", "chromatic", unit="choice", choices=("major", "minor", "chromatic", "custom")),
              P("speed", 30.0, 0, 500, "ms", auto=True), P("strength", 1.0, 0, 1, "frac", auto=True)]
    for _n in ("c", "cs", "d", "ds", "e", "f", "fs", "g", "gs", "a", "as", "b"):
        PARAMS.append(P(f"note_{_n}", 1.0, 0, 1, "", auto=True))
    del _n
    TIME_FX = True


class Spectrum(RustOnly):
    NAME = "spectrum"
    PARAMS = [P("floor", -90.0, -120, -30, "dB", auto=True), P("fall", 400.0, 50, 3000, "ms", auto=True)]


class Plate(RustOnly):
    NAME = "plate"
    PARAMS = [P("decay", 0.5, 0.05, 0.85, "frac", auto=True), P("damping", 0.4, 0, 1, "frac", auto=True),
              P("wet", 0.25, 0, 1, "frac", auto=True), P("predelay", 0.0, 0, 200, "ms"),
              P("lowcut", 100.0, 20, 2000, "Hz"), P("highcut", 10000.0, 1000, 20000, "Hz"),
              P("width", 1.0, 0, 1, "frac", auto=True)]
    TIME_FX = True


class Tremolo(RustOnly):
    NAME = "tremolo"
    PARAMS = [P("rate", 4.0, 0.05, 20, "Hz", auto=True), P("sync", "off", unit="choice", choices=("off", "on")),
              P("note", 0.5, 1 / 16, 8, "beats", auto=True), P("depth", 0.5, 0, 1, "frac", auto=True),
              P("shape", "sine", unit="choice", choices=("sine", "triangle", "square")),
              P("phase", 0.0, 0, 180, "deg", auto=True)]
    TIME_FX = True


class Autopan(RustOnly):
    NAME = "autopan"
    PARAMS = [P("rate", 1.0, 0.05, 20, "Hz", auto=True), P("sync", "off", unit="choice", choices=("off", "on")),
              P("note", 1.0, 1 / 16, 8, "beats", auto=True), P("depth", 0.5, 0, 1, "frac", auto=True),
              P("shape", "sine", unit="choice", choices=("sine", "triangle", "square"))]
    TIME_FX = True


class MidSide(RustOnly):
    NAME = "midside"
    PARAMS = [P("mid", 0.0, -60, 12, "dB", auto=True), P("side", 0.0, -60, 12, "dB", auto=True),
              P("width", 1.0, 0, 2, "x", auto=True)]


class StepGate(RustOnly):
    NAME = "stepgate"
    PARAMS = [P("pattern", "x-x-x-x-", unit="pattern"), P("note", 0.25, 1 / 16, 4, "beats", auto=True),
              P("level", -80.0, -80, 0, "dB", auto=True), P("attack", 1.0, 0.1, 50, "ms", auto=True),
              P("release", 10.0, 0.1, 200, "ms", auto=True)]
    TIME_FX = True


class Tape(RustOnly):
    NAME = "tape"
    PARAMS = [P("drive", 6.0, 0, 24, "dB", auto=True), P("wow", 0.2, 0, 1, "frac", auto=True),
              P("flutter", 0.2, 0, 1, "frac", auto=True), P("bump", 2.0, 0, 6, "dB", auto=True),
              P("rolloff", 14000.0, 1000, 20000, "Hz", auto=True), P("mix", 1.0, 0, 1, "frac", auto=True)]
    TIME_FX = True


PLUGIN_KEY_RE = re.compile(r"[A-Za-z0-9_\-]{1,64}")


def plugin_key_ok(k: str) -> bool:
    """A plugin key: the table name in [plugins.<key>], as "plugin <key>" names it."""
    return bool(PLUGIN_KEY_RE.fullmatch(k))


class PluginFx(Effect):
    """"plugin <key>": a hosted VST3 or CLAP plugin. Its parameters are the plugin's own, by id, and live
    in the song's [plugins.<key>] table. It is not in EFFECTS (it can't be added or run here)."""
    NAME = "plugin"
    PARAMS: list[P] = []
    POSITIONAL: list[str] = []

    def __init__(self, key=""):
        super().__init__()
        self.plugin = key

    @classmethod
    def param(cls, name) -> P:
        raise FxError("a plugin's parameters are its own, by id: set them with the Rust command line "
                      "(daw-rs-rust) or in the editor")

    def check_auto(self, param, values):
        raise FxError("a plugin lane is checked by the song: its param is the plugin's parameter id")

    def spec(self) -> str:
        return f"plugin {self.plugin}" + (" bypass" if self.bypass else "")

    def process(self, x, ctx):
        raise FxError(f"plugin {self.plugin}: the Python renderer can't host plugins: "
                      "render with --engine rust (daw-rs-rust) or the editor")

EFFECTS = {c.NAME: c for c in (EQ, Comp, Clip, Sat, Drive, OTT, Filter, Chorus, Width, Delay, Reverb, Gate, Crush,
                                Transient, Gain, Limiter, Flanger, Phaser, Pitch, Plate, Convolution, Vocoder,
                                Tremolo, Autopan, MidSide, StepGate, Tape, Multiband, Splitter, PitchFix, Spectrum)}


# ---------------------------------------------------------------- parse
def parse(spec: str) -> Effect:
    if not isinstance(spec, str) or not spec.strip():
        raise FxError("empty effect")
    toks = spec.split()
    bypass = len(toks) > 1 and toks[-1] == "bypass"
    if bypass:
        toks.pop()
    name = toks[0]
    if name == "plugin":
        if len(toks) == 2 and plugin_key_ok(toks[1]):
            e = PluginFx(toks[1])
            e.bypass = bypass
            return e
        if len(toks) == 1:
            raise FxError('plugin: name the plugin, like: fx lead add plugin "Surge XT Effects"')
        raise FxError(f"plugin: the song file writes a plugin effect as 'plugin <key>', got '{' '.join(toks[1:])}'")
    cls = EFFECTS.get(name)
    if cls is None:
        raise FxError(f"unknown effect '{name}'; effects: {', '.join(EFFECTS)}")
    vals, pos = {}, list(cls.POSITIONAL)
    for ti, t in enumerate(toks[1:]):
        if "=" in t:
            k, val = t.split("=", 1)
            p = cls.param(k)
        else:
            # a second choice, like `eq lowcut 200Hz highcut 5kHz`: one effect has one of each
            for c in cls.PARAMS:
                if c.unit == "choice" and t in c.choices and c.name in vals:
                    raise FxError(f"{name}: '{t}' is a second {c.name}; one {name} has one. "
                                  f"Add another {name} for it: {name} {' '.join(toks[ti + 1:])}")
            if not pos:
                raise FxError(f"{name}: extra value '{t}'; name it like param=value "
                              f"({', '.join(p.name for p in cls.PARAMS)})")
            p = cls.param(pos.pop(0))
            val = t
        if p.name in vals:
            raise FxError(f"{name}: {p.name} given twice")
        vals[p.name] = parse_value(val, p)
    e = cls(**vals)
    e.bypass = bypass
    return e


def run_chain(specs, x, ctx_for):
    """Run a list of effect strings in order. ctx_for(i, effect) -> Ctx for the i-th (0-based)."""
    for i, s in enumerate(specs):
        e = parse(s)
        if e.bypass:
            continue
        y = e.process(x, ctx_for(i, e))
        if not np.isfinite(y).all():
            y = np.nan_to_num(y, nan=0.0, posinf=0.0, neginf=0.0)
        x = y.astype(np.float32, copy=False)
    return x


def describe() -> str:
    lines = []
    for n, c in EFFECTS.items():
        ps = []
        for p in c.PARAMS:
            rng = ("|".join(p.choices) if p.unit == "choice" else "name" if p.unit == "text" else "x- steps" if p.unit == "pattern"
                   else f"{fmt_value(p.lo, p)}..{fmt_value(p.hi, p)}")
            ps.append(f"{p.name} {rng} ({fmt_value(p.default, p)}){' auto' if p.auto else ''}")
        lines.append(f"{n}: {', '.join(ps)}")
    return "\n".join(lines)
