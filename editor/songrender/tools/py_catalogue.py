"""Render every catalogue part of the riddim recipes with the Python tool, for the Rust parity check
(`examples/catalogue_parity.rs`).

    python -I editor/songrender/tools/py_catalogue.py <out folder> [bpm]

<out>/cases.json lists the cases: label, part, seed, instrument, note, beats. <out>/<label>.npy is the
Python audio of each (float32, 2 x frames), made as `daw.edit.render_synth` makes it: the instrument
the seed picks, the note plus the catalogue transpose through the plugin, held `beats` beats, one
second of tail, times the catalogue gain. A drum piece (`drums.<piece>`) is rendered the same way;
`resample synth` in Python takes no drum piece, so this is the reference for the Rust extension.
The stem cache is skipped (MUSIC_NO_CACHE), so every case is a fresh plugin render.
"""
from __future__ import annotations

import json
import os
import random
import sys
import time
import tomllib
from pathlib import Path

os.environ["MUSIC_NO_CACHE"] = "1"
REPO = Path(__file__).resolve().parents[3]
MUSIC = REPO / "tools" / "music"
sys.path.insert(0, str(MUSIC))

import numpy as np  # noqa: E402

import engine  # noqa: E402
from daw import fx as fxm  # noqa: E402
from framework import sound  # noqa: E402

CATALOGUE_PARTS = ("piano", "strings", "choir", "bells")
DRUM_PIECES = ("kick", "snare", "hat_closed", "hat_open", "perc")


def spec_for(recipes, part, seed):
    rng = random.Random(seed)
    if part.startswith("drums."):
        return sound.drum_specs(recipes, rng)[part[6:]]
    return sound.catalogue_spec(part, "", recipes, rng)


def seeds_for(recipes, part):
    """One seed per instrument the part can pick, the lowest seed that picks it."""
    found = {}
    for seed in range(1, 400):
        spec = spec_for(recipes, part, seed)
        found.setdefault(spec["catalogue_name"], seed)
    return found


def render(spec, part, note, beats, bpm):
    hold = beats * 60.0 / bpm
    k = int(note + spec.get("transpose", 0))
    ev = [(bytes([0x90, k, 100]), 0.0), (bytes([0x80, k, 0]), hold)]
    y = np.asarray(engine.plugin_render(spec, ev, hold + 1.0), np.float32)
    if y.ndim == 1:
        y = np.vstack([y, y])
    return (y[:2] * float(fxm.db2a(spec.get("gain_db", 0.0)))).astype(np.float32)


def main():
    if len(sys.argv) < 2:
        print(__doc__)
        return 2
    out = Path(sys.argv[1])
    out.mkdir(parents=True, exist_ok=True)
    bpm = float(sys.argv[2]) if len(sys.argv) > 2 else 120.0
    recipes = tomllib.loads((MUSIC / "framework" / "recipes" / "riddim.toml").read_text(encoding="utf-8"))
    cases = []
    for part in CATALOGUE_PARTS:
        for name, seed in seeds_for(recipes, part).items():
            spec = spec_for(recipes, part, seed)
            test = int(spec["test_note"])
            cases.append(dict(part=part, seed=seed, instrument=name, note=test, beats=1.0))
            if spec.get("pitched"):
                cases.append(dict(part=part, seed=seed, instrument=name, note=test + 7, beats=2.0))
    for piece in DRUM_PIECES:
        part = f"drums.{piece}"
        for name, seed in seeds_for(recipes, part).items():
            spec = spec_for(recipes, part, seed)
            cases.append(dict(part=part, seed=seed, instrument=name, note=int(spec["note"]), beats=1.0))
    for c in cases:
        c["label"] = f"{c['part'].replace('.', '_')}_{c['instrument']}_n{c['note']}_b{c['beats']:g}"
        spec = spec_for(recipes, c["part"], c["seed"])
        t = time.time()
        y = render(spec, c["part"], c["note"], c["beats"], bpm)
        np.save(out / f"{c['label']}.npy", y)
        c["gain_db"] = spec.get("gain_db", 0.0)
        c["transpose"] = spec.get("transpose", 0)
        c["pitched"] = bool(spec.get("pitched"))
        c["seconds"] = round(time.time() - t, 2)
        print(f"{c['label']:48s} {y.shape[1]:7d} frames  {c['seconds']:5.1f} s", flush=True)
    (out / "cases.json").write_text(json.dumps({"bpm": bpm, "cases": cases}, indent=1), encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
