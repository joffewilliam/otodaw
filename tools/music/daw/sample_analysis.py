"""Audio measurements for the sample library index (library.py).

`measure_file(path)` reads one audio file and returns a plain dict of numbers. It makes no
decisions about names, types or kinds; library.py does that. Only numpy, scipy and soundfile
are used. At most the first MAX_S seconds are analysed; the true length is always reported.

Measurements (all keys present unless the file is unreadable, then only "error"):
  sr, ch, frames, length_s, analysed_s
  peak_db         sample peak in dBFS
  rms_db          RMS of the analysed part in dBFS
  loudness        loudest 3 s window (short-term, K-weighted, BS.1770 filter) in LUFS
  centroid_hz     spectral centroid of the summed magnitude spectrum
  low_frac        share of spectral energy under 150 Hz
  hi_frac         share of spectral energy over 6 kHz
  flatness        spectral flatness 100 Hz - 10 kHz (0 tonal .. 1 noise)
  tail_s          time from the envelope peak until it is 40 dB lower (tail_open: it never was)
  attack_s        time to the envelope peak
  rise            envelope energy in the last third over the first third (risers are high)
  stereo, width   "mono" or "stereo", and side share 0..1
  f0_midi, f0_conf   YIN pitch (MIDI number, float) and a 0..1 confidence; None if unvoiced
  chroma_root, chroma_mode, chroma_conf   Krumhansl-Schmuckler key from the chroma vector
  bpm, bpm_bars, bpm_conf, bpm_how   tempo from onset autocorrelation, fitted to a whole
                                      number of bars when the length allows
"""
import math
import os

import numpy as np
import soundfile as sf
from scipy import signal

MAX_S = 30.0
BAR_SUPPORT_MIN = 0.35        # how much onset support a whole-bar tempo needs to beat the raw onset peak

_KS_MAJOR = np.array([6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88])
_KS_MINOR = np.array([6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17])


# ---------------------------------------------------------------------------------------- helpers

def to_db(x, floor=1e-10):
    return 20.0 * math.log10(max(float(x), floor))


def frames_of(x, n, hop):
    """Windowed frames (rows) of a 1-D signal; the signal is zero-padded to at least one frame."""
    if len(x) < n:
        x = np.concatenate([x, np.zeros(n - len(x), dtype=x.dtype)])
    v = np.lib.stride_tricks.sliding_window_view(x, n)[::hop]
    return v * np.hanning(n).astype(x.dtype)


def decimate_to(x, sr, target):
    """Integer-factor decimation so the rate lands near `target` Hz. Returns (signal, new_sr)."""
    f = max(1, int(round(sr / target)))
    if f == 1:
        return x, sr
    return signal.resample_poly(x, 1, f).astype(np.float32), sr / f


# -------------------------------------------------------------------------------------- loudness

def k_weight_filters(sr):
    """BS.1770 K-weighting: high shelf then high-pass, as second-order sections."""
    # high shelf
    g, q, fc = 3.99984385397, 0.7071752369554193, 1681.9744509555319
    k = math.tan(math.pi * fc / sr)
    vh = 10 ** (g / 20)
    vb = vh ** 0.4996667741545416
    a0 = 1 + k / q + k * k
    shelf = np.array([[(vh + vb * k / q + k * k) / a0, 2 * (k * k - vh) / a0, (vh - vb * k / q + k * k) / a0,
                       1.0, 2 * (k * k - 1) / a0, (1 - k / q + k * k) / a0]])
    # high-pass
    q2, fc2 = 0.5003270373253953, 38.13547087613982
    k2 = math.tan(math.pi * fc2 / sr)
    a02 = 1 + k2 / q2 + k2 * k2
    hp = np.array([[1.0, -2.0, 1.0, 1.0, 2 * (k2 * k2 - 1) / a02, (1 - k2 / q2 + k2 * k2) / a02]])
    return np.vstack([shelf, hp])


def short_term_lufs(x, sr, window_s=3.0):
    """Loudest `window_s` window of x (frames x channels) in LUFS, K-weighted, ungated.

    Files shorter than the window use the whole file. Silence returns -120."""
    sos = k_weight_filters(sr)
    y = signal.sosfilt(sos, x, axis=0)
    ms = (y.astype(np.float64) ** 2).sum(axis=1)             # channel weights are 1 for L, R
    n = len(ms)
    w = int(window_s * sr)
    if n <= w:
        m = ms.mean()
    else:
        c = np.concatenate([[0.0], np.cumsum(ms)])
        step = max(1, int(0.5 * sr))
        starts = np.arange(0, n - w + 1, step)
        m = ((c[starts + w] - c[starts]) / w).max()
    if m <= 1e-14:
        return -120.0
    return -0.691 + 10 * math.log10(m)


# ----------------------------------------------------------------------------------------- pitch

def _yin_frame(x, sr, fmin, fmax, w, thr=0.15):
    """YIN on one frame (needs len(x) >= w + sr/fmin). Returns (f0 Hz or None, confidence 0..1)."""
    tau_max = int(sr / fmin)
    tau_min = max(2, int(sr / fmax))
    a = x[:w]
    b = x[:w + tau_max + 1]
    nfft = 1 << int(math.ceil(math.log2(len(a) + len(b))))
    r = np.fft.irfft(np.conj(np.fft.rfft(a, nfft)) * np.fft.rfft(b, nfft), nfft)[:tau_max + 1]
    cs = np.concatenate([[0.0], np.cumsum(b.astype(np.float64) ** 2)])
    e0 = cs[w]
    tau = np.arange(tau_max + 1)
    e_tau = cs[np.minimum(tau + w, len(b))] - cs[np.minimum(tau, len(b))]
    d = e0 + e_tau - 2 * r
    d[0] = 0.0
    cm = np.ones_like(d)
    run = np.cumsum(d[1:])
    cm[1:] = d[1:] * tau[1:] / np.maximum(run, 1e-12)
    # first dip under the threshold, walked down to its local minimum
    t = None
    for i in range(tau_min, tau_max):
        if cm[i] < thr:
            while i + 1 < tau_max and cm[i + 1] < cm[i]:
                i += 1
            t = i
            break
    if t is None:
        t = int(np.argmin(cm[tau_min:tau_max])) + tau_min
        if cm[t] > 0.35:
            return None, 0.0
    if 1 <= t < tau_max:                                       # parabolic refinement
        y0, y1, y2 = cm[t - 1], cm[t], cm[t + 1]
        den = y0 - 2 * y1 + y2
        off = 0.5 * (y0 - y2) / den if abs(den) > 1e-12 else 0.0
        tf = t + max(-1.0, min(1.0, off))
    else:
        tf = float(t)
    return sr / tf, float(max(0.0, 1.0 - cm[t]))


def yin_pitch(mono, sr):
    """Pitch of the steady part of a one-shot. Returns (midi float, confidence) or (None, 0).

    Works at about 11 kHz. Frames start 20 ms after the envelope peak (skips the click and the
    first pitch drop of an 808) and run until the level is 30 dB under the peak or 1.5 s."""
    x, rate = decimate_to(mono, sr, 11025)
    fmin, fmax = 30.0, 2000.0
    w = 1024 if rate < 16000 else 2048
    need = w + int(rate / fmin) + 2
    blk = max(1, int(rate * 0.01))
    nb = len(x) // blk
    if nb < 2:
        return None, 0.0
    env = np.sqrt((x[:nb * blk].reshape(nb, blk) ** 2).mean(axis=1)) + 1e-9
    pk = int(np.argmax(env))
    if env[pk] < 1e-4:
        return None, 0.0
    start = pk * blk + int(0.02 * rate)
    stop = nb
    for i in range(pk + 1, nb):
        if env[i] < env[pk] * 10 ** (-30 / 20):
            stop = i
            break
    end = min(stop * blk, start + int(1.5 * rate), len(x))
    if end - start < w // 2:                                   # very short hit: use what is there
        start = max(0, min(pk * blk, len(x) - w // 2))
        end = len(x)
    seg = x[start:end]
    if len(seg) < need:
        seg = np.concatenate([seg, np.zeros(need - len(seg), dtype=seg.dtype)])
    hop = max(1, int(rate * 0.09))
    res = []
    for s in range(0, max(1, len(seg) - need + 1), hop):
        f, c = _yin_frame(seg[s:s + need].astype(np.float64), rate, fmin, fmax, w)
        if f is not None and c >= 0.7:
            res.append((69 + 12 * math.log2(f / 440.0), c))
        elif f is None:
            res.append((None, 0.0))
        else:
            res.append((None, c))
        if len(res) >= 14:
            break
    if not res:
        return None, 0.0
    voiced = [(m, c) for m, c in res if m is not None]
    if not voiced:
        return None, 0.0
    # strongest cluster of voiced frames (within half a semitone)
    best, best_w = None, 0.0
    for m0, _ in voiced:
        grp = [(m, c) for m, c in voiced if abs(m - m0) < 0.5]
        wsum = sum(c for _, c in grp)
        if wsum > best_w:
            best_w, best = wsum, grp
    midi = float(np.median([m for m, _ in best]))
    conf = (len(best) / len(res)) * float(np.mean([c for _, c in best]))
    return midi, float(min(1.0, conf))


# ---------------------------------------------------------------------------------------- chroma

def chroma_key(mono, sr):
    """Krumhansl-Schmuckler key from a pitch-class vector. Returns (root pc, "major"/"minor", corr)."""
    x, rate = decimate_to(mono, sr, 22050)
    n = 8192
    fr = frames_of(x.astype(np.float32), n, n // 2)
    mag = np.abs(np.fft.rfft(fr, axis=1))
    mag = np.sqrt(mag).sum(axis=0)                             # compressed, summed over time
    f = np.fft.rfftfreq(n, 1.0 / rate)
    ok = (f >= 65.0) & (f <= 1000.0)      # overtones above 1 kHz pull the key towards the fifth
    pc = (np.round(12 * np.log2(f[ok] / 440.0)).astype(int) + 9) % 12   # A = 9
    ch = np.zeros(12)
    np.add.at(ch, pc, mag[ok])
    if ch.sum() <= 0 or ch.std() == 0:
        return None, None, 0.0
    best = (-2.0, 0, "major")
    for mode, prof in (("major", _KS_MAJOR), ("minor", _KS_MINOR)):
        for r in range(12):
            c = float(np.corrcoef(ch, np.roll(prof, r))[0, 1])
            if c > best[0]:
                best = (c, r, mode)
    return best[1], best[2], float(max(0.0, best[0]))


def dominant_pitch_class(mono, sr):
    """Pitch class with the most low-register energy (root of a chord or bass note)."""
    x, rate = decimate_to(mono, sr, 11025)
    n = 8192
    fr = frames_of(x.astype(np.float32), n, n // 2)
    mag = np.abs(np.fft.rfft(fr, axis=1)).sum(axis=0)
    f = np.fft.rfftfreq(n, 1.0 / rate)
    ok = (f >= 40.0) & (f <= 400.0)
    if not ok.any() or mag[ok].max() <= 0:
        return None
    return int((np.round(12 * np.log2(f[ok][int(np.argmax(mag[ok]))] / 440.0)) + 9) % 12)


# ----------------------------------------------------------------------------------------- tempo

_BAR_PRIOR = {1: 0.7, 2: 0.85, 3: 0.5, 4: 1.0, 6: 0.5, 8: 1.0, 12: 0.5, 16: 0.9, 24: 0.4, 32: 0.7,
              48: 0.3, 64: 0.4}


def _tempo_prior(bpm):
    return math.exp(-0.5 * (math.log2(bpm / 125.0) / 0.7) ** 2)


def estimate_tempo(mono, sr, length_s):
    """Tempo from onset autocorrelation. Returns (bpm, bars, strength, how) or (None, None, 0, None).

    `strength` is the autocorrelation at one beat (0..1); rhythmic loops reach 0.2 and up. When
    the length is a whole number of bars at a tempo close to the autocorrelation peak (or its
    half or double), that tempo is used, which makes it exact for loops cut on the bar."""
    x, rate = decimate_to(mono, sr, 22050)
    n, hop = 1024, 128
    if len(x) < n * 2:
        return None, None, 0.0, None
    mag = np.abs(np.fft.rfft(frames_of(x.astype(np.float32), n, hop), axis=1))
    lm = np.log1p(30.0 * mag)
    flux = np.maximum(lm[1:] - lm[:-1], 0.0).sum(axis=1)
    flux -= flux.mean()
    if np.allclose(flux, 0):
        return None, None, 0.0, None
    t = len(flux)
    nfft = 1 << int(math.ceil(math.log2(2 * t)))
    ac = np.fft.irfft(np.abs(np.fft.rfft(flux, nfft)) ** 2, nfft)[:t]
    ac = ac / ac[0]
    hop_s = hop / rate
    lags = np.arange(t)

    def ac_at(bpm):
        lag = 60.0 / bpm / hop_s
        if lag >= t - 1:
            return 0.0
        return float(np.interp(lag, lags, ac))

    def score(bpm):
        s, wsum = ac_at(bpm), 1.0
        for m, wt in ((2, 0.5), (4, 0.25)):
            if 60.0 / bpm * m / hop_s < t - 1:
                s += wt * ac_at(bpm / m)
                wsum += wt
        return s / wsum

    grid = np.arange(55.0, 210.01, 0.25)
    sc = np.array([score(b) for b in grid])
    wsc = sc * np.array([_tempo_prior(b) for b in grid])
    i = int(np.argmax(wsc))
    onset_bpm = float(grid[i])
    strength = float(max(0.0, min(1.0, ac_at(onset_bpm))))
    if length_s and length_s > 0.5:
        # loops are usually cut on a bar line: score every whole-bar tempo the length allows by
        # how well the onsets support it, and prefer the usual tempos and bar counts
        top = max(float(sc.max()), 1e-9)
        cands = []
        for bars, prior in _BAR_PRIOR.items():
            b = 240.0 * bars / length_s
            if not (60.0 <= b <= 200.0):
                continue
            sup = max(score(b * (1 + e)) for e in (-0.01, 0.0, 0.01)) / top
            cands.append((prior * _tempo_prior(b) * (0.4 + sup), b, bars, sup))
        if cands:
            _, b, bars, sup = max(cands)
            if top < 0.05 or sup >= BAR_SUPPORT_MIN:                      # little rhythm: the length decides
                return float(b), int(bars), strength, "bars+onset"
    return onset_bpm, None, strength, "onset"


# ------------------------------------------------------------------------------------- the file

def measure_file(path, max_s=MAX_S):
    try:
        info = sf.info(path)
        sr, total, ch = info.samplerate, info.frames, info.channels
        if total <= 0:
            return {"error": "empty file"}
        n_read = int(min(total, sr * max_s))
        x, _ = sf.read(path, frames=n_read, dtype="float32", always_2d=True)
    except Exception as e:                                     # unreadable or unsupported file
        return {"error": f"{type(e).__name__}: {str(e)[:100]}"}
    if len(x) == 0:
        return {"error": "no samples"}
    x = np.nan_to_num(x)
    m = {"sr": int(sr), "ch": int(ch), "frames": int(total), "length_s": round(total / sr, 4),
         "analysed_s": round(len(x) / sr, 3)}
    peak = float(np.abs(x).max())
    m["peak_db"] = round(to_db(peak), 2)
    mono = x.mean(axis=1)
    m["rms_db"] = round(to_db(math.sqrt(float((mono.astype(np.float64) ** 2).mean()))), 2)
    if peak < 1e-5:
        m["silent"] = True
        return m
    m["loudness"] = round(short_term_lufs(x, sr), 2)

    # stereo
    if x.shape[1] >= 2:
        mid = (x[:, 0] + x[:, 1]) * 0.5
        side = (x[:, 0] - x[:, 1]) * 0.5
        em = float(np.sqrt((mid.astype(np.float64) ** 2).mean()))
        es = float(np.sqrt((side.astype(np.float64) ** 2).mean()))
        m["width"] = round(es / (em + es + 1e-12), 3)
        m["stereo"] = "mono" if es < em * 10 ** (-50 / 20) else "stereo"
    else:
        m["width"] = 0.0
        m["stereo"] = "mono"

    # envelope: tail, attack, rise
    blk = max(1, int(sr * 0.005))
    nb = len(mono) // blk
    if nb >= 3:
        env = np.sqrt((mono[:nb * blk].astype(np.float64).reshape(nb, blk) ** 2).mean(axis=1)) + 1e-12
        edb = 20 * np.log10(env)
        pk = int(np.argmax(edb))
        m["attack_s"] = round(pk * blk / sr, 4)
        below = np.nonzero(edb[pk:] < edb[pk] - 40.0)[0]
        if len(below):
            m["tail_s"] = round(float(below[0]) * blk / sr, 3)
        else:
            m["tail_s"] = round((nb - pk) * blk / sr, 3)
            m["tail_open"] = True
        e2 = env ** 2
        third = max(1, nb // 3)
        m["rise"] = round(float(e2[-third:].sum() / (e2[:third].sum() + 1e-18)), 3)
    else:
        m["tail_s"], m["attack_s"], m["rise"] = round(len(mono) / sr, 3), 0.0, 1.0

    # spectrum
    nfft = 2048
    mag = np.abs(np.fft.rfft(frames_of(mono, nfft, nfft // 2), axis=1))
    spec = mag.sum(axis=0)
    freqs = np.fft.rfftfreq(nfft, 1.0 / sr)
    if spec.sum() > 0:
        m["centroid_hz"] = round(float((freqs * spec).sum() / spec.sum()), 1)
        p = (mag ** 2).sum(axis=0)
        tot = p.sum() + 1e-30
        m["low_frac"] = round(float(p[freqs < 150].sum() / tot), 4)
        m["hi_frac"] = round(float(p[freqs > 6000].sum() / tot), 4)
        band = p[(freqs >= 100) & (freqs <= 10000)] + 1e-30
        m["flatness"] = round(float(np.exp(np.log(band).mean()) / band.mean()), 4)
    else:
        m["centroid_hz"], m["low_frac"], m["hi_frac"], m["flatness"] = 0.0, 0.0, 0.0, 1.0

    # pitch, key, tempo
    midi, conf = yin_pitch(mono, sr)
    m["f0_midi"] = None if midi is None else round(midi, 3)
    m["f0_conf"] = round(conf, 3)
    if len(mono) >= 2048:
        r, mode, c = chroma_key(mono, sr)
        m["chroma_root"], m["chroma_mode"], m["chroma_conf"] = r, mode, round(c, 3)
        m["bass_pc"] = dominant_pitch_class(mono, sr)
    else:
        m["chroma_root"], m["chroma_mode"], m["chroma_conf"], m["bass_pc"] = None, None, 0.0, None
    bpm, bars, st, how = estimate_tempo(mono, sr, total / sr)
    m["bpm"] = None if bpm is None else round(bpm, 2)
    m["bpm_bars"], m["bpm_conf"], m["bpm_how"] = bars, round(st, 3), how
    return m


def measure_worker(path):
    """Process-pool entry point: (path, measurements)."""
    try:
        return path, measure_file(path)
    except Exception as e:                                     # a bad file never stops the build
        return path, {"error": f"{type(e).__name__}: {str(e)[:100]}"}


def lower_priority():
    """Run pool workers below normal priority so the machine stays responsive."""
    try:
        import psutil
        p = psutil.Process(os.getpid())
        p.nice(psutil.BELOW_NORMAL_PRIORITY_CLASS if os.name == "nt" else 10)
    except Exception:
        pass
