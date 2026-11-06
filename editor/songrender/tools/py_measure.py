"""Run the Python `measure` on bar ranges of a song and write what it measured, so the Rust port
(`examples/measure_parity.rs`) can run on the same render and be compared line by line.

    python -I editor/songrender/tools/py_measure.py <song.toml> <out folder> <first-last | section>...

<out>/samples.json and <out>/samples/<name>.wav: every sample built (float32), with its slices, its
root note and its chroma key.
<out>/<first>-<last>/lines.txt: the report lines of daw.measure. In the same folder the render it
measured, in py_dump's layout: master.wav, premaster.wav, stems/<track>.wav and report.json.
"""
from __future__ import annotations

import json
import sys
import time
from pathlib import Path

REPO = Path(__file__).resolve().parents[3]
MUSIC = REPO / "tools" / "music"
sys.path.insert(0, str(MUSIC))

import numpy as np  # noqa: E402
import soundfile as sf  # noqa: E402

from daw import measure as M  # noqa: E402
from daw.render import Renderer  # noqa: E402
from daw.song import Song  # noqa: E402


def wav(path: Path, x):
    path.parent.mkdir(parents=True, exist_ok=True)
    sf.write(str(path), np.asarray(x, np.float32).T, 48000, subtype="FLOAT")


def main():
    if len(sys.argv) < 4:
        print(__doc__)
        return 2
    song = Song.load(sys.argv[1])
    out = Path(sys.argv[2])
    out.mkdir(parents=True, exist_ok=True)
    r = Renderer(song, disk_cache=False)
    from daw.edit import measure_root
    from daw.sample_analysis import chroma_key
    info = {}
    names = sorted(set(song.samples) | {c.sample for c in song.clips})
    for n in names:
        try:
            s = r.editor.get(n)
        except Exception as e:  # noqa: BLE001  a slice past the end: measure fails the same way
            info[n] = {"error": str(e), "slices": [], "root": None}
            continue
        rec = {"slices": [[int(a), int(b)] for a, b in s.slices] if "." not in n else [], "root": None, "chroma": None}
        try:
            root = measure_root(s.x, s.sr)
        except Exception:  # noqa: BLE001
            root = None
        rec["root"] = None if root is None else float(root)
        if s.x.shape[1] / s.sr > 4.0:
            pc, mode, corr = chroma_key(s.x.mean(axis=0), s.sr)
            rec["chroma"] = [None if pc is None else int(pc), str(mode), float(corr)]
        if "." not in n:
            wav(out / "samples" / f"{n}.wav", s.x)
        info[n] = rec
    (out / "samples.json").write_text(json.dumps(info, indent=1), encoding="utf-8")
    orig = r.render
    cap = {}

    def capture(*a, **k):
        cap["res"] = orig(*a, **k)
        return cap["res"]
    r.render = capture
    for arg in sys.argv[3:]:
        if "-" in arg and arg.replace("-", "").isdigit():
            a, b = (int(v) for v in arg.split("-"))
        else:
            a, b = song.section(arg).bars
        t0 = time.time()
        rep = M.measure(song, (a, b), renderer=r)
        d = out / f"{a}-{b}"
        d.mkdir(parents=True, exist_ok=True)
        (d / "lines.txt").write_text("\n".join(rep.lines()) + "\n", encoding="utf-8")
        res = cap["res"]
        wav(d / "master.wav", res.audio)
        wav(d / "premaster.wav", res.premaster)
        for k, v in res.stems.items():
            wav(d / "stems" / f"{k}.wav", v)
        m = res.master
        (d / "report.json").write_text(json.dumps({
            "first": res.first_bar, "last": res.last_bar, "frames": int(res.audio.shape[1]), "premaster_lufs": res.premaster_lufs,
            "premaster_peak": res.premaster_peak, "lufs": res.lufs, "true_peak": res.true_peak, "seconds": res.seconds,
            "master": {k: (float(v) if not isinstance(v, int) else v) for k, v in m.items()}}, indent=1), encoding="utf-8")
        print(f"{a}-{b}: {len(rep.lines())} lines, {len(rep.flags)} problems, {time.time() - t0:.0f} s")
    return 0


if __name__ == "__main__":
    sys.exit(main())
