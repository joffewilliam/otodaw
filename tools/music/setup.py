"""Rebuild the music toolchain on a clean PC. Safe to re-run: finished steps are skipped.

    python tools/music/setup.py            # any Python 3.11; builds the venv itself
    python tools/music/setup.py --verify   # only re-check hashes / commits, change nothing
    python tools/music/setup.py --libs big_rusty_drums,akir   # only these sample libraries
    python tools/music/setup.py --seed "D:/New folder/tools/music/incoming"   # reuse files already on disk

Installs into the tools folder from the settings file (settings.py; python tools/music/settings.py shows it):
  venv/            pinned packages from requirements.txt
  dl/              downloaded archives, each checked against sha256 in assets.lock.json
  surge-xt/        Surge XT portable (VST3 + factory data); 3rd-party patches moved to surge_unused/
  sfizz_x/         sfizz VST3 unpacked from the official installer with innoextract (no install, no admin)
  VSCO-2-CE/, VCSL/  sample libraries cloned at the pinned commit
  ../audio-analyzer/v1.0.0/  audio-analyzer-rs cli.exe (listening reports) and mcp-server.exe
  libs/<name>/     sample libraries from the lock's "libraries" list (archives unpacked, file sets copied)
Then regenerates the SFZ mappings (make_sfz.py). No window opens; nothing needs admin rights.
"""
import hashlib
import json
import os
import shutil
import subprocess
import tarfile
import sys
import urllib.request
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from paths import TOOLS  # noqa: E402
VENV_PY = TOOLS / "venv" / "Scripts" / "python.exe"


def sha256(p):
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def run(cmd, **kw):
    print("  $", " ".join(str(c) for c in cmd))
    subprocess.run([str(c) for c in cmd], check=True, **kw)


def fetch(a, verify_only):
    dl = TOOLS / "dl" / a["url"].rsplit("/", 1)[1]
    if not dl.exists():
        if verify_only:
            return False
        dl.parent.mkdir(parents=True, exist_ok=True)
        print(f"  download {a['url']}")
        urllib.request.urlretrieve(a["url"], dl)
    got = sha256(dl)
    if got != a["sha256"]:
        raise SystemExit(f"sha256 mismatch for {dl}: {got} != {a['sha256']}")
    print(f"  sha256 ok {dl.name}")
    return dl


def install(a, verify_only=False):
    dest = TOOLS / a["dest"]
    print(f"[{a['name']} {a['version']}]")
    if a["kind"] == "git":
        if not dest.exists():
            if verify_only:
                raise SystemExit(f"missing {dest}")
            run(["git", "clone", "--filter=blob:none", "--no-checkout", a["url"], dest])
            run(["git", "-C", dest, "checkout", a["commit"]])
        head = subprocess.run(["git", "-C", str(dest), "rev-parse", "HEAD"], capture_output=True, text=True).stdout.strip()
        if head != a["commit"]:
            if verify_only:
                raise SystemExit(f"{dest} at {head}, lock wants {a['commit']}")
            run(["git", "-C", dest, "fetch", "--depth", "1", "origin", a["commit"]])
            run(["git", "-C", dest, "checkout", a["commit"]])
        print(f"  commit ok {a['commit'][:12]}")
        return
    dl = fetch(a, verify_only)
    if dest.exists() or verify_only:
        return
    if a["kind"] == "zip":
        with zipfile.ZipFile(dl) as z:
            z.extractall(dest)
    elif a["kind"] == "inno":
        run([TOOLS / "innoextract" / "innoextract.exe", "-s", "-d", dest, dl])
    if a.get("post") == "move_surge_3rdparty":
        data = dest / "Surge Synth Team" / "SurgeXTData"
        (TOOLS / "surge_unused").mkdir(exist_ok=True)
        for sub in ("patches_3rdparty", "wavetables_3rdparty"):
            if (data / sub).exists():
                shutil.move(str(data / sub), str(TOOLS / "surge_unused" / sub))


# ---------------------------------------------------------------- sample libraries
WIN_TAR = Path(os.environ.get("SystemRoot", r"C:\Windows")) / "System32" / "tar.exe"   # bsdtar: 7z, rar
HASHES = TOOLS / "dl" / ".sha256_ok.json"     # size + mtime of files already hashed, so --verify stays fast


def lib_cache_path(lib, f):
    """Archives sit in dl/ by file name; file sets in dl/<library>/<path>."""
    return TOOLS / "dl" / (f["name"] if lib["kind"] != "files" else Path(lib["name"]) / f["path"])


def _hash_ok(path, want, memo):
    st = path.stat()
    key = str(path)
    if memo.get(key) == [st.st_size, st.st_mtime_ns, want]:
        return True
    if sha256(path) != want:
        return False
    memo[key] = [st.st_size, st.st_mtime_ns, want]
    return True


def lib_problems(lib, memo):
    """Cache files that are missing or fail their sha256 -> [(file entry, path, reason)]."""
    bad = []
    for f in lib["files"]:
        path = lib_cache_path(lib, f)
        if not path.exists():
            bad.append((f, path, "missing"))
        elif path.stat().st_size != f["size"] or not _hash_ok(path, f["sha256"], memo):
            bad.append((f, path, "sha256 mismatch"))
    return bad


def seed_library(lib, incoming, memo):
    """Hard-link (or copy) files already downloaded under <incoming>/<seed> into the download cache.
    A file is only taken when its size and sha256 match the lock."""
    n = 0
    for f, path, why in lib_problems(lib, memo):
        src = Path(incoming) / lib["seed"] / (f["name"] if lib["kind"] != "files" else f["path"])
        if not src.exists() or src.stat().st_size != f["size"] or sha256(src) != f["sha256"]:
            continue
        path.parent.mkdir(parents=True, exist_ok=True)
        if path.exists():
            path.unlink()
        try:
            os.link(src, path)
        except OSError:
            shutil.copy2(src, path)
        n += 1
    return n


def fetch_library(lib, memo):
    for f, path, why in lib_problems(lib, memo):
        if why != "missing":
            raise SystemExit(f"{lib['name']}: {path} does not match its sha256 in assets.lock.json; delete it and run again")
        if lib.get("manual") or not f.get("url"):
            raise SystemExit(f"{lib['name']}: {path.name} is not in the download cache.\n"
                             f"  {lib.get('manual', 'This file has no script download.')}\n"
                             f"  Source: {f.get('url') or lib['home']}\n  Put it here: {path}\n"
                             f"  Expected sha256 {f['sha256']}, {f['size']} bytes")
        path.parent.mkdir(parents=True, exist_ok=True)
        print(f"  download {f['url']}")
        tmp = path.with_name(path.name + ".part")
        urllib.request.urlretrieve(f["url"], tmp)
        os.replace(tmp, path)
    bad = lib_problems(lib, memo)
    if bad:
        raise SystemExit(f"{lib['name']}: {bad[0][1]} {bad[0][2]}")


def _unpack(kind, archive, dest):
    if kind == "zip":
        with zipfile.ZipFile(archive) as z:
            z.extractall(dest)
    elif kind == "tar":
        with tarfile.open(archive) as t:
            t.extractall(dest, filter="data")
    elif kind in ("7z", "rar"):
        # Windows' bsdtar reads 7z and rar; it refuses absolute paths and ".." entries by default
        subprocess.run([str(WIN_TAR), "-xf", str(archive), "-C", str(dest)], check=True)
    else:
        raise ValueError(f"unknown library kind {kind}")


def lib_stamp(lib):
    return {"name": lib["name"], "files": sorted(f["sha256"] for f in lib["files"])}


def install_library(lib, verify_only=False, memo=None):
    """Take the library's files from the download cache (downloading what is missing) and unpack them
    into <tools>/<dest>. dest/.installed.json lists the file hashes; a changed lock entry unpacks again."""
    memo = {} if memo is None else memo
    dest = TOOLS / lib["dest"]
    stamp = dest / ".installed.json"
    print(f"[{lib['name']}]")
    if verify_only:
        bad = lib_problems(lib, memo)
        if bad:
            raise SystemExit(f"{lib['name']}: {bad[0][1]} {bad[0][2]}")
        if not stamp.exists() or json.loads(stamp.read_text()) != lib_stamp(lib):
            raise SystemExit(f"{lib['name']}: {dest} is not installed from the locked files")
        print(f"  sha256 ok ({len(lib['files'])} file(s)), installed")
        return
    fetch_library(lib, memo)
    if stamp.exists() and json.loads(stamp.read_text()) == lib_stamp(lib):
        print("  installed")
        return
    tmp = dest.with_name(dest.name + ".tmp")
    if tmp.exists():
        shutil.rmtree(tmp)
    tmp.mkdir(parents=True)
    for f in lib["files"]:
        src = lib_cache_path(lib, f)
        if lib["kind"] == "files":
            out = tmp / f["path"]
            out.parent.mkdir(parents=True, exist_ok=True)
            try:
                os.link(src, out)
            except OSError:
                shutil.copy2(src, out)
        else:
            print(f"  unpack {src.name}")
            _unpack(lib["kind"], src, tmp)
    (tmp / ".installed.json").write_text(json.dumps(lib_stamp(lib)), encoding="utf-8")
    if dest.exists():
        shutil.rmtree(dest)
    os.replace(tmp, dest)
    print(f"  installed to {dest}")


def libraries(names=None):
    libs = json.loads((HERE / "assets.lock.json").read_text(encoding="utf-8")).get("libraries", [])
    if names:
        unknown = set(names) - {l["name"] for l in libs}
        if unknown:
            raise SystemExit(f"not in assets.lock.json libraries: {sorted(unknown)}")
        libs = [l for l in libs if l["name"] in names]
    return libs


def run_libraries(verify_only, names=None, seed=None):
    memo = json.loads(HASHES.read_text()) if HASHES.exists() else {}
    try:
        for lib in libraries(names):
            if seed and not verify_only:
                n = seed_library(lib, seed, memo)
                if n:
                    print(f"[{lib['name']}] seeded {n} file(s) from {seed}")
            install_library(lib, verify_only, memo)
    finally:
        HASHES.parent.mkdir(parents=True, exist_ok=True)
        HASHES.write_text(json.dumps(memo), encoding="utf-8")


def _arg(flag):
    if flag in sys.argv:
        i = sys.argv.index(flag)
        return sys.argv[i + 1] if i + 1 < len(sys.argv) else None
    return None


def main():
    verify_only = "--verify" in sys.argv
    names = [n for n in (_arg("--libs") or "").split(",") if n]
    seed = _arg("--seed")
    if names:   # only the named libraries; nothing else is touched
        run_libraries(verify_only, names, seed)
        return
    TOOLS.mkdir(parents=True, exist_ok=True)
    if not VENV_PY.exists():
        if verify_only:
            raise SystemExit("venv missing")
        run([sys.executable, "-m", "venv", TOOLS / "venv"])
    if not verify_only:
        run([VENV_PY, "-m", "pip", "install", "-q", "-r", HERE / "requirements.txt"])
    frz = subprocess.run([str(VENV_PY), "-m", "pip", "freeze"], capture_output=True, text=True).stdout.split()
    want = [l.strip() for l in (HERE / "requirements.txt").read_text().splitlines() if l.strip() and not l.startswith("#")]
    missing = [w for w in want if w not in frz]
    if missing:
        raise SystemExit(f"venv does not match requirements.txt: {missing}")
    print("[venv] packages match requirements.txt")
    lock = json.loads((HERE / "assets.lock.json").read_text())
    order = sorted(lock["assets"], key=lambda a: a["name"] != "innoextract")   # innoextract first
    for a in order:
        install(a, verify_only)
    run_libraries(verify_only, None, seed)
    if not verify_only:
        run([VENV_PY, HERE / "make_sfz.py"])
    print("toolchain ready:", TOOLS)


if __name__ == "__main__":
    main()
