"""Render an Ableton Live .als arrangement to a stereo 48 kHz WAV through our own DSP.

Usage: python -I play_als.py <project.als> <out_dir> [--samples <dir-or-zip> ...]

Reads arrangement clips (position, length, start offset, loop, warp markers, gain, transpose,
fades, disabled), mixer (mute and its automation, volume and its automation, pan, sends), groups
(TrackGroupId), return tracks, frozen tracks (their FreezeSequencer clips and freeze files) and
device chains. Ableton devices are mapped from their XML parameters; third-party plugins get a
stand-in or are skipped. Every device is logged as mapped / stand-in / skipped / frozen.

Writes full.wav (chains + project master chain + our bus clipper and tp_limit at -7 LUFS) and
raw.wav (clips, clip gain, mixer volume, mute and pan only, then the same loudness stage), each
with a 320 kbps MP3, plus log.txt with the device log and the checks.
"""
from __future__ import annotations

import argparse
import gzip
import io
import os
import sys
import xml.etree.ElementTree as ET
import zipfile
from pathlib import Path

import numpy as np
import pedalboard as pb
import soundfile as sf
from scipy.ndimage import maximum_filter1d
from scipy.signal import butter, hilbert, resample_poly, sosfilt, sosfiltfilt

REPO = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(REPO / "tools" / "music"))
sys.path.insert(0, str(REPO / "tools" / "music" / "framework"))
import analysis  # noqa: E402

SR = 48000
BLK = 64          # automation resolution in samples
TAIL_S = 4.0
LOG: list[str] = []
DEVLOG: list[tuple[str, str, str, str]] = []   # (track, device, status, reason)


def log(*a):
    s = " ".join(str(x) for x in a)
    LOG.append(s)
    print(s, flush=True)


def v(el, tag, default=None):
    if el is None:
        return default
    x = el.find(tag)
    return x.get("Value") if x is not None and x.get("Value") is not None else default


def fv(el, tag, default=0.0):
    r = v(el, tag)
    if r is None:
        return default
    if r in ("true", "false"):
        return 1.0 if r == "true" else 0.0
    return float(r)


def db2a(d):
    return 10.0 ** (np.asarray(d) / 20.0)


def a2db(a):
    return 20.0 * np.log10(np.maximum(np.asarray(a), 1e-12))


# ---------------------------------------------------------------- song and automation
class Song:
    def __init__(self, live, envs, bpm, n):
        self.live, self.envs, self.bpm, self.n = live, envs, bpm, n
        self.spb = 60.0 / bpm             # seconds per beat

    def beat_to_s(self, b):
        return int(round(b * self.spb * SR))

    def curve(self, events, kind="float"):
        """Per-sample curve of an automation lane (linear between points, steps for bools)."""
        nb = -(-self.n // BLK)
        tb = (np.arange(nb) * BLK + BLK / 2) / SR / self.spb     # block centres in beats
        t = np.array([e[0] for e in events])
        y = np.array([e[1] for e in events], dtype=np.float64)
        if kind == "bool":
            idx = np.searchsorted(t, tb, side="right") - 1
            out = y[np.clip(idx, 0, len(y) - 1)]
        else:
            out = np.interp(tb, t, y)
        return np.repeat(out, BLK)[:self.n].astype(np.float32)

    def param(self, el, tag, kind="float"):
        """(constant, curve or None) for a device or mixer parameter element child."""
        p = el.find(tag) if el is not None else None
        if p is None:
            return None, None
        man = p.find("Manual")
        c = None
        if man is None:
            return None, None
        val = man.get("Value")
        const = (1.0 if val == "true" else 0.0) if val in ("true", "false") else float(val)
        at = p.find("AutomationTarget")
        if at is not None and at.get("Id") in self.envs:
            ev, k = self.envs[at.get("Id")]
            c = self.curve(ev, "bool" if k == "BoolEvent" else kind)
        return const, c

    def pv(self, el, tag, default=0.0):
        c, cur = self.param(el, tag)
        return default if c is None else c

    def pcur(self, el, tag, default=0.0):
        """Per-sample curve, or a constant array, for a parameter."""
        c, cur = self.param(el, tag)
        if cur is not None:
            return cur
        return np.full(self.n, default if c is None else c, np.float32)


def read_envelopes(tr):
    out = {}
    for env in tr.findall("AutomationEnvelopes/Envelopes/AutomationEnvelope"):
        pid = env.find("EnvelopeTarget/PointeeId").get("Value")
        evs = env.find("Automation/Events")
        pts, kind = [], None
        for e in evs:
            kind = e.tag
            val = e.get("Value")
            pts.append((float(e.get("Time")), (1.0 if val == "true" else 0.0) if val in ("true", "false") else float(val)))
        if pts:
            pts.sort(key=lambda p: p[0])
            out[pid] = (pts, kind)
    return out


# ---------------------------------------------------------------- samples
class Samples:
    def __init__(self, proj_dir, extra):
        self.proj = Path(proj_dir)
        self.extra = [Path(p) for p in extra]
        self.cache = {}
        self.zips = {}
        self.missing = set()

    def _zip_find(self, rel):
        tail = "/".join(rel.replace("\\", "/").split("/")[-3:])
        for z in self.extra:
            if z.suffix.lower() != ".zip":
                continue
            zf = self.zips.setdefault(z, zipfile.ZipFile(z))
            for nm in zf.namelist():
                if nm.endswith(tail) and "__MACOSX" not in nm:
                    return zf.read(nm), f"{z.name}:{nm}"
        return None, None

    def load(self, rel, abspath=None):
        if rel in self.cache:
            return self.cache[rel]
        cand = [self.proj / rel]
        name = rel.replace("\\", "/").split("/")[-1]
        for d in self.extra:
            if d.is_dir():
                cand += list(d.rglob(name))
        data, where = None, None
        for c in cand:
            if c.exists():
                data, where = c.read_bytes(), str(c)
                break
        if data is None:
            data, where = self._zip_find(rel)
        if data is None:
            self.missing.add(rel)
            self.cache[rel] = None
            return None
        x, sr = sf.read(io.BytesIO(data), dtype="float32", always_2d=True)
        x = x.T
        if x.shape[0] == 1:
            x = np.vstack([x, x])
        x = x[:2]
        if sr != SR:
            x = resample_poly(x, SR, sr, axis=1).astype(np.float32)
        if not str(where).startswith(str(self.proj)):
            log(f"sample found outside the project: {rel} -> {where}")
        self.cache[rel] = x
        return x


def interp_read(src, pos):
    """Linear-interpolated read of src (2, n) at fractional sample positions pos; 0 outside."""
    n = src.shape[1]
    ok = (pos >= 0) & (pos <= n - 1)
    p = np.where(ok, pos, 0)
    i = np.floor(p).astype(np.int64)
    f = (p - i).astype(np.float32)
    j = np.minimum(i + 1, n - 1)
    out = src[:, i] * (1 - f) + src[:, j] * f
    out[:, ~ok] = 0
    return out


WARP_CACHE = {}


def beat_domain(key, src, markers, semis, mode, spb):
    """The sample re-timed onto the song's beat grid at the project tempo: returns (audio, b0) where
    audio sample k is clip beat b0 + k / (spb*SR). Segments between warp markers are time-stretched
    (Rubber Band via pedalboard) with the clip transpose; Re-Pitch mode (3) resamples instead."""
    ck = (key, tuple(markers), semis, mode)
    if ck in WARP_CACHE:
        return WARP_CACHE[ck]
    n = src.shape[1]
    dur = n / SR
    ms = sorted(markers, key=lambda m: m[1])
    if len(ms) == 1:
        ms = ms + [(ms[0][0] + spb, ms[0][1] + 1)]
    # extrapolate to the file start and end with the neighbouring segment's rate
    r0 = (ms[1][0] - ms[0][0]) / (ms[1][1] - ms[0][1])
    pts = []
    if ms[0][0] > 0:
        pts.append((0.0, ms[0][1] - ms[0][0] / r0))
    pts += ms
    rl = (pts[-1][0] - pts[-2][0]) / (pts[-1][1] - pts[-2][1])
    if pts[-1][0] < dur:
        pts.append((dur, pts[-1][1] + (dur - pts[-1][0]) / rl))
    # merge tiny segments (< 50 ms) into their neighbour so the stretcher gets usable chunks
    keep = [pts[0]]
    for p in pts[1:]:
        if p[0] - keep[-1][0] < 0.05 and p is not pts[-1]:
            continue
        keep.append(p)
    pts = keep
    b0 = pts[0][1]
    out = []
    for (s0, bb0), (s1, bb1) in zip(pts[:-1], pts[1:]):
        a, b = int(round(s0 * SR)), int(round(s1 * SR))
        tlen = int(round((bb1 - b0) * spb * SR)) - sum(o.shape[1] for o in out)
        chunk = src[:, a:b]
        if tlen <= 0 or chunk.shape[1] == 0:
            continue
        ratio = chunk.shape[1] / tlen
        if mode == 3 or (abs(ratio - 1) < 1e-3 and semis == 0) or chunk.shape[1] < 4096:
            pos = np.arange(tlen) * ratio * (2 ** (semis / 12) if mode == 3 else 1.0)
            y = interp_read(chunk, pos)
        else:
            y = np.asarray(pb.time_stretch(chunk, SR, stretch_factor=float(ratio), pitch_shift_in_semitones=float(semis),
                                           high_quality=True), dtype=np.float32)
            y = y[:, :tlen] if y.shape[1] >= tlen else np.pad(y, ((0, 0), (0, tlen - y.shape[1])))
        out.append(y)
    res = (np.concatenate(out, axis=1) if out else np.zeros((2, 1), np.float32), b0)
    WARP_CACHE[ck] = res
    return res


def render_clips(song, clips, samples, tname):
    """Place a track's arrangement AudioClips. Returns (2, n) audio and a per-bar 'has clip' mask."""
    y = np.zeros((2, song.n), np.float32)
    spb = song.spb
    active = np.zeros(song.n // max(1, song.beat_to_s(4)) + 2, bool)
    used = 0
    for c in clips:
        if v(c, "Disabled") == "true":
            continue
        rel = v(c, "SampleRef/FileRef/RelativePath") or v(c, "SampleRef/FileRef/Path")
        src = samples.load(rel)
        if src is None:
            continue
        cs, ce = fv(c, "CurrentStart"), fv(c, "CurrentEnd")
        ls, le = fv(c, "Loop/LoopStart"), fv(c, "Loop/LoopEnd")
        srel = fv(c, "Loop/StartRelative")
        loop = v(c, "Loop/LoopOn") == "true"
        warped = v(c, "IsWarped") == "true"
        semis = fv(c, "PitchCoarse") + fv(c, "PitchFine") / 100.0
        gain = fv(c, "SampleVolume", 1.0)
        s0, s1 = max(0, song.beat_to_s(cs)), min(song.n, song.beat_to_s(ce))
        if s1 <= s0:
            continue
        k = np.arange(s1 - s0, dtype=np.float64)
        if warped:
            markers = [(float(w.get("SecTime")), float(w.get("BeatTime"))) for w in c.findall("WarpMarkers/WarpMarker")]
            bd, b0 = beat_domain(rel, src, markers, semis, int(fv(c, "WarpMode")), spb)
            b = ls + srel + k / (spb * SR)                     # clip-content beats
            unit = spb * SR                                     # output samples per content unit
        else:
            rate = 2 ** (semis / 12.0)
            b = ls + srel + k / SR * rate                       # content seconds
            unit = SR / rate
        if loop and le > ls:
            b = np.where(b >= le, ls + np.mod(b - ls, le - ls), b)
            valid = np.ones_like(b, bool)
        else:
            valid = b < le
        if warped:
            seg = interp_read(bd, (b - b0) * spb * SR)
        else:
            seg = interp_read(src, b * SR)
        seg[:, ~valid] = 0
        seg *= gain
        L = s1 - s0
        fi = int(fv(c, "Fades/FadeInLength") * unit)
        fo = int(fv(c, "Fades/FadeOutLength") * unit)
        env = np.ones(L, np.float32)
        if fi > 0:
            m = min(fi, L)
            env[:m] = np.linspace(0, 1, m, endpoint=False)
        if fo > 0:
            m = min(fo, L)
            env[L - m:] *= np.linspace(1, 0, m)
        y[:, s0:s1] += seg * env
        bar = song.beat_to_s(4)
        active[s0 // bar:(s1 - 1) // bar + 1] = True
        used += 1
    return y, active, used


# ---------------------------------------------------------------- DSP helpers
def biquad(kind, f, g_db, q):
    """RBJ biquad as an sos row (b0 b1 b2 a0 a1 a2)."""
    f = float(np.clip(f, 10.0, SR * 0.49))
    q = max(float(q), 0.05)
    A = 10 ** (g_db / 40)
    w = 2 * np.pi * f / SR
    cw, sw = np.cos(w), np.sin(w)
    al = sw / (2 * q)
    if kind == "lp":
        b = [(1 - cw) / 2, 1 - cw, (1 - cw) / 2]; a = [1 + al, -2 * cw, 1 - al]
    elif kind == "hp":
        b = [(1 + cw) / 2, -(1 + cw), (1 + cw) / 2]; a = [1 + al, -2 * cw, 1 - al]
    elif kind == "bp":
        b = [al, 0, -al]; a = [1 + al, -2 * cw, 1 - al]
    elif kind == "notch":
        b = [1, -2 * cw, 1]; a = [1 + al, -2 * cw, 1 - al]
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


def sos_for(kind, f, g, q, stages=1):
    if stages == 1:
        return biquad(kind, f, g, q)[None]
    qs = [0.5412, 1.3066] if stages == 2 else [0.5098, 0.6013, 0.9000, 2.5629]
    return np.stack([biquad(kind, f, g, qq if i else max(q, qq)) for i, qq in enumerate(qs)])


def filt_tv(x, make, params, blk=256):
    """Filter x (2, n) with sos from make(*params at block) where params are per-sample curves.
    Constant params are done in one pass."""
    if all(np.ptp(p) < 1e-6 for p in params):
        return sosfilt(make(*[float(p[0]) for p in params]), x, axis=1).astype(np.float32)
    n = x.shape[1]
    out = np.empty_like(x)
    zi = None
    last = None
    for s in range(0, n, blk):
        e = min(n, s + blk)
        key = tuple(round(float(p[s]), 4) for p in params)
        if key != last:
            sos = make(*key)
            if zi is None or zi.shape[0] != sos.shape[0]:
                zi = np.zeros((sos.shape[0], 2, 2))
            last = key
        o, zo = sosfilt(sos, x[:, s:e], axis=1, zi=zi)
        zi = zo
        out[:, s:e] = o
    return out


def follower(level, attack_ms, release_ms, blk):
    """One-pole attack/release follower on a per-block level array."""
    aa = np.exp(-blk / (SR * max(attack_ms, 0.01) / 1000))
    ar = np.exp(-blk / (SR * max(release_ms, 0.1) / 1000))
    out = np.empty_like(level)
    e = 0.0
    for i, x in enumerate(level):
        e = aa * e + (1 - aa) * x if x > e else ar * e + (1 - ar) * x
        out[i] = e
    return out


def block_level(x, blk, rms=True):
    n = x.shape[1]
    m = np.abs(x).max(axis=0) if not rms else (x ** 2).mean(axis=0)
    m = np.pad(m, (0, (-n) % blk)).reshape(-1, blk)
    return np.sqrt(m.mean(axis=1)) if rms else m.max(axis=1)


def expand_blocks(g, n, blk):
    return np.repeat(g, blk)[:n].astype(np.float32)


def split3(x, f1, f2):
    sos1 = butter(4, f1, "lowpass", fs=SR, output="sos")
    lo = sosfiltfilt(sos1, x, axis=1)
    rest = x - lo
    sos2 = butter(4, f2, "lowpass", fs=SR, output="sos")
    mid = sosfiltfilt(sos2, rest, axis=1)
    return [lo.astype(np.float32), mid.astype(np.float32), (rest - mid).astype(np.float32)]


def pbrun(board, x):
    return np.asarray(pb.Pedalboard(board if isinstance(board, list) else [board])(x, SR), dtype=np.float32)


# ---------------------------------------------------------------- devices
def dev_eq8(d, x, song):
    gg = song.pcur(d, "GlobalGain")
    scale = song.pv(d, "Scale", 1.0)
    y = x
    kinds = {0: ("hp", 4), 1: ("hp", 1), 2: ("lowshelf", 1), 3: ("bell", 1), 4: ("notch", 1),
             5: ("highshelf", 1), 6: ("lp", 1), 7: ("lp", 4)}
    for i in range(8):
        pa = d.find(f"Bands.{i}/ParameterA")
        if pa is None or not song.pv(pa, "IsOn"):
            continue
        mode = int(song.pv(pa, "Mode"))
        kind, st = kinds[mode]
        fr, gn, q = song.pcur(pa, "Freq"), song.pcur(pa, "Gain"), song.pcur(pa, "Q", 0.71)
        if kind in ("bell", "lowshelf", "highshelf") and abs(float(gn.max())) < 1e-3 and abs(float(gn.min())) < 1e-3:
            continue

        def make(f, g, qq, kind=kind, st=st):
            if st == 4:
                return sos_for(kind, f, 0, qq, 4)
            return sos_for(kind, f, g * scale, qq * (1.0 if kind != "hp" and kind != "lp" else 1.0), 1)
        y = filt_tv(y, make, [fr, gn, q])
    return y * db2a(gg)[None], "mapped", "RBJ biquads per band (A curve), 48 dB cuts as 4 stages"


def dev_stereogain(d, x, song):
    g = song.pcur(d, "Gain", 1.0)
    y = x.copy()
    if song.pv(d, "PhaseInvertL"):
        y[0] *= -1
    if song.pv(d, "PhaseInvertR"):
        y[1] *= -1
    w = song.pv(d, "StereoWidth", 1.0)
    if song.pv(d, "Mono"):
        w = 0.0
    m, s = (y[0] + y[1]) / 2, (y[0] - y[1]) / 2
    if v(d, "MidSideBalanceOn") == "true":
        # Mid/Side mode: 0 = mid only, 1 = both, 2 = side only (the D-Stereo return uses 2, so it
        # adds width and no second copy of the mid)
        b = song.pv(d, "MidSideBalance", 1.0)
        m, s = m * min(1.0, 2.0 - b), s * min(1.0, b)
    elif abs(w - 1) > 1e-4:
        s = s * w
    if song.pv(d, "BassMono"):
        sos = butter(2, song.pv(d, "BassMonoFrequency", 120), "highpass", fs=SR, output="sos")
        s = sosfilt(sos, s).astype(np.float32)
    y = np.stack([m + s, m - s])
    bal = song.pv(d, "Balance")
    if bal:
        y[0] *= min(1, 1 - bal)
        y[1] *= min(1, 1 + bal)
    if song.pv(d, "Mute"):
        y[:] = 0
    return y * g[None], "mapped", "gain, width, mono, bass mono, balance, phase"


def dev_autofilter(d, x, song):
    ft = int(song.pv(d, "FilterType"))
    kind = {0: "lp", 1: "hp", 2: "bp", 3: "notch"}.get(ft, "lp")
    cut = song.pcur(d, "Cutoff", 100.0)
    res = song.pv(d, "Resonance", 0.2)
    q = 0.707 + res * 6.0
    st = 2 if song.pv(d, "Slope") else 1
    mod = song.pcur(d, "ModHub", 0.0)
    note = "cutoff as note number 440*2^((v-69)/12), resonance to Q"
    if float(np.abs(mod).max()) > 0:
        lvl = block_level(x, BLK, rms=False)
        env = follower(lvl, song.pv(d, "Attack", 6.0), song.pv(d, "Release", 200.0), BLK)
        env = expand_blocks(np.clip(env, 0, 1), x.shape[1], BLK)
        cut = cut + mod * env
        status = "stand-in"
        note += "; ModHub read as envelope-follower amount in semitones on a 0-1 peak follower (scale guessed)"
    else:
        status = "mapped"
    hz = 440.0 * 2 ** ((np.clip(cut, 15, 140) - 69) / 12)
    hz = np.minimum(hz, 20000.0).astype(np.float32)
    if kind == "notch":
        def make(f, kind=kind):
            return np.concatenate([biquad(kind, f, 0, q if i == st - 1 else 0.707)[None] for i in range(st)])
        return filt_tv(x, make, [hz]), status, note
    # A biquad whose coefficients jump every block blows up when the envelope sweeps the cutoff fast
    # (measured +19.6 dB peak spikes on Bass). JUCE's ladder filter keeps its state across blocks and
    # smooths the cutoff, so it stays stable under modulation.
    mode = {("lp", 1): "LPF12", ("lp", 2): "LPF24", ("hp", 1): "HPF12", ("hp", 2): "HPF24",
            ("bp", 1): "BPF12", ("bp", 2): "BPF24"}[(kind, st)]
    flt = pb.LadderFilter(mode=getattr(pb.LadderFilter.Mode, mode), cutoff_hz=float(hz[0]),
                          resonance=float(np.clip(res / 1.25 * 0.7, 0, 0.9)), drive=1.0)
    out = np.empty_like(x)
    blk = 128
    for s in range(0, x.shape[1], blk):
        flt.cutoff_hz = float(hz[s])
        out[:, s:s + blk] = flt.process(np.ascontiguousarray(x[:, s:s + blk]), SR, reset=False)
    note += f"; JUCE ladder {mode}, cutoff per 128 samples, resonance {res:.2f} -> {res / 1.25 * 0.7:.2f} (scale guessed)"
    return out, status, note


def mbd_band(b, song, d, sfx, amount, tscale, peak):
    inp = db2a(song.pv(d, f"InputGain{sfx}"))
    b = b * inp
    blk = 32
    lvl = block_level(b, blk, rms=not peak)
    ldb = a2db(lvl)
    ta, tb_ = song.pv(d, f"AboveThreshold{sfx}", 0), song.pv(d, f"BelowThreshold{sfx}", -80)
    ra, rb = song.pv(d, f"AboveRatio{sfx}") * amount, song.pv(d, f"BelowRatio{sfx}") * amount
    gdb = np.zeros_like(ldb)
    over = ldb > ta
    gdb[over] = (ldb[over] - ta) * ra                      # ra < 0: downward compression above
    under = (ldb < tb_) & (ldb > -75)
    gdb[under] = (tb_ - ldb[under]) * rb                   # rb > 0: upward compression below
    gdb = np.clip(gdb, -60, 36)
    att = song.pv(d, f"Attack{sfx}", 10) * tscale
    rel = song.pv(d, f"Release{sfx}", 100) * tscale
    # smooth the gain: attack when gain falls, release when it rises
    aa = np.exp(-blk / (SR * max(att, 0.05) / 1000))
    ar = np.exp(-blk / (SR * max(rel, 0.5) / 1000))
    sm = np.empty_like(gdb)
    g = 0.0
    for i, t in enumerate(gdb):
        g = aa * g + (1 - aa) * t if t < g else ar * g + (1 - ar) * t
        sm[i] = g
    out = b * db2a(expand_blocks(sm, b.shape[1], blk))[None]
    return out * db2a(song.pv(d, f"Gain{sfx}"))


def dev_mbd(d, x, song):
    f1, f2 = song.pv(d, "SplitLowMid", 120), song.pv(d, "SplitMidHigh", 2500)
    amount = song.pv(d, "GlobalAmount", 1.0)
    tscale = song.pv(d, "GlobalTime", 1.0)
    peak = bool(song.pv(d, "EnvelopeIsPeak"))
    bands = split3(x, f1, f2)
    y = np.zeros_like(x)
    for b, sfx in zip(bands, ("Low", "Mid", "High")):
        if song.pv(d, f"Active{sfx}", 1):
            y += mbd_band(b, song, d, sfx, amount, tscale, peak)
        else:
            y += b
    y = y * db2a(song.pv(d, "OutputGain"))
    # Level-matched: our model put +4 to +8 dB on every OTT (twice per bass chain, +13 dB), which then
    # drove KClip and the master Glue into 60 dB of clipping. Whether Live's Amount also scales the
    # band input/output gains is not known, so the stand-in keeps the band shaping and returns the
    # input's power.
    px, py = float((x.astype(np.float64) ** 2).sum()), float((y.astype(np.float64) ** 2).sum())
    if py > 0 and px > 0:
        y = y * np.float32(np.sqrt(px / py))
    return y, "stand-in", \
        "3-band up/down compressor (ratios as slope offsets, scaled by Amount), output level-matched to the input"


def dev_compressor2(d, x, song, key=None):
    """Feed-forward peak compressor with soft knee. Threshold is stored as linear amplitude, Ratio as
    the ratio itself (3.4e38 = infinite), Attack/Release in ms, Gain and Knee in dB. With the
    sidechain on, the detector listens to the routed track (key); without that track it is bypassed."""
    thr = float(a2db(song.pv(d, "Threshold", 1.0)))
    ratio = max(song.pv(d, "Ratio", 4.0), 1.0)
    slope = 1.0 / ratio - 1.0
    knee = song.pv(d, "Knee", 6.0)
    att, rel = song.pv(d, "Attack", 1.0), song.pv(d, "Release", 50.0)
    sc = d.find("SideChain")
    sc_on = sc is not None and v(sc, "OnOff/Manual") == "true"
    if sc_on and key is None:
        return x, "skipped", "sidechain key track not rendered; bypassed"
    det = key if sc_on else x
    blk = 32
    ldb = a2db(block_level(det, blk, rms=False))
    over = ldb - thr
    gdb = np.where(2 * over < -knee, 0.0,
                   np.where(2 * np.abs(over) <= knee, slope * (over + knee / 2) ** 2 / (2 * max(knee, 1e-6)), slope * over))
    aa = np.exp(-blk / (SR * max(att, 0.01) / 1000))
    ar = np.exp(-blk / (SR * max(rel, 1.0) / 1000))
    sm = np.empty_like(gdb)
    g = 0.0
    for i, t in enumerate(gdb):
        g = aa * g + (1 - aa) * t if t < g else ar * g + (1 - ar) * t
        sm[i] = g
    y = x * db2a(expand_blocks(sm, x.shape[1], blk))[None] * db2a(song.pv(d, "Gain"))
    w = song.pv(d, "DryWet", 1.0)
    src = "sidechain from the routed track" if sc_on else "own signal"
    r = "inf" if ratio > 1e6 else f"{ratio:g}"
    return (w * y + (1 - w) * x).astype(np.float32), "mapped", \
        f"threshold {thr:.1f} dB, ratio {r}, knee {knee:g} dB, {src}; expansion not modelled"


def soft_clip(y, knee=0.5, ceil=0.944):
    """Live's Glue soft clip caps the output at -0.5 dBFS. Linear up to the knee (-6 dBFS), then a
    tanh bend into the ceiling, so normal levels pass untouched (tanh on everything added
    distortion at every level)."""
    a = np.abs(y)
    bent = knee + (ceil - knee) * np.tanh((a - knee) / (ceil - knee))
    return (np.sign(y) * np.where(a > knee, bent, a)).astype(np.float32)


def dev_glue(d, x, song):
    thr = song.pv(d, "Threshold", 0.0)
    ratio = [2.0, 4.0, 10.0][int(song.pv(d, "Ratio"))]
    att = [0.01, 0.1, 0.3, 1, 3, 10, 30][int(song.pv(d, "Attack"))]
    rel = [100, 200, 400, 600, 800, 1200, 400][int(song.pv(d, "Release"))]
    y = pbrun(pb.Compressor(thr, ratio, att, rel), x) * db2a(song.pv(d, "Makeup"))
    if song.pv(d, "PeakClipIn"):
        y = soft_clip(y)
    w = song.pv(d, "DryWet", 1.0)
    return w * y + (1 - w) * x, "mapped", "glue compressor settings, soft clip linear to -6 dBFS, ceiling -0.5 dBFS"


def dev_saturator(d, x, song):
    pre = db2a(song.pv(d, "PreDrive"))
    post = db2a(song.pv(d, "PostDrive"))
    y = np.tanh(x * pre) * post
    if song.pv(d, "PostClip"):
        y = np.clip(y, -1, 1)
    w = song.pv(d, "DryWet", 1.0)
    st = "mapped" if int(song.pv(d, "Type")) == 0 else "stand-in"
    return (w * y + (1 - w) * x).astype(np.float32), st, "analog clip as tanh; colour EQ not modelled"


def dev_delay(d, x, song):
    def t(side):
        if song.pv(d, f"DelayLine_Sync{side}"):
            six = [1, 2, 3, 4, 5, 6, 8, 16][int(song.pv(d, f"DelayLine_SyncedSixteenth{side}"))]
            return six * song.spb / 4
        return song.pv(d, f"DelayLine_Time{side}", 0.25)
    tl = t("L")
    tr = tl if song.pv(d, "DelayLine_Link") else t("R")
    fb = song.pv(d, "Feedback", 0.3)
    wet = np.stack([pbrun(pb.Delay(tl, fb, 1.0), x[:1])[0], pbrun(pb.Delay(tr, fb, 1.0), x[1:])[0]])
    if song.pv(d, "Filter_On"):
        f, bw = song.pv(d, "Filter_Frequency", 1000), song.pv(d, "Filter_Bandwidth", 8)
        wet = pbrun([pb.HighpassFilter(max(20, f / 2 ** (bw / 2))), pb.LowpassFilter(min(20000, f * 2 ** (bw / 2)))], wet)
    w = song.pv(d, "DryWet", 0.5)
    return (1 - w) * x + w * wet, "mapped", f"delay {tl * 1000:.0f}/{tr * 1000:.0f} ms, feedback {fb:.2f}, band filter on the wet"


def dev_gate(d, x, song):
    thr = float(a2db(song.pv(d, "Threshold", 0.01)))
    ret = song.pv(d, "Return", 3.0)
    floor = db2a(song.pv(d, "Gain", -80))
    att, hold, rel = song.pv(d, "Attack", 0.1), song.pv(d, "Hold", 10), song.pv(d, "Release", 50)
    blk = 32
    ldb = a2db(block_level(x, blk, rms=False))
    hold_b = int(hold / 1000 * SR / blk)
    target = np.empty_like(ldb)
    open_, h = False, 0
    for i, l in enumerate(ldb):
        if l > thr:
            open_, h = True, hold_b
        elif open_ and l < thr - ret:
            if h > 0:
                h -= 1
            else:
                open_ = False
        target[i] = 1.0 if open_ else floor
    g = follower(target, att, rel, blk)
    return x * expand_blocks(g, x.shape[1], blk)[None], "mapped", f"threshold {thr:.1f} dB, hold {hold:.0f} ms, floor"


def freq_shift(x, hz):
    n = x.shape[1]
    ph = 2 * np.pi * np.cumsum(hz.astype(np.float64)) / SR
    an = hilbert(x, axis=1)
    return np.real(an * np.exp(1j * ph)[None]).astype(np.float32)


def dev_shifter(d, x, song):
    mode = int(song.pv(d, "Global_ShifterMode"))
    w = song.pv(d, "Global_DryWet", 1.0)
    if mode == 1:
        hz = song.pcur(d, "ModBasedShifting_FShift_Coarse") + song.pcur(d, "ModBasedShifting_Fine")
        if float(np.abs(hz).max()) < 1e-3:
            return x, "mapped", "frequency shift of 0 Hz (automation never moves it here)"
        nz = np.abs(hz) > 1e-3
        y = x.copy()
        y[:, nz] = freq_shift(x, hz)[:, nz]
        return (1 - w) * x + w * y, "mapped", "frequency shift by Hilbert transform, follows automation"
    if mode == 2:
        hz = song.pv(d, "ModBasedShifting_RingMod_Coarse", 1000)
        t = np.arange(x.shape[1]) / SR
        y = x * np.sin(2 * np.pi * hz * t)[None]
        return (1 - w) * x + w * y, "mapped", "ring modulation"
    st = song.pv(d, "Pitch_Coarse") + song.pv(d, "Pitch_Fine") / 100
    if abs(st) < 1e-3:
        return x, "mapped", "pitch shift of 0 (window-size automation not modelled)"
    y = pbrun(pb.PitchShift(st), x)
    return (1 - w) * x + w * y, "mapped", "pitch shift"


def dev_roar(d, x, song):
    ig = song.pv(d, "Input_InputGain", 1.0)
    y = x * ig
    stages = 0
    for s in (1, 2, 3):
        if not song.pv(d, f"Stage{s}_On") or not song.pv(d, f"Stage{s}_Shaper_On"):
            continue
        amt = song.pv(d, f"Stage{s}_Shaper_Amount")
        if amt <= 0:
            continue
        drive = db2a(amt * 36.0)
        bias = song.pv(d, f"Stage{s}_Shaper_Bias") * 0.3
        y = (np.tanh(y * drive + bias) - np.tanh(bias)) / max(np.tanh(drive), 1e-3) * song.pv(d, f"Stage{s}_Shaper_Trim", 1.0)
        if song.pv(d, f"Stage{s}_Filter_On") and int(song.pv(d, f"Stage{s}_Filter_Type")) == 0:
            y = sosfilt(biquad("lp", song.pv(d, f"Stage{s}_Filter_Frequency", 16000), 0, 0.707)[None], y, axis=1)
        stages += 1
    og = song.pv(d, "Output_OutputGain", 1.0)
    w = song.pv(d, "Output_DryWet", 1.0)
    y = (w * y + (1 - w) * x * ig) * og
    return y.astype(np.float32), "stand-in", f"{stages} shaper stage(s) as biased tanh, drive = amount x 36 dB; feedback and modulation not modelled"


def dev_doubler(d, x, song):
    mode = int(song.pv(d, "Mode"))
    w = song.pv(d, "DryWet", 0.5)
    if mode == 2:
        dt = song.pv(d, "DoublerDelayTime", 0.02)
        k = int(dt * SR)
        wet = x.copy()
        wet[1] = np.concatenate([np.zeros(k, np.float32), x[1, :-k]]) if k > 0 else x[1]
        y = (1 - w) * x + w * wet
        return y * song.pv(d, "OutputGain", 1.0), "stand-in", f"doubler as a {dt * 1000:.0f} ms delay on the right side, no modulation"
    y = pbrun(pb.Phaser(rate_hz=0.5, feedback=song.pv(d, "Feedback", 0.3), mix=1.0), x)
    return (1 - w) * x + w * y, "stand-in", "phaser/flanger as pedalboard Phaser"


def dev_reverb(d, x, song):
    """Freeverb stand-in. Input filter from BandLowOn/BandHighOn (band edges BandFreq / * 2^(BandWidth/2)),
    Dry/Wet from MixDirect (Live's Reverb has no DryWet parameter), room size picked to match the decay
    time by a measured Freeverb RT60 table, and the wet scaled to the input's power (Freeverb's own
    wet gain is +1.6 to +5.9 dB, rising with room size)."""
    decay = song.pv(d, "DecayTime", 1500) / 1000
    # Freeverb RT60 measured by Schroeder integration (damping 0.5): room 0.05 -> 0.53 s ... 0.95 -> 5.28 s
    room = float(np.interp(decay, [0.53, 0.73, 1.01, 1.25, 1.63, 2.28, 3.72, 5.28], [0.05, 0.3, 0.5, 0.6, 0.7, 0.8, 0.9, 0.95]))
    pre = song.pv(d, "PreDelay", 0) / 1000
    width = song.pv(d, "StereoSeparation", 100) / 100
    hi = song.pv(d, "ShelfHiFreq", 8000) if song.pv(d, "ShelfHighOn") else 20000
    bf, bw = song.pv(d, "BandFreq", 1000), song.pv(d, "BandWidth", 8)
    pre_f = []
    if song.pv(d, "BandLowOn"):
        pre_f.append(pb.HighpassFilter(max(20.0, bf / 2 ** (bw / 2))))
    if song.pv(d, "BandHighOn"):
        pre_f.append(pb.LowpassFilter(min(20000.0, bf * 2 ** (bw / 2))))
    xin = pbrun(pre_f, x) if pre_f else x
    wet = pbrun([pb.Delay(max(pre, 0.0), 0, 1.0), pb.Reverb(room_size=room, damping=0.5, wet_level=1.0, dry_level=0.0,
                 width=min(width, 1.0)), pb.LowpassFilter(min(hi, 20000))], xin)
    px, pw = float((xin.astype(np.float64) ** 2).sum()), float((wet.astype(np.float64) ** 2).sum())
    if pw > 0:
        wet = wet * np.float32(np.sqrt(px / pw))
    dw = song.pv(d, "MixDirect", 1.0)
    return (1 - dw) * x + dw * wet, "stand-in",         f"Freeverb room {room:.2f} for decay {decay:.2f} s, predelay {pre * 1000:.0f} ms, input filter "         f"{'low cut ' if song.pv(d, 'BandLowOn') else ''}{'high cut' if song.pv(d, 'BandHighOn') else ''}, wet power = input, wet {dw:.2f}"


def plugin_params(d):
    return {p.find("ParameterName").get("Value"): float(p.find("ParameterValue/Manual").get("Value"))
            for p in d.findall("ParameterList/*")
            if p.find("ParameterName") is not None and p.find("ParameterValue/Manual") is not None
            and p.find("ParameterName").get("Value")}


def dev_plugin(d, x, song, name):
    pp = plugin_params(d)
    if name == "KClip Zero":
        ig = (pp.get("inGain", 0.5) - 0.5) * 48
        og = (pp.get("outGain", 0.5) - 0.5) * 48
        soft = pp.get("soften", 0.0)
        y = x * db2a(ig)
        thr = 0.98
        hard = np.clip(y, -thr, thr)
        y = (1 - soft) * hard + soft * thr * np.tanh(y / thr)
        return y * db2a(og), "stand-in", f"clipper at -0.2 dBFS, in {ig:+.1f} dB / out {og:+.1f} dB (knob scale guessed as +-24 dB)"
    if name == "Ozone Imager 2":
        if pp.get("Global Bypass", 0) >= 0.5:
            return x, "stand-in", "bypassed"
        width = pp.get("Width", 0.5) * 2
        st = pp.get("Stereoize Amt", 0) if pp.get("Enable Stereoize", 0) >= 0.5 else 0
        m, s = (x[0] + x[1]) / 2, (x[0] - x[1]) / 2 * width
        k = int(0.012 * SR)
        dm = np.concatenate([np.zeros(k, np.float32), m[:-k]])
        s = s + st * 0.5 * pbrun(pb.HighpassFilter(300), dm[None])[0]
        return np.stack([m + s, m - s]), "stand-in", f"side gain x{width:.2f} plus a 12 ms Haas side signal at {st:.2f}"
    if name == "ValhallaSupermassive":
        mix = pp.get("Mix", 0.5)
        wet = pbrun(pb.Reverb(room_size=0.95, damping=0.3, wet_level=1, dry_level=0, width=1.0), x)
        return (1 - mix) * x + mix * wet, "stand-in", f"big Freeverb at mix {mix:.2f}"
    if name == "SerumFX":
        return x, "skipped", "Serum FX state is an opaque plugin blob; no readable parameters (only unset automation slots)"
    return x, "skipped", f"plugin {name}: no stand-in"


DEVICES = {"Eq8": dev_eq8, "StereoGain": dev_stereogain, "AutoFilter": dev_autofilter, "MultibandDynamics": dev_mbd,
           "Compressor2": dev_compressor2, "GlueCompressor": dev_glue, "Saturator": dev_saturator, "Delay": dev_delay,
           "Gate": dev_gate, "Shifter": dev_shifter, "Roar": dev_roar, "PhaserNew": dev_doubler, "Reverb": dev_reverb}


def plugin_name(d):
    for t in (".//PluginDesc/VstPluginInfo/PlugName", ".//PluginDesc/Vst3PluginInfo/Name", ".//PluginDesc/AuPluginInfo/Name"):
        e = d.find(t)
        if e is not None:
            return e.get("Value")
    return "?"


PROBE: list[dict] | None = None    # set to a list to measure every device (--probe)
PBLK = 4800                         # 100 ms blocks for the tail measure


def _lufs(x):
    try:
        L = analysis.lufs(x, SR)
    except Exception:
        return -120.0
    return float(L) if np.isfinite(L) else -120.0


def _blocks_pow(x):
    p = (x.astype(np.float64) ** 2).mean(axis=0)
    p = np.pad(p, (0, (-len(p)) % PBLK)).reshape(-1, PBLK).sum(axis=1)
    return p


def sine_thd(fn, d, song, level_db, f=220.0):
    """THD+N in dB of a 220 Hz sine at level_db RMS sent through the device (first second of its
    automation): residual after a least-squares fit of the fundamental, relative to that fit."""
    s2 = Song(song.live, song.envs, song.bpm, SR)
    t = np.arange(SR) / SR
    amp = float(db2a(level_db)) * np.sqrt(2)
    x = np.stack([amp * np.sin(2 * np.pi * f * t)] * 2).astype(np.float32)
    y = np.asarray(fn(d, x, s2)[0], np.float64)[0, int(0.4 * SR):int(0.9 * SR)]
    tt = t[int(0.4 * SR):int(0.9 * SR)]
    A = np.stack([np.sin(2 * np.pi * f * tt), np.cos(2 * np.pi * f * tt), np.ones_like(tt)], 1)
    c, *_ = np.linalg.lstsq(A, y, rcond=None)
    fit = A[:, :2] @ c[:2]
    res = y - A @ c
    return float(a2db(np.sqrt((res ** 2).mean()) / max(np.sqrt((fit ** 2).mean()), 1e-12)))


def probe(tname, label, d, fn, x, y, song):
    px, py = _blocks_pow(x), _blocks_pow(y)
    act = px > px.max() * 1e-6 if px.max() > 0 else px > 1
    ex = px[act].sum()
    rms_x = 10 * np.log10(max(px[act].sum() / max(act.sum() * PBLK, 1), 1e-24))
    rms_y = 10 * np.log10(max(py[act].sum() / max(act.sum() * PBLK, 1), 1e-24))
    pkx, pky = float(a2db(np.abs(x).max())), float(a2db(np.abs(y).max()))
    tail = 10 * np.log10(max(py[~act].sum(), 1e-24) / max(ex, 1e-24))
    try:
        thd = sine_thd(fn, d, song, rms_x) if fn is not None else float("nan")
    except Exception:
        thd = float("nan")
    PROBE.append(dict(track=tname, dev=label, dlufs=_lufs(y) - _lufs(x), drms=rms_y - rms_x, dpk=pky - pkx,
                      pk=pky, crest=pky - rms_y, tail=tail, thd=thd))


def sidechain_key(d, keys):
    """Post-FX audio of the track a device's sidechain is routed to ("AudioIn/Track.37/PostFxOut")."""
    t = d.find("SideChain//RoutedInput/Routable/Target")
    if t is None or keys is None:
        return None
    parts = t.get("Value").split("/")
    tid = next((p.split(".")[1] for p in parts if p.startswith("Track.")), None)
    return keys.get(tid)


def run_chain(tname, devs, x, song, frozen=False, master=False, keys=None):
    if devs is None:
        return x
    for d in devs:
        label = d.tag + (f" '{v(d, 'UserName')}'" if v(d, "UserName") else "")
        if d.tag == "PluginDevice":
            label = f"PluginDevice {plugin_name(d)}"
        if d.tag == "MxDeviceAudioEffect":
            fr = d.find(".//PatchSlot//FileRef/RelativePath")
            label = "Max for Live " + (fr.get("Value").split("/")[-1] if fr is not None else "?")
        if frozen:
            DEVLOG.append((tname, label, "frozen", "rendered into the freeze file"))
            continue
        on_c, on_cur = song.param(d, "On")
        if on_c == 0 and on_cur is None:
            DEVLOG.append((tname, label, "off", "device switched off"))
            continue
        if master and d.tag == "Limiter":
            DEVLOG.append((tname, label, "replaced", "replaced by our bus clipper and tp_limit"))
            continue
        if d.tag in ("SpectrumAnalyzer", "Tuner"):
            DEVLOG.append((tname, label, "mapped", "analyser, no effect on the audio"))
            continue
        if d.tag == "MxDeviceAudioEffect":
            DEVLOG.append((tname, label, "skipped", "Max for Live device"))
            continue
        try:
            if d.tag == "PluginDevice":
                y, st, why = dev_plugin(d, x, song, plugin_name(d))
            elif d.tag == "Compressor2":
                y, st, why = dev_compressor2(d, x, song, sidechain_key(d, keys))
            elif d.tag in DEVICES:
                y, st, why = DEVICES[d.tag](d, x, song)
            else:
                DEVLOG.append((tname, label, "skipped", f"no mapping for {d.tag}"))
                continue
        except Exception as e:  # a broken device must not stop the render; it is logged
            DEVLOG.append((tname, label, "skipped", f"error: {e!r}"))
            continue
        y = np.nan_to_num(np.asarray(y, np.float32))
        if on_cur is not None:
            y = x + on_cur[None] * (y - x)
            why += "; on/off automation followed"
        DEVLOG.append((tname, label, st, why))
        if PROBE is not None:
            pn = plugin_name(d) if d.tag == "PluginDevice" else None
            fn = (lambda dd, xx, ss, pn=pn: dev_plugin(dd, xx, ss, pn)) if pn else DEVICES[d.tag]
            if d.tag == "Compressor2":
                fn = (lambda dd, xx, ss: dev_compressor2(dd, xx, ss, None))
            probe(tname, label, d, fn, x, y, song)
        x = y
    return x


# ---------------------------------------------------------------- mixer
def mixer_gain(song, mixer, use_mute=True):
    vol = song.pcur(mixer, "Volume", 1.0)
    if use_mute:
        vol = vol * song.pcur(mixer, "Speaker", 1.0)
    pan = song.pcur(mixer, "Pan", 0.0)
    gl = vol * np.minimum(1.0, 1.0 - pan)
    gr = vol * np.minimum(1.0, 1.0 + pan)
    return np.stack([gl, gr])


def name_of(tr):
    return v(tr.find("Name"), "EffectiveName") or "?"


def render(als, samples, raw=False):
    root = ET.fromstring(gzip.open(als).read())
    live = root.find("LiveSet")
    main = live.find("MainTrack")
    if main is None:
        main = live.find("MasterTrack")
    bpm = float(main.find("DeviceChain/Mixer/Tempo/Manual").get("Value"))
    tracks = list(live.find("Tracks"))
    envs = {}
    for tr in tracks + [main]:
        envs.update(read_envelopes(tr))
    end_beats = 0.0
    sections = []
    for tr in tracks:
        if name_of(tr) == "STRUCTURE":
            for c in tr.findall("DeviceChain/MainSequencer/ClipTimeable/ArrangerAutomation/Events/MidiClip"):
                sections.append((fv(c, "CurrentStart"), fv(c, "CurrentEnd"), v(c, "Name")))
        for c in tr.iter("AudioClip"):
            if c.find("CurrentEnd") is not None:
                end_beats = max(end_beats, fv(c, "CurrentEnd"))
    if sections:
        end_beats = max(s[1] for s in sections)
    n = int(round(end_beats * 60 / bpm * SR + TAIL_S * SR))
    song = Song(live, envs, bpm, n)
    returns = [t for t in tracks if t.tag == "ReturnTrack"]
    ret_bus = [np.zeros((2, n), np.float32) for _ in returns]
    groups = {t.get("Id"): np.zeros((2, n), np.float32) for t in tracks if t.tag == "GroupTrack"}
    mix = np.zeros((2, n), np.float32)
    bar = song.beat_to_s(4)
    nbars = int(np.ceil(end_beats / 4))
    per_track = {}
    clip_bars = {}
    keys = {}                     # track Id -> post-FX audio, for sidechains

    def out(tr, x):
        mixer = tr.find("DeviceChain/Mixer")
        g = mixer_gain(song, mixer)
        y = x * g
        if not raw:
            for i, sh in enumerate(mixer.findall("Sends/TrackSendHolder")):
                if i < len(ret_bus):
                    s = song.pcur(sh, "Send", 0.0)
                    if float(s.max()) > 0.0005:
                        ret_bus[i] += y * s[None]
        gid = v(tr, "TrackGroupId", "-1")
        (groups[gid] if gid in groups else mix)[:] += y
        return y

    def bar_rms(y):
        m = (y ** 2).mean(axis=0)[:nbars * bar]
        m = np.pad(m, (0, nbars * bar - len(m))).reshape(nbars, bar).mean(axis=1)
        return a2db(np.sqrt(m))

    # audio and midi tracks first (groups listed before their children, so do leaves, then groups)
    for tr in tracks:
        if tr.tag not in ("AudioTrack", "MidiTrack"):
            continue
        nm = name_of(tr)
        frozen = v(tr, "Freeze") == "true"
        seq = "FreezeSequencer" if frozen else "MainSequencer"
        clips = tr.findall(f"DeviceChain/{seq}/Sample/ArrangerAutomation/Events/AudioClip")
        if not clips:
            continue
        x, active, used = render_clips(song, clips, samples, nm)
        if not raw:
            x = run_chain(nm, tr.find("DeviceChain/DeviceChain/Devices"), x, song, frozen=frozen, keys=keys)
        keys[tr.get("Id")] = x
        y = out(tr, x)
        per_track[nm] = bar_rms(y)
        clip_bars[nm] = active[:nbars] & (mixer_gain(song, tr.find("DeviceChain/Mixer"))[0].reshape(-1)[::bar][:nbars] > 0)
        log(f"track {nm}: {used} clips{' (frozen)' if frozen else ''}")
    for tr in tracks:
        if tr.tag != "GroupTrack":
            continue
        nm = name_of(tr)
        x = groups[tr.get("Id")]
        if not raw:
            x = run_chain(nm, tr.find("DeviceChain/DeviceChain/Devices"), x, song, keys=keys)
        out(tr, x)
    if not raw:
        for tr, x in zip(returns, ret_bus):
            nm = name_of(tr)
            x = run_chain(nm, tr.find("DeviceChain/DeviceChain/Devices"), x, song)
            mix += x * mixer_gain(song, tr.find("DeviceChain/Mixer"))
        mix = run_chain("Main", main.find("DeviceChain/DeviceChain/Devices"), mix, song, master=True)
    mix *= mixer_gain(song, main.find("DeviceChain/Mixer"), use_mute=False)
    return mix, dict(song=song, sections=sections, per_track=per_track, clip_bars=clip_bars, nbars=nbars, bar=bar,
                     end_beats=end_beats)


# ---------------------------------------------------------------- master, files, checks
def master_stage(mix, target, bus_clip_db=0.5):
    import engine
    cfg = {**engine.MASTER_DEFAULTS, "target_lufs": target, "bus_clip_db": bus_clip_db, "bus_clip_shape": "hard",
           "loudness_tol_lu": 0.2}
    seg = (0, mix.shape[1])
    gain_db = target - analysis.lufs(mix, SR)
    y, mlog = engine._master_clipped(mix.astype(np.float32), seg, cfg, gain_db)
    return y, mlog


def write(path, y):
    sf.write(path, y.T, SR, subtype="PCM_24")
    import imageio_ffmpeg
    import subprocess
    mp3 = path.with_suffix(".mp3")
    subprocess.run([imageio_ffmpeg.get_ffmpeg_exe(), "-y", "-loglevel", "error", "-i", str(path), "-b:a", "320k", str(mp3)],
                   check=True)
    return mp3


def silences(y, info, min_s=0.25):
    """Runs of digital silence (|x| < 1e-7) at least min_s long inside bars where some clip plays."""
    bar = info["bar"]
    any_clip = np.zeros(info["nbars"], bool)
    for m in info["clip_bars"].values():
        any_clip |= m
    a = np.abs(y).max(axis=0) < 1e-7
    k = int(min_s * SR)
    runs = []
    i, n = 0, len(a)
    d = np.diff(np.concatenate([[0], a.astype(np.int8), [0]]))
    starts, ends = np.where(d == 1)[0], np.where(d == -1)[0]
    for s, e in zip(starts, ends):
        if e - s >= k:
            b0, b1 = s // bar, min((e - 1) // bar, info["nbars"] - 1)
            if any_clip[b0:b1 + 1].any():
                runs.append((s / SR, e / SR, b0 + 1, b1 + 1))
    return runs


def report(tag, y, info, plain_lufs, mlog=None):
    song = info["song"]
    bar, nbars = info["bar"], info["nbars"]
    log(f"\n==== {tag}")
    log(f"plain sum: {plain_lufs:.2f} LUFS integrated, peak {float(a2db(np.abs(y).max())):.2f} dBFS before mastering" if mlog else "")
    L = analysis.lufs(y, SR)
    tp = analysis.true_peak_db(y)
    log(f"final: {L:.2f} LUFS integrated, true peak {tp:.2f} dBTP" + (f", master steps {len(mlog)}, last {mlog[-1]}" if mlog else ""))
    log(f"true peak <= -1 dBTP: {'yes' if tp <= -1.0 + 1e-6 else 'NO'}")
    sil = silences(y, info)
    log(f"digital silences >= 0.25 s inside bars with clips: {len(sil)}" + ("" if not sil else " " + str(sil[:10])))
    m = (y ** 2).mean(axis=0)[:nbars * bar]
    e = a2db(np.sqrt(np.pad(m, (0, nbars * bar - len(m))).reshape(nbars, bar).mean(axis=1)))
    log("bar  section             rms dB  tracks with clips  tracks above -50 dBFS")
    secs = info["sections"]
    for b in range(nbars):
        sec = next((s[2] for s in secs if s[0] <= b * 4 < s[1]), "")
        nclip = sum(1 for mk in info["clip_bars"].values() if b < len(mk) and mk[b])
        naud = sum(1 for r in info["per_track"].values() if r[b] > -50)
        log(f"{b + 1:3d}  {sec[:18]:18s}  {e[b]:6.1f}  {nclip:3d}               {naud:3d}")
    log("section means (rms dB, tracks with clips):")
    for s0, s1, nm in secs:
        b0, b1 = int(s0 // 4), int(s1 // 4)
        nclip = [sum(1 for mk in info["clip_bars"].values() if b < len(mk) and mk[b]) for b in range(b0, b1)]
        log(f"  bars {b0 + 1:2d}-{b1:2d} {nm:20s} {float(np.mean(e[b0:b1])):6.1f} dB  tracks {min(nclip)}-{max(nclip)}")
    import tomllib
    import genre_check
    from check import Report
    genre = tomllib.loads((REPO / "docs/music_research/genres/riddim.toml").read_text(encoding="utf-8"))
    rep = Report()
    genre_check.run(rep, y, SR, genre, bpm=song.bpm)
    log("genre check (riddim, 140 BPM):")
    log(rep.text())


def main(argv):
    ap = argparse.ArgumentParser()
    ap.add_argument("als")
    ap.add_argument("out")
    ap.add_argument("--samples", nargs="*", default=[], help="extra folders or zip files to look for missing samples")
    ap.add_argument("--lufs", type=float, default=-7.0)
    ap.add_argument("--probe", action="store_true", help="measure every device of the full render, write devices_probe.txt")
    a = ap.parse_args(argv)
    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    samples = Samples(Path(a.als).parent, a.samples)
    if a.probe:
        global PROBE
        PROBE = []
        full, info = render(a.als, samples, raw=False)
        rows = ["track            device                              dLUFS  dRMS  dPeak  peak  crest   tail  THD+N  flags"]
        for r in PROBE:
            fl = []
            if r["dlufs"] > 6 or r["drms"] > 6:
                fl.append("LOUD")
            if r["tail"] > -30:
                fl.append("TAIL")
            if r["thd"] > -20:
                fl.append("DIST")
            if r["pk"] > 0:
                fl.append("OVER0")
            rows.append(f"{r['track'][:16]:16s} {r['dev'][:34]:34s} {r['dlufs']:6.1f} {r['drms']:5.1f} {r['dpk']:6.1f} {r['pk']:5.1f} "
                        f"{r['crest']:5.1f} {r['tail']:6.1f} {r['thd']:6.1f}  {' '.join(fl)}")
        rows.append(f"sum before master: {analysis.lufs(full, SR):.2f} LUFS, peak {float(a2db(np.abs(full).max())):.2f} dBFS")
        (out / "devices_probe.txt").write_text("\n".join(rows), encoding="utf-8")
        print("\n".join(rows))
        return 0

    full, info = render(a.als, samples, raw=False)
    plain = analysis.lufs(full, SR)
    log(f"full plain sum {plain:.2f} LUFS")
    full_m, mlog = master_stage(full, a.lufs)
    p1 = out / "full.wav"
    mp1 = write(p1, full_m)
    report("FULL", full_m, info, plain, mlog)

    raw, rinfo = render(a.als, samples, raw=True)
    rplain = analysis.lufs(raw, SR)
    raw_m, rlog = master_stage(raw, a.lufs)
    p2 = out / "raw.wav"
    mp2 = write(p2, raw_m)
    report("RAW (clip gain, volume, mute, pan; same loudness stage)", raw_m, rinfo, rplain, rlog)

    log("\n==== devices")
    counts = {}
    for t, dname, st, why in DEVLOG:
        counts[st] = counts.get(st, 0) + 1
        log(f"{st:9s} {t:16s} {dname:34s} {why}")
    log("counts: " + ", ".join(f"{k} {n}" for k, n in sorted(counts.items())))
    log("missing samples: " + (", ".join(sorted(samples.missing)) or "none"))
    log(f"files: {p1} {mp1} {p2} {mp2}")
    (out / "log.txt").write_text("\n".join(LOG), encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
