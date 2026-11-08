"""Scripts for the commands only the Rust model has (daw-rs), checked against saved results.

parity/rust_only/*.txt are command scripts in the same format as parity/scripts (#song, #who,
#tone, #write, ... and the lines to run). Each runs through daw-rs only, on a scratch folder made
as parity.py makes it. Then:

1. the output of every batch and every file under songs/ and reports/ (after the same normalising
   as the Python/Rust compare) is compared with parity/rust_only/expected/<script>.expected;
   `parity.py --bless` writes those files (look at the diff in git before committing it). Undo and
   redo steps (.history, .redo) are kept as one hash each;
2. every song the script left is opened with Python's song reader (daw/song.py): it must read, pass
   its checks and write back byte for byte, and the Python renderer (daw/render.py) renders a short
   range of it (#pyrender <bars> in the script, default 1-2; `#pyrender 1-2 silent` when that range
   must be silent) and the result must be finite and sound, or silent, as the script says. With
   `#engine rust` runs the script through `daw-rs --engine rust` (daw-rs-rust), for edits and
   commands that only the Rust engine builds. With `#pyrender 1-2 refused` the song plays a plugin or a built-in instrument: the Python renderer
   must refuse it (Song.plugin_refusal) instead. So
   what Rust writes is read and played by Python as well.

Nothing is played aloud: the renders stay in memory.
"""
from __future__ import annotations

import difflib
import hashlib
import json
import os
import shutil
import subprocess
import time
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
DIR = HERE / "rust_only"
EXPECTED = DIR / "expected"

# runs in a Python subprocess (venv, MUSIC_SETTINGS set): read, write back, render a short range
PY_CHECK = r'''
import json, sys
from pathlib import Path
sys.path.insert(0, sys.argv[1])
import numpy as np
from daw.song import Song
from daw.render import Renderer

path, first, last, want = Path(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4]), sys.argv[5]
text = path.read_bytes().decode("utf-8")
out = {"song": path.name}
song = Song.loads(text, path=path)
song.validate()
out["tracks"] = len(song.tracks)
out["clips"] = len(song.clips)
out["patterns"] = len(song.patterns)
out["roundtrip"] = song.dumps() == text
last = min(last, song.info.bars)
if want == "refused":
    out.update(refused=song.plugin_refusal(), finite=True, peak=0.0, seconds=0.0, bars=[first, last])
    print(json.dumps(out))
    sys.exit(0)
r = Renderer(song, disk_cache=False).render((first, last))
a = np.asarray(r.audio)
out["finite"] = bool(np.isfinite(a).all())
out["peak"] = float(np.abs(a).max()) if a.size else 0.0
out["seconds"] = round(a.shape[-1] / r.sr, 2)
out["bars"] = [first, last]
print(json.dumps(out))
'''


def engine_of(lines_src: str) -> list[str]:
    """-> ["--engine", "rust"] when the script has an `#engine rust` line (it builds audio with the
    Rust engine, as the editor does), else []."""
    for line in lines_src.splitlines():
        if line.strip() == "#engine rust":
            return ["--engine", "rust"]
    return []


def pyrender_of(lines_src: str) -> tuple[int, int, str]:
    """-> first bar, last bar, "sound" | "silent" from the #pyrender line (default 1-2 sound)."""
    for raw in lines_src.splitlines():
        s = raw.strip()
        if s.startswith("#pyrender "):
            w = s.split()
            a, _, b = w[1].partition("-")
            return int(a), int(b or a), (w[2] if len(w) > 2 else "sound")
    return 1, 2, "sound"


def expected_text(P, out: list[str], root: Path) -> str:
    rows = ["=== output"]
    rows += P.norm("\n".join(out), root).splitlines()
    for k, v in P.snapshot(root).items():
        if "/.history/" in k or "/.redo/" in k:         # undo and redo steps: one hash each keeps the file small
            rows.append(f"=== file {k}")
            rows.append("sha256 " + hashlib.sha256(v.encode("utf-8")).hexdigest())
            continue
        if (".frozen/" in k or ".consolidated/" in k) and k.endswith(".wav"):      # daw-rs renders these through the Python bridge, whose output varies by run
            rows.append(f"=== file {k}")
            rows.append("audio")
            continue
        rows.append(f"=== file {k}")
        rows += v.splitlines()
    return "\n".join(rows) + "\n"


def python_checks(P, root: Path, first: int, last: int, want: str) -> list[str]:
    bad = []
    songs = sorted((root / "songs").glob("*.song.toml"))
    if not songs:
        return ["no song file was left to open with Python"]
    for f in songs:
        r = subprocess.run([str(P.PYTHON), "-I", "-c", PY_CHECK, str(P.MUSIC), str(f), str(first), str(last), want],
                           env=P.side_env(root), cwd=P.REPO, capture_output=True, text=True, encoding="utf-8",
                           errors="replace")
        if r.returncode != 0:
            bad.append(f"{f.name}: Python could not read or render it (exit {r.returncode})\n"
                       + "\n".join(r.stderr.strip().splitlines()[-8:]))
            continue
        d = json.loads(r.stdout.strip().splitlines()[-1])
        if want == "refused":
            print(f"    python {d['song']}: {d['tracks']} tracks, {d['clips']} clips, write-back "
                  f"{'identical' if d['roundtrip'] else 'DIFFERENT'}, render refused: {d['refused']}")
            if not d["roundtrip"]:
                bad.append(f"{f.name}: song.py writes it back different from what Rust wrote")
            if not d["refused"]:
                bad.append(f"{f.name}: the Python renderer did not refuse a song with a built-in instrument")
            continue
        print(f"    python {d['song']}: {d['tracks']} tracks, {d['clips']} clips, {d['patterns']} patterns, "
              f"write-back {'identical' if d['roundtrip'] else 'DIFFERENT'}, bars {d['bars'][0]}-{d['bars'][1]} "
              f"rendered ({d['seconds']} s, peak {d['peak']:.3f})")
        if not d["roundtrip"]:
            bad.append(f"{f.name}: song.py writes it back different from what Rust wrote")
        if not d["finite"]:
            bad.append(f"{f.name}: the Python render has NaN or infinite samples")
        if want == "sound" and d["peak"] < 1e-4:
            bad.append(f"{f.name}: the Python render of bars {first}-{last} is silent, the script expects sound")
        if want == "silent" and d["peak"] > 1e-4:
            bad.append(f"{f.name}: the Python render of bars {first}-{last} has sound (peak {d['peak']:.4f}), "
                       "the script expects silence")
    return bad


def run_all(P, rs: str, only: str | None, bless: bool, keep: bool, real: dict) -> tuple[int, int]:
    """-> (scripts run, number of failures)."""
    ran, failures = 0, 0
    for f in sorted(DIR.glob("*.txt")):
        if only and only not in f.name:
            continue
        t0 = time.time()
        name = f.stem
        lines, _argvs = P.read_script(f)
        first, last, want = pyrender_of(f.read_text(encoding="utf-8"))
        root = P.SCRATCH / f"rust_only_{name}"
        P.make_root(root, real)
        out = P.run_lines([rs, *engine_of(f.read_text(encoding='utf-8'))], root, lines)
        got = expected_text(P, out, root)
        exp_file = EXPECTED / f"{name}.expected"
        bad: list[str] = []
        if bless:
            EXPECTED.mkdir(parents=True, exist_ok=True)
            exp_file.write_text(got, encoding="utf-8", newline="\n")
        elif not exp_file.exists():
            bad.append(f"no saved result {exp_file.name}; run parity.py --bless and read the file")
        else:
            want_text = exp_file.read_text(encoding="utf-8")
            if want_text != got:
                d = list(difflib.unified_diff(want_text.splitlines(), got.splitlines(), "saved", "now",
                                              lineterm="", n=1))
                bad.append(f"output or files differ from {exp_file.name} ({sum(1 for x in d if x[:1] in '+-') - 2} "
                           "lines)\n  " + "\n  ".join(d[:50]))
        n_lines = sum(1 for w, _, _ in lines if w != "!")
        print(f"{name}: {n_lines} lines run by daw-rs, {'blessed' if bless else 'compared with ' + exp_file.name}"
              f" ({time.time() - t0:.0f} s)")
        bad += python_checks(P, root, first, last, want)
        for b in bad:
            print("  " + b.replace("\n", "\n  "))
        failures += len(bad)
        ran += 1
        if not keep and not bad:
            P.remove(root)
    return ran, failures
