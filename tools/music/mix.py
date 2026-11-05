"""Mix layer: change how a finished song sounds without touching its notes.

A song may have a mix file, tools/music/mixes/<song>.json. The engine applies it after each track's
own effects (the song file's fx, automation, level and pan), so a remix needs no plugin render:
`render.py <song> --mix-only` re-runs it from the cached instrument stems in seconds.

Mix file (every key optional; docs/music_pipeline.md has the full reference):

    {
      "preset": "soft",
      "roles":  {"drums": {"soften": {"attack_ms": 12, "amount_db": 3}}},
      "tracks": {
        "flute": {
          "gain_db": -2, "pan": 0.1, "width": 0.8, "mute": false,
          "eq": [{"type": "highpass", "hz": 200}, {"type": "bell", "hz": 3500, "db": -3, "q": 1.4}],
          "tame": {"above_db": 3, "ratio": 4},
          "comp": {"threshold_db": -20, "ratio": 3, "attack_ms": 10, "release_ms": 150},
          "soften": {"attack_ms": 15, "amount_db": 4},
          "saturation": 0.2,
          "sends": {"plate": 0.4},
          "send_volume": {"plate": [{"ride": ["41:1", "57:1"], "db": -6}]},
          "duck": {"source": "kick909", "depth_db": 3},
          "volume": [{"ride": ["16:1", "17:1"], "db": -4},
                     {"fade_in": "H2", "len": "1 bar"},
                     {"points": [["33:1", 0], ["37:1", -6]]}]
        }
      },
      "buses":  {"echo": {"kind": "delay", "beats": 0.75, "feedback": 0.3}},
      "bus":    {"eq": [...], "comp": {...}, "volume": [...]},
      "master": {"target_lufs": -16, "ceiling_dbtp": -1, "glue_ratio": 1.5, "eq": [...]}
    }

Positions: "17:2.5" = loop bar 17, beat 2.5 (both from 1, like the spike report); "intro 1:1";
a section name from the song's SECTIONS ("H2" = its first beat, "H2 end" = just after its last);
"62.3s" = seconds in <song>_full. Lengths: "2 bars", "1 beat", "250 ms", "1.5 s", or a number of
beats. Loop automation repeats on every loop pass and wraps across the loop seam.
"""
from __future__ import annotations

import copy
import json
import re

import numpy as np
from scipy.signal import butter, sosfilt, sosfiltfilt

from paths import HERE, SR

MIXES = HERE / "mixes"
BLOCK = 64            # samples per dynamics and automation block (1.33 ms at 48 kHz)
DIP_MS = 10.0         # how fast a fade-in drops to its start level, and a fade-out comes back
FLOOR_DB = -100.0     # "silent" for fades

# ---------------------------------------------------------------- presets
PRESETS = {
    # Calm game-music finish: gentle master compression, a presence tamer on high parts, slower
    # attacks on mallets, plucks and drums, and a slight low-pass on the master top end.
    "soft": {
        "roles": {
            "melody": {"tame": {"above_db": 3, "ratio": 3, "max_cut_db": 6}, "soften": {"attack_ms": 20, "amount_db": 3}},
            "keys": {"tame": {"above_db": 3, "ratio": 3, "max_cut_db": 6}, "soften": {"attack_ms": 15, "amount_db": 4}},
            "vocal": {"tame": {"above_db": 3, "ratio": 3, "max_cut_db": 6}},
            "fx": {"tame": {"above_db": 3, "ratio": 3, "max_cut_db": 6}},
            "drums": {"soften": {"attack_ms": 10, "amount_db": 3}},
        },
        "master": {"glue_threshold_db": -22.0, "glue_ratio": 1.5, "glue_attack_ms": 30.0, "glue_release_ms": 300.0,
                   "eq": [{"type": "lowpass", "hz": 14000, "slope": 12}]},
    },
}

TRACK_KEYS = {"gain_db", "mute", "pan", "width", "volume", "eq", "tame", "comp", "limit", "soften", "saturation",
              "sends", "send_volume", "duck", "why"}
MASTER_KEYS = {"target_lufs", "ceiling_dbtp", "hpf_hz", "low_shelf_db", "low_shelf_hz", "high_shelf_db",
               "high_shelf_hz", "glue_threshold_db", "glue_ratio", "glue_attack_ms", "glue_release_ms",
               "ogg_quality", "eq"}


def mix_path(name):
    return MIXES / f"{name}.json"


def load(name):
    """The song's mix file as a dict, or None when it has none."""
    p = mix_path(name)
    if not p.exists():
        return None
    return json.loads(p.read_text(encoding="utf-8"))


def resolve(mix, song):
    """Preset, then role defaults, then per-track settings (later wins, key by key). Returns
    {"tracks": {name: settings}, "buses", "bus", "master"} with every track name checked."""
    names = [t.name for t in song.tracks]
    preset = {}
    if mix.get("preset"):
        if mix["preset"] not in PRESETS:
            raise ValueError(f"mix preset '{mix['preset']}' is not one of: {', '.join(PRESETS)}")
        preset = copy.deepcopy(PRESETS[mix["preset"]])
    unknown = set(mix) - {"preset", "roles", "tracks", "buses", "bus", "master", "why", "notes"}
    if unknown:
        raise ValueError(f"mix file: unknown keys {sorted(unknown)}")
    for name in mix.get("tracks", {}):
        if name not in names:
            raise ValueError(f"mix file: no track '{name}' in {song.name} (tracks: {', '.join(names)})")
    out = {}
    for t in song.tracks:
        s = {}
        for layer in (preset.get("roles", {}).get(t.role, {}), mix.get("roles", {}).get(t.role, {}),
                      mix.get("tracks", {}).get(t.name, {})):
            s.update(copy.deepcopy(layer))
        bad = set(s) - TRACK_KEYS
        if bad:
            raise ValueError(f"mix file: track '{t.name}': unknown keys {sorted(bad)}")
        if s:
            out[t.name] = s
    master = {**preset.get("master", {}), **mix.get("master", {})}
    bad = set(master) - MASTER_KEYS
    if bad:
        raise ValueError(f"mix file: master: unknown keys {sorted(bad)}")
    return {"tracks": out, "buses": mix.get("buses", {}), "bus": mix.get("bus", {}), "master": master}


# ---------------------------------------------------------------- positions and lengths
class Clock:
    """Reads mix-file positions and lengths against one song."""

    def __init__(self, song):
        self.song = song
        self.bpb = song.beats_per_bar
        self.ib, self.lb = song.intro_beats, song.loop_beats
        self.sections = {}
        sec = getattr(song, "sections", None) or {}
        items = sorted(((k, v[0], v[1]) if isinstance(v, (tuple, list)) else (k, v, None) for k, v in sec.items()),
                       key=lambda t: t[1])
        for k, (name, a, b) in enumerate(items):
            if b is None:
                b = items[k + 1][1] if k + 1 < len(items) else song.loop_bars
            self.sections[name] = (a, b)

    def pos(self, v):
        """-> (domain, beat): ("loop", beats from the loop start) or ("intro", beats from the song start)."""
        if isinstance(v, (int, float)):
            b = float(v)
            return ("intro", b) if b < self.ib else ("loop", b - self.ib)
        s = str(v).strip()
        m = re.fullmatch(r"(-?\d+(?:\.\d+)?)\s*s", s)
        if m:
            b = float(m.group(1)) * self.song.bpm / 60.0
            return ("intro", b) if b < self.ib else ("loop", b - self.ib)
        m = re.fullmatch(r"(intro\s+)?(\d+)(?::(\d+(?:\.\d+)?))?", s)
        if m:
            bar, beat = int(m.group(2)), float(m.group(3) or 1)
            if bar < 1 or beat < 1:
                raise ValueError(f"position '{v}': bars and beats count from 1")
            b = (bar - 1) * self.bpb + beat - 1
            return ("intro", b) if m.group(1) else ("loop", b)
        m = re.fullmatch(r"(\S+?)(\s+end)?", s)
        if m and m.group(1) in self.sections:
            a, e = self.sections[m.group(1)]
            return ("loop", (e if m.group(2) else a) * self.bpb)
        raise ValueError(f"can't read position '{v}': use '17:1' (loop bar:beat), 'intro 1:1', a section name "
                         f"({', '.join(self.sections) or 'this song has no SECTIONS'}), or '62.3s'")

    def length(self, v):
        """-> beats."""
        if isinstance(v, (int, float)):
            return float(v)
        s = str(v).strip()
        m = re.fullmatch(r"(\d+(?:\.\d+)?)\s*(bars?|beats?|ms|s)", s)
        if not m:
            raise ValueError(f"can't read length '{v}': use '2 bars', '1 beat', '250 ms', '1.5 s' or a number of beats")
        x, unit = float(m.group(1)), m.group(2)
        if unit.startswith("bar"):
            return x * self.bpb
        if unit.startswith("beat"):
            return x
        sec = x / 1000.0 if unit == "ms" else x
        return sec * self.song.bpm / 60.0


# ---------------------------------------------------------------- automation
CURVES = ("smooth", "lin", "db")


def _item_points(item, clock):
    """One automation item -> (domain, [(beat, db, curve)], hold). hold=False: 0 dB outside the points;
    hold=True: the points hold their end values (and loop around the loop)."""
    curve = item.get("curve", "smooth")
    if curve not in CURVES:
        raise ValueError(f"automation curve '{curve}' is not one of {CURVES}")
    dip = DIP_MS / 1000.0 * clock.song.bpm / 60.0
    if "ride" in item:
        (da, a), (db_, b) = clock.pos(item["ride"][0]), clock.pos(item["ride"][1])
        if da != db_ or b <= a:
            raise ValueError(f"ride {item['ride']}: both ends must be in the same part and in order")
        r = clock.length(item.get("ramp", "1 beat"))
        g = float(item["db"])
        return da, [(a - r, 0.0, curve), (a, g, curve), (b, g, curve), (b + r, 0.0, curve)], False
    if "fade_in" in item:
        d, a = clock.pos(item["fade_in"])
        L = clock.length(item.get("len", "1 bar"))
        f = float(item.get("from_db", FLOOR_DB))
        return d, [(a - dip, 0.0, "db"), (a, f, "db"), (a + L, 0.0, curve)], False
    if "fade_out" in item:
        d, a = clock.pos(item["fade_out"])
        L = clock.length(item.get("len", "1 bar"))
        f = float(item.get("to_db", FLOOR_DB))
        if "until" in item:
            d2, u = clock.pos(item["until"])
            if d2 != d:
                raise ValueError(f"fade_out until {item['until']}: must be in the same part as {item['fade_out']}")
        else:
            u = clock.lb if d == "loop" else clock.ib
        u = max(u, a + L)
        return d, [(a, 0.0, curve), (a + L, f, curve), (u, f, "db"), (u + dip, 0.0, "db")], False
    if "points" in item:
        pts = []
        dom = None
        for p in item["points"]:
            d, b = clock.pos(p[0])
            if dom is not None and d != dom:
                raise ValueError("points: keep intro and loop points in separate lists")
            dom = d
            pts.append((b, float(p[1]), p[2] if len(p) > 2 else curve))
        pts.sort(key=lambda q: q[0])
        return dom, pts, True
    raise ValueError(f"automation item needs ride, fade_in, fade_out or points: {item}")


def _eval(pts, x):
    """dB at beats x along points [(beat, db, curve)]; the curve of a point shapes the segment that
    arrives at it. Ends hold flat."""
    xs = np.array([p[0] for p in pts])
    ys = np.array([p[1] for p in pts])
    if len(pts) == 1:
        return np.full(len(x), ys[0])
    i = np.clip(np.searchsorted(xs, x, side="right") - 1, 0, len(xs) - 2)
    x0, x1 = xs[i], xs[i + 1]
    f = np.clip((x - x0) / np.maximum(x1 - x0, 1e-12), 0.0, 1.0)
    y0, y1 = ys[i], ys[i + 1]
    out = np.empty(len(x))
    kinds = np.array([pts[k + 1][2] for k in range(len(pts) - 1)])[i]
    m = kinds == "db"
    out[m] = y0[m] + (y1[m] - y0[m]) * f[m]
    for kind in ("lin", "smooth"):
        m = kinds == kind
        if not m.any():
            continue
        ff = f[m] if kind == "lin" else 0.5 - 0.5 * np.cos(np.pi * f[m])
        a0, a1 = 10 ** (y0[m] / 20), 10 ** (y1[m] / 20)
        out[m] = 20 * np.log10(np.maximum(a0 + (a1 - a0) * ff, 1e-6))
    out[x < xs[0]] = ys[0]
    out[x > xs[-1]] = ys[-1]
    return out


def envelope(items, clock, n):
    """Automation items -> linear gain (n,) float32 on the render timeline (intro, then every loop
    pass, then the tail), or None when there is nothing to do."""
    if not items:
        return None
    song = clock.song
    grid = np.arange(0, n + BLOCK, BLOCK)
    beats = grid / SR * song.bpm / 60.0
    in_intro = beats < clock.ib
    p = np.where(in_intro, beats - clock.ib, np.mod(beats - clock.ib, clock.lb))   # loop position (< 0 in intro)
    db = np.zeros(len(grid))
    for item in items:
        dom, pts, hold = _item_points(item, clock)
        if dom == "intro":
            v = _eval(pts, beats)
            if not hold:
                v = np.where((beats >= pts[0][0]) & (beats <= pts[-1][0]), v, 0.0)
            db += np.where(in_intro, v, 0.0)
            continue
        if hold:   # loops: copies one loop before and after, so the curve wraps across the seam
            ext = [(b - clock.lb, g, c) for b, g, c in pts] + pts + [(b + clock.lb, g, c) for b, g, c in pts]
            db += np.where(in_intro, 0.0, _eval(ext, p))
            continue
        lo, hi = pts[0][0], pts[-1][0]
        for shift in (0.0, clock.lb, -clock.lb):   # wrap across the seam; in the intro, only shift 0
            q = p + shift
            inside = (q >= lo) & (q <= hi)
            if shift:
                inside &= ~in_intro
            if inside.any():
                db[inside] += _eval(pts, q[inside])
    if not np.any(db):
        return None
    g = 10 ** (np.maximum(db, FLOOR_DB) / 20)
    return np.interp(np.arange(n), grid, g).astype(np.float32)


# ---------------------------------------------------------------- EQ
def _biquad_sos(kind, f, g_db, q):
    """RBJ cookbook peaking and shelving biquads as one sos row."""
    A = 10 ** (g_db / 40)
    w = 2 * np.pi * min(f, SR * 0.45) / SR
    cw, sw = np.cos(w), np.sin(w)
    if kind == "bell":
        al = sw / (2 * q)
        b = [1 + al * A, -2 * cw, 1 - al * A]
        a = [1 + al / A, -2 * cw, 1 - al / A]
    else:
        al = sw / 2 * np.sqrt((A + 1 / A) * (1 / q - 1) + 2)
        sa = 2 * np.sqrt(A) * al
        if kind == "low_shelf":
            b = [A * ((A + 1) - (A - 1) * cw + sa), 2 * A * ((A - 1) - (A + 1) * cw), A * ((A + 1) - (A - 1) * cw - sa)]
            a = [(A + 1) + (A - 1) * cw + sa, -2 * ((A - 1) + (A + 1) * cw), (A + 1) + (A - 1) * cw - sa]
        else:
            b = [A * ((A + 1) + (A - 1) * cw + sa), -2 * A * ((A - 1) - (A + 1) * cw), A * ((A + 1) + (A - 1) * cw - sa)]
            a = [(A + 1) - (A - 1) * cw + sa, 2 * ((A - 1) - (A + 1) * cw), (A + 1) - (A - 1) * cw - sa]
    return np.array([[b[0] / a[0], b[1] / a[0], b[2] / a[0], 1.0, a[1] / a[0], a[2] / a[0]]])


def eq_sos(bands):
    """EQ band list -> one sos cascade. Bands: highpass / lowpass (hz, slope 6-48 dB per octave,
    Butterworth), low_shelf / high_shelf (hz, db, q 0.707), bell (hz, db, q 1.0)."""
    rows = []
    for b in bands:
        kind = b["type"]
        if kind in ("highpass", "lowpass"):
            order = max(1, int(round(b.get("slope", 12) / 6)))
            rows.append(butter(order, min(float(b["hz"]), SR * 0.45), kind, fs=SR, output="sos"))
        elif kind in ("low_shelf", "high_shelf", "bell"):
            if float(b.get("db", 0.0)):
                rows.append(_biquad_sos(kind, float(b["hz"]), float(b["db"]), float(b.get("q", 1.0 if kind == "bell" else 0.707))))
        else:
            raise ValueError(f"EQ band type '{kind}' is not highpass, lowpass, low_shelf, high_shelf or bell")
    return np.concatenate(rows) if rows else None


def apply_eq(x, bands):
    sos = eq_sos(bands)
    return x if sos is None else sosfilt(sos, x, axis=1).astype(np.float32)


# ---------------------------------------------------------------- dynamics
def _blocks(power):
    """Per-sample power (n,) -> mean power per BLOCK."""
    n = len(power) // BLOCK * BLOCK
    out = power[:n].reshape(-1, BLOCK).mean(axis=1)
    if n < len(power):
        out = np.append(out, power[n:].mean())
    return out


def _follow(v, att_ms, rel_ms):
    """One-pole attack/release follower over block values (attack when rising)."""
    aa = float(np.exp(-BLOCK / (SR * max(att_ms, 0.01) / 1000)))
    ar = float(np.exp(-BLOCK / (SR * max(rel_ms, 0.01) / 1000)))
    out = []
    s = 0.0
    for x in v.tolist():
        c = aa if x > s else ar
        s = c * s + (1 - c) * x
        out.append(s)
    return np.array(out)


def _gain_computer(level_db, thr, ratio, knee):
    over = level_db - thr
    slope = 1 - 1 / max(ratio, 1.0)
    gr = np.where(over > knee / 2, slope * over, 0.0)
    if knee > 0:
        k = (over > -knee / 2) & (over <= knee / 2)
        gr = np.where(k, slope * (over + knee / 2) ** 2 / (2 * knee), gr)
    return gr


def _to_samples(g_blocks, n):
    centers = np.arange(len(g_blocks)) * BLOCK + BLOCK / 2
    return np.interp(np.arange(n), centers, g_blocks).astype(np.float32)


def _typical_db(level_db):
    """Median level of the blocks where the part plays: within 40 dB of its loudest blocks (99.9th
    percentile), so a part that plays for a few bars is measured on those bars, not on its silence."""
    hi = np.percentile(level_db, 99.9)
    on = level_db[level_db > hi - 40]
    return float(np.median(on)) if len(on) else float(hi)


def compress(x, cfg, log=None, name=""):
    """Stereo-linked compressor with a soft knee. threshold_db (dBFS of the track before its level),
    or above_db over the track's typical level (default 0). ratio 3, attack_ms 10, release_ms 150,
    knee_db 6, makeup_db 0. Detector: RMS per 1.3 ms block."""
    lvl = 10 * np.log10(np.maximum(_blocks((x.astype(np.float64) ** 2).mean(axis=0)), 1e-20))
    thr = cfg["threshold_db"] if "threshold_db" in cfg else _typical_db(lvl) + cfg.get("above_db", 0.0)
    gr = _gain_computer(lvl, thr, cfg.get("ratio", 3.0), cfg.get("knee_db", 6.0))
    gr = _follow(gr, cfg.get("attack_ms", 10.0), cfg.get("release_ms", 150.0))
    if log is not None:
        log.append(f"{name}: compressor threshold {thr:.1f} dBFS, ratio {cfg.get('ratio', 3.0):g}, "
                   f"most reduction {gr.max():.1f} dB")
    g = 10 ** ((cfg.get("makeup_db", 0.0) - gr) / 20)
    return (x * _to_samples(g, x.shape[1])).astype(np.float32)


def limit(x, cfg, log=None, name=""):
    """Soft limiter: ceiling_db (dBFS before the track level), release_ms 80. A fast, hard-kneed compressor."""
    return compress(x, {"threshold_db": cfg.get("ceiling_db", -6.0), "ratio": 20.0, "knee_db": 3.0,
                        "attack_ms": cfg.get("attack_ms", 1.0), "release_ms": cfg.get("release_ms", 80.0)},
                    log, name + " (limiter)")


def tame(x, cfg, log=None, name=""):
    """Presence tamer: a dynamic EQ cut on one band (default 2-6 kHz). The band's level drives the
    cut; only the band is turned down, and only while it is over the threshold.
    low_hz 2000, high_hz 6000, threshold_db (band dBFS before the track level) or above_db over the
    band's typical level (default 3), ratio 4, attack_ms 5, release_ms 120, knee_db 6, max_cut_db 9."""
    lo, hi = cfg.get("low_hz", 2000.0), cfg.get("high_hz", 6000.0)
    sos = butter(2, [lo, hi], "bandpass", fs=SR, output="sos")
    band = sosfiltfilt(sos, x.astype(np.float64), axis=1)      # zero phase: x - k*band is a clean cut
    lvl = 10 * np.log10(np.maximum(_blocks((band ** 2).mean(axis=0)), 1e-20))
    thr = cfg["threshold_db"] if "threshold_db" in cfg else _typical_db(lvl) + cfg.get("above_db", 3.0)
    gr = _gain_computer(lvl, thr, cfg.get("ratio", 4.0), cfg.get("knee_db", 6.0))
    gr = np.minimum(_follow(gr, cfg.get("attack_ms", 5.0), cfg.get("release_ms", 120.0)), cfg.get("max_cut_db", 9.0))
    if log is not None:
        log.append(f"{name}: presence tamer {lo:g}-{hi:g} Hz, threshold {thr:.1f} dBFS, ratio {cfg.get('ratio', 4.0):g}, "
                   f"most cut {gr.max():.1f} dB, cut over 1 dB {np.mean(gr > 1) * 100:.0f}% of the time")
    g = 10 ** (-gr / 20)
    return (x + (_to_samples(g, x.shape[1]) - 1.0) * band).astype(np.float32)


def soften(x, cfg, log=None, name=""):
    """Transient softener: turns down the start of each hit, as if its attack were slower.
    attack_ms 15 (how long the start is held down), amount_db 4 (most cut), release_ms 60."""
    p = _blocks(np.abs(x).max(axis=0).astype(np.float64) ** 2)
    rel = cfg.get("release_ms", 60.0)
    fast = _follow(p, 0.1, rel)
    slow = _follow(p, cfg.get("attack_ms", 15.0), rel)
    gr = np.clip(10 * np.log10(np.maximum(fast, 1e-20) / np.maximum(slow, 1e-20)), 0.0, cfg.get("amount_db", 4.0))
    if log is not None:
        log.append(f"{name}: transient softener attack {cfg.get('attack_ms', 15.0):g} ms, up to {cfg.get('amount_db', 4.0):g} dB")
    return (x * _to_samples(10 ** (-gr / 20), x.shape[1])).astype(np.float32)


def saturate(x, amount):
    """Tape warmth (fx.tape), level-matched so the track keeps its loudness. amount 0..1."""
    import fx as fxm
    y = fxm.tape(drive=float(amount), warmth=0.4)(x, SR, None)
    r0 = np.sqrt(np.mean(x.astype(np.float64) ** 2))
    r1 = np.sqrt(np.mean(y.astype(np.float64) ** 2))
    return (y * (r0 / r1 if r1 > 0 else 1.0)).astype(np.float32)


def width(x, w):
    mid, side = (x[0] + x[1]) * 0.5, (x[0] - x[1]) * 0.5 * w
    return np.stack([mid + side, mid - side]).astype(np.float32)


# ---------------------------------------------------------------- the mixer the engine calls
class Mixer:
    def __init__(self, mix, song, n):
        self.cfg = resolve(mix, song)
        self.song, self.n = song, n
        self.clock = Clock(song)
        self._track_log = {}   # filled from worker threads; read in track order
        self._bus_log = []

    @property
    def log(self):
        return [line for t in self.song.tracks for line in self._track_log.get(t.name, [])] + self._bus_log

    def track(self, t):
        return self.cfg["tracks"].get(t.name, {})

    def pre(self, t, x):
        """Before the track level and pan: EQ, presence tamer, compressor, limiter, softener, warmth."""
        s = self.track(t)
        if s.get("mute"):
            return x
        lg = []
        if s.get("eq"):
            x = apply_eq(x, s["eq"])
        if s.get("tame") is not None:
            x = tame(x, s["tame"], lg, t.name)
        if s.get("comp"):
            x = compress(x, s["comp"], lg, t.name)
        if s.get("limit"):
            x = limit(x, s["limit"], lg, t.name)
        if s.get("soften"):
            x = soften(x, s["soften"], lg, t.name)
        if s.get("saturation"):
            x = saturate(x, s["saturation"])
        self._track_log[t.name] = lg
        return x

    def pan_level(self, t):
        s = self.track(t)
        return float(s.get("pan", t.pan)), t.level_db + float(s.get("gain_db", 0.0))

    def post(self, t, stem):
        """After level and pan: stereo width, volume automation, mute."""
        s = self.track(t)
        if s.get("mute"):
            return np.zeros_like(stem)
        if "width" in s:
            stem = width(stem, float(s["width"]))
        env = envelope(s.get("volume"), self.clock, stem.shape[1])
        return stem * env if env is not None else stem

    def duck(self, t):
        s = self.track(t)
        return s["duck"] if "duck" in s else t.duck

    def send(self, t, bus):
        """(send level, send automation or None)."""
        s = self.track(t)
        lvl = s.get("sends", {}).get(bus, t.sends.get(bus, 0.0))
        return lvl, envelope(s.get("send_volume", {}).get(bus), self.clock, self.n)

    def buses(self, song_sends):
        return {**song_sends, **self.cfg["buses"]}

    def bus(self, mix):
        """The summed mix, before the mix bus and master: EQ, compressor, volume automation."""
        b = self.cfg["bus"]
        if b.get("eq"):
            mix = apply_eq(mix, b["eq"])
        if b.get("comp"):
            mix = compress(mix, b["comp"], self._bus_log, "mix bus")
        env = envelope(b.get("volume"), self.clock, mix.shape[1])
        return mix * env if env is not None else mix

    def master_cfg(self, base):
        return {**base, **{k: v for k, v in self.cfg["master"].items() if k != "eq"}}

    def master_eq(self):
        bands = self.cfg["master"].get("eq")
        return (lambda y: apply_eq(y, bands)) if bands else None
