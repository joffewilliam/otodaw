"""Parity check for clip mute and track color: song.py (Python) and the Rust model read, keep and
write them the same, and both renderers (render.py and editor/songrender) leave muted clips out.

    python tools/music/daw/parity/mute_color.py [--song tools/music/songs/riddim_01.song.toml]
                                                [--bars 33-34] [--rs <daw-rs.exe>] [--keep]

On a scratch copy of the song it:
1. mutes every clip of one audio track and one note track, and one clip of a third track that has
   more than one clip in the bars, and gives two tracks a color (a hand edit of the file);
2. checks that song.py reads the file and writes it back byte for byte;
3. runs the same command (`track set <track> vol=-2`) through daw.py and through daw-rs on two
   copies, and compares the files byte for byte (both keep `mute` and `color`);
4. renders the bars with render.py (editor/songrender/tools/py_dump.py), with and without the
   mutes, and with songrender (the `parity` example, from the same samples), and checks:
   the fully muted tracks are silent in both renders; the third track is quieter than without
   the mute in both; Rust and Python stems of every track agree as closely as without mutes.

Needs daw-rs (cargo build --release -p music-model) and builds the songrender example on first
use. Exit code 0 when every check passed.
"""
from __future__ import annotations

import argparse
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
MUSIC = HERE.parents[1]
REPO = MUSIC.parents[1]
EDITOR = REPO / "editor"
sys.path.insert(0, str(MUSIC))

import numpy as np  # noqa: E402
import soundfile as sf  # noqa: E402

from daw.song import Song  # noqa: E402

results: list[tuple[str, bool, str]] = []


def check(name: str, ok: bool, detail: str = ""):
    results.append((name, ok, detail))
    print(f"{'pass' if ok else 'FAIL'}  {name}{f'  ({detail})' if detail else ''}", flush=True)


def settings_file(root: Path) -> Path:
    """A settings file with the real tools, sample and plugin folders (as parity.py makes it) and
    the scratch folder for reports and projects."""
    sys.path.insert(0, str(HERE))
    from parity import make_root, real_settings
    make_root(root, real_settings())
    return root / "settings.toml"


def run(cmd: list[str], env: dict, stdin: str | None = None) -> subprocess.CompletedProcess:
    return subprocess.run(cmd, input=stdin, capture_output=True, text=True, encoding="utf-8", env=env, cwd=REPO)


def span(c) -> tuple[float, float]:
    """A clip's place in bars (1-based, end exclusive)."""
    a = c.bars[0] + (c.beat - 1) / 4
    if c.beats is None:
        return a, c.bars[1] + 1
    return a, a + c.beats / 4


def level_db(x) -> float:
    r = float(np.sqrt(np.mean(np.square(x, dtype=np.float64)))) if x.size else 0.0
    return 20 * np.log10(r) if r > 0 else -300.0


def stem(folder: Path, track: str):
    f = folder / "stems" / f"{track}.wav"
    return sf.read(str(f), dtype="float32", always_2d=True)[0].T if f.exists() else None


def null_db(a, b) -> float:
    n = min(a.shape[1], b.shape[1])
    return level_db(a[:, :n] - b[:, :n]) - max(level_db(b[:, :n]), -300.0)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--song", default=str(MUSIC / "songs" / "riddim_01.song.toml"))
    ap.add_argument("--bars", default="33-34")
    ap.add_argument("--rs", default=str(EDITOR / "target" / "release" / ("daw-rs.exe" if os.name == "nt" else "daw-rs")))
    ap.add_argument("--keep", action="store_true")
    a = ap.parse_args()
    b0, b1 = (int(v) for v in a.bars.split("-"))

    root = Path(tempfile.mkdtemp(prefix="mute_color_"))
    env = {**os.environ, "MUSIC_SETTINGS": str(settings_file(root)), "PYTHONIOENCODING": "utf-8", "DAW_RS_PYTHON": sys.executable}
    src = Path(a.song)
    name = src.name.split(".")[0]

    def copy(tag: str) -> Path:
        d = root / tag / name
        d.mkdir(parents=True)
        f = d / src.name
        shutil.copyfile(src, f)
        return f

    plain = copy("plain")
    song = Song.load(plain)
    hits = [(i, c) for i, c in enumerate(song.clips) if span(c)[0] < b1 + 1 and span(c)[1] > b0]
    by_track: dict[str, list[int]] = {}
    for i, c in hits:
        by_track.setdefault(c.track, []).append(i)
    audio = next(t for t, ids in by_track.items() if all(not song.clips[i].is_note for i in ids))
    note = next((t for t, ids in by_track.items() if all(song.clips[i].is_note for i in ids)), None)
    part = next(t for t, ids in by_track.items() if t not in (audio, note) and len(ids) >= 2
                and all(not song.clips[i].is_note for i in ids))
    muted = [i for i, c in enumerate(song.clips) if c.track in (audio, note)] + [by_track[part][0]]
    colors = {audio: "#e0703a", part: "#3a8fe0"}
    print(f"{name} bars {b0}-{b1}: all clips muted on {audio}" + (f" and {note} (note clips)" if note else "")
          + f"; one of {len(by_track[part])} clips muted on {part}; colors on {audio}, {part}", flush=True)

    # 1. the hand edit: mute and color written as the editor's model writes them
    for i in muted:
        song.clips[i].mute = True
    for t, col in colors.items():
        song.track(t).color = col
    text = song.dumps()
    for tag in ("muted", "py", "rs"):
        f = copy(tag)
        f.write_text(text, encoding="utf-8", newline="\n")
    mf = root / "muted" / name / src.name
    check("song.py writes mute only where set", text.count("mute = true") - sum(t.mute for t in song.tracks) == len(muted))
    check("song.py writes color after mute", all(f'name = "{t}"\n' in text and f'color = "{c}"' in text for t, c in colors.items()))

    # 2. song.py round trip
    check("song.py reads it back byte for byte", Song.load(mf).dumps() == text)

    # 3. the same command through both models
    line = f"track set {part} vol=-2\n"
    py = run([sys.executable, str(MUSIC / "daw" / "daw.py"), "--who", "user", str(root / "py" / name / src.name), "-"], env, line)
    rs = run([a.rs, "--who", "user", str(root / "rs" / name / src.name), "-"], env, line)
    check("daw.py runs a command on the file", py.returncode == 0, (py.stdout + py.stderr).strip()[-300:] if py.returncode else "")
    check("daw-rs runs a command on the file", rs.returncode == 0, (rs.stdout + rs.stderr).strip()[-300:] if rs.returncode else "")
    tp = (root / "py" / name / src.name).read_bytes()
    tr = (root / "rs" / name / src.name).read_bytes()
    check("daw.py and daw-rs write the same file", tp == tr)
    check("both keep mute and color", tp.count(b"mute = true") == text.count("mute = true") and tp.count(b"color = ") == len(colors))

    # 4. renders
    dump = EDITOR / "songrender" / "tools" / "py_dump.py"
    outs = {}
    for tag, f in (("plain", plain), ("muted", mf)):
        o = root / f"py_{tag}"
        r = run([sys.executable, str(dump), str(f), str(o), "--bars", a.bars] + ([] if tag == "muted" else ["--no-samples"]), env)
        if r.returncode:
            check(f"render.py renders ({tag})", False, (r.stdout + r.stderr).strip()[-500:])
            return finish(root, a.keep)
        outs[tag] = o
    rso = root / "rs_muted"
    r = subprocess.run(["cargo", "run", "--release", "-q", "-p", "music-songrender", "--example", "parity", "--",
                        str(mf), str(outs["muted"]), str(rso)], capture_output=True, text=True, encoding="utf-8", cwd=EDITOR)
    if r.returncode:
        check("songrender renders", False, (r.stdout + r.stderr).strip()[-500:])
        return finish(root, a.keep)
    print(r.stdout, flush=True)
    for t in [audio] + ([note] if note else []):
        p, q = stem(outs["muted"], t), stem(rso, t)
        before = stem(outs["plain"], t)
        check(f"{t}: sounds without the mutes", before is not None and level_db(before) > -80, f"{level_db(before):.1f} dB" if before is not None else "no stem")
        check(f"{t}: silent in render.py", p is not None and level_db(p) < -200, f"{level_db(p):.1f} dB" if p is not None else "no stem")
        check(f"{t}: silent in songrender", q is not None and level_db(q) < -200, f"{level_db(q):.1f} dB" if q is not None else "no stem")
    p, q, before = stem(outs["muted"], part), stem(rso, part), stem(outs["plain"], part)
    check(f"{part}: quieter with one clip muted in render.py", level_db(p) < level_db(before) - 0.5, f"{level_db(before):.1f} -> {level_db(p):.1f} dB")
    check(f"{part}: songrender matches render.py", null_db(q, p) < -40, f"null {null_db(q, p):.1f} dB")
    return finish(root, a.keep)


def finish(root: Path, keep: bool):
    failed = [r for r in results if not r[1]]
    print(f"{len(results) - len(failed)}/{len(results)} pass" + (f"; files in {root}" if keep else ""))
    if not keep:
        shutil.rmtree(root, ignore_errors=True)
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
