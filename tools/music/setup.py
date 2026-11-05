"""Rebuild the music toolchain on a clean PC. Safe to re-run: finished steps are skipped.

    python tools/music/setup.py            # any Python 3.11; builds the venv itself
    python tools/music/setup.py --verify   # only re-check hashes / commits, change nothing

Installs into D:/New folder/tools/music (or PAPERWING_MUSIC_TOOLS):
  venv/            pinned packages from requirements.txt
  dl/              downloaded archives, each checked against sha256 in assets.lock.json
  surge-xt/        Surge XT portable (VST3 + factory data); 3rd-party patches moved to surge_unused/
  sfizz_x/         sfizz VST3 unpacked from the official installer with innoextract (no install, no admin)
  VSCO-2-CE/, VCSL/  sample libraries cloned at the pinned commit
  ../audio-analyzer/v1.0.0/  audio-analyzer-rs cli.exe (listening reports) and mcp-server.exe
Then regenerates the SFZ mappings (make_sfz.py). No window opens; nothing needs admin rights.
"""
import hashlib
import json
import os
import shutil
import subprocess
import sys
import urllib.request
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
TOOLS = Path(os.environ.get("PAPERWING_MUSIC_TOOLS", r"D:\New folder\tools\music"))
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


def main():
    verify_only = "--verify" in sys.argv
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
    if not verify_only:
        run([VENV_PY, HERE / "make_sfz.py"])
    print("toolchain ready:", TOOLS)


if __name__ == "__main__":
    main()
