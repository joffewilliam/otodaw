"""Sound-matching test: how well can an agent match a sound it can't hear?

A hidden bass sound is rendered with the small synth in ../hear/synth.py. A test
agent runs ../hear/match.py with its trial id, gets 12 attempts, and sees one kind
of feedback per trial: `levels` (what otodaw's levels prints today), `mel` (a plain
spectrogram), `describe` (a written description), or `describe+figure`.

1. python setup.py                 creates ../hear_private/<trial>.bin and index.json
2. give each test agent one trial id and the path of ../hear/match.py; the agent
   must not read any file except images the tool prints
3. python baseline.py <target>     default patch, random guesses, and a search with no agent
4. python score.py trial=N ...     N is the attempt each agent chose
5. python page.py <folder>         results page with audio

Needs the packages in ../requirements.txt. This file is not shown to test agents."""
import json
import os
import random
import sys
import zlib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "hear"))
import synth  # noqa: E402

PRIV = os.path.join(ROOT, "hear_private")
os.makedirs(PRIV, exist_ok=True)

TARGETS = {
    "wobble": dict(osc="saw", note=33, unison=3, detune_cents=18, sub=0.5, cutoff_lo=180, cutoff_hi=2600,
                   resonance=0.45, lfo_rate="1/8T", lfo_shape="sine", vowel_amount=0.0, drive_db=12),
    "growl": dict(osc="fm", note=31, fm_ratio=2.0, fm_index=5.0, fm_index_lfo=0.7, unison=1, sub=0.3,
                  cutoff_lo=400, cutoff_hi=6000, resonance=0.15, lfo_rate="1/16", lfo_shape="saw_down",
                  vowel_a="o", vowel_b="e", vowel_amount=0.7, drive_db=20),
    "talk": dict(osc="square", note=36, unison=1, sub=0.0, cutoff_lo=500, cutoff_hi=1800, resonance=0.7,
                 lfo_rate="1/4T", lfo_shape="square", vowel_a="u", vowel_b="a", vowel_amount=0.5, drive_db=5),
}
CONDITIONS = ["levels", "mel", "describe", "describe+figure"]

rng = random.Random(20261112)
ids = rng.sample([f"{a}{b}" for a in "bcdfghjkmnpqrstvwxz" for b in "23456789"], len(TARGETS) * len(CONDITIONS))
index = {}
i = 0
for tname, tparams in TARGETS.items():
    full = synth.validate({**synth.default_params(), **tparams})
    for cond in CONDITIONS:
        tid = ids[i]; i += 1
        with open(os.path.join(PRIV, tid + ".bin"), "wb") as fh:
            fh.write(zlib.compress(json.dumps({"target": full, "condition": cond, "name": tname}).encode()))
        index[tid] = {"target": tname, "condition": cond}
json.dump({"index": index, "targets": {k: synth.validate({**synth.default_params(), **v}) for k, v in TARGETS.items()}},
          open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "index.json"), "w"), indent=1)
for tid, v in index.items():
    print(tid, v)
