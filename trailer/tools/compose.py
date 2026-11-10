"""Frame-by-frame compositor for the trailer.

A cut is a list of shots that follow one another (stock footage, recorded takes of the app, black)
plus text, flashes and fades laid over them by time. `render` draws every frame at the output
size and pipes it to ffmpeg, so cuts land on exact frames. Sizes in a cut are fractions of the
frame, so the same cut renders at 3840x2160 or as a small preview.
"""
import math
import subprocess
from pathlib import Path

import cv2
import numpy as np
from PIL import Image, ImageDraw, ImageFilter, ImageFont

from take import FF, Take

FONT = "C:/Windows/Fonts/bahnschrift.ttf"  # ships with Windows; variable weight and width


def clamp(x, lo=0.0, hi=1.0):
    return lo if x < lo else hi if x > hi else x


def smooth(x):
    x = clamp(x)
    return x * x * (3 - 2 * x)


def ease_out(x):
    return 1 - (1 - clamp(x)) ** 3


def lerp(a, b, p):
    return a + (b - a) * p


class Stock:
    """A stock clip read forward frame by frame; a jump back or far ahead seeks."""

    def __init__(self, path):
        self.path, self.cap, self.pos, self.img = str(path), None, -1, None

    def frame(self, t: float) -> np.ndarray:
        if self.cap is None:
            self.cap = cv2.VideoCapture(self.path)
            if not self.cap.isOpened():
                raise IOError(f"can't open {self.path}")
            self.fps = self.cap.get(cv2.CAP_PROP_FPS)
            self.count = int(self.cap.get(cv2.CAP_PROP_FRAME_COUNT))
        k = min(max(int(round(t * self.fps)), 0), self.count - 1)
        if k == self.pos and self.img is not None:
            return self.img
        if self.pos < 0 or k < self.pos or k > self.pos + 90:
            self.cap.set(cv2.CAP_PROP_POS_FRAMES, k)
            self.pos = k - 1
        while self.pos < k - 1:
            self.cap.grab()
            self.pos += 1
        ok, img = self.cap.read()
        self.pos = k
        if ok:
            self.img = img
        return self.img


class Frame:
    """What a render needs to draw: the output size and the opened sources."""

    def __init__(self, w: int, h: int, footage: Path):
        self.W, self.H, self.footage = w, h, Path(footage)
        self._stock, self._take, self._mask, self._lut, self._text = {}, {}, {}, {}, {}
        yy, xx = np.mgrid[0:h, 0:w].astype(np.float32)
        d = np.sqrt(((xx - w / 2) / (w / 2)) ** 2 + ((yy - h / 2) / (h / 2)) ** 2) / math.sqrt(2)
        v = np.clip(1 - 0.55 * np.clip(d - 0.35, 0, 1) ** 1.6 / 0.65**1.6, 0, 1)
        self.vignette = cv2.merge([(v * 255).astype(np.uint8)] * 3)

    def stock(self, clip) -> Stock:
        if clip not in self._stock:
            self._stock[clip] = Stock(self.footage / f"{clip}.mp4")
        return self._stock[clip]

    def take(self, folder) -> Take:
        if folder not in self._take:
            self._take[folder] = Take(folder)
        return self._take[folder]

    def place(self, img, s, tx, ty, border=cv2.BORDER_REPLICATE):
        """`img` scaled by `s` with its top left at (tx, ty), drawn on a frame-sized picture."""
        if s < 0.6:  # shrink in a filtered step first, or a big reduction aliases
            f = max(s, 0.05) / 0.9
            img = cv2.resize(img, None, fx=f, fy=f, interpolation=cv2.INTER_AREA)
            s /= f
        m = np.float32([[s, 0, tx], [0, s, ty]])
        return cv2.warpAffine(img, m, (self.W, self.H), flags=cv2.INTER_CUBIC if s > 0.9 else cv2.INTER_LINEAR, borderMode=border)

    def cover(self, img, zoom=1.0, cx=0.5, cy=0.5):
        """`img` filling the frame, enlarged by `zoom` about the point (cx, cy) of the picture."""
        h, w = img.shape[:2]
        s = max(self.W / w, self.H / h) * zoom
        tx = clamp(self.W / 2 - s * cx * w, self.W - s * w, 0)
        ty = clamp(self.H / 2 - s * cy * h, self.H - s * h, 0)
        if s == 1 and tx == 0 and ty == 0:
            return img.copy()
        return self.place(img, s, tx, ty)

    def look(self, img, dim=1.0, vignette=True):
        """The grade every stock shot gets: more contrast, cool shadows, darker edges."""
        key = round(dim, 3)
        if key not in self._lut:
            x = np.arange(256, dtype=np.float32) / 255
            curve = np.clip(x - 0.035 * np.sin(2 * math.pi * x), 0, 1)  # gentle S: darker lows, brighter highs
            shadow = (1 - x) ** 2
            b = np.clip(curve + 0.030 * shadow, 0, 1) * dim
            g = np.clip(curve + 0.006 * shadow, 0, 1) * dim
            r = np.clip(curve - 0.020 * shadow, 0, 1) * dim
            self._lut[key] = (np.dstack([b, g, r]).reshape(256, 1, 3) * 255).round().astype(np.uint8)
        out = cv2.LUT(img, self._lut[key])
        return cv2.multiply(out, self.vignette, scale=1 / 255) if vignette else out

    def card_mask(self, w, h, radius):
        key = (w, h, radius)
        if key not in self._mask:
            big = Image.new("L", (w, h), 0)
            ImageDraw.Draw(big).rounded_rectangle((0, 0, w - 1, h - 1), radius, fill=255)
            self._mask[key] = np.asarray(big)
        return self._mask[key]

    def text(self, lines, size, **style) -> np.ndarray:
        key = (repr(lines), round(size, 2), repr(sorted(style.items())))
        if key not in self._text:
            self._text[key] = text_image(lines, size, **style)
        return self._text[key]


def blend(under, over, alpha):
    """`over` on `under` through an 8-bit alpha picture (one channel)."""
    a3 = cv2.merge([alpha, alpha, alpha])
    return cv2.add(cv2.multiply(over, a3, scale=1 / 255), cv2.multiply(under, cv2.bitwise_not(a3), scale=1 / 255))


def text_image(lines, size, weight=700, width=78, tracking=0.06, color=(255, 255, 255), gap=0.22, shadow=0.7, align="center"):
    """Lines of text as a BGRA picture. A line is a string, or (string, options) where options
    override size (a multiple of `size`), weight, width, tracking and color for that line."""
    rows = []
    for line in lines:
        s, o = (line, {}) if isinstance(line, str) else line
        px = max(4, int(round(size * o.get("size", 1.0))))
        font = ImageFont.truetype(FONT, px)
        font.set_variation_by_axes([o.get("weight", weight), o.get("width", width)])
        tr = px * o.get("tracking", tracking)
        adv = [font.getlength(ch) + tr for ch in s]
        asc, desc = font.getmetrics()
        rows.append((s, font, adv, sum(adv) - tr, px, asc, o.get("color", color)))
    pad = int(size * 0.6) + 8
    tw = int(max(r[3] for r in rows)) + 2 * pad
    th = int(sum(r[4] for r in rows) + sum(r[4] for r in rows[:-1]) * gap) + 2 * pad
    img = Image.new("RGBA", (tw, th), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    y = pad
    for s, font, adv, w, px, asc, col in rows:
        x = pad if align == "left" else (tw - w) / 2
        for ch, a in zip(s, adv):
            d.text((x, y + (px - asc) * 0.0), ch, font=font, fill=tuple(col) + (255,))
            x += a
        y += px * (1 + gap)
    if shadow:
        soft = img.getchannel("A").filter(ImageFilter.GaussianBlur(size * 0.14)).point(lambda v: int(v * shadow))
        under = Image.new("RGBA", (tw, th), (0, 0, 0, 0))
        under.putalpha(soft)
        img = Image.alpha_composite(under, img)
    return cv2.cvtColor(np.asarray(img), cv2.COLOR_RGBA2BGRA)


def overlay(dst, bgra, cx, cy, opacity=1.0, scale=1.0):
    """A BGRA picture drawn on `dst` centred at pixel (cx, cy)."""
    if opacity <= 0:
        return
    if scale != 1.0:
        bgra = cv2.resize(bgra, None, fx=scale, fy=scale, interpolation=cv2.INTER_AREA if scale < 1 else cv2.INTER_LINEAR)
    h, w = bgra.shape[:2]
    x0, y0 = int(round(cx - w / 2)), int(round(cy - h / 2))
    sx0, sy0 = max(0, -x0), max(0, -y0)
    x1, y1 = min(dst.shape[1], x0 + w), min(dst.shape[0], y0 + h)
    x0, y0 = max(0, x0), max(0, y0)
    if x1 <= x0 or y1 <= y0:
        return
    part = bgra[sy0 : sy0 + y1 - y0, sx0 : sx0 + x1 - x0]
    a = part[:, :, 3]
    if opacity < 1:
        a = cv2.convertScaleAbs(a, alpha=opacity)
    dst[y0:y1, x0:x1] = blend(dst[y0:y1, x0:x1], np.ascontiguousarray(part[:, :, :3]), a)


# --- shots ---------------------------------------------------------------------------------


class Black:
    def __init__(self, level=0):
        self.level = level

    def draw(self, f: Frame, u: float, dur: float):
        return np.full((f.H, f.W, 3), self.level, np.uint8)


class StockShot:
    """Stock footage filling the frame. `zoom` and `centre` run from their first value to their
    second over the shot."""

    def __init__(self, clip, src=0.0, speed=1.0, zoom=(1.0, 1.06), centre=((0.5, 0.5), (0.5, 0.5)), dim=1.0, flip=False):
        self.clip, self.src, self.speed, self.zoom, self.centre, self.dim, self.flip = clip, src, speed, zoom, centre, dim, flip

    def draw(self, f: Frame, u: float, dur: float):
        img = f.stock(self.clip).frame(self.src + u * self.speed)
        p = clamp(u / dur) if dur > 0 else 0
        (ax, ay), (bx, by) = self.centre
        out = f.cover(img, lerp(*self.zoom, p), lerp(ax, bx, p), lerp(ay, by, p))
        if self.flip:
            out = cv2.flip(out, 1)
        return f.look(out, self.dim)


class AppShot:
    """A recorded take of the app. `view` is (cx, cy, z) at the start and at the end of the shot:
    the point of the take at the centre of the frame (fractions of the take's picture) and how
    many frame widths the take's full width spans. Below 1 the take sits as a card on `back`
    (another shot, blurred and darkened); from 1 up it fills the frame as a close-up. With `crop`
    the shot uses only that part of the take, and `view` counts in fractions of the part."""

    def __init__(self, take, src=0.0, speed=1.0, view=((0.5, 0.5, 0.9), (0.5, 0.5, 0.93)), back=None, back_dim=0.35, ease=smooth, radius=0.012, until=None, crop=None):
        self.take, self.src, self.speed, self.view, self.back, self.back_dim, self.ease, self.radius, self.until = take, src, speed, view, back, back_dim, ease, radius, until
        self.crop = crop  # (x0, y0, x1, y1) as fractions of the take: the part of it this shot uses

    def draw(self, f: Frame, u: float, dur: float):
        t = self.src + u * self.speed
        if self.until is not None:
            t = min(t, self.until)
        img = f.take(self.take).frame(t)
        if self.crop:
            h, w = img.shape[:2]
            x0, y0, x1, y1 = self.crop
            img = np.ascontiguousarray(img[int(y0 * h) : int(y1 * h), int(x0 * w) : int(x1 * w)])
        h, w = img.shape[:2]
        p = self.ease(u / dur) if dur > 0 else 0
        cx, cy, z = (lerp(a, b, p) for a, b in zip(*self.view))
        s = z * f.W / w
        if s * w >= f.W and s * h >= f.H:  # a close-up never shows past the edge of the take
            cx = clamp(cx, f.W / 2 / (s * w), 1 - f.W / 2 / (s * w))
            cy = clamp(cy, f.H / 2 / (s * h), 1 - f.H / 2 / (s * h))
        tx, ty = f.W / 2 - s * cx * w, f.H / 2 - s * cy * h
        covers = tx <= 0 and ty <= 0 and tx + s * w >= f.W and ty + s * h >= f.H
        if covers:
            return f.place(img, s, tx, ty)
        if self.back is not None:
            small = cv2.resize(self.back.draw(f, u, dur), (f.W // 8, f.H // 8), interpolation=cv2.INTER_AREA)
            small = cv2.GaussianBlur(small, (0, 0), f.W / 8 * 0.012)
            under = cv2.convertScaleAbs(cv2.resize(small, (f.W, f.H), interpolation=cv2.INTER_LINEAR), alpha=self.back_dim)
        else:
            under = np.full((f.H, f.W, 3), 8, np.uint8)
        # a soft shadow under the card, worked out small and enlarged
        q = 8
        sh = np.zeros((f.H // q, f.W // q), np.float32)
        off = f.H * 0.012
        cv2.rectangle(sh, (int(tx / q), int((ty + off) / q)), (int((tx + s * w) / q), int((ty + s * h + off) / q)), 1.0, -1)
        sh = cv2.GaussianBlur(sh, (0, 0), f.W / q * 0.014)
        keep = cv2.resize(((1 - 0.75 * sh) * 255).astype(np.uint8), (f.W, f.H), interpolation=cv2.INTER_LINEAR)
        under = cv2.multiply(under, cv2.merge([keep, keep, keep]), scale=1 / 255)
        card = f.place(img, s, tx, ty, cv2.BORDER_CONSTANT)
        alpha = f.place(f.card_mask(w, h, int(w * self.radius)), s, tx, ty, cv2.BORDER_CONSTANT)
        return blend(under, card, alpha)


# --- the cut -------------------------------------------------------------------------------


class Cut:
    """Shots in order, and what lies over them. Times are seconds from the start."""

    def __init__(self, length: float, fps: int = 30):
        self.length, self.fps = length, fps
        self.shots, self.texts, self.flashes, self.fades, self.dips = [], [], [], [], []

    def shot(self, start, shot, mix=0.0):
        """`shot` runs from `start` to the next shot. `mix` seconds of dissolve from the one before."""
        self.shots.append((start, shot, mix))

    def text(self, start, end, lines, size=0.09, at=(0.5, 0.5), fade_in=0.08, fade_out=0.25, drift=0.04, **style):
        """Text from `start` to `end`. `size` is the line height as a fraction of the frame
        height; `at` is its centre; `drift` is how much it grows while it is up."""
        self.texts.append(dict(start=start, end=end, lines=lines, size=size, at=at, fade_in=fade_in, fade_out=fade_out, drift=drift, style=style))

    def flash(self, at, strength=0.8, decay=0.18):
        self.flashes.append((at, strength, decay))

    def fade(self, start, end, a=1.0, b=0.0):
        """Picture brightness runs from `a` to `b` between `start` and `end` (text included)."""
        self.fades.append((start, end, a, b))

    def dip(self, start, end, level=0.45, edge=0.2):
        """Darkens the picture under text between `start` and `end`."""
        self.dips.append((start, end, level, edge))

    def frame(self, f: Frame, t: float) -> np.ndarray:
        shots = sorted(self.shots, key=lambda s: s[0])
        k = max((i for i, s in enumerate(shots) if s[0] <= t + 1e-9), default=0)
        start, shot, mix = shots[k]
        end = shots[k + 1][0] if k + 1 < len(shots) else self.length
        img = shot.draw(f, t - start, end - start)
        if mix > 0 and t - start < mix and k > 0:
            pstart, prev, _ = shots[k - 1]
            p = smooth((t - start) / mix)
            img = cv2.addWeighted(prev.draw(f, t - pstart, start - pstart), 1 - p, img, p, 0)
        for a, b, level, edge in self.dips:
            if a <= t < b:
                g = min(smooth((t - a) / edge), smooth((b - t) / edge)) if edge > 0 else 1
                img = cv2.convertScaleAbs(img, alpha=lerp(1, level, g))
        for x in self.texts:
            if not x["start"] <= t < x["end"]:
                continue
            u, left = t - x["start"], x["end"] - t
            op = min(clamp(u / x["fade_in"]) if x["fade_in"] > 0 else 1, clamp(left / x["fade_out"]) if x["fade_out"] > 0 else 1)
            grow = 1 + x["drift"]
            pic = f.text(x["lines"], x["size"] * f.H * grow, **x["style"])
            sc = lerp(1.0, grow, u / (x["end"] - x["start"])) / grow
            overlay(img, pic, x["at"][0] * f.W, x["at"][1] * f.H, op, sc)
        for at, strength, decay in self.flashes:
            if 0 <= t - at < decay * 6:
                img = cv2.convertScaleAbs(img, alpha=1, beta=255 * strength * math.exp(-(t - at) / decay))
        for a, b, va, vb in self.fades:
            if a <= t < b:
                img = cv2.convertScaleAbs(img, alpha=lerp(va, vb, smooth((t - a) / (b - a))))
        return img


def render(cut: Cut, out, footage, height=2160, start=0.0, end=None, audio=None, crf=15, preset="slow"):
    """Writes the cut (or the stretch from `start` to `end`) as H.264, with `audio` if given."""
    w = height * 16 // 9
    f = Frame(w, height, footage)
    end = cut.length if end is None else end
    n0, n1 = int(round(start * cut.fps)), int(round(end * cut.fps))
    out = Path(out)
    silent = out.with_name(out.stem + ".video.mp4") if audio else out
    enc = subprocess.Popen(
        [FF, "-hide_banner", "-loglevel", "error", "-y", "-f", "rawvideo", "-pix_fmt", "bgr24", "-s", f"{w}x{height}", "-r", str(cut.fps), "-i", "-",
         "-vf", "scale=out_color_matrix=bt709:out_range=tv", "-c:v", "libx264", "-preset", preset, "-crf", str(crf), "-pix_fmt", "yuv420p",
         "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709", "-color_range", "tv", "-movflags", "+faststart", str(silent)],
        stdin=subprocess.PIPE,
    )
    for k in range(n0, n1):
        enc.stdin.write(cut.frame(f, k / cut.fps).tobytes())
        if (k - n0) % 150 == 0:
            print(f"{k / cut.fps:6.2f} s", flush=True)
    enc.stdin.close()
    if enc.wait():
        raise RuntimeError("ffmpeg failed")
    if audio:
        length = (n1 - n0) / cut.fps
        subprocess.run(
            [FF, "-hide_banner", "-loglevel", "error", "-y", "-i", str(silent), "-ss", f"{start:.6f}", "-i", str(audio), "-map", "0:v", "-map", "1:a",
             "-c:v", "copy", "-af", "apad", "-c:a", "aac", "-b:a", "320k", "-ar", "48000", "-t", f"{length:.6f}", "-movflags", "+faststart", str(out)],
            check=True,
        )
        silent.unlink()
    print(f"{out}: {n1 - n0} frames")


def still(cut: Cut, t: float, out, footage, height=2160):
    f = Frame(height * 16 // 9, height, footage)
    cv2.imwrite(str(out), cut.frame(f, t), [cv2.IMWRITE_JPEG_QUALITY, 92])
    print(out)
