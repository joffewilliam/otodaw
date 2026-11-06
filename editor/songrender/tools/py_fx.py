"""Record every effect of a song as the Python renderer runs it: each device's input and output
in the song's render, so the Rust devices can be measured one at a time on the same audio
(examples/fx_parity.rs).

    python editor/songrender/tools/py_fx.py <song.toml> <out folder>

<out>/<track>/in.wav (the chain input), <track>/<i>.wav (the output of effect i, 1-based; the
input of effect i+1), float32, trimmed to the frames where the chain sounds: index.json lists
{track, kind, fx: [spec...], first frame, frames}.
"""
from __future__ import annotations

import json
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(REPO / "tools" / "music"))

import numpy as np  # noqa: E402
import soundfile as sf  # noqa: E402

import daw.fx as fxm  # noqa: E402
import daw.render as rd  # noqa: E402
from daw.song import Song  # noqa: E402


def main():
    song = Song.load(sys.argv[1])
    out = Path(sys.argv[2])
    out.mkdir(parents=True, exist_ok=True)
    r = rd.Renderer(song, disk_cache=False)
    current = []
    taken = {}
    orig_chain_out = rd.Renderer._chain_out
    orig_run = fxm.run_chain

    def chain_out(self, name, win):
        current.append(name)
        try:
            return orig_chain_out(self, name, win)
        finally:
            current.pop()

    def run_chain(specs, x, ctx_for):
        name = current[-1]
        steps = [x]
        for i, s in enumerate(specs):
            e = fxm.parse(s)
            y = e.process(x, ctx_for(i, e))
            if not np.isfinite(y).all():
                y = np.nan_to_num(y, nan=0.0, posinf=0.0, neginf=0.0)
            x = y.astype(np.float32, copy=False)
            steps.append(x)
        if specs and name not in taken:
            taken[name] = steps
        return x

    rd.Renderer._chain_out = chain_out
    fxm.run_chain = run_chain
    r.render(None, stems=False, master=False, levels=False)
    index = []
    for name, steps in taken.items():
        t = song.track(name)
        loud = np.zeros(steps[0].shape[1], bool)
        for s in steps:
            loud |= np.abs(s).max(axis=0) > 1e-7
        nz = np.nonzero(loud)[0]
        if len(nz) == 0:
            continue
        # keep 1 s before the first sound: before it every step is silent, so the devices start
        # from the same (empty) state as in the song
        a, b = max(0, int(nz[0]) - 48000), int(nz[-1]) + 1
        if any(s.split()[0] == "chorus" for s in t.fx):
            a = 0  # the chorus LFO runs from the window start
        d = out / name
        d.mkdir(parents=True, exist_ok=True)
        sf.write(str(d / "in.wav"), steps[0][:, a:b].T, 48000, subtype="FLOAT")
        for i, s in enumerate(steps[1:], 1):
            sf.write(str(d / f"{i}.wav"), s[:, a:b].T, 48000, subtype="FLOAT")
        index.append({"track": name, "kind": t.kind, "fx": list(t.fx), "first": a, "frames": b - a})
    (out / "index.json").write_text(json.dumps(index, indent=1))
    print(f"{len(index)} chains, {sum(len(i['fx']) for i in index)} effects")


if __name__ == "__main__":
    main()
