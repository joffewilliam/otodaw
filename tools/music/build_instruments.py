"""Build the recorded instruments in <repo>/instruments from open-licensed sample libraries.

One recipe per instrument: <repo>/instruments_src/<id>.toml (the keys are in
docs/instrument_files.md, "Building the recorded instruments"). The output is an instrument
folder per recipe: instrument.toml and FLAC files (docs/instrument_files.md is the format).

    python tools/music/build_instruments.py                 build every instrument, then check them
    python tools/music/build_instruments.py violin cello    only these
    python tools/music/build_instruments.py --no-check      build only
    python tools/music/build_instruments.py --check-only    check what is built
    python tools/music/build_instruments.py --demos <dir>   render a demo phrase of each into <dir>
    python tools/music/build_instruments.py --copy-to <dir> copy the built folders into <dir>

Needs: Python 3.11 or later with numpy, scipy and soundfile (tools/music/requirements.txt), and
the source libraries in the tools folder of the settings (VCSL, VSCO-2-CE, libs/<name>;
setup.py fetches them). The checks and the demos also need the Rust toolchain (cargo): they
play every instrument through the app's own player (editor/songrender/tests/
recorded_instruments.rs).
"""
import argparse
import hashlib
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import tomllib
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

import numpy as np
import soundfile as sf
from scipy import signal

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import sample_loop  # noqa: E402
REPO = HERE.parent.parent
RECIPES = REPO / "instruments_src"
OUT = REPO / "instruments"
REPORTS = REPO / "reports" / "instruments"
# raise it when the processing changes, so every instrument is built again
VERSION = 14
BUILT_BY = "# Built by tools/music/build_instruments.py"

# The loudness every instrument is set to: the loudest 400 ms of a mezzo-forte (velocity 80)
# note in the middle of its range, RMS in dBFS, at the instrument's own Volume.
TARGET_DB = -28.0
MF = 80 / 127
# The peak a single note at full velocity may reach.
CEILING_DB = -1.0
BUDGET_BYTES = int(1.4e9)

PC = {"c": 0, "d": 2, "e": 4, "f": 5, "g": 7, "a": 9, "b": 11}
NOTE_RE = re.compile(r"(?<![A-Za-z])([A-Ga-g])(#|s|b)?(-?\d)(?![0-9])")
DYN_WORDS = {"ppp": 1, "pp": 2, "p": 3, "soft": 3, "mp": 4, "mf": 5, "f": 6, "loud": 6, "ff": 7, "fff": 8}
NAMES = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"]


def key_name(k):
    return f"{NAMES[k % 12]}{k // 12 - 1}"


def tools_folder():
    """The folder of the source libraries: MUSIC_SOURCES, or the settings' tools folder."""
    env = os.environ.get("MUSIC_SOURCES")
    if env:
        return Path(env)
    sys.path.insert(0, str(HERE))
    import settings
    return Path(settings.CURRENT.tools)


# ---------------------------------------------------------------- reading sources

def note_number(letter, accidental, octave):
    return 12 * (int(octave) + 1) + PC[letter.lower()] + (1 if accidental in ("#", "s") else -1 if accidental == "b" else 0)


def parse_name(stem, rx):
    """(note or None, dyn, rr) of a file name. `rx` may name the groups note, dyn and rr; with no
    pattern the note is the first note-looking word, the dynamic `v2`, `vl2` or a word (p, mf,
    ff), the round robin `rr2` or a last number."""
    note = dyn = rr = None
    if rx is not None:
        m = rx.search(stem)
        if not m:
            return None
        g = m.groupdict()
        if g.get("note"):
            n = NOTE_RE.fullmatch(g["note"]) or re.fullmatch(r"([A-Ga-g])(#|s|b)?(-?\d)", g["note"])
            if not n:
                raise SystemExit(f"'{g['note']}' in {stem} is not a note name")
            note = note_number(*n.groups())
        elif g.get("index") is not None:
            note = ("index", int(g["index"]))
        dyn, rr = g.get("dyn"), g.get("rr")
        if "note" not in rx.groupindex and "index" not in rx.groupindex:
            note = ("label", g.get("label", ""))  # no note in the name: a kit hit, or a pitch to measure
    s = stem.replace("-", "_")
    if note is None:
        m = NOTE_RE.search(s)
        if not m:
            return None
        note = note_number(*m.groups())
    if dyn is None:
        m = re.search(r"(?:_|^)(?:vl|v|dyn)(\d+)(?=_|$)", s.lower())
        if m:
            dyn = m.group(1)
        else:
            dyn = next((t for t in re.split(r"[_ ]", s.lower()) if t in DYN_WORDS), "1")
    if rr is None:
        m = re.search(r"rr(\d+)", s.lower()) or re.search(r"_(\d{1,2})(?:_[A-Za-z]+)?$", s)
        rr = m.group(1) if m else "1"
    return note, dyn, rr


def dyn_rank(d):
    d = str(d).lower()
    return (0, int(d)) if d.isdigit() else (0, DYN_WORDS[d]) if d in DYN_WORDS else (1, d)


def rr_rank(r):
    r = str(r)
    return (0, int(r), "") if r.isdigit() else (1, 0, r)


def smpl_loop(path):
    """The first loop of a WAV file's smpl chunk as (start, end), end exclusive; or None."""
    try:
        with open(path, "rb") as f:
            head = f.read(12)
            if head[:4] != b"RIFF" or head[8:12] != b"WAVE":
                return None
            while True:
                h = f.read(8)
                if len(h) < 8:
                    return None
                tag, size = h[:4], struct.unpack("<I", h[4:])[0]
                if tag == b"smpl":
                    d = f.read(size)
                    if len(d) >= 60 and struct.unpack("<I", d[28:32])[0] >= 1:
                        start, end = struct.unpack("<II", d[44:52])
                        return (start, end + 1) if end > start else None
                    return None
                f.seek(size + (size & 1), 1)
    except OSError:
        return None


def sfz_regions(path, defines=None, seen=None):
    """The regions of an SFZ file with the opcodes they inherit: {sample path (lower case, /):
    opcodes}. Reads #include and #define."""
    path = Path(path)
    text = path.read_text(encoding="utf-8", errors="replace")
    defines = {} if defines is None else defines
    out, level = {}, {"control": {}, "global": {}, "master": {}, "group": {}, "region": None}
    order = ["control", "global", "master", "group", "region"]

    def flush():
        r = level["region"]
        if r is not None and "sample" in r:
            ops = {}
            for k in order[1:]:
                ops.update(level[k] or {})
            base = level["control"].get("default_path", "")
            out[(base + ops["sample"]).replace("\\", "/").lower()] = ops

    # opcodes go to the header opened last
    last = {"name": "global"}

    def feed(text, folder):
        text = re.sub(r"//[^\n]*", "", text)
        for line in text.splitlines():
            line = line.strip()
            m = re.match(r'#include\s+"([^"]+)"', line)
            if m:
                for base in (folder, path.parent, path.parent.parent):
                    inc = base / m.group(1)
                    if inc.is_file():
                        feed(inc.read_text(encoding="utf-8", errors="replace"), folder)
                        break
                continue
            m = re.match(r"#define\s+(\$\w+)\s+(\S+)", line)
            if m:
                defines[m.group(1)] = m.group(2)
                continue
            for var, val in sorted(defines.items(), key=lambda kv: -len(kv[0])):
                line = line.replace(var, val)
            for tok in re.split(r"(<\w+>)", line):
                tok = tok.strip()
                if not tok:
                    continue
                h = re.fullmatch(r"<(\w+)>", tok)
                if h:
                    flush()
                    name = h.group(1)
                    level["region"] = None
                    if name in order:
                        for lower in order[order.index(name) + 1:]:
                            level[lower] = {} if lower != "region" else None
                        level[name] = {}
                        last["name"] = name
                    else:
                        last["name"] = "other"
                    continue
                if last["name"] == "other":
                    continue
                for m in re.finditer(r"(\w+)=(.*?)(?=\s+\w+=|$)", tok):
                    level[last["name"]][m.group(1)] = m.group(2).strip()

    feed(text, path.parent)
    flush()
    return out


def read_audio(path):
    """(frames x channels float64, rate). At most two channels."""
    x, sr = sf.read(str(path), dtype="float64", always_2d=True)
    return x[:, :2], sr


# ---------------------------------------------------------------- measuring

def yin(seg, sr, fmin, fmax, threshold=0.12):
    """YIN on one frame: Hz or None. The same steps as songrender's analysis::pitch::yin_pitch."""
    seg = seg - seg.mean()
    if len(seg) < 512 or np.max(np.abs(seg)) < 1e-6:
        return None
    tau_max = min(int(sr / fmin), len(seg) // 2)
    tau_min = max(2, int(sr / fmax))
    if tau_max <= tau_min + 2:
        return None
    w = len(seg) - tau_max
    n = 1 << int(np.ceil(np.log2(len(seg) * 2)))
    acf = np.fft.irfft(np.conj(np.fft.rfft(seg[:w], n)) * np.fft.rfft(seg, n), n)[:tau_max + 1]
    cs = np.concatenate([[0.0], np.cumsum(seg ** 2)])
    taus = np.arange(tau_max + 1)
    d = cs[w] + (cs[taus + w] - cs[taus]) - 2 * acf
    d[0] = 0
    cmnd = np.ones_like(d)
    cmnd[1:] = d[1:] * np.arange(1, len(d)) / np.maximum(np.cumsum(d[1:]), 1e-12)
    tau = None
    for t in range(tau_min, tau_max - 1):
        if cmnd[t] < threshold:
            while t + 1 < tau_max and cmnd[t + 1] < cmnd[t]:
                t += 1
            tau = t
            break
    if tau is None:
        tau = tau_min + int(np.argmin(cmnd[tau_min:tau_max]))
        if cmnd[tau] > 0.4:
            return None
    if 1 <= tau < len(cmnd) - 1:
        y0, y1, y2 = cmnd[tau - 1], cmnd[tau], cmnd[tau + 1]
        den = y0 - 2 * y1 + y2
        tau = tau + (0.5 * (y0 - y2) / den if abs(den) > 1e-12 else 0)
    return sr / tau


# Where a note's pitch is read: frames of FRAME_S seconds starting this long after its start.
# recorded_instruments.rs reads a rendered note the same way.
FRAME_STARTS = [0.1 + 0.1 * i for i in range(14)]
FRAME_S = 0.2


def pitch_of(x, sr, guess=None, wide=False):
    """The pitch of a trimmed note as a MIDI number (median over frames), or None. `guess` (a
    MIDI number) keeps the search within half an octave of it. Frames more than 20 dB under
    the loudest frame are not read: there the note has died away."""
    m = x.mean(axis=1) if x.ndim == 2 else x
    if guess is None:
        fmin, fmax = 25.0, 4500.0
    else:
        f = 440.0 * 2 ** ((guess - 69) / 12)
        fmin, fmax = (f / 2.6, f * 2.6) if wide else (f * 0.72, f * 1.4)
    need = max(FRAME_S, 2.5 / fmin)
    got = []
    for s in FRAME_STARTS:
        a, b = int(s * sr), int((s + need) * sr)
        if b > len(m):
            break
        hz = yin(m[a:b], sr, fmin, fmax)
        if hz:
            got.append((69 + 12 * np.log2(hz / 440.0), float(np.sqrt(np.mean(m[a:b] ** 2)))))
    if got:
        top = max(r for _, r in got)
        got = [g for g, r in got if r >= 0.1 * top]
    if not got and len(m) > int(0.03 * sr):
        # a short note: one frame over what there is, after the attack
        a = min(int(0.02 * sr), len(m) // 4)
        seg = m[a:a + int(need * sr)]
        if len(seg) >= 2.2 * sr / fmin:
            hz = yin(seg, sr, fmin, fmax)
            if hz:
                got.append(69 + 12 * np.log2(hz / 440.0))
    if not got:
        return None
    # vibrato swings round the note: the mean of the frames near the median
    got.sort()
    med = got[len(got) // 2]
    return float(np.mean([g for g in got if abs(g - med) <= 0.6]))


def spectrum(x, sr, start=0.1, length=1.5):
    """Magnitudes of a note's sound from `start` s on, and the width of a bin in Hz."""
    m = x.mean(axis=1) if x.ndim == 2 else x
    seg = m[int(start * sr):int((start + length) * sr)]
    if len(seg) < int(0.25 * sr):
        seg = m[:int(length * sr)]
    n = 1 << 18
    mag = np.abs(np.fft.rfft(seg * np.hanning(len(seg)), n))
    return mag, sr / n


def peak_near(mag, hz_bin, hz, cents):
    """The strongest partial within `cents` of `hz`: (its frequency, its power)."""
    a = int(hz * 2 ** (-cents / 1200) / hz_bin)
    b = int(np.ceil(hz * 2 ** (cents / 1200) / hz_bin)) + 1
    if a < 1 or b >= len(mag) - 1:
        return hz, 0.0
    i = a + int(np.argmax(mag[a:b]))
    y0, y1, y2 = mag[i - 1], mag[i], mag[i + 1]
    d = y0 - 2 * y1 + y2
    off = 0.5 * (y0 - y2) / d if d != 0 else 0.0
    return (i + float(np.clip(off, -0.5, 0.5))) * hz_bin, float(y1 * y1)


def partial_pitch(x, sr, note, first_only=False):
    """The pitch of a note whose period can't be read (a drum with a pitch, a tremolo, a very
    high or low note), from its partials. Of the note's first four harmonics, the lowest whose
    strongest partial within 6 semitones holds 2% of the power of the four is the one read;
    `first_only` reads the note's own partial whatever its power (a timpani, whose other
    partials are not harmonics). The pitch is that partial's when it is within 80 cents of the
    harmonic, else None: the sound's strongest partial there is another note's. The check in
    editor/songrender/tests/recorded_instruments.rs reads the same way."""
    f = 440.0 * 2 ** ((note - 69) / 12)
    mag, hz_bin = spectrum(x, sr)
    hs = (1,) if first_only else (1, 2, 3, 4)
    found = [peak_near(mag, hz_bin, h * f, 600.0) for h in hs]
    total = sum(pw for _, pw in found)
    if total <= 0:
        return None
    for h, (hz, pw) in zip(hs, found):
        if pw >= 0.02 * total:
            cents = 1200 * np.log2(hz / (h * f))
            return note + cents / 100 if abs(cents) <= 80 else None
    return None


def note_pitch(x, sr, note):
    """A note's pitch as a MIDI number: its period when that reads within 0.95 semitone of the
    note, else its partials, else what the period read."""
    pt = pitch_of(x, sr, note)
    if pt is not None and abs(pt - note) <= 0.95:
        return pt
    alt = partial_pitch(x, sr, note)
    if alt is not None and abs(alt - note) <= 0.8:
        return alt
    return pt


def env_db(x, sr, win_ms=2.0):
    """RMS envelope in dB over windows of `win_ms`, and the window's length in frames."""
    m = np.max(np.abs(x), axis=1)
    w = max(1, int(sr * win_ms / 1000))
    n = len(m) // w
    if n == 0:
        return np.array([-200.0]), w
    e = np.sqrt(np.mean(m[:n * w].reshape(n, w) ** 2, axis=1))
    return 20 * np.log10(np.maximum(e, 1e-10)), w


def loud_db(x, sr, win_s=0.4):
    """The loudest `win_s` seconds, RMS in dBFS (power mean of the channels)."""
    p = np.mean(x ** 2, axis=1)
    w = min(len(p), int(win_s * sr))
    if w == 0:
        return -200.0
    c = np.concatenate([[0.0], np.cumsum(p)])
    return 10 * np.log10(max(np.max(c[w:] - c[:-w]) / w, 1e-20))


def noise_floor_range_db(x, sr):
    """Peak over the quietest 50 ms that isn't digital silence, in dB."""
    e, _ = env_db(x, sr, 50.0)
    e = e[e > -110.0]
    peak = 20 * np.log10(max(np.max(np.abs(x)), 1e-10))
    return peak - float(np.min(e)) if len(e) else 0.0


# ---------------------------------------------------------------- processing

def to_rate(x, sr):
    """Sources above 48 kHz come down to 48 kHz; 44.1 and 48 kHz stay as they are."""
    if sr <= 48000:
        return x, sr
    from fractions import Fraction
    fr = Fraction(48000, sr)
    return signal.resample_poly(x, fr.numerator, fr.denominator, axis=0), 48000


def trim(x, sr, loop=None, start_db=-40.0, end_db=-60.0, pre_ms=3.0):
    """Cut the silence before the sound (the attack stays: the cut is `pre_ms` before the
    level first comes within `start_db` of the peak) and after it. Returns the audio, the
    loop moved by the cut, and the frames cut from the start."""
    e, w = env_db(x, sr)
    peak = float(np.max(e))
    on = np.flatnonzero(e > peak + start_db)
    a = max(0, int(on[0]) * w - int(pre_ms * sr / 1000)) if len(on) else 0
    if loop:
        a = min(a, loop[0])
        b = min(len(x), loop[1] + 64)
    else:
        live = np.flatnonzero(e > peak + end_db)
        b = min(len(x), (int(live[-1]) + 1) * w + int(0.05 * sr)) if len(live) else len(x)
    y = x[a:b].copy()
    fi = min(len(y), max(1, int(0.001 * sr)))
    if a > 0:
        y[:fi] *= np.linspace(0.0, 1.0, fi)[:, None]
    if not loop:
        fo = min(len(y), int(0.03 * sr))
        y[len(y) - fo:] *= np.linspace(1.0, 0.0, fo)[:, None]
    return y, ((loop[0] - a, loop[1] - a) if loop else None), a


def shorten(x, sr, max_s, fade_s):
    """Keep at most `max_s` seconds, fading out over the last `fade_s`."""
    n = int(max_s * sr)
    if max_s <= 0 or len(x) <= n:
        return x
    y = x[:n].copy()
    f = min(n, int(fade_s * sr))
    y[n - f:] *= (np.cos(np.linspace(0.0, np.pi / 2, f)) ** 2)[:, None]
    return y


def is_mono(x):
    """A stereo file whose sides differ by less than -35 dB of its middle."""
    if x.shape[1] == 1:
        return True
    mid, side = (x[:, 0] + x[:, 1]) / 2, (x[:, 0] - x[:, 1]) / 2
    return np.sqrt(np.mean(side ** 2)) < 10 ** (-35 / 20) * max(np.sqrt(np.mean(mid ** 2)), 1e-12)


def repitch(x, semis):
    """The audio `semis` semitones higher (shorter), by FFT resampling."""
    if abs(semis) < 1e-4:
        return x
    n = len(x)
    pad = int(2 ** np.ceil(np.log2(n)))
    y = np.zeros((pad, x.shape[1]))
    y[:n] = x
    ratio = 2 ** (semis / 12)
    out = signal.resample(y, int(round(pad / ratio)), axis=0)
    return out[:int(round(n / ratio))]


def write_flac(path, x, sr, bits, seed):
    """Normalise to -1 dBFS and write. Returns the gain in dB that restores the level. 16-bit
    files get TPDF dither."""
    peak = float(np.max(np.abs(x)))
    if peak < 1e-9:
        raise ValueError(f"{path.name}: the source is silent")
    g = 10 ** (CEILING_DB / 20) / peak
    y = x * g
    if bits == 16:
        rng = np.random.default_rng(seed)
        y = y + (rng.random(y.shape) - rng.random(y.shape)) / 32768.0
    y = np.clip(y, -1.0, 1.0 - 1e-7)
    path.parent.mkdir(parents=True, exist_ok=True)
    sf.write(str(path), y, sr, format="FLAC", subtype="PCM_16" if bits == 16 else "PCM_24")
    return -20 * np.log10(g)


# ---------------------------------------------------------------- one instrument

class Problem(Exception):
    pass


def source_root(recipe_part, recipe, tools):
    src = recipe_part.get("source", recipe.get("source"))
    if not src:
        raise Problem("no source")
    root = tools / src
    if not root.is_dir():
        raise Problem(f"the source folder {root} is not there")
    return root


def collect(part, recipe, tools):
    """The files of one part: dicts with path, note, dyn, rr."""
    root = source_root(part, recipe, tools)
    folders = part.get("folders") or [part.get("folder", "")]
    rx = re.compile(part["match"]) if part.get("match") else None
    skip = re.compile(part["skip"]) if part.get("skip") else None
    out = []
    table = part.get("files")  # file name -> key, for names that hold no note
    mic_folders, mic_suffixes = part.get("mic_folders"), part.get("mic_suffixes")
    gains = part.get("mic_gains_db") or [0.0] * len(mic_folders or mic_suffixes or [1])
    for folder in folders:
        d = root / folder
        first = d / mic_folders[0] if mic_folders else d
        if not first.is_dir():
            raise Problem(f"the folder {first} is not there")
        for p in sorted(first.iterdir()):
            if p.suffix.lower() not in (".wav", ".flac", ".ogg") or (skip and skip.search(p.stem)):
                continue
            stem = p.stem
            if mic_suffixes:
                if not stem.endswith(mic_suffixes[0]):
                    continue
                stem = stem[:-len(mic_suffixes[0])]
            if table is not None:
                if stem not in table:
                    continue
                got = parse_name(stem, rx) if rx is not None else None
                note, dyn, rr = int(table[stem]), (got[1] if got else "1"), (got[2] if got else "1")
            else:
                got = parse_name(stem, rx)
                if got is None:
                    continue
                note, dyn, rr = got
            e = {"path": p, "note": note, "dyn": dyn, "rr": rr}
            if isinstance(note, tuple):
                if note[0] == "index":
                    e["note"] = part.get("index_base", 0) + part.get("index_step", 1) * note[1]
                else:
                    e["note"], e["label"] = -1, note[1]
            if mic_folders and mic_suffixes:  # each microphone has its own folder and name ending
                e["mics"] = [(d / m / (stem + sfx + p.suffix), g) for m, sfx, g in zip(mic_folders, mic_suffixes, gains)]
            elif mic_folders:
                e["mics"] = [(d / m / p.name, g) for m, g in zip(mic_folders, gains)]
            elif mic_suffixes:
                e["mics"] = [(d / (stem + sfx + p.suffix), g) for sfx, g in zip(mic_suffixes, gains)]
            if "mics" in e:
                miss = [str(m) for m, _ in e["mics"] if not m.is_file()]
                if miss:
                    continue  # a hit one microphone lacks
            out.append(e)
    if table is not None:
        miss = sorted(set(table) - {e["path"].stem for e in out})
        if miss:
            raise Problem(f"files of the table are not in {folders}: {', '.join(miss)}")
    if not out:
        raise Problem(f"no files in {folders} match {part.get('match', 'a note name')}")
    return out


def pick_dyns(dyns, part, most):
    """The dynamics to keep, soft to loud: `dyn` of the part, or at most `most` spread over
    what there is (the softest, the loudest and the middle)."""
    have = sorted(set(dyns), key=dyn_rank)
    if part.get("dyn"):
        want = [str(d) for d in part["dyn"]]
        miss = [d for d in want if d not in have]
        if miss:
            raise Problem(f"dynamics {miss} are not in the source (it has {have})")
        return want
    if len(have) <= most:
        return have
    idx = sorted({round(i * (len(have) - 1) / (most - 1)) for i in range(most)}) if most > 1 else [len(have) // 2]
    return [have[i] for i in idx]


def thin(notes, step):
    """Of the sampled notes, the ones to keep so that kept notes are at least `step` apart; the
    top note stays."""
    notes = sorted(notes)
    if step <= 1 or len(notes) < 3:
        return notes
    keep = [notes[0]]
    for n in notes[1:]:
        if n - keep[-1] >= step:
            keep.append(n)
    if keep[-1] != notes[-1]:
        if notes[-1] - keep[-1] < 2 and len(keep) > 1:
            keep[-1] = notes[-1]
        else:
            keep.append(notes[-1])
    return keep


def octave_shift(entries, opts, cache):
    """How many octaves the file names of a part are off: measured on a few of its files."""
    if "octave" in opts and opts["octave"] != "auto":
        return int(opts["octave"])
    notes = sorted({e["note"] for e in entries})
    probe = [notes[len(notes) // 4], notes[len(notes) // 2], notes[(3 * len(notes)) // 4]]
    offs = []
    for n in probe:
        e = next(e for e in entries if e["note"] == n)
        x, sr, _ = prepared(e, opts, cache)
        p = pitch_of(x, sr)
        if p is not None:
            offs.append(round((p - n) / 12))
    if not offs:
        return 0
    return int(sorted(offs)[len(offs) // 2])


def drum_pitch(x, sr, lo, hi):
    """The pitch of a timpani hit as a MIDI number, or None. Its partials sit near 1, 1.5 and 2
    times its pitch: the pitch is the lowest strong partial that has another about a fifth
    above it, else the strongest partial between `lo` and `hi`."""
    mag, hz_bin = spectrum(x, sr, 0.15, 1.5)
    f_lo, f_hi = 440.0 * 2 ** ((lo - 1 - 69) / 12), 440.0 * 2 ** ((hi + 20 - 69) / 12)
    mm = mag.copy()
    mm[:int(f_lo / hz_bin)] = 0
    mm[int(f_hi / hz_bin):] = 0
    peaks = []
    for _ in range(8):
        i = int(np.argmax(mm))
        if mm[i] <= 0:
            break
        hz, pw = peak_near(mag, hz_bin, i * hz_bin, 30.0)
        peaks.append((69 + 12 * np.log2(hz / 440.0), np.sqrt(pw)))
        mm[int(i * 0.94):int(i * 1.06) + 1] = 0
    if not peaks:
        return None
    top = max(v for _, v in peaks)
    strong = sorted((pt, v) for pt, v in peaks if v >= top * 10 ** (-16 / 20))
    inside = [(pt, v) for pt, v in strong if lo - 0.5 <= pt <= hi + 0.5]
    for pt, _ in inside:
        if any(6.3 <= q - pt <= 7.4 for q, _ in strong):
            return float(pt)
    return float(max(inside, key=lambda t: t[1])[0]) if inside else None


def notes_by_pitch(entries, part, opts, cache, notes_out):
    """Files whose names have no note (`label` in the pattern names a tuning): the note is the
    nearest one to the pitch of the label's loudest file (`drum_pitch`), inside `pitch_range`.
    Of the labels on one note, the one nearest the note stays."""
    lo, hi = part.get("pitch_range", [24, 96])
    best, pitches = {}, {}
    for label in sorted({e["label"] for e in entries}):
        mine = [e for e in entries if e["label"] == label]
        probe = sorted(mine, key=lambda e: (dyn_rank(e["dyn"]), rr_rank(e["rr"])))[-1]
        x, sr, _ = prepared(probe, opts, cache)
        pitch = drum_pitch(x, sr, lo, hi) if len(x) >= int(0.5 * sr) else None
        if pitch is None:
            notes_out.append(f"{label}: no pitch found, left out")
            continue
        note = int(round(pitch))
        pitches[label] = pitch
        if note not in best or abs(pitch - note) < best[note][0]:
            best[note] = (abs(pitch - note), label)
    out = []
    for note, (_, label) in sorted(best.items()):
        for e in entries:
            if e["label"] == label:
                e["note"] = note
                e["partials"] = True
                e["label_pitch"] = pitches[label]
                out.append(e)
    if not out:
        raise Problem("no file's pitch could be measured")
    return out


def prepared(e, opts, cache):
    """A source file read, at 48 kHz or less, trimmed and shortened: (audio, rate, loop).
    With `_full` in the options (a pitched instrument, whose files `auto_loops` shortens or
    loops later) it is not shortened: it is cut, with no fade, half a second after
    `max_seconds` times `_full`."""
    full = opts.get("_full", 0)
    key = (str(e["path"]), full)
    if key not in cache:
        if e.get("mics"):
            parts = [(read_audio(m), g) for m, g in e["mics"]]
            sr = parts[0][0][1]
            if any(a[1] != sr for a, _ in parts):
                raise Problem(f"{e['path'].name}: its microphones have different sample rates")
            x = np.zeros((max(len(a[0]) for a, _ in parts), 2))
            for (a, _), g in parts:
                x[:len(a)] += (a if a.shape[1] == 2 else np.repeat(a, 2, axis=1)) * 10 ** (g / 20)
        else:
            x, sr = read_audio(e["path"])
        x, sr2 = to_rate(x, sr)
        loop = e.get("loop")
        if loop and sr2 != sr:
            loop = (int(loop[0] * sr2 / sr), int(loop[1] * sr2 / sr))
        if loop and not (0 <= loop[0] < loop[1] <= len(x)):
            loop = None
        skip = int(e.get("offset", 0) * sr2 / sr)
        if skip:
            x = x[skip:]
            loop = (loop[0] - skip, loop[1] - skip) if loop else None
        x, loop, _ = trim(x, sr2, loop, start_db=opts.get("start_db", -40.0), pre_ms=opts.get("pre_ms", 3.0))
        if not loop and not full:
            x = shorten(x, sr2, opts.get("max_seconds", 0), opts.get("fade_seconds", 0.5))
        elif not loop and opts.get("max_seconds", 0) > 0:
            x = x[:int((opts["max_seconds"] * full + 0.5) * sr2)]
        cache[key] = (x, sr2, loop)
    return cache[key]


def loops_of(part, recipe, tools, entries):
    """Give each entry the loop its source has: the SFZ's loop_start and loop_end, or the WAV
    file's own loop. Only when the part asks (`loops = true`)."""
    if not part.get("loops"):
        return
    root = source_root(part, recipe, tools)
    regions = {}
    for s in part.get("sfz", []):
        for name, ops in sfz_regions(root / s).items():
            regions[Path(name).name] = ops
    for e in entries:
        ops = regions.get(e["path"].name.lower(), {})
        if ops.get("loop_mode", "loop_continuous") in ("no_loop", "one_shot"):
            continue
        if "loop_start" in ops and "loop_end" in ops:
            e["loop"] = (int(ops["loop_start"]), int(ops["loop_end"]) + 1)
        elif e["path"].suffix.lower() == ".wav":
            lp = smpl_loop(e["path"])
            if lp:
                e["loop"] = lp
        if "offset" in ops:
            e["offset"] = int(ops["offset"])


# A recording with no loop may give way to the recording of a note at most this far away.
NEAR_SEMIS = 4


def auto_loops(files, missing, notes, crossfade_ms=10):
    """Loop or shorten the files of a pitched instrument: (name, audio, rate, loop, zone) each.

    A loop from the source is played round as the player plays it (a linear crossfade of
    `crossfade_ms`) and checked like a loop the build finds (`sample_loop.check`). One that
    doesn't pass gives way to a loop the build finds in the same audio, when there is one that
    passes; else it stays, with a note.

    The files with no loop are taken part by part. A part is sustained when most of its
    recordings have a steady part and the level of that part falls, in the middle recording,
    slower than 2 dB a second (`sample_loop.DECAY_DB_S`); a piano, a harp or a plucked string
    falls faster. `auto_loop = true` or `false` in the recipe (`[options]` or a part) says it
    instead. Every recording of a sustained part gets a loop (`sample_loop.find_loop`), which
    is checked by playing it round. One with no loop that passes goes into `missing` and is
    gives way to the looped recording of the nearest note of its part and dynamic, at most
    `NEAR_SEMIS` away (a note says so); with none, it goes into `missing` and is shortened to
    `max_seconds`, like the recordings of a part that decays.
    Returns {part: (sustained, the middle slope)}."""
    by = defaultdict(list)
    for i, f in enumerate(files):
        by[f[4]["_part"]].append(i)
    said = {}
    for part, idxs in sorted(by.items()):
        popts = files[idxs[0]][4]["_opts"]
        mode = popts.get("auto_loop")
        for i in idxs:
            name, x, sr, loop, z = files[i]
            if loop is None or mode is False:
                continue
            hz = 440.0 * 2 ** ((z["_pitch"] - 69) / 12)
            ls, le = loop
            n = min(int(crossfade_ms / 1000 * sr), ls, le - ls)
            played = x
            if n > 0:
                played = x.copy()
                t = (np.arange(n) / n)[:, None]
                played[le - n:le] = x[le - n:le] * (1 - t) + x[ls - n:ls] * t
            problem, _ = sample_loop.check(played, sr, ls, le, max(n, 1), hz, yin)
            if problem is None:
                continue
            y, found, got = sample_loop.find_loop(x, sr, hz, None, yin)
            if y is not None:
                z["auto_loop"] = got
                z["replaced"] = problem
                files[i] = (name, y, sr, found, z)
            else:
                notes.append(f"{name} ({z['src']}): the source's loop stays though {problem}; no other loop passed ({got})")
        todo = [i for i in idxs if files[i][3] is None]
        if not todo:
            continue
        slopes = sorted(st["slope"] for st in (sample_loop.steady(files[i][1], files[i][2]) for i in todo) if st and st["seconds"] > 0)
        mid = slopes[len(slopes) // 2] if slopes else -99.0
        sustained = bool(mode) if mode is not None else (len(slopes) * 2 > len(todo) and mid >= sample_loop.DECAY_DB_S)
        said[part] = (sustained, round(mid, 2))
        max_s = popts.get("max_seconds", 0)
        none = []
        for i in todo:
            name, x, sr, _, z = files[i]
            if sustained:
                hz = 440.0 * 2 ** ((z["_pitch"] - 69) / 12)
                y, loop, got = sample_loop.find_loop(x, sr, hz, int(max_s * sr) if max_s > 0 else None, yin)
                if y is not None:
                    z["auto_loop"] = got
                    files[i] = (name, y, sr, loop, z)
                    continue
                none.append((i, got))
            files[i] = (name, shorten(x, sr, max_s, popts.get("fade_seconds", 0.5)), sr, None, z)
        # a recording with no loop gives way to the looped recording of a near note of the same
        # part and dynamic, at most NEAR_SEMIS away, which then plays this one's keys too
        for i, got in none:
            name, _, _, _, z = files[i]
            near = [j for j in idxs if j != i and files[j][3] is not None and files[j][4]["vel"] == z["vel"] and abs(files[j][4]["_pitch"] - z["_pitch"]) <= NEAR_SEMIS + 0.5]
            if not near:
                missing.append(f"{name} ({z['src']}): {got}")
                continue
            # a higher note first: played lower it turns darker, and a soft layer played higher
            # would turn brighter than the loud layer of its keys
            j = min(near, key=lambda j: (files[j][4]["_pitch"] < z["_pitch"], abs(files[j][4]["_pitch"] - z["_pitch"]), files[j][4]["rr"] != z["rr"], j))
            _, y, sr, loop, zj = files[j]
            notes.append(f"{name} ({z['src']}) has no loop ({got}): its keys play the recording of {files[j][0]} ({zj['src']})")
            z.update(root=zj["root"], tune=zj["tune"], gain=zj["gain"], src=zj["src"], _pitch=zj["_pitch"], auto_loop=zj.get("auto_loop"), borrowed=files[j][0])
            files[i] = (name, y, sr, loop, z)
    return said


def vel_splits(n):
    """Velocity ranges of n layers, soft to loud, that meet."""
    return [(1 if j == 0 else 1 + (127 * j) // n, (127 * (j + 1)) // n) for j in range(n)]


def key_spans(roots, lo, hi):
    """The keys each root plays: split halfway to its neighbours, the ends reach lo and hi.
    A root outside lo..hi plays only keys inside; None for a root with no key left."""
    spans = []
    for i, r in enumerate(roots):
        a = lo if i == 0 else max(lo, (roots[i - 1] + r) // 2 + 1)
        b = hi if i == len(roots) - 1 else min(hi, (r + roots[i + 1]) // 2)
        spans.append((a, b) if a <= b else None)
    return spans


def build_pitched(recipe, tools, out_dir, log):
    opts = recipe.get("options", {})
    most_dyn, most_rr, step = opts.get("layers", 3), opts.get("round_robins", 1), opts.get("step", 3)
    cache, zones, notes_out = {}, [], []
    parts = recipe.get("parts")
    if not parts:
        raise Problem("no [[parts]]")
    blend = recipe.get("blend", False)
    all_parts, sampled = [], []
    for part in parts:
        popts = {**opts, **{k: v for k, v in part.items() if k in ("octave", "max_seconds", "fade_seconds", "start_db", "pre_ms", "auto_loop")}}
        # the audio stays whole until `auto_loops`; a blend's is cut later still, since a
        # recording played higher gets shorter
        popts["_full"] = round(2 ** (part.get("reach", 4) / 12), 3) if recipe.get("blend", False) else 1
        entries = collect(part, recipe, tools)
        loops_of(part, recipe, tools, entries)
        if any("label" in e for e in entries):
            entries = notes_by_pitch(entries, part, popts, cache, notes_out)
            popts["octave"] = 0
        if part.get("files"):
            popts["octave"] = 0  # the table's keys are the pitches
        shift = octave_shift(entries, popts, cache)
        for e in entries:
            e["note"] += 12 * shift + part.get("transpose", 0)
        if part.get("keys"):
            lo, hi = part["keys"]
        else:
            lo, hi = recipe["range"] if (len(parts) == 1 and recipe.get("range")) else (min(e["note"] for e in entries), max(e["note"] for e in entries))
        pick_lo, pick_hi = part.get("notes", [lo - 6, hi + 6])
        entries = [e for e in entries if pick_lo <= e["note"] <= pick_hi]
        if not entries:
            raise Problem(f"part {part.get('folder')}: no notes between {key_name(pick_lo)} and {key_name(pick_hi)}")
        dyns = pick_dyns([e["dyn"] for e in entries], part, most_dyn)
        entries = [e for e in entries if e["dyn"] in dyns]
        all_parts.append({"part": part, "opts": popts, "entries": entries, "dyns": dyns, "keys": (lo, hi), "shift": shift})
        sampled.append(f"{part.get('folder', (part.get('folders') or ['?'])[0]).split('/')[-1]}: sampled {key_name(min(e['note'] for e in entries))}-{key_name(max(e['note'] for e in entries))} ({len({e['note'] for e in entries})} notes), dynamics {dyns}, octave {shift:+d}")

    def measured(e, popts):
        """The entry's audio and its pitch as a MIDI number (the name's note when it can't be
        measured)."""
        x, sr, loop = prepared(e, popts, cache)
        if "pitch" not in e:
            if e.get("partials"):
                p = partial_pitch(x, sr, e["note"], first_only=True)
                if p is None:
                    p = e.get("label_pitch")  # a soft hit: the tuning's own pitch
            else:
                p = note_pitch(x, sr, e["note"]) if opts.get("tune", True) else None
            if p is None or abs(p - e["note"]) > 0.95:
                if opts.get("tune", True):
                    off = "none" if p is None else "%+.0f cents" % ((p - e["note"]) * 100)
                    notes_out.append(f"{e['path'].name}: pitch not measured ({off}), taken as {key_name(e['note'])}")
                p = float(e["note"])
            e["pitch"] = p
        return x, sr, loop

    files = []  # (file name, audio, rate, loop, zone fields)
    if not blend:
        for pi, ap in enumerate(all_parts):
            part, popts, entries, dyns = ap["part"], ap["opts"], ap["entries"], ap["dyns"]
            roots = thin({e["note"] for e in entries}, part.get("step", step))
            spans = key_spans(roots, *ap["keys"])
            tag = part.get("tag", "")
            for root, span in zip(roots, spans):
                if span is None:
                    continue
                here = [d for d in dyns if any(e["note"] == root and e["dyn"] == d for e in entries)]
                for (v0, v1), d in zip(vel_splits(len(here)), here):
                    rrs = sorted({e["rr"] for e in entries if e["note"] == root and e["dyn"] == d}, key=rr_rank)[:part.get("round_robins", most_rr)]
                    for slot, r in enumerate(rrs, 1):
                        e = next(e for e in entries if e["note"] == root and e["dyn"] == d and e["rr"] == r)
                        x, sr, loop = measured(e, popts)
                        name = f"{tag}{key_name(root).replace('#', 's')}_{len(here) > 1 and 'v%d' % (here.index(d) + 1) or 'v1'}{'_rr%d' % slot if len(rrs) > 1 else ''}.flac"
                        z = {"root": root, "keys": span, "vel": (v0, v1) if len(here) > 1 else None, "rr": slot if len(rrs) > 1 else None, "tune": round((root - e["pitch"]) * 100, 1), "gain": part.get("gain_db", 0.0), "src": e["path"].name, "_part": pi, "_opts": popts, "_pitch": e["pitch"]}
                        files.append((name, x, sr, loop, z))
    else:
        layers = max(len(ap["dyns"]) for ap in all_parts)
        layers = min(layers, most_dyn)
        if not recipe.get("range"):
            raise Problem("a blend needs a range")
        lo, hi = recipe["range"]
        half = step // 2
        roots = list(range(lo + half, hi + 1, step))
        if roots[-1] + (step - 1 - half) < hi:
            roots.append(hi)
        spans = key_spans(roots, lo, hi)
        for root, span in zip(roots, spans):
            for li, (v0, v1) in enumerate(vel_splits(layers)):
                mix, rate, used = None, None, []
                for ap in all_parts:
                    part, popts, entries, dyns = ap["part"], ap["opts"], ap["entries"], ap["dyns"]
                    klo, khi = ap["keys"]
                    fade = part.get("fade_keys", 0)
                    if not (klo <= root <= khi):
                        continue
                    weight = 1.0
                    if fade:
                        # an edge another part shares fades over `fade_keys` keys
                        if part.get("fade_low", True) and root - klo < fade and klo > lo:
                            weight *= (root - klo + 1) / (fade + 1)
                        if part.get("fade_high", True) and khi - root < fade and khi < hi:
                            weight *= (khi - root + 1) / (fade + 1)
                    d = dyns[round(li * (len(dyns) - 1) / max(1, layers - 1))] if layers > 1 else dyns[len(dyns) // 2]
                    cands = [e for e in entries if e["dyn"] == d] or entries
                    e = min(cands, key=lambda e: (abs(e["note"] - root), rr_rank(e["rr"])))
                    if abs(e["note"] - root) > part.get("reach", 4):
                        continue
                    x, sr, _ = measured(e, popts)
                    y = repitch(x if x.shape[1] == 2 else np.repeat(x, 2, axis=1), root - e["pitch"]) * weight * 10 ** (part.get("gain_db", 0.0) / 20)
                    if mix is None:
                        mix, rate = y, sr
                    else:
                        if sr != rate:
                            raise Problem("the parts of a blend have different sample rates")
                        if len(y) > len(mix):
                            mix, y = y, mix
                        mix = mix.copy()
                        mix[:len(y)] += y
                    used.append(e["path"].name)
                if mix is None:
                    raise Problem(f"no part plays {key_name(root)}")
                name = f"{key_name(root).replace('#', 's')}_v{li + 1}.flac"
                pm = note_pitch(mix, rate, root) if opts.get("tune", True) else None
                if pm is None or abs(pm - root) > 0.5:
                    if opts.get("tune", True):
                        notes_out.append(f"{name}: pitch of the mix not measured")
                    pm = float(root)
                z = {"root": root, "keys": span, "vel": (v0, v1) if layers > 1 else None, "rr": None, "tune": round((root - pm) * 100, 1), "gain": 0.0, "src": " + ".join(used), "_part": 0, "_opts": opts, "_pitch": pm}
                files.append((name, mix, rate, None, z))

    missing = []
    said = auto_loops(files, missing, notes_out, recipe.get("loop_crossfade_ms", 10))
    stereo = opts.get("mono", "auto")
    mono = all(is_mono(f[1]) for f in files) if stereo == "auto" else bool(stereo)
    bits = opts.get("bits", "auto")
    if bits == "auto":
        bits = 24 if max(noise_floor_range_db(f[1], f[2]) for f in files[:: max(1, len(files) // 12)]) > 90.0 else 16
    for name, x, sr, loop, z in files:
        if mono:
            x = x.mean(axis=1, keepdims=True)
        g = write_flac(out_dir / "samples" / name, x, sr, bits, int(hashlib.sha1(name.encode()).hexdigest()[:8], 16))
        z.update(file=f"samples/{name}", gain=round(z["gain"] + g, 2), loop=loop, peak_db=CEILING_DB, loud=loud_db(x, sr) + CEILING_DB - 20 * np.log10(max(np.max(np.abs(x)), 1e-12)), rate=sr)
        z["loud1"] = loud_db(x[:sr], sr) + CEILING_DB - 20 * np.log10(max(np.max(np.abs(x)), 1e-12))
        zones.append(z)
    even_layers(zones, opts, notes_out)
    made = [z["auto_loop"] for z in zones if z.get("auto_loop")]
    loops = {"sustained": any(s for s, _ in said.values()), "slopes": [m for _, m in said.values()], "found": len(made), "missing": missing,
             "replaced": {z["file"]: z["replaced"] for z in zones if z.get("replaced")},
             "files": {z["file"]: z["auto_loop"] for z in zones if z.get("auto_loop")}}
    if made:
        loops.update(seconds=[min(g["loop_s"] for g in made), max(g["loop_s"] for g in made)], fade_ms=[min(g["fade_ms"] for g in made), max(g["fade_ms"] for g in made)],
                     in_step=sum(1 for g in made if g["in_step"]), worst_bump_db=max(g["bump_db"] for g in made), worst_step_db=max(abs(g["step_db"]) for g in made),
                     worst_pitch_cents=max((g["pitch_cents"] for g in made if "pitch_cents" in g), default=None))
    return zones, {"mono": mono, "bits": bits, "notes": notes_out, "spans": sampled, "dynamics": max(len(ap["dyns"]) for ap in all_parts) if not blend else layers, "auto_loops": loops}


def even_layers(zones, opts, notes):
    """A louder layer must not be quieter than the one under it: where a source's loud file is
    the quieter one (files normalised by their maker), the louder layer is raised to
    `layer_step_db` above the softer one, measured on the loudest 400 ms of the first second.
    `layer_range_db` then bounds how far apart the softest and the loudest layer of a key are:
    the softer layers are raised in proportion."""
    step = opts.get("layer_step_db", 3.0)
    by = defaultdict(list)
    for z in zones:
        if z["vel"]:
            by[(z["keys"], z["rr"] or 1)].append(z)
    most = opts.get("layer_range_db")
    raised = 0
    for group in by.values():
        group.sort(key=lambda z: z["vel"][0])
        for a, b in zip(group, group[1:]):
            la, lb = a.get("loud1", a["loud"]) + a["gain"], b.get("loud1", b["loud"]) + b["gain"]
            if lb < la + step:
                b["gain"] = round(b["gain"] + (la + step - lb), 2)
                raised += 1
        if most:
            # the velocity already sets the level: the layers keep at most `layer_range_db`
            lv = [z.get("loud1", z["loud"]) + z["gain"] for z in group]
            spread = max(lv) - min(lv)
            if spread > most:
                for z, l in zip(group, lv):
                    z["gain"] = round(z["gain"] + (max(lv) - l) * (1 - most / spread), 2)
    if raised:
        notes.append(f"{raised} of {sum(len(g) - 1 for g in by.values())} louder layers were not {step:g} dB louder in the source and were raised")


def build_kit(recipe, tools, out_dir, log):
    opts = recipe.get("options", {})
    cache, zones, key_names, notes_out = {}, [], {}, []
    files = []
    for kd in recipe.get("keys", []):
        key = kd["key"]
        key_names[key] = kd["name"]
        entries = collect(kd, recipe, tools)
        popts = {**opts, **{k: v for k, v in kd.items() if k in ("max_seconds", "fade_seconds", "start_db", "pre_ms")}}
        dyns = pick_dyns([e["dyn"] for e in entries], kd, kd.get("layers", opts.get("layers", 3)))
        base = re.sub(r"[^a-z0-9]+", "_", kd["name"].lower()).strip("_")
        group = []
        for (v0, v1), d in zip(vel_splits(len(dyns)), dyns):
            rrs = sorted({e["rr"] for e in entries if e["dyn"] == d}, key=rr_rank)[:kd.get("round_robins", opts.get("round_robins", 2))]
            for slot, r in enumerate(rrs, 1):
                e = next(e for e in entries if e["dyn"] == d and e["rr"] == r)
                x, sr, _ = prepared(e, popts, cache)
                name = f"{key}_{base}{'_v%d' % (dyns.index(d) + 1) if len(dyns) > 1 else ''}{'_rr%d' % slot if len(rrs) > 1 else ''}.flac"
                z = {"root": key, "keys": (key, key), "vel": (v0, v1) if len(dyns) > 1 else None, "rr": slot if len(rrs) > 1 else None, "tune": round(kd.get("tune", 0.0) * 100, 1), "gain": kd.get("gain_db", 0.0), "choke": kd.get("choke", 0), "src": e["path"].name, "level_db": kd.get("level_db")}
                group.append((name, x, sr, None, z))
        files += group
    mono = all(is_mono(f[1]) for f in files) if opts.get("mono", "auto") == "auto" else bool(opts["mono"])
    bits = opts.get("bits", "auto")
    if bits == "auto":
        bits = 24 if max(noise_floor_range_db(f[1], f[2]) for f in files[:: max(1, len(files) // 12)]) > 90.0 else 16
    for name, x, sr, loop, z in files:
        if mono:
            x = x.mean(axis=1, keepdims=True)
        g = write_flac(out_dir / "samples" / name, x, sr, bits, int(hashlib.sha1(name.encode()).hexdigest()[:8], 16))
        z.update(file=f"samples/{name}", gain=round(z["gain"] + g, 2), loop=None, loud=loud_db(x, sr, 0.1) + CEILING_DB - 20 * np.log10(max(np.max(np.abs(x)), 1e-12)), rate=sr)
        zones.append(z)
    # keys from another source than the kit's own: their loudest hit peaks `level_db` under
    # the kit's loudest own hit
    own = [z["gain"] for z in zones if z["level_db"] is None]
    top = max(own) if own else 0.0
    for key in key_names:
        zs = [z for z in zones if z["root"] == key and z["level_db"] is not None]
        if zs:
            move = top + zs[0]["level_db"] - max(z["gain"] for z in zs)
            for z in zs:
                z["gain"] = round(z["gain"] + move, 2)
    even_layers(zones, opts, notes_out)
    return zones, {"mono": mono, "bits": bits, "notes": notes_out, "key_names": key_names, "dynamics": max((len({z["vel"] for z in zones if z["root"] == k}) for k in key_names), default=1)}


def level(recipe, zones, kit):
    """The instrument's gain_db: a mezzo-forte middle note at TARGET_DB, lowered when a note at
    full velocity would pass the ceiling. Returns (gain, what limited it)."""
    va = 0.8 if kit else 1.0
    curve = 1 - va + va * MF * MF
    if kit:
        ref_key = recipe.get("level_key", 38)
    else:
        lo, hi = min(z["keys"][0] for z in zones), max(z["keys"][1] for z in zones)
        ref_key = recipe.get("level_key", (lo + hi) // 2)
    cands = [z for z in zones if z["keys"][0] <= ref_key <= z["keys"][1]] or zones
    vel = round(MF * 127)
    fit = [z for z in cands if not z["vel"] or z["vel"][0] <= vel <= z["vel"][1]] or cands
    z = fit[0]
    now = z["loud"] + z["gain"] + 20 * np.log10(curve)
    gain = TARGET_DB - now + recipe.get("level_db", 0.0)
    top = max(z["gain"] for z in zones) + CEILING_DB  # the loudest zone's peak at full velocity
    limited = ""
    if top + gain > CEILING_DB:
        limited = f"level {gain - (CEILING_DB - top):.1f} dB under the target: a note at full velocity would clip"
        gain = CEILING_DB - top
    if gain > 12.0:
        limited = f"level {gain - 12.0:.1f} dB under the target: gain_db stops at 12"
        gain = 12.0
    return round(float(gain), 1), limited


def toml_text(s):
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"') + '"'


def write_definition(recipe, zones, info, gain, out_dir):
    kit = recipe["kind"] == "kit"
    L = [f"{BUILT_BY} from instruments_src/{out_dir.name}.toml. Don't edit: change the recipe.",
         f"name = {toml_text(recipe['name'])}", f"family = {toml_text(recipe['family'])}", f"kind = {toml_text(recipe['kind'])}"]
    if recipe.get("programs") is not None:
        L.append(f"programs = {list(recipe['programs'])}")
    if recipe.get("words"):
        L.append("words = [" + ", ".join(toml_text(w) for w in recipe["words"]) + "]")
    lo = min(z["keys"][0] for z in zones)
    hi = max(z["keys"][1] for z in zones)
    L.append(f"range = [{lo}, {hi}]")
    L.append(f"licence = {toml_text(recipe['licence'])}")
    L.append(f"credit = {toml_text(recipe['credit'])}")
    L.append(f"gain_db = {gain}")
    if "loop_crossfade_ms" in recipe:
        L.append(f"loop_crossfade_ms = {recipe['loop_crossfade_ms']}")
    env = recipe.get("envelope", {})
    if env:
        L += ["", "[envelope]"] + [f"{k} = {env[k]}" for k in ("attack_ms", "decay_ms", "sustain", "release_ms") if k in env]
    if kit:
        L += ["", "[key_names]"] + [f"{k} = {toml_text(v)}" for k, v in sorted(info["key_names"].items())]
    for z in sorted(zones, key=lambda z: (z["keys"][0], (z["vel"] or (0, 0))[0], z["rr"] or 0)):
        L += ["", "[[zones]]", f"file = {toml_text(z['file'])}"]
        if not kit or z["tune"]:
            L.append(f"root = {z['root']}")
        L.append(f"keys = [{z['keys'][0]}, {z['keys'][1]}]")
        if z["vel"]:
            L.append(f"vel = [{z['vel'][0]}, {z['vel'][1]}]")
        if z["rr"]:
            L.append(f"rr = {z['rr']}")
        if z["tune"]:
            L.append(f"tune = {z['tune']}")
        if z["gain"]:
            L.append(f"gain_db = {max(-60.0, min(24.0, z['gain']))}")
        if z.get("loop"):
            L.append(f"loop = [{z['loop'][0]}, {z['loop'][1]}]")
        if z.get("choke"):
            L.append(f"choke = {z['choke']}")
    (out_dir / "instrument.toml").write_text("\n".join(L) + "\n", encoding="utf-8")


def licence_check(recipe, tools):
    """The recipe's licence file must be in its source folder."""
    srcs = {recipe.get("source")} | {p.get("source") for p in recipe.get("parts", []) + recipe.get("keys", [])}
    files = recipe.get("licence_files") or {}
    for src in sorted(s for s in srcs if s):
        name = files.get(src) or recipe.get("licence_file")
        if not name or not (tools / src / name).is_file():
            raise Problem(f"no licence file for the source {src} (licence_file = {name!r})")


def stamp(recipe_path):
    h = hashlib.sha256()
    h.update(str(VERSION).encode())
    h.update(recipe_path.read_bytes())
    return h.hexdigest()[:20]


def folder_bytes(d):
    return sum(p.stat().st_size for p in d.rglob("*") if p.is_file())


def build_one(args):
    recipe_path, tools, out, force = args
    iid = recipe_path.stem
    out_dir = out / iid
    info_file = REPORTS / "build" / f"{iid}.json"
    try:
        if not force and info_file.is_file() and (out_dir / "instrument.toml").is_file():
            old = json.loads(info_file.read_text(encoding="utf-8"))
            if old.get("stamp") == stamp(recipe_path) and old.get("ok"):
                return old
        recipe = tomllib.loads(recipe_path.read_text(encoding="utf-8"))
        licence_check(recipe, tools)
        if out_dir.exists():
            shutil.rmtree(out_dir)
        out_dir.mkdir(parents=True)
        kit = recipe["kind"] == "kit"
        zones, info = (build_kit if kit else build_pitched)(recipe, tools, out_dir, None)
        gain, limited = level(recipe, zones, kit)
        write_definition(recipe, zones, info, gain, out_dir)
        tunes = [abs(z["tune"]) for z in zones if not kit]
        res = {"id": iid, "ok": True, "stamp": stamp(recipe_path), "name": recipe["name"], "family": recipe["family"], "kind": recipe["kind"], "source": sorted({recipe.get("source")} | {p.get("source") for p in recipe.get("parts", []) + recipe.get("keys", [])} - {None}),
               "licence": recipe["licence"], "credit": recipe["credit"], "bytes": folder_bytes(out_dir), "files": len({z["file"] for z in zones}), "range": [min(z["keys"][0] for z in zones), max(z["keys"][1] for z in zones)],
               "dynamics": info["dynamics"], "mono": info["mono"], "bits": info["bits"], "rate": sorted({z["rate"] for z in zones}), "gain_db": gain, "level_note": limited, "loops": sum(1 for z in zones if z.get("loop")),
               "largest_tune_cents": max(tunes, default=0.0), "notes": info["notes"], "spans": info.get("spans", []), "auto_loops": info.get("auto_loops")}
    except (Problem, ValueError, KeyError, OSError) as e:
        if out_dir.exists():
            shutil.rmtree(out_dir, ignore_errors=True)
        res = {"id": iid, "ok": False, "error": f"{type(e).__name__}: {e}"}
    info_file.parent.mkdir(parents=True, exist_ok=True)
    info_file.write_text(json.dumps(res, indent=1), encoding="utf-8")
    return res


# ---------------------------------------------------------------- demo phrases

def scale_keys(lo, hi, tonic_pc=0, minor=False):
    steps = [0, 2, 3, 5, 7, 8, 10] if minor else [0, 2, 4, 5, 7, 9, 11]
    return [k for k in range(lo, hi + 1) if (k - tonic_pc) % 12 in steps]


def demo_notes(recipe, built):
    """About ten seconds of music for an instrument: [start s, length s, key, velocity]."""
    if recipe.get("demo_notes"):
        return [list(n) for n in recipe["demo_notes"]]
    kind = recipe.get("demo", "melody")
    lo, hi = built["range"]
    if recipe.get("demo_range"):
        lo, hi = recipe["demo_range"]
    pc = recipe.get("demo_tonic", 0)
    sc = scale_keys(lo, hi, pc, recipe.get("demo_minor", False))
    tonics = [k for k in sc if k % 12 == pc % 12]
    n = []
    if kind == "kit":
        # two bars of a groove at 100 bpm, a fill, a closing crash
        b = 0.6
        kick, snare, hat, ohat, ride, crash = 36, 38, 42, 46, 51, 49
        toms = [50, 48, 47, 45, 43, 41]
        for bar in range(3):
            t0 = bar * 4 * b
            for i in range(8):
                n.append([t0 + i * b / 2, 0.1, hat if not (bar == 1 and i == 7) else ohat, 96 if i % 2 == 0 else 62])
            for beat, v in [(0, 112), (1.5, 84), (2, 108)] + ([(3.5, 90)] if bar == 1 else []):
                n.append([t0 + beat * b, 0.1, kick, v])
            for beat, v in [(1, 110), (3, 114)] + ([(2.75, 40), (1.75, 36)] if bar != 0 else []):
                n.append([t0 + beat * b, 0.1, snare, v])
        t0 = 3 * 4 * b
        for i in range(4):
            n.append([t0 + i * b / 4, 0.1, snare, 60 + 16 * i])
        for i, tk in enumerate(toms):
            n.append([t0 + b + i * b / 3, 0.1, tk, 96 + 5 * i])
        for i in range(3):
            n.append([t0 + 3 * b + i * b / 3, 0.1, kick if i < 2 else snare, 110])
        n.append([t0 + 4 * b, 0.1, crash, 120])
        n.append([t0 + 4 * b, 0.1, kick, 120])
        n.append([t0 + 4 * b + b, 0.1, ride, 70])
        return n
    if kind == "timpani":
        ks = recipe.get("demo_keys") or [k for k in (41, 43, 48, 45, 50) if lo <= k <= hi]
        t = 0.0
        for k, v in zip(ks[:2] * 2, (50, 50, 80, 80)):
            n.append([t, 0.8, k, v])
            t += 0.9
        for i in range(12):  # a roll that grows
            n.append([t + i * 0.09, 0.1, ks[0], 40 + 7 * i])
        t += 12 * 0.09
        for k, d in zip([ks[0], ks[1], ks[0], ks[-1], ks[0]], [0.45, 0.45, 0.3, 0.3, 2.5]):
            n.append([t, d, k, 124])
            t += d
        return n
    mid = tonics[len(tonics) // 2] if tonics else sc[len(sc) // 2]
    i_mid = sc.index(mid)
    low = sc[max(0, i_mid - 7)] if i_mid >= 7 else sc[0]
    high_i = min(len(sc) - 1, i_mid + 7)
    if kind == "pluck":
        # a walking line, soft then loud, low to high, and a closing chord tone
        walk = [sc[max(0, i_mid - 7 + j)] for j in (0, 2, 4, 5, 7, 4, 2, 0)]
        t = 0.0
        for j, k in enumerate(walk):
            n.append([t, 0.45, k, 56])
            t += 0.5
        up = sc[max(0, i_mid - 7):high_i + 1]
        for j, k in enumerate(up[:12]):
            n.append([t, 0.22, k, 84 + 3 * j])
            t += 0.25
        n.append([t, 2.0, up[min(len(up) - 1, 12)] if len(up) > 12 else up[-1], 122])
        return n
    if kind == "chordal":
        # soft low long note and a soft chord, a rising loud run of short notes, a loud chord
        tri = lambda root_i: [sc[min(len(sc) - 1, root_i + j)] for j in (0, 2, 4)]
        n.append([0.0, 1.4, low, 50])
        for k in tri(i_mid):
            n.append([1.5, 1.8, k, 48])
        t = 3.5
        run = sc[max(0, i_mid - 7):high_i + 1]
        for j, k in enumerate(run[:14]):
            n.append([t, 0.16, k, 78 + 3 * j])
            t += 0.18
        n.append([t, 1.0, sc[high_i], 118])
        t += 1.1
        for k in [low] + tri(max(0, i_mid - 3)) + [sc[min(len(sc) - 1, i_mid + 4)]]:
            n.append([t, 2.6, k, 116])
        return n
    # a melody for one voice: long soft notes low to high, loud short notes rising, a long
    # loud high note and a long last one
    t = 0.0
    for k in (low, sc[max(0, i_mid - 3)], mid):
        n.append([t, 1.1, k, 48])
        t += 1.15
    run = sc[max(0, i_mid - 4):high_i + 1]
    for j, k in enumerate(run[:10]):
        n.append([t, 0.17, k, 100 + 2 * j])
        t += 0.2
    n.append([t, 1.6, sc[high_i], 122])
    t += 1.7
    for k, d in ((sc[min(len(sc) - 1, i_mid + 4)], 0.4), (sc[min(len(sc) - 1, i_mid + 2)], 0.4), (mid, 2.0)):
        n.append([t, d * 0.95, k, 108])
        t += d
    return n


# ---------------------------------------------------------------- the player's side

def cargo_test(env_extra, only):
    """Run one test of editor/songrender/tests/recorded_instruments.rs."""
    env = {**os.environ, **env_extra}
    cmd = ["cargo", "test", "-q", "-p", "music-songrender", "--test", "recorded_instruments", "--", only, "--exact", "--nocapture"]
    return subprocess.run(cmd, cwd=REPO / "editor", env=env).returncode


SOUND_KEYS = ("tone", "attack_ms", "sustains", "hold_ms", "decay_ms", "mean_hz", "noise", "low", "high", "pitch", "off_semis", "off_cents")
SOUND_TABLE = re.compile(r"\n\[sound\]\n(?:[^\[\n][^\n]*\n)*")


def sound_table(m):
    """The [sound] table of a definition: what the app's sound test measured."""
    def value(v):
        if isinstance(v, bool):
            return "true" if v else "false"
        return toml_text(v) if isinstance(v, str) else repr(v)
    return "[sound]\n" + "".join(f"{k} = {value(m[k])}\n" for k in SOUND_KEYS if k in m)


def with_sound(text, m):
    """A definition's text with this [sound] table before its zones, in place of the one it has."""
    text = SOUND_TABLE.sub("\n", text, count=1)
    at = text.index("\n[[zones]]")
    return text[:at].rstrip("\n") + "\n\n" + sound_table(m) + text[at:]


def measure_sounds(out, ids):
    """Play the app's sound test on the built instruments `ids` (all when empty) and write what
    it measured into each instrument.toml. No audio is built or changed."""
    REPORTS.mkdir(parents=True, exist_ok=True)
    report = REPORTS / "sounds.json"
    if report.exists():
        report.unlink()
    env = {"RECORDED_INSTRUMENTS": str(out), "RECORDED_INSTRUMENTS_SOUNDS": str(report)}
    if ids:
        env["RECORDED_INSTRUMENTS_ONLY"] = ",".join(ids)
    code = cargo_test(env, "sounds_are_measured")
    sounds = json.loads(report.read_text(encoding="utf-8")) if report.exists() else {}
    for iid, m in sorted(sounds.items()):
        f = out / iid / "instrument.toml"
        f.write_text(with_sound(f.read_text(encoding="utf-8"), m), encoding="utf-8", newline="\n")
        print(f"{iid}: {m['tone']}, {('holds %.1f s' % (m['hold_ms'] / 1000) if m.get('hold_ms') else 'sustains') if m['sustains'] else 'fades'}, attack {m['attack_ms']} ms, plays {key_name(m['low'])}-{key_name(m['high'])}", flush=True)
    return code


def run_checks(out, ids):
    REPORTS.mkdir(parents=True, exist_ok=True)
    report = REPORTS / "check.json"
    if report.exists():
        report.unlink()
    env = {"RECORDED_INSTRUMENTS": str(out), "RECORDED_INSTRUMENTS_REPORT": str(report)}
    if ids:
        env["RECORDED_INSTRUMENTS_ONLY"] = ",".join(ids)
    code = cargo_test(env, "every_recorded_instrument_loads_sounds_in_tune_and_does_not_clip")
    rows = json.loads(report.read_text(encoding="utf-8")) if report.exists() else []
    return code, rows


def table(built, checks):
    by = {c["id"]: c for c in checks}
    L = ["| Instrument | Source | Licence | Size | Keys | Dynamics | Loads | Keys sound | Worst pitch | Full velocity peak | Loud over soft | Result |", "|---|---|---|---|---|---|---|---|---|---|---|---|"]
    for b in sorted((b for b in built if b.get("ok")), key=lambda b: (b["family"], b["name"])):
        c = by.get(b["id"], {})
        dyn = c.get("dynamics_text", "-")
        L.append(f"| {b['name']} | {', '.join(b['source'])} | {b['licence']} | {b['bytes'] / 1e6:.1f} MB | {key_name(b['range'][0])}-{key_name(b['range'][1])} | {b['dynamics']} | {'yes' if c.get('loads') else 'no' if c else '-'} | {c.get('keys_text', '-')} | {c.get('pitch_text', '-')} | {c.get('peak_text', '-')} | {dyn} | {'pass' if c.get('pass') else ('FAIL: ' + '; '.join(c.get('problems', []))) if c else 'not checked'} |")
    return "\n".join(L)


def main():
    ap = argparse.ArgumentParser(description="Build the recorded instruments (docs/instrument_files.md).")
    ap.add_argument("ids", nargs="*", help="instrument ids; all when none is given")
    ap.add_argument("--out", type=Path, default=OUT)
    ap.add_argument("--force", action="store_true", help="build again even when the recipe is unchanged")
    ap.add_argument("--no-check", action="store_true")
    ap.add_argument("--check-only", action="store_true")
    ap.add_argument("--measure-only", action="store_true", help="measure what the built instruments sound like and write it into their definitions; builds and checks nothing")
    ap.add_argument("--demos", type=Path, help="render <id>_phrase.wav of every built instrument and demo_list.json into this folder")
    ap.add_argument("--copy-to", type=Path, help="copy the built instrument folders into this folder")
    ap.add_argument("--jobs", type=int, default=max(1, (os.cpu_count() or 4) // 2))
    a = ap.parse_args()
    recipes = sorted(RECIPES.glob("*.toml"))
    if a.ids:
        miss = [i for i in a.ids if not (RECIPES / f"{i}.toml").is_file()]
        if miss:
            raise SystemExit(f"no recipe for {', '.join(miss)} in {RECIPES}")
        recipes = [r for r in recipes if r.stem in a.ids]
    a.out.mkdir(parents=True, exist_ok=True)
    if a.measure_only:
        sys.exit(measure_sounds(a.out, a.ids))
    built = []
    if not a.check_only:
        tools = tools_folder()
        jobs = [(r, tools, a.out, a.force) for r in recipes]
        with ProcessPoolExecutor(max_workers=a.jobs) as pool:
            for res in pool.map(build_one, jobs):
                built.append(res)
                if res.get("ok"):
                    print(f"{res['id']}: {res['bytes'] / 1e6:.1f} MB, {res['files']} files, {key_name(res['range'][0])}-{key_name(res['range'][1])}, {res['dynamics']} dynamics, {'mono' if res['mono'] else 'stereo'} {res['bits']}-bit, gain {res['gain_db']} dB{', ' + res['level_note'] if res['level_note'] else ''}", flush=True)
                    for sp in res.get("spans", []):
                        print(f"    {sp}")
                    al = res.get("auto_loops") or {}
                    if al.get("found"):
                        pc = al.get("worst_pitch_cents")
                        print(f"    loops found for {al['found']} recordings: {al['seconds'][0]:.1f}-{al['seconds'][1]:.1f} s long, crossfade {al['fade_ms'][0]}-{al['fade_ms'][1]} ms; at the join the level moves at most {al['worst_bump_db']:.1f} dB, steps at most {al['worst_step_db']:.1f} dB{'' if pc is None else f', the pitch at most {pc:.0f} cents'}")
                    if al.get("replaced"):
                        print(f"    {len(al['replaced'])} loops of the source didn't pass the checks and gave way to loops found here: {', '.join(Path(f).stem for f in al['replaced'])}")
                    for miss in al.get("missing", []):
                        print(f"    NO LOOP: {miss}")
                    for note in res["notes"][:6]:
                        print(f"    {note}")
                    if len(res["notes"]) > 6:
                        print(f"    and {len(res['notes']) - 6} more")
                else:
                    print(f"{res['id']}: NOT BUILT: {res['error']}", flush=True)
    else:
        for r in recipes:
            f = REPORTS / "build" / f"{r.stem}.json"
            if f.is_file():
                built.append(json.loads(f.read_text(encoding="utf-8")))
    # an instrument this tool built whose recipe is gone is removed; any other folder stays
    known = {r.stem for r in sorted(RECIPES.glob("*.toml"))}
    for d in a.out.iterdir():
        f = d / "instrument.toml"
        if d.is_dir() and f.is_file() and d.name not in known and not a.ids and f.read_text(encoding="utf-8", errors="replace").startswith(BUILT_BY):
            print(f"{d.name}: no recipe, removed")
            shutil.rmtree(d)
    total = sum(folder_bytes(d) for d in a.out.iterdir() if d.is_dir())
    print(f"total: {total / 1e6:.1f} MB of {BUDGET_BYTES / 1e6:.0f} MB")
    unlooped = [(b["id"], (b.get("auto_loops") or {}).get("missing", [])) for b in built if b.get("ok")]
    unlooped = [(i, m) for i, m in unlooped if m]
    if unlooped:
        print("Recordings of a sustained instrument with no loop (a held note ends with the recording):")
        for i, m in unlooped:
            print(f"  {i}: {len(m)}: " + "; ".join(x.split(":")[0] for x in m))
    failed = [b["id"] for b in built if not b.get("ok")]
    code = 1 if failed or total > BUDGET_BYTES else 0
    checks = []
    if not a.no_check:
        # what each new instrument sounds like goes into its definition; the checks ask for it
        unmeasured = [b["id"] for b in built if b.get("ok") and "\n[sound]\n" not in (a.out / b["id"] / "instrument.toml").read_text(encoding="utf-8")]
        if unmeasured and not a.check_only:
            code = measure_sounds(a.out, unmeasured) or code
        ccode, checks = run_checks(a.out, a.ids)
        code = code or ccode
    text = table(built, checks) + f"\n\nTotal: {total / 1e6:.1f} MB\n"
    if failed:
        text += "\nNot built: " + ", ".join(failed) + "\n"
    REPORTS.mkdir(parents=True, exist_ok=True)
    (REPORTS / "table.md").write_text(text, encoding="utf-8")
    print(f"table: {REPORTS / 'table.md'}")
    if a.demos:
        a.demos.mkdir(parents=True, exist_ok=True)
        phrases, listing = [], []
        for b in built:
            if not b.get("ok"):
                continue
            recipe = tomllib.loads((RECIPES / f"{b['id']}.toml").read_text(encoding="utf-8"))
            phrases.append({"id": b["id"], "file": f"{b['id']}_phrase.wav", "notes": demo_notes(recipe, b)})
            listing.append({"file": f"{b['id']}_phrase.wav", "instrument": b["name"], "what": "The phrase at the default settings"})
        pfile = REPORTS / "phrases.json"
        pfile.write_text(json.dumps(phrases), encoding="utf-8")
        dcode = cargo_test({"RECORDED_INSTRUMENTS": str(a.out), "RECORDED_INSTRUMENTS_PHRASES": str(pfile), "RECORDED_INSTRUMENTS_DEMOS": str(a.demos)}, "demo_phrases_render")
        code = code or dcode
        if not a.ids:
            (a.demos / "demo_list.json").write_text(json.dumps(listing, indent=2), encoding="utf-8")
    if a.copy_to:
        a.copy_to.mkdir(parents=True, exist_ok=True)
        for b in built:
            if b.get("ok"):
                dst = a.copy_to / b["id"]
                if dst.exists():
                    shutil.rmtree(dst)
                shutil.copytree(a.out / b["id"], dst)
        print(f"copied to {a.copy_to}")
    sys.exit(code)


if __name__ == "__main__":
    main()
