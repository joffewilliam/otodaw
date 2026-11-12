"""Matching without an agent: the default patch, random guesses, and an optimizer
that renders many attempts and keeps what lowers the spectral distance."""
import json
import os
import sys
import time

import numpy as np
from scipy.optimize import differential_evolution

from common import ADMIN, INDEX, KEYS, decode, mel_loss, params_right, synth

name = sys.argv[1]
target_p = INDEX["targets"][name]
target = synth.render(target_p)
out = {"target": name}

import librosa  # noqa: E402
_FB = {n: librosa.filters.mel(sr=synth.SR, n_fft=n, n_mels=80) for n in (512, 2048, 8192)}


def _logmel(y, n):
    S = np.abs(librosa.stft(y.astype(float), n_fft=n, hop_length=n // 4)) ** 2
    return np.log(_FB[n] @ S + 1e-6)


_T = {n: _logmel(target, n) for n in _FB}
_slow = mel_loss


def mel_loss(_, y):  # same number as match.mel_loss, with the target cached
    return float(np.mean([np.mean(np.abs(_T[n] - _logmel(y, n))) for n in _FB]))


_y = synth.render(synth.default_params())
assert abs(mel_loss(target, _y) - _slow(target, _y)) < 1e-4, (mel_loss(target, _y), _slow(target, _y))

out["default_loss"] = mel_loss(target, synth.render(synth.default_params()))

rng = np.random.default_rng(7)
best12 = []
for rep in range(10):
    best12.append(min(mel_loss(target, synth.render(decode(rng.random(len(KEYS))))) for _ in range(12)))
out["random12_loss_mean"] = float(np.mean(best12))
out["random12_loss_min"] = float(np.min(best12))

for label, maxiter in (("opt300", 5), ("opt2000", 24)):
    evals = [0]

    def f(x):
        evals[0] += 1
        return mel_loss(target, synth.render(decode(x)))

    t = time.time()
    res = differential_evolution(f, [(0, 1)] * len(KEYS), popsize=3, maxiter=maxiter, tol=0, polish=False,
                                 init="sobol", seed=11, mutation=(0.4, 1.0), recombination=0.7)
    p = decode(res.x)
    right, keys = params_right(target_p, p)
    out[label] = {"loss": float(res.fun), "evals": evals[0], "seconds": time.time() - t, "params": p,
                  "right": right, "of": len(keys)}
    json.dump(out, open(os.path.join(ADMIN, f"baseline_{name}.json"), "w"), indent=1)
    print(label, res.fun, evals[0], f"{time.time() - t:.0f}s", f"{len(right)}/{len(keys)}", flush=True)
json.dump(out, open(os.path.join(ADMIN, f"baseline_{name}.json"), "w"), indent=1)
print("done", json.dumps({k: v for k, v in out.items() if not isinstance(v, dict)}))
