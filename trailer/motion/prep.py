"""Prepares what the motion scenes read: stock clips as frame sequences, an index of every app
take (frame times, playhead fit, marks), and the song's level per video frame.

    python -I prep.py [height=1080]

Writes work/motion/frames/<name>/0001.jpg ... and work/motion/data.json.
"""
import json
import subprocess
import sys
import wave
from pathlib import Path

import imageio_ffmpeg
import numpy as np

WORK = Path(__file__).resolve().parent.parent / "work"
OUT = WORK / "motion"
FF = imageio_ffmpeg.get_ffmpeg_exe()
FPS = 30

# name: (pexels id, start in the clip, speed, seconds of output)
CLIPS = {
    "sea": ("11287848", 1.0, 0.7, 6.0),
    "smash": ("16449783", 3.0, 0.5, 4.0),
    "surf": ("40200251", 1.0, 0.8, 8.0),
    "stacks": ("26256528", 0.9, 0.6, 4.0),
    "storm": ("36012150", 0.1, 1.0, 2.0),
    "storm2": ("36012150", 2.5, 1.0, 2.0),
    "sunrise": ("32132549", 2.0, 1.0, 2.0),
    "wave": ("20363746", 9.6, 0.9, 2.5),
    "flight": ("35837647", 1.0, 1.3, 4.0),
    "ridge": ("39306853", 1.0, 0.8, 8.0),
    "clouds": ("31308456", 1.0, 1.5, 4.0),
    "dive": ("35837645", 1.3, 1.0, 4.0),
    "bolt": ("5116864", 8.9, 1.0, 1.5),
    "fpv": ("2977311", 2.0, 1.2, 3.0),
}
TAKES = ["play_song", "shot_mixer", "shot_piano", "shot_browser", "shot_thread", "shot_type", "take_build"]


def clips(height):
    w = height * 16 // 9
    counts = {}
    for name, (clip, src, speed, secs) in CLIPS.items():
        d = OUT / "frames" / name
        n = int(round(secs * FPS))
        stamp = d / f"done_{height}_{clip}_{src}_{speed}_{secs}"
        if not stamp.exists():
            if d.exists():
                for f in d.iterdir():
                    f.unlink()
            d.mkdir(parents=True, exist_ok=True)
            subprocess.run(
                [FF, "-hide_banner", "-loglevel", "error", "-y", "-ss", str(src), "-i", str(WORK / "footage" / "src" / f"{clip}.mp4"),
                 "-vf", f"setpts=PTS/{speed},fps={FPS},scale={w}:{height}:force_original_aspect_ratio=increase:flags=lanczos,crop={w}:{height}",
                 "-frames:v", str(n), "-q:v", "2", str(d / "%04d.jpg")],
                check=True,
            )
            stamp.write_text("")
        counts[name] = len(list(d.glob("*.jpg")))
        print(name, counts[name])
    return counts


def takes():
    out = {}
    for name in TAKES:
        folder = WORK / "capture" / name
        files, times, clock = [], [], []
        for line in (folder / "stamps.csv").read_text().splitlines():
            f, t, ms = line.split(",")
            files.append(f)
            times.append(round(float(t), 4))
            clock.append(int(ms))
        info = {"files": files, "times": times, "marks": {}}
        sync = WORK / "capture" / f"{name}_sync.json"
        if sync.exists():
            d = json.loads(sync.read_text())
            for m in d.get("marks", []):
                info["marks"][m["what"]] = (m["ms"] - clock[0]) / 1000
            pts = [(fr / d["sr"], (ms - clock[0]) / 1000) for ms, fr, on in d.get("log", []) if on and fr > 0]
            if pts:
                b, a = np.polyfit([p[0] for p in pts], [p[1] for p in pts], 1)
                info["a"], info["b"] = float(a), float(b)
        out[name] = info
    return out


def levels():
    """Per video frame: the low end (kick, impacts), the top (snare, hats) and the whole mix, 0 to 1."""
    w = wave.open(str(WORK / "audio" / "anthem.wav"))
    sr = w.getframerate()
    x = np.frombuffer(w.readframes(w.getnframes()), np.int16).reshape(-1, w.getnchannels()).mean(axis=1) / 32768
    n = 4096
    win = np.hanning(n)
    freqs = np.fft.rfftfreq(n, 1 / sr)
    bands = {"low": (30, 120), "high": (2500, 9000), "all": (30, 16000)}
    out = {k: [] for k in bands}
    for f in range(int(len(x) / sr * FPS)):
        c = int((f + 0.5) / FPS * sr)
        seg = x[max(0, c - n // 2) : c + n // 2]
        seg = np.pad(seg, (0, n - len(seg)))
        mag = np.abs(np.fft.rfft(seg * win)) ** 2
        for k, (lo, hi) in bands.items():
            out[k].append(float(np.sqrt(mag[(freqs >= lo) & (freqs < hi)].sum())))
    for k in out:
        v = np.array(out[k])
        v = v / np.percentile(v, 99)
        out[k] = [round(float(min(1.0, a)), 3) for a in v]
    return out


if __name__ == "__main__":
    height = int(sys.argv[1]) if len(sys.argv) > 1 else 1080
    data = {"height": height, "clips": clips(height), "takes": takes(), "levels": levels()}
    (OUT / "data.json").write_text(json.dumps(data))
    print("data.json", (OUT / "data.json").stat().st_size)
