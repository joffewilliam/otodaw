"""Build every sample of a song with the Python editor (tools/music/daw/edit.py) and write what the
Rust editor is compared with (examples/sample_parity.rs): each built sample as a float32 WAV and
its figures, plus the build times cold (empty caches) and warm (from the edit cache on disk).

    python editor/songrender/tools/py_samples.py <song.toml> <out folder> [--cache <folder>]

--cache: every cache folder the build writes (daw_edits, stems, framework_patches) goes under
this folder instead of <tools>/cache, emptied first, so the build is cold. Without it the build
uses the real caches.

<out>/samples/<name>.wav and samples.json: {"cold_s", "warm_s", "samples": {name: {"key",
"frames", "peak_db", "rms_db", "root", "slices", "chroma", "build_s", "error"}}}.

    python editor/songrender/tools/py_samples.py --parity-songs <scratch folder>

runs the parity scripts that make samples (tools/music/daw/parity/scripts 02, 05, 06) with the
Python daw into <scratch>/<script>/ and prints the song files they leave.

    python editor/songrender/tools/py_samples.py <song.toml> <out folder> --onsets

adds edit.onsets of each sample already in <out> to samples.json.

    python editor/songrender/tools/py_samples.py <song.toml> <out folder> --repeat a,b --cache <folder>

builds the named samples again from empty caches and prints the null against the first build in
<out>: how far Surge's own randomness moves a Python render.

    python editor/songrender/tools/py_samples.py --decode <out folder>

writes every MP3 and AIFF file of the library index as edit.load_audio reads it, for
examples/decode_parity.rs.
"""
from __future__ import annotations

import argparse
import json
import math
import shutil
import sys
import time
from pathlib import Path

REPO = Path(__file__).resolve().parents[3]
MUSIC = REPO / "tools" / "music"
sys.path.insert(0, str(MUSIC))

import numpy as np  # noqa: E402
import soundfile as sf  # noqa: E402


def redirect(cache: Path):
    """Point every cache the sample build writes at `cache`."""
    import engine
    from daw import edit
    from framework import sound
    if cache.exists():
        shutil.rmtree(cache)
    (cache / "daw_edits").mkdir(parents=True)
    edit.CACHE_DIR = cache / "daw_edits"
    engine.CACHE = cache
    sound.PATCH_DIR = cache / "framework_patches"


def build_all(song, names):
    from types import SimpleNamespace
    from daw import edit
    from daw.render import Renderer
    from daw.song import SongError
    try:
        r = Renderer(song, disk_cache=False)
    except SongError:
        # a song with no tempo yet has no renderer; its samples build without one
        # unless an edit needs the tempo or a track render (that sample reports its error)
        r = SimpleNamespace(editor=edit.Editor(song))
    out, t0 = {}, time.time()
    for n in names:
        t1 = time.time()
        try:
            r.editor.get(n)
            out[n] = {"build_s": time.time() - t1}
        except Exception as e:  # reported per sample, the rest still build
            out[n] = {"error": f"{type(e).__name__}: {e}", "build_s": time.time() - t1}
    return r, out, time.time() - t0


def figures(r, n, info, out: Path):
    from daw.edit import measure_root, onsets
    from daw.sample_analysis import chroma_key
    s = r.editor.get(n)
    x = s.x
    sf.write(str(out / "samples" / f"{n}.wav"), np.asarray(x, np.float32).T, 48000, subtype="FLOAT")
    x64 = x.astype(np.float64)
    pk = float(np.abs(x).max()) if x.size else 0.0
    root = measure_root(x, 48000)
    pc, mode, corr = chroma_key(x.mean(axis=0), 48000)
    info.update(onsets=[int(v) for v in onsets(x, 48000, 9.0)])
    info.update(key=r.editor.chain_key(n), frames=int(x.shape[1]), peak_db=20 * math.log10(max(pk, 1e-12)),
                rms_db=10 * math.log10(max(float((x64 ** 2).mean()) if x.size else 0.0, 1e-24)),
                root=None if root is None else float(root), slices=[[int(a), int(b)] for a, b in s.slices],
                chroma={"pc": None if pc is None else int(pc), "mode": str(mode), "corr": float(corr)})


def parity_songs(scratch: Path):
    sys.path.insert(0, str(MUSIC / "daw" / "parity"))
    import parity as P
    real = P.real_settings()
    py_cmd = [str(P.PYTHON), "-I", str(P.DAW_PY)]
    for f in sorted(P.SCRIPTS.glob("*.daw")):
        if not f.name.startswith(("02", "05", "06")):
            continue
        root = scratch / f.stem
        P.make_root(root, real)
        lines, argvs = P.read_script(f)
        P.run_lines(py_cmd, root, lines)
        for s in sorted(root.rglob("*.song.toml")):
            print(s)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("song", nargs="?")
    ap.add_argument("out", nargs="?")
    ap.add_argument("--cache")
    ap.add_argument("--parity-songs")
    ap.add_argument("--decode", help="folder: write every MP3 and AIFF library file as Python reads it")
    ap.add_argument("--repeat",help="names: build these again under --cache and null them against <out>")
    ap.add_argument("--onsets", action="store_true", help="only add edit.onsets of the samples already in <out>")
    a = ap.parse_args()
    if a.parity_songs:
        parity_songs(Path(a.parity_songs))
        return
    if a.decode:
        # every MP3 and AIFF file of the library index, read as edit.load_audio reads it
        from daw.edit import load_audio
        from paths import CACHE
        idx = json.loads((CACHE / "library_index.json").read_text(encoding="utf-8"))
        out = Path(a.decode)
        (out / "decode").mkdir(parents=True, exist_ok=True)
        rows = []
        for i, rec in enumerate(idx["samples"].values()):
            p = rec.get("path") or ""
            if Path(p).suffix.lower() in (".mp3", ".aif", ".aiff"):
                w = out / "decode" / f"{i}.wav"
                sf.write(str(w), load_audio(Path(p)).T, 48000, subtype="FLOAT")
                rows.append([p, str(w)])
        (out / "decode.json").write_text(json.dumps(rows, indent=1), encoding="utf-8")
        print(f"{len(rows)} files")
        return
    if a.repeat:
        # the named samples built again from empty caches (--cache), against the first build in <out>:
        # how far Surge's own randomness moves a Python render
        from daw.song import Song
        redirect(Path(a.cache))
        song = Song.load(a.song)
        names = a.repeat.split(",")
        r, info, _ = build_all(song, names)
        for n in names:
            if "error" in info[n]:
                print(f"{n}: {info[n]['error']}")
                continue
            y = r.editor.get(n).x.astype(np.float64)
            x = sf.read(str(Path(a.out) / "samples" / f"{n}.wav"), dtype="float32", always_2d=True)[0].T.astype(np.float64)
            k = min(x.shape[1], y.shape[1])
            d = float(((y[:, :k] - x[:, :k]) ** 2).sum()) / max(float((x[:, :k] ** 2).sum()), 1e-30)
            print(f"{n}: python run against python run, null {10 * math.log10(max(d, 1e-24)):.0f} dB")
        return
    if a.onsets:
        from daw.edit import onsets
        f = Path(a.out) / "samples.json"
        d = json.loads(f.read_text(encoding="utf-8"))
        for n, v in d["samples"].items():
            w = Path(a.out) / "samples" / f"{n}.wav"
            if w.is_file():
                x = sf.read(str(w), dtype="float32", always_2d=True)[0].T
                v["onsets"] = [int(p) for p in onsets(x, 48000, 9.0)]
        f.write_text(json.dumps(d, indent=1), encoding="utf-8")
        return
    from daw.song import Song
    out = Path(a.out)
    (out / "samples").mkdir(parents=True, exist_ok=True)
    if a.cache:
        redirect(Path(a.cache))
    song = Song.load(a.song)
    names = list(song.samples)
    r, info, cold = build_all(song, names)
    _, warm_info, warm = build_all(song, names)   # a new editor: from the edit cache on disk
    for n in names:
        if "error" not in info[n]:
            info[n]["warm_s"] = warm_info[n]["build_s"]
            figures(r, n, info[n], out)
    (out / "samples.json").write_text(json.dumps({"cold_s": cold, "warm_s": warm, "samples": info}, indent=1), encoding="utf-8")
    print(f"{len(names)} samples, cold {cold:.2f} s, warm {warm:.2f} s, {sum('error' in v for v in info.values())} errors")


if __name__ == "__main__":
    main()
