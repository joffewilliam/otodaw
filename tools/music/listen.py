"""Listening report from the audio analyzer (audio-analyzer-rs cli.exe, MIT, pinned in assets.lock.json).

    venv/Scripts/python.exe tools/music/listen.py <audio file>                  # print the key lines
    venv/Scripts/python.exe tools/music/listen.py compare <a> <b> [<out.txt>]   # A/B diff

render.py runs it on every render (reports/music/<song>/analysis.txt) and with --compare.
MUSIC_ANALYZER=<path to cli.exe> overrides the pinned copy. The analyzer's tempo guess can be double
the real tempo, so nothing here checks tempo.
"""
from __future__ import annotations

import json
import math
import os
import re
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from paths import HERE, TOOLS  # noqa: E402

PITCHES = {"C": 0, "C#": 1, "DB": 1, "D": 2, "D#": 3, "EB": 3, "E": 4, "F": 5, "F#": 6, "GB": 6, "G": 7,
           "G#": 8, "AB": 8, "A": 9, "A#": 10, "BB": 10, "B": 11, "CB": 11, "E#": 5, "B#": 0, "FB": 4}
BANDS = ["sub_bass", "bass", "low_mid", "mid", "upper_mid", "presence", "brilliance"]


def analyzer_exe() -> Path:
    raw = os.environ.get("MUSIC_ANALYZER", "").strip()
    if raw:
        return Path(raw)
    lock = json.loads((HERE / "assets.lock.json").read_text(encoding="utf-8"))
    a = next(a for a in lock["assets"] if a["name"] == "audio-analyzer")
    return (TOOLS / a["dest"] / "cli.exe").resolve()


def start(audio, out_txt):
    """Start the analyzer on audio, writing its output to out_txt. Returns the process, or a
    one-line reason when the analyzer is missing."""
    exe = analyzer_exe()
    if not exe.exists():
        return f"audio analyzer not found at {exe} (run tools/music/setup.py); no listening report"
    out_txt = Path(out_txt)
    out_txt.parent.mkdir(parents=True, exist_ok=True)
    f = open(out_txt, "wb")
    try:
        return subprocess.Popen([str(exe), str(audio)], stdout=f, stderr=subprocess.STDOUT)
    finally:
        f.close()


def finish(proc, out_txt, timeout=300):
    """Wait for start()'s process; return (text, None) or (None, reason)."""
    if isinstance(proc, str):
        return None, proc
    try:
        rc = proc.wait(timeout=timeout)
    except subprocess.TimeoutExpired:
        proc.kill()
        return None, f"audio analyzer took over {timeout} s; killed it"
    text = Path(out_txt).read_bytes().decode("utf-8", errors="replace")
    if rc != 0:
        return None, f"audio analyzer exited with code {rc}; output in {out_txt}"
    return text, None


def _num(pattern, text, cast=float):
    m = re.search(pattern, text)
    return cast(m.group(1)) if m else None


def _secs(stamp):
    m, s = stamp.split(":")
    return int(m) * 60 + float(s)   # the analyzer can print 1:60.0 for 2:00.0; this reads it right


def parse(text):
    """The analyzer's report -> dict of the numbers the pipeline uses."""
    d = {}
    m = re.search(r"Estimated key:\s+([A-G][#b]?) (major|minor) \(confidence: ([\d.]+)\)", text)
    if m:
        d["key"], d["key_confidence"] = f"{m.group(1)} {m.group(2)}", float(m.group(3))
    d["tempo"] = _num(r"Estimated tempo:\s+([\d.]+) BPM", text)
    d["tempo_confidence"] = _num(r"Estimated tempo:\s+[\d.]+ BPM \(confidence: ([\d.]+)\)", text)
    d["centroid_hz"] = _num(r"Spectral Centroid:\s+avg ([\d.]+) Hz", text)
    d["rolloff_hz"] = _num(r"Spectral Rolloff:\s+avg ([\d.]+) Hz", text)
    d["flatness"] = _num(r"Spectral Flatness:\s+avg ([\d.]+)", text)
    energy = text.split("Frequency Band Energy:", 1)[-1].split("Spectral Contrast", 1)[0]
    d["bands"] = {b: float(v) for b, v in re.findall(r"^\s+(\w+)\s+\(.*?\):\s+([\d.eE+-]+)", energy, re.M)
                  if b in BANDS}
    d["crest_db"] = _num(r"Crest factor:\s+([\d.]+) dB", text)
    d["lufs"] = _num(r"Integrated:\s+(-?[\d.]+) LUFS", text)
    d["true_peak_dbtp"] = _num(r"True peak:\s+(-?[\d.]+) dBTP", text)
    d["percussive_ratio"] = _num(r"Percussive ratio:\s+([\d.]+)", text)
    sect = text.split("Detecting section boundaries", 1)[-1]
    d["boundaries"] = [(_secs(t), float(c)) for t, c in
                       re.findall(r"^\s+(\d+:\d+\.\d+)s\s+\S+\s+\(confidence: ([\d.]+)\)", sect, re.M)]
    return d


def band_db(bands):
    """Band energies as dB of their sum (the raw numbers are tiny and hard to read)."""
    total = sum(bands.values())
    return {b: 10 * math.log10(max(v, 1e-12) / total) for b, v in bands.items()} if total > 0 else {}


def _clock(s):
    return f"{int(s // 60)}:{s % 60:04.1f}"


def summary_lines(d, bar_s=None):
    """Short ASCII lines for the render summary. bar_s: seconds per bar, to place section
    boundaries on bars (bar 1 = file start)."""
    out = []
    if "key" in d:
        out.append(f"key {d['key']} (confidence {d['key_confidence']:.2f})")
    if d.get("tempo") is not None:
        out.append(f"tempo guess {d['tempo']:.1f} BPM (can be double the real tempo)")
    if d.get("centroid_hz") is not None:
        out.append(f"brightness (spectral centroid) {d['centroid_hz']:.0f} Hz, rolloff {d['rolloff_hz']:.0f} Hz")
    if d.get("bands"):
        out.append("bands, dB of total: " + ", ".join(f"{b} {v:.1f}" for b, v in band_db(d["bands"]).items()))
    if d.get("crest_db") is not None:
        out.append(f"crest factor {d['crest_db']:.1f} dB")
    if d.get("boundaries"):
        parts = []
        for t, c in d["boundaries"]:
            where = f" bar {t / bar_s + 1:.1f}" if bar_s else ""
            parts.append(f"{_clock(t)}{where} ({c:.2f})")
        out.append(f"section boundaries ({len(parts)}): " + ", ".join(parts))
    return out


def compare(a, b, out_txt, timeout=300):
    """Run the analyzer's A/B compare (a = new, b = old). Returns (text, None) or (None, reason)."""
    exe = analyzer_exe()
    if not exe.exists():
        return None, f"audio analyzer not found at {exe} (run tools/music/setup.py); no compare"
    for p in (a, b):
        if not Path(p).exists():
            return None, f"compare: {p} does not exist"
    r = subprocess.run([str(exe), "compare", str(a), str(b)], capture_output=True, timeout=timeout)
    text = (r.stdout + r.stderr).decode("utf-8", errors="replace")
    Path(out_txt).parent.mkdir(parents=True, exist_ok=True)
    Path(out_txt).write_text(text, encoding="utf-8")
    if r.returncode != 0:
        return None, f"audio analyzer compare exited with code {r.returncode}; output in {out_txt}"
    return text, None


def compare_lines(text):
    """The rows of a compare report that changed (Delta is not ~same / match), ASCII only."""
    rows = []
    for line in text.splitlines():
        s = line.strip()
        if not s or s.startswith(("═", "──", "Track", "Compared")) or "Track A" in s:
            continue
        if re.search(r"~same|~match|\bmatch\b|both centred", s) or s.startswith(("Spotify", "Apple", "YouTube")):
            continue
        if re.search(r"\d", s):
            rows.append(s.replace("–", "-").replace("→", "->").encode("ascii", "replace").decode())
    return rows


def key_pc(name):
    """'E major' / 'c# minor' / 'Bb major' -> (pitch class, is_minor), or None."""
    m = re.fullmatch(r"\s*([A-Ga-g])([#b]?)\s+(major|minor)\s*", name or "", re.I)
    if not m:
        return None
    pc = PITCHES.get((m.group(1) + m.group(2)).upper())
    return None if pc is None else (pc, m.group(3).lower() == "minor")


def keys_agree(declared, heard):
    """'same', 'relative' (C major / A minor) or None."""
    a, b = key_pc(declared), key_pc(heard)
    if a is None or b is None:
        return None
    if a == b:
        return "same"
    if a[1] != b[1]:
        major, minor = (a, b) if not a[1] else (b, a)
        if (major[0] + 9) % 12 == minor[0]:
            return "relative"
    return None


def main(argv):
    if len(argv) >= 3 and argv[0] == "compare":
        out = argv[3] if len(argv) > 3 else "compare.txt"
        text, err = compare(argv[1], argv[2], out)
        if err:
            print(err)
            return 1
        print(f"compare saved to {out}")
        for line in compare_lines(text):
            print("  " + line)
        return 0
    if len(argv) == 1:
        out = Path(argv[0]).with_suffix(".analysis.txt")
        text, err = finish(start(argv[0], out), out)
        if err:
            print(err)
            return 1
        print(f"analysis saved to {out}")
        for line in summary_lines(parse(text)):
            print("  " + line)
        return 0
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
