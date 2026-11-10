"""Downloads the small preview of each stock clip in a list and makes contact sheets to pick from.

    python -I previews.py <list file> <folder>

The list has one clip per line: `<pexels id> <path under videos.pexels.com/video-files/>`.
Each sheet row is one clip: its id and five frames spread over its length.
"""
import subprocess
import sys
import urllib.request
from pathlib import Path

import imageio_ffmpeg
from PIL import Image, ImageDraw

FF = imageio_ffmpeg.get_ffmpeg_exe()
BASE = "https://videos.pexels.com/video-files/"
ROWS = 8


def fetch(url: str, dest: Path) -> None:
    if dest.exists() and dest.stat().st_size > 0:
        return
    req = urllib.request.Request(url, headers={"User-Agent": "Mozilla/5.0", "Referer": "https://www.pexels.com/"})
    with urllib.request.urlopen(req, timeout=60) as r:
        dest.write_bytes(r.read())


def frames(clip: Path, n: int = 5) -> list[Image.Image]:
    out = clip.with_suffix("")
    out.mkdir(exist_ok=True)
    # n frames spread over the clip: a thumbnail filter per stretch would be slow; pick by time
    dur = duration(clip)
    got = []
    for k in range(n):
        f = out / f"{k}.jpg"
        if not f.exists():
            t = dur * (k + 0.5) / n
            subprocess.run([FF, "-hide_banner", "-loglevel", "error", "-y", "-ss", f"{t:.2f}", "-i", str(clip), "-frames:v", "1", "-vf", "scale=384:216", str(f)], check=False)
        if f.exists():
            got.append(Image.open(f))
    return got


def duration(clip: Path) -> float:
    r = subprocess.run([FF, "-hide_banner", "-i", str(clip)], capture_output=True, text=True)
    for line in r.stderr.splitlines():
        if "Duration:" in line:
            h, m, s = line.split("Duration:")[1].split(",")[0].strip().split(":")
            return int(h) * 3600 + int(m) * 60 + float(s)
    return 0.0


def main() -> None:
    listing, folder = Path(sys.argv[1]), Path(sys.argv[2])
    folder.mkdir(parents=True, exist_ok=True)
    rows = []
    for line in listing.read_text().splitlines():
        if not line.strip():
            continue
        vid, rel = line.split()
        clip = folder / f"{vid}.mp4"
        try:
            fetch(BASE + rel, clip)
            rows.append((vid, duration(clip), frames(clip)))
        except Exception as e:  # one bad clip must not stop the sheet
            print(f"{vid}: {e}")
    for s in range(0, len(rows), ROWS):
        part = rows[s : s + ROWS]
        sheet = Image.new("RGB", (120 + 5 * 388, len(part) * 220), "black")
        d = ImageDraw.Draw(sheet)
        for y, (vid, dur, fr) in enumerate(part):
            d.text((6, y * 220 + 90), f"{vid}\n{dur:.0f} s", fill="white")
            for x, im in enumerate(fr):
                sheet.paste(im, (120 + x * 388, y * 220 + 2))
        name = folder / f"sheet_{s // ROWS + 1:02d}.jpg"
        sheet.save(name, quality=80)
        print(name)


if __name__ == "__main__":
    main()
