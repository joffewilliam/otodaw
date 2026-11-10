"""Contact sheets of video clips with the time of each frame, to pick in-points.

    python -I clip_sheet.py <out folder> <count> <clip.mp4>...

Writes `<out folder>/<clip name>.jpg`, `count` frames spread over the clip, 6 per row.
"""
import sys
from pathlib import Path

import cv2
import numpy as np


def sheet(clip: Path, out: Path, count: int, cols: int = 6, w: int = 640) -> None:
    cap = cv2.VideoCapture(str(clip))
    fps = cap.get(cv2.CAP_PROP_FPS) or 30
    total = int(cap.get(cv2.CAP_PROP_FRAME_COUNT))
    cells = []
    for k in range(count):
        f = int(total * (k + 0.5) / count)
        cap.set(cv2.CAP_PROP_POS_FRAMES, f)
        ok, img = cap.read()
        if not ok:
            continue
        cell = cv2.resize(img, (w, int(round(img.shape[0] * w / img.shape[1]))), interpolation=cv2.INTER_AREA)
        cv2.rectangle(cell, (0, 0), (110, 30), (0, 0, 0), -1)
        cv2.putText(cell, f"{f / fps:.2f}", (6, 22), cv2.FONT_HERSHEY_SIMPLEX, 0.7, (255, 255, 255), 2)
        cells.append(cell)
    while len(cells) % cols:
        cells.append(np.zeros_like(cells[0]))
    rows = [np.hstack(cells[r : r + cols]) for r in range(0, len(cells), cols)]
    cv2.imwrite(str(out), np.vstack(rows), [cv2.IMWRITE_JPEG_QUALITY, 80])
    print(f"{out}  {total / fps:.1f} s at {fps:.0f} fps, {int(cap.get(3))}x{int(cap.get(4))}")


if __name__ == "__main__":
    folder, count = Path(sys.argv[1]), int(sys.argv[2])
    folder.mkdir(parents=True, exist_ok=True)
    for c in sys.argv[3:]:
        sheet(Path(c), folder / (Path(c).stem + ".jpg"), count)
