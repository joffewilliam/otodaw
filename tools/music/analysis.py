"""Shared audio measurements: pitch (YIN), loudness, true peak."""
import numpy as np
import pyloudnorm
from scipy.signal import resample_poly


def mono(x):
    x = np.asarray(x, dtype=np.float64)
    if x.ndim == 2:
        return x.mean(axis=0) if x.shape[0] <= 8 else x.mean(axis=1)
    return x


def yin_pitch(x, sr, fmin=25.0, fmax=4200.0, start=0.08, length=0.35, threshold=0.12):
    """Fundamental frequency in Hz of a held note (YIN with parabolic interpolation), or None."""
    x = mono(x)
    on = np.flatnonzero(np.abs(x) > 0.1 * np.max(np.abs(x)) + 1e-12)
    a = (on[0] if len(on) else 0) + int(start * sr)
    seg = x[a:a + int(length * sr)]
    if len(seg) < 2048 or np.max(np.abs(seg)) < 1e-5:
        return None
    seg = seg - seg.mean()
    tau_max = min(int(sr / fmin), len(seg) // 2)
    tau_min = max(2, int(sr / fmax))
    w = len(seg) - tau_max
    # YIN difference d(tau) = sum_{j<w} (x_j - x_{j+tau})^2, windowed correlation via FFT
    n = 1 << int(np.ceil(np.log2(len(seg) * 2)))
    acf = np.fft.irfft(np.conj(np.fft.rfft(seg[:w], n)) * np.fft.rfft(seg, n), n)[:tau_max + 1]
    cs = np.concatenate([[0.0], np.cumsum(seg ** 2)])
    e0 = cs[w] - cs[0]
    taus = np.arange(tau_max + 1)
    et = cs[taus + w] - cs[taus]
    d = e0 + et - 2 * acf
    d[0] = 0
    cmnd = np.ones_like(d)
    cmnd[1:] = d[1:] * np.arange(1, len(d)) / np.maximum(np.cumsum(d[1:]), 1e-12)
    tau = None
    for t in range(tau_min, tau_max - 1):
        if cmnd[t] < threshold:
            while t + 1 < tau_max and cmnd[t + 1] < cmnd[t]:
                t += 1
            tau = t
            break
    if tau is None:
        tau = tau_min + int(np.argmin(cmnd[tau_min:tau_max]))
        if cmnd[tau] > 0.4:
            return None
    if 1 <= tau < len(cmnd) - 1:
        y0, y1, y2 = cmnd[tau - 1], cmnd[tau], cmnd[tau + 1]
        den = y0 - 2 * y1 + y2
        tau = tau + (0.5 * (y0 - y2) / den if abs(den) > 1e-12 else 0)
    return sr / tau


def cents(f, midi_note):
    ref = 440.0 * 2 ** ((midi_note - 69) / 12)
    return 1200 * np.log2(f / ref)


def lufs(x, sr):
    """Integrated loudness (ITU-R BS.1770-4). x: (channels, samples)."""
    return pyloudnorm.Meter(sr).integrated_loudness(np.asarray(x, dtype=np.float64).T)


def oversampled_peaks(x, oversample=4, parts=8, pad=256):
    """Per input sample: the largest |x| over the channels and the oversample sub-samples of x
    upsampled with resample_poly. Runs in overlapping time slices on threads; each slice keeps pad
    input samples of context on both sides, so the numbers equal one resample_poly call on the
    whole signal (checked bit for bit). x: (channels, samples), any float dtype."""
    from concurrent.futures import ThreadPoolExecutor
    x = np.atleast_2d(x)
    n = x.shape[1]
    step = -(-n // parts)
    jobs = [(c, s0, min(n, s0 + step)) for c in range(x.shape[0]) for s0 in range(0, n, step)]

    def run(job):
        c, s0, e = job
        a, b = max(0, s0 - pad), min(n, e + pad)
        up = np.abs(resample_poly(x[c, a:b], oversample, 1))
        return c, s0, up[oversample * (s0 - a): oversample * (e - a)].reshape(e - s0, oversample).max(axis=1)

    out = np.zeros(n, dtype=x.dtype)
    with ThreadPoolExecutor(max_workers=min(len(jobs), 16)) as ex:
        for c, s0, pk in ex.map(run, jobs):
            np.maximum(out[s0:s0 + len(pk)], pk, out=out[s0:s0 + len(pk)])
    return out


def true_peak_db(x, oversample=4):
    """True peak in dBTP by 4x oversampling (BS.1770 style)."""
    x = np.atleast_2d(np.asarray(x, dtype=np.float64))
    p = max(float(oversampled_peaks(x, oversample).max()), np.max(np.abs(x)))
    return 20 * np.log10(max(p, 1e-12))


# ---------------------------------------------------------------- short-window loudness (spike checks)
BLOCK_S = 0.1   # 100 ms blocks: 400 ms momentary windows and 3 s short-term windows step by one block


def _block_mean(power, sr, block_s=BLOCK_S):
    """Per-sample power (samples,) -> mean power of each whole block."""
    n = int(round(block_s * sr))
    k = len(power) // n
    return power[: k * n].reshape(k, n).mean(axis=1)


def k_blocks(x, sr, block_s=BLOCK_S):
    """K-weighted power per block, summed over channels (BS.1770 channel weight 1 for L and R).
    x: (channels, samples). The loudness of any run of blocks is -0.691 + 10 log10(mean of them)."""
    x = np.atleast_2d(np.asarray(x, dtype=np.float64))
    meter = pyloudnorm.Meter(sr)
    p = np.zeros(x.shape[1])
    for ch in x:
        y = ch
        for stage in meter._filters.values():
            y = stage.apply_filter(y)
        p += y * y
    return _block_mean(p, sr, block_s)


def band_blocks(x, sr, lo=2000.0, hi=6000.0, block_s=BLOCK_S):
    """Power per block in the lo..hi band (4th-order Butterworth band-pass), summed over channels."""
    from scipy.signal import butter, sosfilt
    x = np.atleast_2d(np.asarray(x, dtype=np.float64))
    sos = butter(4, [lo, hi], btype="bandpass", fs=sr, output="sos")
    p = np.zeros(x.shape[1])
    for ch in x:
        y = sosfilt(sos, ch)
        p += y * y
    return _block_mean(p, sr, block_s)


def window_mean(blocks, nblocks):
    """Mean of each run of nblocks consecutive blocks; entry i covers blocks i .. i+nblocks-1."""
    c = np.concatenate([[0.0], np.cumsum(blocks)])
    return (c[nblocks:] - c[:-nblocks]) / nblocks


def lu(power):
    """K-weighted mean power -> LUFS."""
    return -0.691 + 10 * np.log10(np.maximum(power, 1e-20))


def loudness_range(short_term_lufs):
    """EBU Tech 3342 loudness range of short-term (3 s) values: absolute gate -70 LUFS, relative gate
    20 LU under the power mean of the rest, then the 95th minus the 10th percentile.
    Returns (range, p10, p95)."""
    s = np.asarray(short_term_lufs)
    s = s[s > -70]
    if not len(s):
        return 0.0, -70.0, -70.0
    gate = lu(np.mean(10 ** ((s + 0.691) / 10))) - 20
    s = s[s > gate]
    p10, p95 = np.percentile(s, 10), np.percentile(s, 95)
    return float(p95 - p10), float(p10), float(p95)
