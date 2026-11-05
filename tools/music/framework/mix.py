"""Mix stage: per-track fx, levels, sends and ducking plus master settings, read from the genre's
framework/mix/<genre>.toml [mix_stage] table.

make.py calls apply(song, genre_id, log) after the sounds are built. Each track named in
[mix_stage.tracks] gets, appended to its own fx, in this order:

  high-pass (hpf_hz) -> parallel 3-band compression (ott) -> clipper (clip_db shaved off the
  track's measured peak, 4x oversampled) -> presence EQ after the clipper (presence_db) ->
  2-6 kHz band compression (presence_ratio) -> mono below mono_below_hz -> width above
  width_above_hz (chorus or short delay in the side signal) -> peak level (peak_db, dBFS)

Tracks the file does not name get mono below mono_below_hz only.

level_db is set to 0 (peak_db sets the level), sends replace the track's sends, and duck_db makes
a Track.duck from drums_kick. [mix_stage.master] goes into Song.master (the engine's bus clipper and
loudness loop); [mix_stage.buses] replaces Song.sends (the reverb buses).

A genre with no mix file leaves the song as the part writers made it.
"""
from __future__ import annotations

import tomllib
from pathlib import Path

import numpy as np
import pedalboard as pb
from scipy.signal import butter, resample_poly, sosfiltfilt

MIX_DIR = Path(__file__).resolve().parent / "mix"
KICK = "drums_kick"


def mix_path(genre_id: str) -> Path:
    return MIX_DIR / f"{genre_id}.toml"


def load(genre_id: str) -> dict | None:
    p = mix_path(genre_id)
    if not p.exists():
        return None
    with open(p, "rb") as f:
        return tomllib.load(f).get("mix_stage")


# ---------------------------------------------------------------- dsp helpers
def _peak(x):
    return float(np.abs(x).max()) if x.size else 0.0


def clip_os(x, threshold, shape="hard", oversample=4):
    """Clip at threshold (linear) at `oversample` x the sample rate, so the harmonics a hard clip makes
    above the original Nyquist are filtered off instead of folding back."""
    if oversample > 1:
        up = resample_poly(x, oversample, 1, axis=-1)
    else:
        up = np.asarray(x, dtype=np.float64)
    if shape == "soft":
        up = threshold * np.tanh(up / threshold)
    else:
        np.clip(up, -threshold, threshold, out=up)
    y = resample_poly(up, 1, oversample, axis=-1) if oversample > 1 else up
    return np.asarray(y[..., :x.shape[-1]], dtype=np.float32)


def _split(x, sr, hz):
    """(low, high) with low + high == x exactly: zero-phase low-pass, high is the rest."""
    sos = butter(4, hz, "lowpass", fs=sr, output="sos")
    low = sosfiltfilt(sos, x, axis=-1)
    return low, x - low


def _hp(x, sr, hz):
    sos = butter(4, hz, "highpass", fs=sr, output="sos")
    return sosfiltfilt(sos, x, axis=-1)


def ott(x, sr, depth, xover=(200.0, 2500.0), ratio=4.0):
    """Parallel 3-band downward compression at `depth` (0-1 wet), each band's threshold at its own RMS
    so the setting does not depend on the input level; make-up returns each band to its RMS."""
    low, rest = _split(x, sr, xover[0])
    mid, high = _split(rest, sr, xover[1])
    wet = np.zeros_like(x, dtype=np.float32)
    for band in (low, mid, high):
        b = np.asarray(band, dtype=np.float32)
        rms = float(np.sqrt(np.mean(b ** 2)) + 1e-12)
        thr = 20 * np.log10(rms)
        c = np.asarray(pb.Compressor(thr, ratio, 3.0, 60.0)(b, sr), dtype=np.float32)
        crms = float(np.sqrt(np.mean(c ** 2)) + 1e-12)
        wet += c * (rms / crms)
    return (1 - depth) * x + depth * wet


def band_control(x, sr, lo, hi, ratio, release_ms=80.0):
    """Compress only the lo-hi band (threshold at the band's own RMS, make-up back to that RMS), so its
    loud moments are held down and the band stays steady; the rest passes untouched."""
    below, rest = _split(x, sr, lo)
    band, above = _split(rest, sr, hi)
    b = np.asarray(band, dtype=np.float32)
    rms = float(np.sqrt(np.mean(b ** 2)) + 1e-12)
    c = np.asarray(pb.Compressor(20 * np.log10(rms), ratio, 2.0, release_ms)(b, sr), dtype=np.float32)
    c *= rms / (float(np.sqrt(np.mean(c ** 2))) + 1e-12)
    return below + c + above


def mono_below(x, sr, hz):
    """Side signal high-passed (zero phase) at hz: below it L == R; the mid signal is untouched."""
    if x.shape[0] != 2:
        return x
    m, s = (x[0] + x[1]) / 2, (x[0] - x[1]) / 2
    s = _hp(s, sr, hz)
    return np.stack([m + s, m - s]).astype(np.float32)


def widen(x, sr, kind, side_db, above_hz):
    """Mid/side width: side = (chorus or 14 ms delay of the mid) high-passed at above_hz, at side_db
    against the mid. The mono fold-down is the mid, unchanged."""
    m = ((x[0] + x[1]) / 2).astype(np.float32) if x.shape[0] == 2 else x[0].astype(np.float32)
    s = (x[0] - x[1]) / 2 if x.shape[0] == 2 else np.zeros_like(m)
    src = np.stack([m, m])
    if kind == "chorus":
        fxb = pb.Chorus(rate_hz=0.7, depth=0.35, centre_delay_ms=9.0, feedback=0.0, mix=1.0)
    else:
        fxb = pb.Delay(delay_seconds=0.014, feedback=0.0, mix=1.0)
    wet = np.asarray(fxb(src, sr), dtype=np.float32)[0]
    wet = _hp(wet, sr, above_hz)
    mp = float(np.sqrt(np.mean(m ** 2)) + 1e-12)
    wp = float(np.sqrt(np.mean(wet ** 2)) + 1e-12)
    s = s + wet * (mp / wp) * 10 ** (side_db / 20)
    return np.stack([m + s, m - s]).astype(np.float32)


# ---------------------------------------------------------------- the per-track chain
class MonoBelow:
    def __init__(self, hz):
        self.hz = hz

    def __call__(self, x, sr, song):
        x = np.asarray(x, dtype=np.float32)
        return mono_below(x, sr, self.hz) if x.ndim == 2 else x


class TrackChain:
    """One callable for the engine's fx list (engine.apply_fx calls f(x, sr, song)). Writes what it did
    into .report (measured peak in, clip threshold, peak out)."""

    def __init__(self, name, cfg, stage):
        self.name, self.cfg, self.stage = name, cfg, stage
        self.report = {}

    def __call__(self, x, sr, song):
        c, st = self.cfg, self.stage
        x = np.asarray(x, dtype=np.float32)
        if x.ndim == 1:
            x = np.stack([x, x])
        p_in = _peak(x)
        if p_in < 1e-7:
            self.report = {"silent": True}
            return x
        if c.get("hpf_hz"):
            x = _hp(x, sr, c["hpf_hz"]).astype(np.float32)
        if c.get("ott"):
            x = ott(x, sr, float(c["ott"])).astype(np.float32)
        p = _peak(x)
        clip_db = float(c.get("clip_db", 0.0))
        if clip_db > 0:
            x = clip_os(x, p * 10 ** (-clip_db / 20), c.get("clip_shape", "hard"), int(st.get("oversample", 4)))
        if c.get("presence_db"):
            eq = pb.PeakFilter(float(c.get("presence_hz", 3000)), float(c["presence_db"]), float(c.get("presence_q", 0.7)))
            x = np.asarray(eq(x, sr), dtype=np.float32)
        if c.get("presence_ratio"):
            x = band_control(x, sr, 2000.0, 6000.0, float(c["presence_ratio"])).astype(np.float32)
        if st.get("mono_below_hz"):
            x = mono_below(x, sr, float(st["mono_below_hz"]))
        if c.get("width"):
            x = widen(x, sr, c["width"], float(c.get("width_db", -6.0)), float(st.get("width_above_hz", 200)))
        p_out = _peak(x)
        target = 10 ** (float(c.get("peak_db", -12.0)) / 20)
        x = x * (target / max(p_out, 1e-12))
        self.report = {"peak_in_db": round(20 * np.log10(p), 1), "clip_db": clip_db,
                       "peak_out_db": float(c.get("peak_db", -12.0))}
        return x.astype(np.float32)


def apply(song, genre_id, log):
    """Set each track's mix and the master from framework/mix/<genre_id>.toml. Returns the stage dict
    or None when the genre has no mix file."""
    st = load(genre_id)
    if st is None:
        log.append(f"mix: no {mix_path(genre_id).name}; tracks keep the part writers' levels, master default")
        return None
    tracks = st.get("tracks", {})
    names = {t.name for t in song.tracks}
    beat_ms = 60000.0 / song.bpm
    for t in song.tracks:
        c = tracks.get(t.name)
        if c is None:
            # mono below the crossover on every track, even one the file does not name
            if st.get("mono_below_hz"):
                t.fx = list(t.fx) + [MonoBelow(float(st["mono_below_hz"]))]
            log.append(f"mix {t.name}: not in the mix file; level as written, mono below {st.get('mono_below_hz')} Hz")
            continue
        t.fx = list(t.fx) + [TrackChain(t.name, c, st)]
        t.level_db = 0.0
        t.pan = 0.0
        if "sends" in c:
            t.sends = dict(c["sends"])
        if c.get("duck_db") and KICK in names and t.name != KICK:
            rel = float(c.get("duck_release_beats", 0.5)) * beat_ms
            t.duck = {"source": KICK, "depth_db": float(c["duck_db"]), "attack_ms": float(c.get("duck_attack_ms", 10)),
                      "release_ms": rel}
        elif t.duck and t.duck.get("source") != KICK:
            t.duck = None
        bits = [f"peak {c.get('peak_db')} dBFS"]
        if c.get("clip_db"):
            bits.append(f"clip {c['clip_db']} dB {c.get('clip_shape', 'hard')}")
        if c.get("ott"):
            bits.append(f"3-band compression {int(c['ott'] * 100)} %")
        if c.get("presence_db"):
            bits.append(f"EQ {c['presence_db']:+g} dB at {c.get('presence_hz', 3000)} Hz")
        if c.get("width"):
            bits.append(f"width {c['width']} {c.get('width_db')} dB above {st.get('width_above_hz')} Hz")
        if t.duck:
            bits.append(f"duck {t.duck['depth_db']} dB from {KICK}, release {t.duck['release_ms']:.0f} ms")
        log.append(f"mix {t.name}: " + ", ".join(bits))
    if st.get("buses"):
        song.sends = {k: dict(v) for k, v in st["buses"].items()}
    m = dict(st.get("master", {}))
    song.master = {**song.master, **m}
    log.append("mix master: " + ", ".join(f"{k} {v}" for k, v in m.items()))
    return st
