"""Downloads the stock clips in a list at full size.

    python -I fetch_clips.py <list file> <folder>

The list is clips.txt: `<pexels id> <path under videos.pexels.com/video-files/> <description>`.
Each clip lands in `<folder>/<id>.mp4`. A clip already there is skipped; a failed one is reported
and the rest still download.
"""
import shutil
import sys
import urllib.request
from pathlib import Path

BASE = "https://videos.pexels.com/video-files/"


def fetch(url: str, dest: Path) -> int:
    part = dest.with_suffix(".part")
    req = urllib.request.Request(url, headers={"User-Agent": "Mozilla/5.0", "Referer": "https://www.pexels.com/"})
    with urllib.request.urlopen(req, timeout=120) as r, open(part, "wb") as f:
        want = int(r.headers.get("Content-Length") or 0)
        shutil.copyfileobj(r, f, 1 << 20)
    got = part.stat().st_size
    if want and got != want:
        part.unlink()
        raise IOError(f"got {got} of {want} bytes")
    part.replace(dest)
    return got


def main() -> None:
    listing, folder = Path(sys.argv[1]), Path(sys.argv[2])
    folder.mkdir(parents=True, exist_ok=True)
    failed = 0
    for line in listing.read_text().splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        vid, rel = line.split()[:2]
        dest = folder / f"{vid}.mp4"
        if dest.exists() and dest.stat().st_size > 0:
            continue
        try:
            print(f"{vid}: {fetch(BASE + rel, dest) / 1e6:.0f} MB", flush=True)
        except Exception as e:
            failed += 1
            print(f"{vid}: FAILED {e}", flush=True)
    print(f"done, {failed} failed", flush=True)
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
