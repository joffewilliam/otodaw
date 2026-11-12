"""Find the tempo of a track and where bar 1 starts, from the audio alone.

    python grid.py <audio file> [...]

Tempo is searched from 110 to 180 BPM. The start of bar 1 is the beat that carries the most low-end hits.
That is right for half-time drums (kick on 1, snare on 3). With a kick on every beat the bar start is a guess."""
import sys

import numpy as np
import soundfile as sf
import librosa

SR, HOP = 22050, 256


def _beat_profile(env, t, period, steps):
    idx = np.minimum((((t / period) % 1.0) * steps).astype(int), steps - 1)
    return np.bincount(idx, weights=env, minlength=steps) / np.maximum(np.bincount(idx, minlength=steps), 1)


def find_grid(mono, sr, lo=110.0, hi=180.0):
    """Returns (bpm, seconds from the start of the audio to the start of bar 1)."""
    m = np.asarray(mono, dtype=np.float32)
    if sr != SR:
        m = librosa.resample(m, orig_sr=sr, target_sr=SR)
    env = librosa.onset.onset_strength(y=m, sr=SR, hop_length=HOP, aggregate=np.median)
    env = env - env.mean()
    t = np.arange(len(env)) * HOP / SR

    def score(bpm):
        prof = _beat_profile(env, t, 60.0 / bpm, 16)
        return prof.max() - np.median(prof)

    coarse = np.arange(lo, hi + 0.01, 0.25)
    b0 = coarse[int(np.argmax([score(b) for b in coarse]))]
    # exact tempo: how well the hits line up over the whole track at the beat, the eighth and the sixteenth note
    w = np.maximum(env, 0)

    def lined_up(bpm):
        return sum(abs(np.sum(w * np.exp(2j * np.pi * h * t * bpm / 60.0))) for h in (1, 2, 4))

    fine = np.arange(b0 - 0.6, b0 + 0.6, 0.005)
    sc = np.array([lined_up(b) for b in fine])
    bpm = float(fine[int(np.argmax(sc))])
    # nearly every produced track has a whole-number tempo: take it when it fits about as well
    if abs(bpm - round(bpm)) < 0.3 and lined_up(round(bpm)) >= 0.9 * sc.max():
        bpm = float(round(bpm))
    period = 60.0 / bpm
    prof = _beat_profile(env, t, period, 64)
    phase = int(np.argmax(prof)) / 64 * period - HOP / SR      # the onset peak lags the hit by about one frame
    S = np.abs(librosa.stft(m, n_fft=1024, hop_length=HOP)) ** 2
    f = librosa.fft_frequencies(sr=SR, n_fft=1024)
    low = np.log1p(1e4 * S[f < 120].sum(0))
    low_on = np.maximum(np.diff(low, prepend=low[0]), 0)
    tt = np.arange(len(low_on)) * HOP / SR
    k = np.floor((tt - phase) / period + 0.25).astype(int)
    near = np.abs((tt - phase) - k * period) < 0.06
    beat = int(np.argmax([low_on[near & (k % 4 == j)].sum() for j in range(4)]))
    return bpm, float((phase + beat * period) % (4 * period))


if __name__ == "__main__":
    for path in sys.argv[1:]:
        y, sr = sf.read(path, always_2d=True)
        bpm, offset = find_grid(y.mean(axis=1), sr)
        print(f"{path}: {bpm:g} BPM, bar 1 at {offset:.3f} s")
