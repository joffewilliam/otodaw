"""Make variants of riddim_01 that reach the branches of `measure` the whole song does not, and run
the Python `measure` on bar ranges of each (py_measure.py), so the Rust port can be compared
(`examples/measure_parity.rs`, one folder per variant).

    python -I editor/songrender/tools/measure_fixtures.py <out folder> [variant ...]

<out>/<variant>/song.toml and, from py_measure, <out>/<variant>/pm/... (samples, lines.txt, the render).

Variants:
  nogenre    a small song (tone.wav clips) with no genre: the reference-map and genre checks are skipped.
  deephouse  the same song with a genre that has a genre file and no reference section map.
  cmajor     the song key changed to C major: samples read out of key.
  hot        the mixbus 9 dB louder: the mix arrives hot, tracks peak over 0 dBFS, the clipper cuts.
  thin       only kick, hat and vox clips: too few layers, no bass slices, no fills, repeated drops.
"""
from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[3]
SRC = REPO / "tools" / "music" / "songs" / "riddim_01.song.toml"
PM = Path(__file__).resolve().parent / "py_measure.py"

# variant -> (song text change, bar ranges)
RANGES = {"nogenre": ["1-8"], "deephouse": ["1-8"], "cmajor": ["11-26"], "hot": ["31-46"], "thin": ["27-46", "47-54"]}


def keep_clips(text: str, keep: set[str]) -> str:
    parts = re.split(r"(?m)^(?=\[\[clips\]\])", text)
    out = [parts[0]]
    for p in parts[1:]:
        m = re.search(r'(?m)^track = "([^"]+)"', p)
        if m and m.group(1) in keep:
            out.append(p)
        elif not p.startswith("[[clips]]"):
            out.append(p)
        else:
            # a clip block of another track: drop it, keep anything after it that is not a clip block
            tail = re.search(r"(?m)^\[\[(?!clips)", p)
            if tail:
                out.append(p[tail.start():])
    return "".join(out)


SMALL = """[song]
name = "small"
{genre}bpm = 124.0
key = "C minor"
bars = 8
sections = [{{ name = "intro", bars = [1, 4] }}, {{ name = "drop", bars = [5, 8] }}]

[samples.k]
from = "tone.wav"

[samples.h]
from = "click.wav"

[[tracks]]
name = "kick"

[[tracks]]
name = "hat"

[[clips]]
track = "kick"
bars = [1, 8]
sample = "k"
loop = true

[[clips]]
track = "hat"
bars = [3, 8]
sample = "h"
loop = true
"""


def write_samples(d: Path) -> None:
    """tone.wav: a 1 s decaying 55 Hz tone; click.wav: 0.25 s of decaying noise."""
    import numpy as np
    import soundfile as sf

    t = np.arange(48000) / 48000
    tone = 0.7 * np.exp(-t * 3.0) * np.sin(2 * np.pi * 55 * t)
    rng = np.random.default_rng(3)
    c = np.arange(12000) / 48000
    click = 0.4 * np.exp(-c * 30.0) * rng.standard_normal(12000)
    sf.write(str(d / "tone.wav"), np.stack([tone, tone], 1).astype("float32"), 48000, subtype="FLOAT")
    sf.write(str(d / "click.wav"), np.stack([click, click * 0.8], 1).astype("float32"), 48000, subtype="FLOAT")


def make(variant: str, text: str) -> str:
    if variant == "nogenre":
        return SMALL.format(genre="")
    if variant == "deephouse":
        return SMALL.format(genre='genre = "deep_house"\n')
    if variant == "cmajor":
        return text.replace('key = "D# minor"', 'key = "C major"')
    if variant == "hot":
        return text.replace('name = "mixbus"\nkind = "group"\n', 'name = "mixbus"\nkind = "group"\nvolume_db = 9.0\n')
    if variant == "thin":
        return keep_clips(text, {"kick", "hat", "vox"})
    raise SystemExit(f"no variant {variant}")


def main():
    if len(sys.argv) < 2:
        print(__doc__)
        return 2
    out = Path(sys.argv[1])
    for v in sys.argv[2:] or list(RANGES):
        d = out / v
        d.mkdir(parents=True, exist_ok=True)
        text = SRC.read_text(encoding="utf-8")
        new = make(v, text)
        assert new != text, f"{v}: the change did not apply"
        if v in ("nogenre", "deephouse"):
            write_samples(d)
        (d / "song.toml").write_text(new, encoding="utf-8", newline="")
        print(f"== {v}", flush=True)
        subprocess.run([sys.executable, "-I", str(PM), str(d / "song.toml"), str(d / "pm"), *RANGES[v]], check=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
