"""Genre check: a rendered song against the genre file's [measured] ranges.

    run(rep, audio, sr, genre, bpm=None, first_bar_s=0.0, beats_per_bar=4) -> dict

rep is check.Report. audio is (channels, samples) float, any sample rate. genre is the parsed genre
file (a dict with a "measured" table, e.g. tomllib.load of docs/music_research/genres/riddim.toml).
bpm is the song's tempo; without it the bar-based numbers (bass and mid movement) are skipped.
first_bar_s is the time of bar 1 in the audio (0 for a file that starts on the downbeat).

CLI (a WAV, a genre file, optional tempo):

    venv/Scripts/python.exe tools/music/framework/genre_check.py song.wav docs/music_research/genres/riddim.toml 145

Where the numbers come from. Every number is measured the way docs/music_research/tools/measure.js
measures the reference tracks (version 4), ported to numpy, so a song's value and the genre's range
mean the same thing:

  loudness      BS.1770 K-weighting with the same filter coefficients, 400 ms blocks every 100 ms,
                gates at -70 LUFS and -10 LU, integrated loudness; sample peak minus integrated
                loudness; short-term range = 95th minus 10th percentile of the 3 s blocks (every
                1 s) above integrated - 20.
  bands         Hann FFT of the mono mix (L+R)/2, 8192 samples at 48 kHz (doubled at 96 kHz so a bin
                keeps its width in Hz), hop a quarter; sub 20-60, low 60-250, mid 250-2000,
                presence 2000-6000, air 6000-16000 Hz; the share of each band in the five-band
                energy of each frame, averaged over frames. Centroid = median frame centroid.
  stereo        L/R correlation; side-to-mid energy per band (side = (L-R)/2, every 4th frame).
  movement      the loudest bars (bar energy within 3 dB of the loudest, 30-16000 Hz, rounded to
                whole dB), 4096-sample frames (doubled at 96 kHz) every 512, in 40-250 Hz ("bass")
                and 250-3000 Hz ("mids"): median centroid, timbre change (1 - overlap of the
                spectrum shape between neighbouring frames, mean), correlation of centroid with
                level (near 1 = a plain filter sweep).

The one place the port differs: measure.js finds the bars by tracking the beat in the audio. A
rendered song knows its tempo, so the bars here are bar_s = beats_per_bar * 60 / bpm long from
first_bar_s. test_checks.py runs both on the same synthetic file and states how closely they agree.

Margin. The genre has only a few reference tracks (riddim: 3), so their min-max range is narrower
than the genre. For n samples from one spread, the expected sample range covers (n - 1) / (n + 1)
of it, so each side of the range is extended by range / (n - 1) (half the range for 3 tracks). A
floor per metric stops a range that happens to be tiny from allowing nothing. The reference loudness
of riddim, -8.2..-6.0, becomes -9.3..-4.9 with this, close to the genre file's own [mix] -9..-5.
Percentages and correlations are clipped to what is possible.

In range (margin included) = PASS. Out = WARN with the value, the allowed range, the reference
range and the margin, and how far out. One report line per group of numbers; the line is WARN if
any number in it is out.
"""
from __future__ import annotations

import math
import sys
from pathlib import Path

import numpy as np
from scipy.signal import lfilter

# ---------------------------------------------------------------- small helpers (as measure.js)
BANDS = [("sub", 20, 60), ("low", 60, 250), ("mid", 250, 2000), ("presence", 2000, 6000), ("air", 6000, 16000)]
CHUNK = 128   # FFT frames per batch, keeps memory flat for long songs


def _round(x):
    """JavaScript Math.round: halves go up."""
    return math.floor(x + 0.5)


def scale_n(n, sr):
    """FFT size for 48 kHz, doubled for every doubling of the sample rate (measure.js scaleN)."""
    return n * 2 ** max(0, _round(math.log2(sr / 48000)))


def db(v):
    return 10 * np.log10(v + 1e-20)


def pct(a, p):
    """measure.js pct: sorted, index floor(p / 100 * n), no interpolation."""
    s = np.sort(np.asarray(a, dtype=np.float64))
    return float(s[min(len(s) - 1, int(math.floor(p / 100 * len(s))))]) if len(s) else float("nan")


def corr(a, b):
    a, b = np.asarray(a, dtype=np.float64), np.asarray(b, dtype=np.float64)
    da, dbb = a - a.mean(), b - b.mean()
    return float((da * dbb).sum() / math.sqrt((da ** 2).sum() * (dbb ** 2).sum() + 1e-20))


def _hann(n):
    return 0.5 - 0.5 * np.cos(2 * np.pi * np.arange(n) / n)


def _frames_power(x, n, hop, starts):
    """Power spectra (bins 0..n/2) of the Hann-windowed frames of x starting at the given samples,
    in batches: yields (first index into starts, array of spectra)."""
    win = _hann(n)
    for i in range(0, len(starts), CHUNK):
        st = starts[i:i + CHUNK]
        idx = st[:, None] + np.arange(n)[None, :]
        sp = np.fft.rfft(x[idx] * win, axis=1)
        yield i, sp.real ** 2 + sp.imag ** 2


# ---------------------------------------------------------------- loudness
def k_weight(x, sr):
    """BS.1770 K-weighting with the coefficients measure.js computes for any sample rate."""
    f0, G, Q = 1681.974450955533, 3.999843853973347, 0.7071752369554196
    K = math.tan(math.pi * f0 / sr)
    Vh = 10 ** (G / 20)
    Vb = Vh ** 0.4996667741545416
    a0 = 1 + K / Q + K * K
    sb = [(Vh + Vb * K / Q + K * K) / a0, 2 * (K * K - Vh) / a0, (Vh - Vb * K / Q + K * K) / a0]
    sa = [1, 2 * (K * K - 1) / a0, (1 - K / Q + K * K) / a0]
    f0, Q = 38.13547087602444, 0.5003270373238773
    K = math.tan(math.pi * f0 / sr)
    d = 1 + K / Q + K * K
    hb, ha = [1, -2, 1], [1, 2 * (K * K - 1) / d, (1 - K / Q + K * K) / d]
    return lfilter(hb, ha, lfilter(sb, sa, x))


def loudness(L, R, sr):
    kl, kr = k_weight(L, sr), k_weight(R, sr)
    c = np.concatenate([[0.0], np.cumsum(kl * kl + kr * kr)])

    def block_ms(length, hop):
        starts = np.arange(0, len(kl) - length + 1, hop)
        return (c[starts + length] - c[starts]) / length

    def lufs(e):
        return -0.691 + 10 * np.log10(e + 1e-20)

    m = block_ms(_round(0.4 * sr), _round(0.1 * sr))
    ab = m[lufs(m) > -70] if len(m) else m
    if not len(ab):
        return {"integrated_lufs": None}
    rel = lufs(ab.mean()) - 10
    integrated = float(lufs(ab[lufs(ab) > rel].mean()))
    st = lufs(block_ms(3 * sr, _round(sr))) if len(kl) >= 3 * sr else np.array([])
    st = st[st > -70]
    gated = st[st > integrated - 20]
    peak = max(float(np.abs(L).max()), float(np.abs(R).max()))
    peak_db = 20 * math.log10(peak + 1e-20)
    return {
        "integrated_lufs": integrated,
        "short_term_range_lu": pct(gated, 95) - pct(gated, 10) if len(gated) else None,
        "short_term_max_lufs": float(st.max()) if len(st) else None,
        "momentary_max_lu_over_integrated": float(lufs(m).max() - integrated),
        "sample_peak_dbfs": peak_db,
        "peak_to_loudness_db": peak_db - integrated,
    }


# ---------------------------------------------------------------- spectrum: bands, centroid, stereo
def spectrum(L, R, sr):
    mono = (L + R) / 2
    side = (L - R) / 2
    n = scale_n(8192, sr)
    hop = n // 4
    half = n // 2
    freqs = np.arange(half + 1) * sr / n
    band_of = np.full(half + 1, -1)
    for b, (_, lo, hi) in enumerate(BANDS):
        band_of[(freqs >= lo) & (freqs < hi)] = b
    starts = np.arange(0, len(mono) - n + 1, hop)
    shares = np.zeros(len(BANDS))
    mid_e, side_e = np.zeros(len(BANDS)), np.zeros(len(BANDS))
    cents = []
    frames = 0
    for i, p in _frames_power(mono, n, hop, starts):
        pk = p[:, 1:]
        b = np.stack([pk[:, band_of[1:] == k].sum(axis=1) for k in range(len(BANDS))], axis=1)
        bt = b.sum(axis=1)
        keep = bt > 1e-12
        if not keep.any():
            continue
        tot = pk.sum(axis=1)
        wsum = (pk * freqs[1:]).sum(axis=1)
        shares += (b[keep] / bt[keep, None]).sum(axis=0)
        mid_e += b[keep].sum(axis=0)
        cents.extend((wsum[keep] / tot[keep]).tolist())
        # side energy on every 4th kept frame, counted across the whole file
        ranks = frames + np.cumsum(keep) - 1
        pick = keep & (ranks % 4 == 0)
        if pick.any():
            sidx = starts[i:i + CHUNK][pick]
            sp = np.fft.rfft(side[sidx[:, None] + np.arange(n)[None, :]] * _hann(n), axis=1)
            sq = (sp.real ** 2 + sp.imag ** 2)[:, 1:]
            for k in range(len(BANDS)):
                side_e[k] += sq[:, band_of[1:] == k].sum() * 4
        frames += int(keep.sum())
    if not frames:
        return None
    m = min(len(L), 30 * sr * 4)
    return {
        "bands_percent": {name: float(shares[k] / frames * 100) for k, (name, _, _) in enumerate(BANDS)},
        "centroid_hz": _round(pct(cents, 50)),
        "stereo_side_to_mid_db": {name: float(db(side_e[k]) - db(mid_e[k])) for k, (name, _, _) in enumerate(BANDS)},
        "stereo_correlation": corr(L[:m], R[:m]),
    }


# ---------------------------------------------------------------- bars and movement in the loud bars
def bar_starts(duration_s, bpm, first_bar_s=0.0, beats_per_bar=4):
    """Bar start times from the known tempo, first_bar_s on. The last entry only closes the last bar."""
    bar_s = beats_per_bar * 60.0 / bpm
    k = int(math.floor((duration_s - first_bar_s) / bar_s + 1e-9)) + 1
    return first_bar_s + np.arange(max(k, 0)) * bar_s


def energy_per_bar(mono, sr, starts):
    """Per bar: dB of the mean 30-16000 Hz frame power, relative to the loudest bar, whole dB
    (measure.js onsets env.all + perBar)."""
    n = scale_n(1024, sr)
    hop = n // 4
    fps = sr / hop
    a_bin, z_bin = max(1, math.ceil(30 * n / sr)), math.floor(16000 * n / sr)
    fs = np.arange(0, len(mono) - n + 1, hop)
    env = np.concatenate([p[:, a_bin:z_bin + 1].sum(axis=1) for _, p in _frames_power(mono, n, hop, fs)]) \
        if len(fs) else np.zeros(0)
    out = []
    for b in range(len(starts) - 1):
        a, z = _round(starts[b] * fps), _round(starts[b + 1] * fps)
        out.append(float(db(env[a:min(z, len(env))].sum() / max(1, z - a))))
    if not out:
        return []
    top = max(out)
    return [_round(v - top) for v in out]


def movement(mono, sr, starts, energy):
    """Centroid, timbre change and brightness-to-level correlation of the bass and mid bands in the
    loud bars (energy >= -3 dB); None when there is no loud bar."""
    n = scale_n(4096, sr)
    hop = n // 8
    loud = [i for i, e in enumerate(energy) if e >= -3]
    if not loud:
        return None
    freqs = np.arange(n // 2 + 1) * sr / n
    result = {"loud_bars": len(loud)}
    # spectra of every frame of every loud bar, once; bands are slices of them
    per_bar = []
    for bar in loud:
        s0, s1 = _round(starts[bar] * sr), _round(starts[bar + 1] * sr)
        last = min(s1, len(mono)) - n
        fs = np.arange(s0, last + 1, hop) if last >= s0 else np.zeros(0, dtype=int)
        per_bar.append(np.concatenate([p for _, p in _frames_power(mono, n, hop, fs)]) if len(fs) else None)
    for name, lo, hi in (("bass", 40, 250), ("growl", 250, 3000)):
        a, z = math.ceil(lo * n / sr), math.floor(hi * n / sr)
        cent, lev, change = [], [], []
        for sp in per_bar:
            if sp is None:
                continue
            band = sp[:, a:z + 1]
            e = band.sum(axis=1)
            cent.extend(((band * freqs[a:z + 1]).sum(axis=1) / (e + 1e-20)).tolist())
            lev.extend(db(e).tolist())
            if len(band) > 1:
                dot = np.sqrt(band[1:] * band[:-1]).sum(axis=1)
                n1, n2 = band[1:].sum(axis=1), band[:-1].sum(axis=1)
                change.extend((1 - dot / np.sqrt(n1 * n2 + 1e-20)).tolist())
        if not cent:
            continue
        result[name] = {
            "centroid_hz": {"p10": _round(pct(cent, 10)), "p50": _round(pct(cent, 50)), "p90": _round(pct(cent, 90))},
            "timbre_change": float(np.mean(change)) if change else float("nan"),
            "brightness_level_corr": corr(cent, lev),
        }
    return result


# ---------------------------------------------------------------- whole measurement
def as_channels(audio):
    """(channels, samples) float64 stereo from mono, stereo or (samples, channels) input."""
    x = np.asarray(audio, dtype=np.float64)
    if x.ndim == 1:
        x = x[None, :]
    if x.shape[0] > 8 and x.shape[1] <= 8:
        x = x.T
    return x[0], x[min(1, x.shape[0] - 1)]


def measure(audio, sr, bpm=None, first_bar_s=0.0, beats_per_bar=4):
    """The measure.js numbers for a rendered song, keyed like measure.js's JSON. Bar-based numbers
    need bpm."""
    L, R = as_channels(audio)
    out = {"seconds": len(L) / sr, "sample_rate": sr, "loudness": loudness(L, R, sr)}
    sp = spectrum(L, R, sr)
    if sp:
        out.update(sp)
    if bpm:
        starts = bar_starts(len(L) / sr, bpm, first_bar_s, beats_per_bar)
        energy = energy_per_bar((L + R) / 2, sr, starts)
        out["energy_per_bar_db"] = energy
        out["movement_in_loud_bars"] = movement((L + R) / 2, sr, starts, energy)
    return out


# ---------------------------------------------------------------- comparison with the genre
# (measured key, short name, unit, floor of the margin per side, hard limits, getter on measure())
def _g(*path):
    def get(m):
        for p in path:
            m = (m or {}).get(p)
        return m
    return get


def _mv(band, field, sub=None):
    return (lambda m: ((m.get("movement_in_loud_bars") or {}).get(band) or {}).get(field) if sub is None
            else (((m.get("movement_in_loud_bars") or {}).get(band) or {}).get(field) or {}).get(sub))


METRICS = {
    "loudness": [
        ("integrated_lufs", "integrated", "LUFS", 0.5, None, _g("loudness", "integrated_lufs"), 1)],
    "peak-to-loudness": [
        ("peak_to_loudness_db", "peak-to-loudness", "dB", 0.5, None, _g("loudness", "peak_to_loudness_db"), 1)],
    "loudness range": [
        ("short_term_range_lu", "short-term range", "LU", 0.5, (0, None), _g("loudness", "short_term_range_lu"), 1)],
    "band balance": [
        (f"band_{b}_percent", b, "%", 1.0, (0, 100), _g("bands_percent", b), 1) for b, _, _ in BANDS
    ] + [("centroid_hz", "centroid", "Hz", 25, (0, None), _g("centroid_hz"), 0)],
    "stereo width": [
        ("stereo_correlation", "L/R correlation", "", 0.03, (-1, 1), _g("stereo_correlation"), 2)
    ] + [(f"side_to_mid_{b}_db", f"side/mid {b}", "dB", 1.0, None, _g("stereo_side_to_mid_db", b), 1)
         for b in ("low", "mid", "presence")],
    "bass movement": [
        ("bass_40_250hz_centroid_p50_hz", "centroid", "Hz", 3, (0, None), _mv("bass", "centroid_hz", "p50"), 0),
        ("bass_40_250hz_brightness_level_corr", "brightness/level corr", "", 0.05, (-1, 1),
         _mv("bass", "brightness_level_corr"), 2),
        ("bass_40_250hz_timbre_change", "timbre change", "", 0.002, (0, 1), _mv("bass", "timbre_change"), 3)],
    "mid movement": [
        ("mids_250_3000hz_centroid_p50_hz", "centroid", "Hz", 25, (0, None), _mv("growl", "centroid_hz", "p50"), 0),
        ("mids_250_3000hz_brightness_level_corr", "brightness/level corr", "", 0.05, (-1, 1),
         _mv("growl", "brightness_level_corr"), 2),
        ("mids_250_3000hz_timbre_change", "timbre change", "", 0.003, (0, 1), _mv("growl", "timbre_change"), 3)],
}


def allowed_range(ref, n_tracks, floor, limits):
    """(low, high, margin) the song may sit in: the reference min-max extended by range / (n - 1)
    each side (at least floor), clipped to limits = (low, high) with None for no limit."""
    lo, hi = float(ref["min"]), float(ref["max"])
    margin = max(floor, (hi - lo) / max(n_tracks - 1, 1))
    a, b = lo - margin, hi + margin
    if limits:
        if limits[0] is not None:
            a = max(a, limits[0])
        if limits[1] is not None:
            b = min(b, limits[1])
    return a, b, margin


def _num(v, digits):
    return f"{v:.{digits}f}" if digits else f"{v:.0f}"


def run(rep, audio, sr, genre, bpm=None, first_bar_s=0.0, beats_per_bar=4):
    """Add the genre-check lines to rep. Returns {"measured": measure() dict, "results": {key: result}}."""
    ref = (genre or {}).get("measured")
    if not ref:
        rep.add("WARN", "genre check", "the genre file has no [measured] section to compare with")
        return {"measured": None, "results": {}}
    n_tracks = len(ref.get("tracks") or []) or 3
    m = measure(audio, sr, bpm, first_bar_s, beats_per_bar)
    results = {}
    if m["loudness"].get("integrated_lufs") is None or "bands_percent" not in m:
        rep.add("WARN", "genre check", "audio is silent or shorter than one 8192-sample frame; nothing to compare")
        return {"measured": m, "results": results}
    if bpm and (ref.get("bpm") or {}).get("min") is not None:
        a, b, margin = allowed_range(ref["bpm"], n_tracks, 2.0, (0, None))
        ok = a <= bpm <= b
        r = ref["bpm"]
        rep.add("PASS" if ok else "WARN", "tempo (genre)",
                f"{bpm:g} BPM (reference {r['min']:g}-{r['max']:g}, margin {margin:.1f}"
                + ("" if ok else f"; {abs(bpm - (a if bpm < a else b)):.1f} BPM {'under' if bpm < a else 'over'} the allowed "
                   f"{'min' if bpm < a else 'max'} {(a if bpm < a else b):.1f}") + ")")
    for group, specs in METRICS.items():
        parts, bad, missing = [], 0, []
        for key, label, unit, floor, limits, get, digits in specs:
            r = ref.get(key)
            if not isinstance(r, dict) or "min" not in r:
                missing.append(label)
                continue
            v = get(m)
            if v is None or (isinstance(v, float) and math.isnan(v)):
                missing.append(label + " (not measurable)")
                continue
            a, b, margin = allowed_range(r, n_tracks, floor, limits)
            ok = a <= v <= b
            results[key] = {"value": v, "ok": ok, "allowed": [a, b], "reference": [r["min"], r["max"]], "margin": margin}
            u = f" {unit}" if unit else ""
            rng = f"reference {_num(r['min'], digits)} to {_num(r['max'], digits)}, margin {_num(margin, digits)}"
            if ok:
                parts.append(f"{label} {_num(v, digits)}{u} ({rng})")
            else:
                bad += 1
                low = v < a
                out = (a - v) if low else (v - b)
                parts.append(f"{label} {_num(v, digits)}{u} is {_num(out, digits)}{u} {'under' if low else 'over'} the allowed "
                             f"{'min' if low else 'max'} {_num(a if low else b, digits)} ({rng})")
        if not parts:
            if missing and group in ("bass movement", "mid movement") and not bpm:
                rep.add("WARN", f"{group} (genre)", "skipped: no tempo given, so the loud bars can't be found")
            elif missing:
                rep.add("WARN", f"{group} (genre)", "not measured: " + ", ".join(missing))
            continue
        extra = ("; no reference or not measurable: " + ", ".join(missing)) if missing else ""
        rep.add("WARN" if bad else "PASS", f"{group} (genre)", "; ".join(parts) + extra)
    return {"measured": m, "results": results}


def main(argv):
    import soundfile as sf
    import tomllib
    here = Path(__file__).resolve().parent.parent
    sys.path.insert(0, str(here))
    from check import Report
    if len(argv) < 3:
        print(__doc__)
        return 2
    audio, sr = sf.read(argv[1], always_2d=True, dtype="float32")
    genre = tomllib.loads(Path(argv[2]).read_text(encoding="utf-8"))
    rep = Report()
    run(rep, audio.T, sr, genre, float(argv[3]) if len(argv) > 3 else None)
    print(rep.text())
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
