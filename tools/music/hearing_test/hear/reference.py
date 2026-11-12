"""Numbers measured from real tracks, and how a render compares with them.

    python reference.py build <out.json> --name "dubstep drop" --kind drop <audio files...>
    python reference.py build <out.json> --name "dubstep bass" --kind sound --bpm 140 <audio files...>

kind drop:  full mixes. The loudest 16 bars of each are measured. Tempo and bar 1 are found from the audio.
kind sound: one instrument on its own. The whole file is measured. --bpm is needed.

Only numbers are stored, never audio. To compare a render: python listen.py <file> --bpm N --against <out.json>"""
import argparse
import json
import os
import sys

import numpy as np
import soundfile as sf

import grid
import listen

BAND_KEYS = ["sub", "bass", "low_mid", "mid", "upper_mid", "presence", "air"]
# key, plain name, unit, smallest spread that counts as a real difference
MEASURES = [("held_top", "held sound above 2 kHz against the held sound under 2 kHz", "dB", 3.0),
            ("top_held", "share of the sound above 2 kHz that is held sound, not hits", "%", 5.0)] + \
           [(f"held_{k}", f"held sound in the {n} band ({lo}-{hi} Hz), against its total", "dB", 3.0)
            for k, (n, lo, hi) in zip(BAND_KEYS, listen.BANDS7)] + \
           [("note_move", "tone movement while a note is held", "dB", 0.5),
            ("tone_move", "tone movement inside a bar", "dB", 0.5),
            ("level_move", "level movement inside a bar", "dB", 2.0),
            ("crest", "crest factor", "dB", 1.5),
            ("width", "width, side share", "%", 2.0),
            ("width_hi", "width above 250 Hz, side share", "%", 4.0),
            ("tones", "different tones", "", 1.0),
            ("hits", "notes or hits per bar", "", 1.0)]


SHORT = {"held_top": "held sound above 2 kHz", "top_held": "held share above 2 kHz", "note_move": "movement while held",
         "tone_move": "tone movement", "level_move": "level movement", "crest": "crest factor", "width": "width",
         "width_hi": "width above 250 Hz", "tones": "different tones", "hits": "hits per bar",
         **{f"held_{k}": f"held {n}" for k, (n, _, _) in zip(BAND_KEYS, listen.BANDS7)}}


def flat(s):
    """The numbers of listen.summary() that get compared, by key."""
    out = {k: float(s[k]) for k, _, _, _ in MEASURES if k in s}
    for k, v in zip(BAND_KEYS, s.get("held", [])):
        out[f"held_{k}"] = float(v)
    return out


def loudest_bars(y, sr, bpm, offset, n=16, beats_per_bar=4):
    bar = int(round(beats_per_bar * 60.0 / bpm * sr))
    y = y[int(round(offset * sr)):]
    count = len(y) // bar
    if count <= n:
        return 1, max(count, 1)
    lv = np.array([10 * np.log10(np.mean(y[i * bar:(i + 1) * bar] ** 2) + 1e-12) for i in range(count)])
    k = int(np.argmax([lv[i:i + n].mean() for i in range(count - n + 1)]))
    return k + 1, k + n


def measure(path, kind, bpm=None):
    """Returns (profile entry, listen.analyse result) for one file."""
    y, sr = sf.read(path, always_2d=True)
    if kind == "drop":
        offset = 0.0
        if bpm is None:
            bpm, offset = grid.find_grid(y.mean(axis=1), sr)
        bars = loudest_bars(y, sr, bpm, offset)
    else:
        if bpm is None:
            raise SystemExit("--bpm is needed for kind sound")
        offset, bars = 0.0, None
    a = listen.analyse_audio(y, sr, bpm, bars=bars, offset=offset)
    s = listen.summary(a)
    if s is None:
        raise SystemExit(f"{path} is silent")
    return {"file": os.path.basename(path), "bpm": bpm, "offset": round(offset, 3), "bars": [a["first"], a["last"]],
            "measures": flat(s)}, a


def load(path):
    with open(path, encoding="utf-8") as fh:
        return json.load(fh)


def _tolerance(rv, floor):
    """How far one real track sits outside the range of the other real tracks, at most.
    A render has to be farther out than that before the difference counts."""
    if len(rv) < 3:
        return floor
    gaps = []
    for i, v in enumerate(rv):
        rest = rv[:i] + rv[i + 1:]
        gaps.append(max(min(rest) - v, v - max(rest), 0.0))
    return max(floor, max(gaps))


def judge(values, ref):
    """Each measure against the range of the real tracks. Returns (outside, inside), outside sorted by how far."""
    outside, inside = [], []
    for key, name, unit, floor in MEASURES:
        rv = [t["measures"][key] for t in ref["tracks"] if key in t["measures"]]
        if key not in values or not rv:
            continue
        lo, hi, v = min(rv), max(rv), values[key]
        tol = _tolerance(rv, floor)
        gap = lo - v if v < lo else v - hi if v > hi else 0.0
        row = {"key": key, "name": name, "unit": unit, "value": v, "lo": lo, "hi": hi, "gap": gap,
               "far": gap / tol, "side": "lower" if v < lo else "higher"}
        (outside if gap > tol else inside).append(row)
    outside.sort(key=lambda r: -r["far"])
    return outside, inside


def _num(v, unit):
    return f"{v:.0f}{unit}" if unit == "%" else f"{v:.1f} {unit}".strip()


def judge_text(values, ref):
    """values is listen.summary() or the flat form."""
    outside, inside = judge(flat(values) if "held" in values else values, ref)
    n = len(ref["tracks"])
    L = [f"against {n} real {'track' if n == 1 else 'tracks'} ({ref['name']}), largest difference first. "
         "A difference counts when it is larger than the real tracks differ from each other:"]
    for r in outside:
        L.append(f"  {r['name']}: {_num(r['value'], r['unit'])}; real: {_num(r['lo'], r['unit'])} to {_num(r['hi'], r['unit'])}; "
                 f"{r['side']} by {_num(r['gap'], r['unit'])}")
    if not outside:
        L.append("  no difference counts")
    if inside:
        L.append("  no difference in: " + "; ".join(SHORT[r["key"]] for r in inside))
    return "\n".join(L)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("cmd", choices=["build"])
    ap.add_argument("out")
    ap.add_argument("--name", required=True)
    ap.add_argument("--kind", choices=["drop", "sound"], required=True)
    ap.add_argument("--bpm", type=float)
    ap.add_argument("audio", nargs="+")
    a = ap.parse_args()
    tracks = []
    for p in a.audio:
        t, _ = measure(p, a.kind, a.bpm)
        tracks.append(t)
        print(f"{t['file']}: {t['bpm']:g} BPM, bars {t['bars'][0]}-{t['bars'][1]}")
    with open(a.out, "w", encoding="utf-8") as fh:
        json.dump({"name": a.name, "kind": a.kind, "tracks": tracks}, fh, indent=1)
    print("wrote", a.out)


if __name__ == "__main__":
    sys.exit(main())
