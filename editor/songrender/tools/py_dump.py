"""Render a song with the Python renderer (tools/music/daw/render.py) and write what the Rust
renderer is compared with: the master, the mix before the master, every track's post-fader stem,
the figures, the render times, and every built sample (float32 WAV, root note, slices), so the
Rust side can render the same song from the same samples.

    python editor/songrender/tools/py_dump.py <song.toml> <out folder> [--bars 1-8] [--no-samples]
                                              [--retouch <track>]

<out>/master.wav, premaster.wav, stems/<track>.wav (float32), report.json, samples/<name>.wav
and samples.json ({name: {"slices": [[a, b]...], "root": midi or null}} for every sample and
every sliced name that clips use). --retouch <track> also times a second render after changing
that track's volume by -1 dB, with the first render's cache (the one-track change re-render).
"""
from __future__ import annotations

import argparse
import json
import sys
import time
from pathlib import Path

REPO = Path(__file__).resolve().parents[3]
MUSIC = REPO / "tools" / "music"
sys.path.insert(0, str(MUSIC))

import numpy as np  # noqa: E402
import soundfile as sf  # noqa: E402

from daw.render import Renderer  # noqa: E402
from daw.song import Song  # noqa: E402


def wav(path: Path, x):
    path.parent.mkdir(parents=True, exist_ok=True)
    sf.write(str(path), np.asarray(x, np.float32).T, 48000, subtype="FLOAT")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("song")
    ap.add_argument("out")
    ap.add_argument("--bars")
    ap.add_argument("--no-samples", action="store_true")
    ap.add_argument("--retouch")
    a = ap.parse_args()
    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    song = Song.load(a.song)
    bars = tuple(int(v) for v in a.bars.split("-")) if a.bars else None
    r = Renderer(song, disk_cache=False)
    rep = {}
    # build every sample first (from the edit cache on disk when it has them), so the render time
    # below is the render alone, as on the Rust side, which loads these files
    t0 = time.time()
    names = list(song.samples)
    used = sorted({c.sample for c in song.clips})
    info = {}
    for n in names:
        r.editor.get(n)
    rep["samples_s"] = time.time() - t0
    if not a.no_samples:
        for n in names:
            s = r.editor.get(n)
            wav(out / "samples" / f"{n}.wav", s.x)
            info[n] = {"slices": [[int(p), int(q)] for p, q in s.slices], "root": None}
        for n in sorted(set(names) | set(used)):
            try:
                root = r.editor.root(n)
            except Exception as e:  # a slice past the end and so on: the render fails the same way
                root = None
                info.setdefault(n, {})["error"] = str(e)
            info.setdefault(n, {"slices": []})["root"] = None if root is None else float(root)
        (out / "samples.json").write_text(json.dumps(info, indent=1), encoding="utf-8")
    t0 = time.time()
    res = r.render(bars, stems=True)
    rep["render_s"] = time.time() - t0
    m = res.master
    rep.update(first=res.first_bar, last=res.last_bar, frames=int(res.audio.shape[1]), premaster_lufs=res.premaster_lufs,
               premaster_peak=res.premaster_peak, lufs=res.lufs, true_peak=res.true_peak,
               master={k: (float(v) if not isinstance(v, int) else v) for k, v in m.items()}, bars=res.bars)
    wav(out / "master.wav", res.audio)
    wav(out / "premaster.wav", res.premaster)
    for k, v in res.stems.items():
        wav(out / "stems" / f"{k}.wav", v)
    if a.retouch:
        t = song.track(a.retouch)
        song.set_track(a.retouch, volume_db=t.volume_db - 1.0)       # in place; cache keys follow it
        t0 = time.time()
        r.render(bars, stems=False)
        rep["retouch_s"] = time.time() - t0
    (out / "report.json").write_text(json.dumps(rep, indent=1, default=float), encoding="utf-8")
    print(json.dumps({k: v for k, v in rep.items() if k != "bars"}, default=float))


if __name__ == "__main__":
    main()
