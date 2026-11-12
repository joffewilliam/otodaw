"""Cut real sounds and drops into ../real_audio for hear.py. The audio stays local (the folder is git-ignored).

    python make_real.py <config.json>

config.json: [{"name", "kind": "bass sound" | "drop", "path", "bpm" (left out for a drop: found from the audio),
               "bars": [first, last] (left out for a drop: the first 8 of its loudest 16), "note"}]"""
import json
import os
import sys

import numpy as np
import soundfile as sf

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(os.path.dirname(HERE), "hear"))
import grid  # noqa: E402
import reference  # noqa: E402

LIB = os.path.join(os.path.dirname(HERE), "real_audio")
os.makedirs(LIB, exist_ok=True)
index = {}
for e in json.load(open(sys.argv[1], encoding="utf-8")):
    y, sr = sf.read(e["path"], always_2d=True)
    bpm, offset = e.get("bpm"), 0.0
    if bpm is None:
        bpm, offset = grid.find_grid(y.mean(axis=1), sr)
    if "bars" in e:
        a, b = e["bars"]
    else:
        a, _ = reference.loudest_bars(y, sr, bpm, offset)
        b = a + 7
    bar = 4 * 60.0 / bpm * sr
    i0 = int(round(offset * sr + (a - 1) * bar))
    seg = y[i0:i0 + int(round((b - a + 1) * bar))]
    seg = seg / max(1.0, np.max(np.abs(seg)) / 0.98)
    name = e["name"]
    sf.write(os.path.join(LIB, name.replace(" ", "_") + ".wav"), seg, sr, subtype="PCM_24")
    index[name] = {"file": name.replace(" ", "_") + ".wav", "kind": e["kind"], "bpm": bpm, "bars": b - a + 1, "note": e.get("note", "")}
    print(f"{name}: {bpm:g} BPM, bars {a}-{b}")
with open(os.path.join(LIB, "index.json"), "w", encoding="utf-8") as fh:
    json.dump(index, fh, indent=1)
print("wrote", os.path.join(LIB, "index.json"))
