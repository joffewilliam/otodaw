"""Render songs end to end and check them. No window opens.

    D:\\New folder\\tools\\music\\venv\\Scripts\\python.exe tools/music/render.py demo
    D:\\New folder\\tools\\music\\venv\\Scripts\\python.exe tools/music/render.py --all

A song is tools/music/songs/<name>.py with a build() -> compose.Song function. Output goes to
reports/music/<name>/ : <name>_loop.wav/.ogg, <name>_intro.*, <name>_full.* (intro + loop, use
loop_offset), MIDI per track, <name>_render.json and <name>_check.txt (with toolchain versions).
--all renders every file in songs/ that defines build() and lists the files it skips.
Exit code 1 if any check fails. MUSIC_WORKERS=<n> limits plugin worker processes (default 8);
MUSIC_NO_CACHE=1 renders every plugin stem fresh. MUSIC_STEMS=1 also writes each track's stem to
reports/music/<name>/stems/, so the spike checks can name the tracks behind each loud moment.
"""
import importlib.util
import platform
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from paths import HERE, REPORTS, TOOLS, VSCO, VCSL  # noqa: E402


def versions():
    def git_head(p):
        try:
            return subprocess.run(["git", "-C", str(p), "rev-parse", "--short", "HEAD"], capture_output=True,
                                  text=True, timeout=20).stdout.strip() or "?"
        except Exception:
            return "?"
    import json
    lock = json.loads((HERE / "assets.lock.json").read_text()) if (HERE / "assets.lock.json").exists() else {}
    ver = {a["name"]: a.get("version", "?") for a in lock.get("assets", [])}
    from importlib.metadata import version as pv
    return {"python": platform.python_version(), "pedalboard": pv("pedalboard"), "numpy": pv("numpy"),
            "scipy": pv("scipy"), "soundfile": pv("soundfile"), "pyloudnorm": pv("pyloudnorm"), "mido": pv("mido"), "surge-xt": ver.get("surge-xt", "1.3.4"), "sfizz": ver.get("sfizz", "1.2.3"),
            "VSCO-2-CE": git_head(VSCO), "VCSL": git_head(VCSL)}


def load_song(name):
    path = Path(name)
    if not path.exists():
        path = HERE / "songs" / f"{name}.py"
    spec = importlib.util.spec_from_file_location(f"song_{path.stem}", path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    song = mod.build()
    if getattr(mod, "SECTIONS", None) and not hasattr(song, "sections"):
        song.sections = mod.SECTIONS   # loop-bar section map, used to name sections in the spike checks
    return song


def song_modules():
    """(songs, skipped): song files that define build(), and helper files that do not. A file whose
    name starts with _ is ignored. Files are told apart by reading the source, so helpers that
    import heavy modules are not run."""
    import ast
    songs, skipped = [], []
    for p in sorted((HERE / "songs").glob("*.py")):
        if p.stem.startswith("_"):
            continue
        tree = ast.parse(p.read_text(encoding="utf-8"), str(p))
        has_build = any(isinstance(n, ast.FunctionDef) and n.name == "build" for n in tree.body)
        (songs if has_build else skipped).append(p.stem)
    return songs, skipped


def render_one(name):
    import check
    import engine
    song = load_song(name)
    out = REPORTS / song.name
    print(f"render {song.name} -> {out}")
    info, _ = engine.render(song, out)
    text, rep, stats = check.run(info, song, versions())
    (out / f"{song.name}_check.txt").write_text(text + "\n", encoding="utf-8")
    import json
    (out / f"{song.name}_spikes.json").write_text(json.dumps(stats["spikes"], indent=1), encoding="utf-8")
    print(text)
    return rep.fails


def main():
    args = sys.argv[1:]
    if not args:
        print(__doc__)
        return 2
    if args[0] == "--all":
        names, skipped = song_modules()
        print(f"--all: {len(names)} songs: {', '.join(names)}")
        print(f"--all: skipped {len(skipped)} files with no build(): {', '.join(skipped) or 'none'}")
    else:
        names = args
    fails = 0
    for n in names:
        fails += render_one(n)
    return 1 if fails else 0


if __name__ == "__main__":
    sys.exit(main())
