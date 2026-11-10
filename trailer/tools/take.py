"""A recorded take of the app (record.mjs): frames by time, a video of a stretch, a contact sheet.

    python take.py cut <take folder> <start s> <end s> <out.mp4> [speed=1] [fps=30] [height=1080]
    python take.py sheet <take folder> <out.jpg> [start s] [end s] [count=24]

The recorder only stores a frame when the page changes, so a time maps to the last frame at or
before it.
"""
import bisect
import subprocess
import sys
from pathlib import Path

import cv2
import imageio_ffmpeg
import numpy as np

FF = imageio_ffmpeg.get_ffmpeg_exe()


class Take:
    def __init__(self, folder):
        self.folder = Path(folder)
        self.files, self.times, self.clock = [], [], []
        for line in (self.folder / "stamps.csv").read_text().splitlines():
            name, t, ms = line.split(",")
            self.files.append(name)
            self.times.append(float(t))
            self.clock.append(int(ms))
        self._at, self._img = -1, None

    @property
    def length(self) -> float:
        return self.times[-1]

    def at_clock(self, ms: int) -> float:
        """Take time of a wall clock time in ms (the marks a take script writes)."""
        return (ms - self.clock[0]) / 1000.0

    def index(self, t: float) -> int:
        return max(0, bisect.bisect_right(self.times, t) - 1)

    def frame(self, t: float) -> np.ndarray:
        """The picture on screen at take time `t`, BGR."""
        k = self.index(t)
        if k != self._at:
            img = cv2.imread(str(self.folder / self.files[k]))
            if img is None:  # a frame still being written, or lost: keep the one before it
                return self._img if self._img is not None else self.frame(self.times[max(0, k - 1)])
            self._at, self._img = k, img
        return self._img


def encoder(out, w: int, h: int, fps: float, crf: int = 16):
    """An ffmpeg process that takes raw BGR frames on stdin and writes H.264."""
    return subprocess.Popen(
        [FF, "-hide_banner", "-loglevel", "error", "-y", "-f", "rawvideo", "-pix_fmt", "bgr24", "-s", f"{w}x{h}", "-r", str(fps), "-i", "-",
         "-c:v", "libx264", "-preset", "medium", "-crf", str(crf), "-pix_fmt", "yuv420p", "-movflags", "+faststart", str(out)],
        stdin=subprocess.PIPE,
    )


def cut(folder, start, end, out, speed=1.0, fps=30.0, height=1080):
    take = Take(folder)
    first = take.frame(start)
    w = int(round(first.shape[1] * height / first.shape[0] / 2)) * 2
    enc = encoder(out, w, height, fps)
    n = int(round((end - start) / speed * fps))
    for k in range(n):
        img = take.frame(start + k / fps * speed)
        enc.stdin.write(cv2.resize(img, (w, height), interpolation=cv2.INTER_AREA).tobytes())
    enc.stdin.close()
    enc.wait()
    print(f"{out}: {n} frames, {n / fps:.2f} s")


def sheet(folder, out, start=0.0, end=None, count=24, cols=4, w=960):
    take = Take(folder)
    end = take.length if end is None else end
    cells = []
    for k in range(count):
        t = start + (end - start) * k / max(1, count - 1)
        img = take.frame(t)
        h = int(round(img.shape[0] * w / img.shape[1]))
        cell = cv2.resize(img, (w, h), interpolation=cv2.INTER_AREA)
        cv2.rectangle(cell, (0, 0), (150, 34), (0, 0, 0), -1)
        cv2.putText(cell, f"{t:.1f} s", (8, 25), cv2.FONT_HERSHEY_SIMPLEX, 0.8, (255, 255, 255), 2)
        cells.append(cell)
    while len(cells) % cols:
        cells.append(np.zeros_like(cells[0]))
    rows = [np.hstack(cells[r : r + cols]) for r in range(0, len(cells), cols)]
    cv2.imwrite(str(out), np.vstack(rows), [cv2.IMWRITE_JPEG_QUALITY, 82])
    print(out)


if __name__ == "__main__":
    a = sys.argv[1:]
    if a[0] == "cut":
        cut(a[1], float(a[2]), float(a[3]), a[4], *(float(x) for x in a[5:7]), *(int(x) for x in a[7:8]))
    elif a[0] == "sheet":
        nums = [float(x) for x in a[3:5]]
        sheet(a[1], a[2], *nums, **({"count": int(a[5])} if len(a) > 5 else {}))
    else:
        sys.exit(__doc__)
