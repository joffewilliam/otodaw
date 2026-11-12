import json
import os
import sys

import numpy as np

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "hear"))
import synth  # noqa: E402
from match import mel_loss  # noqa: E402

ADMIN = os.path.dirname(os.path.abspath(__file__))
INDEX = json.load(open(os.path.join(ADMIN, "index.json")))
KEYS = list(synth.SCHEMA)
LOG_KEYS = {"cutoff_lo", "cutoff_hi"}


def decode(x):
    """Map a vector in [0,1]^n to a parameter dict."""
    p = {}
    for v, k in zip(x, KEYS):
        kind, dom, _, _ = synth.SCHEMA[k]
        v = float(min(max(v, 0.0), 1.0))
        if kind == "choice":
            p[k] = dom[min(int(v * len(dom)), len(dom) - 1)]
        elif kind == "int":
            p[k] = int(round(dom[0] + v * (dom[1] - dom[0])))
        elif k in LOG_KEYS:
            p[k] = float(dom[0] * (dom[1] / dom[0]) ** v)
        else:
            p[k] = float(dom[0] + v * (dom[1] - dom[0]))
    return p


def active_keys(t):
    """Parameters that change the target's sound."""
    keys = [k for k in KEYS]
    if t["osc"] != "fm":
        keys = [k for k in keys if not k.startswith("fm_")]
    if t["unison"] == 1:
        keys.remove("detune_cents")
    if t["vowel_amount"] == 0:
        keys = [k for k in keys if k not in ("vowel_a", "vowel_b")]
    if t["cutoff_lo"] == t["cutoff_hi"] and t["vowel_amount"] == 0 and t.get("fm_index_lfo", 0) == 0:
        keys = [k for k in keys if k not in ("lfo_rate", "lfo_shape")]
    return keys


def params_right(t, a):
    """Count of active parameters an attempt got right: choices equal, numbers
    within 10% of the range (cutoffs within a third of an octave)."""
    keys = active_keys(t)
    right = []
    for k in keys:
        kind, dom, _, _ = synth.SCHEMA[k]
        if kind == "choice":
            ok = a[k] == t[k]
        elif kind == "int":
            ok = a[k] == t[k]
        elif k in LOG_KEYS:
            ok = abs(np.log2(a[k] / t[k])) <= 1 / 3
        else:
            ok = abs(a[k] - t[k]) <= 0.1 * (dom[1] - dom[0])
        if ok:
            right.append(k)
    return right, keys
