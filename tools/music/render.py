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

A song's mix file (tools/music/mixes/<name>.json, see mix.py) is applied when it exists.
Options:
  --mix-only   remix from the cached instrument stems: loads no plugin, never waits for the render
               lock, skips the MIDI files. Fails and names the tracks when a stem is not cached.
  --no-mix     ignore the mix file (renders the song as written).
  --out DIR    write to DIR instead of reports/music/<name>/ (one song only).
  --compare F  after the render, diff the new full file against F (an older version; copy it out of
               the render folder first) with the audio analyzer; saves compare.txt (one song only).

Every render also runs the audio analyzer (listen.py) on the full file while the checks run: the
report goes to analysis.txt and its key lines (key, tempo guess, brightness, bands, crest factor,
section boundaries) are printed after the checks. A missing analyzer prints one line and the
render carries on.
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


def peak_ram_gb():
    """Peak working set of this process in GB (Windows), or 0 when it can't be read."""
    try:
        import ctypes
        from ctypes import wintypes

        class PMC(ctypes.Structure):
            _fields_ = [("cb", wintypes.DWORD), ("PageFaultCount", wintypes.DWORD),
                        ("PeakWorkingSetSize", ctypes.c_size_t), ("WorkingSetSize", ctypes.c_size_t),
                        ("QuotaPeakPagedPoolUsage", ctypes.c_size_t), ("QuotaPagedPoolUsage", ctypes.c_size_t),
                        ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t), ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
                        ("PagefileUsage", ctypes.c_size_t), ("PeakPagefileUsage", ctypes.c_size_t)]
        c = PMC()
        c.cb = ctypes.sizeof(PMC)
        k = ctypes.windll.kernel32
        k.GetCurrentProcess.restype = wintypes.HANDLE
        k.K32GetProcessMemoryInfo.argtypes = [wintypes.HANDLE, ctypes.c_void_p, wintypes.DWORD]
        k.K32GetProcessMemoryInfo(k.GetCurrentProcess(), ctypes.byref(c), c.cb)
        return c.PeakWorkingSetSize / 2 ** 30
    except Exception:
        return 0.0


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


def render_one(name, mix_only=False, no_mix=False, out=None, compare=None, song=None):
    """song: an already built compose.Song (framework/make.py); else songs/<name>.py is loaded."""
    import time
    import check
    import engine
    import listen
    import mix as mixm
    t0 = time.time()
    engine.CACHE_ONLY = mix_only
    song = song if song is not None else load_song(name)
    out = Path(out) if out else REPORTS / song.name
    if compare is not None:
        compare = Path(compare).resolve()
        if not compare.exists():
            print(f"--compare: {compare} does not exist")
            return 1
        if compare.parent == out.resolve() and compare.name.startswith(song.name + "_"):
            print(f"--compare: this render overwrites {compare}; copy it out of {out} first")
            return 1
    mix = None if no_mix else mixm.load(song.name)
    print(f"render {song.name} -> {out}" + (f"  (mix file {mixm.mix_path(song.name).name})" if mix else "")
          + ("  (mix only, from cached stems)" if mix_only else ""))
    try:
        info, _ = engine.render(song, out, mix=mix, write_midi=not mix_only)
    except engine.NotCached as e:
        print(f"--mix-only: {e}")
        return 1
    t1 = time.time()
    for line in info.get("mix_log", []):
        print(f"  mix: {line}")
    full = info["files"].get("full", info["files"]["loop"])["wav"]
    atxt = out / "analysis.txt"
    atxt.unlink(missing_ok=True)
    proc = listen.start(full, atxt)   # runs while the checks do
    heard = {}

    def analysis():
        if "done" not in heard:
            text, err = listen.finish(proc, atxt)
            heard.update(done=True, err=err, data=listen.parse(text) if text else None)
        return heard["data"]

    text, rep, stats = check.run(info, song, versions(), analysis=analysis)
    analysis()
    (out / f"{song.name}_check.txt").write_text(text + "\n", encoding="utf-8")
    import json
    (out / f"{song.name}_spikes.json").write_text(json.dumps(stats["spikes"], indent=1), encoding="utf-8")
    print(text)
    if heard["err"]:
        print(heard["err"])
    else:
        print(f"\nlistening report ({atxt.name}, from {Path(full).name}):")
        bar_s = song.sec(song.beats_per_bar)
        for line in listen.summary_lines(heard["data"], bar_s):
            print("  " + line)
    if compare is not None:
        ctxt = out / "compare.txt"
        ctext, err = listen.compare(full, compare, ctxt)
        if err:
            print(err)
        else:
            rows = listen.compare_lines(ctext)
            print(f"\ncompare ({ctxt.name}): A = this render, B = {compare}")
            for line in rows or ["no differences beyond ~same"]:
                print("  " + line)
    print("render phases: " + ", ".join(f"{k} {v:.1f} s" for k, v in info.get("phase_s", {}).items()))
    print(f"times: build + render {t1 - t0:.1f} s, checks {time.time() - t1:.1f} s, total {time.time() - t0:.1f} s"
          + (f", peak RAM of this process {peak_ram_gb():.1f} GB" if peak_ram_gb() else ""))
    return rep.fails


def main():
    args = sys.argv[1:]
    if not args:
        print(__doc__)
        return 2
    flags = {a for a in args if a in ("--mix-only", "--no-mix")}
    out = compare = None
    if "--out" in args:
        k = args.index("--out")
        out = args[k + 1]
        args = args[:k] + args[k + 2:]
    if "--compare" in args:
        k = args.index("--compare")
        compare = args[k + 1]
        args = args[:k] + args[k + 2:]
    args = [a for a in args if a not in flags]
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
    if (out or compare) and len(names) != 1:
        print("--out and --compare take one song")
        return 2
    for n in names:
        fails += render_one(n, "--mix-only" in flags, "--no-mix" in flags, out, compare)
    return 1 if fails else 0


if __name__ == "__main__":
    sys.exit(main())
