"""Tiles stills into one picture to look over: python -I sheet.py <out.jpg> <columns> <still>..."""
import sys, cv2, numpy as np
out, cols, files = sys.argv[1], int(sys.argv[2]), sys.argv[3:]
w = 1920 // cols; h = w * 9 // 16
tiles = []
for f in files:
    im = cv2.resize(cv2.imread(f), (w, h), interpolation=cv2.INTER_AREA)
    cv2.putText(im, f.rsplit("_", 1)[-1][:-4], (8, 22), 0, 0.6, (0, 255, 255), 2)
    tiles.append(im)
while len(tiles) % cols: tiles.append(np.zeros_like(tiles[0]))
cv2.imwrite(out, np.vstack([np.hstack(tiles[i:i + cols]) for i in range(0, len(tiles), cols)]), [cv2.IMWRITE_JPEG_QUALITY, 85])
