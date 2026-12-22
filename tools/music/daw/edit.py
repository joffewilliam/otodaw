"""Sample edits, applied at render time and cached by a hash of (source, edit chain). The source
file is never written.

Edit strings (a song sample's `edits` list, applied in order):
    tune <note>              measure the root (YIN), then shift to the note, length kept: "tune F1"
    pitch <semitones>        shift, length kept: "pitch -3", "pitch 0.5"
    stretch <from bpm> [<to bpm>]   time-stretch, pitch kept (Rubber Band); to = the song bpm
    trim <start> <end>       seconds ("0.2s", "1800ms"), beats ("2b") or "end": "trim 0 1.8s";
                             an end past the sample pads with silence ("trim 0 4b" makes a 1-bar loop)
    fade in|out <time>       "fade out 40ms"
    reverse
    chop beats <n>           slices of n beats at the song tempo: "chop beats 0.5"
    chop onsets [<dB>]       slices at onsets (level rise of dB in 10 ms, default 9)
    chop at <time> ...       slices that start at these times (and at 0): "chop at 0.5 1.25 2b"
    layer <sample> [<gain dB>] [<own gain dB>]   mix another song sample in: "layer clap2 -6dB"
    drive <dB>               tanh saturation, output level matched to the input (RMS)
    normalize [<peak dB>]    peak to the level (default -1 dB)
    gain <dB>                louder or quieter (-96 to 24 dB)                    } the Rust editor builds these;
    silence <from> <to>      the frames from one time to the other set to zero   } this module reads them and
    part <from> <to> reverse|gain <dB>|normalize [<dB>]|fade in|fade out        } refuses to build them
                             one edit on those frames only
    resample synth <part> [recipe=<name>] [note=<name>] [beats=<n>] [seed=<n>] [words=<a,b>]
                             a framework/sound.py Surge recipe of the song's genre, one held note
                             (default: the song key root in octave 2, 4 beats), rendered to audio
    resample track|group <name> <first>-<last>   render a track or group (post-fx, pre-fader)
A sample whose first edit is a resample has from = "resample".

API:
    parse_edit(text) -> Edit                     (raises EditError)
    Editor(song, render_track=None).get(name) -> Sample   name may be "<sample>.<slice>"
    Sample: x (2, n) float32, sr, slices [(a, b)], root (measured MIDI note, float or None)
    measure_root(x, sr) -> MIDI float or None
    play_notes(sample, events, sr, glide_ms, release_ms) -> (2, n)   the note-clip instrument
"""
from __future__ import annotations

import hashlib
import io
import json
import math
import random
import re
from dataclasses import dataclass, field
from pathlib import Path

import numpy as np
import pedalboard as pb
import soundfile as sf
from scipy.signal import resample_poly

from . import MUSIC
from . import fx as fxm

SR = 48000
EDIT_VERSION = 2             # bump when an edit's output changes, so caches are rebuilt


class EditError(ValueError):
    pass


@dataclass
class Edit:
    op: str
    args: list
    kw: dict = field(default_factory=dict)
    text: str = ""


_TIME = re.compile(r"([+-]?\d+\.?\d*|\.\d+)(ms|s|b)?")
OPS = ("tune", "pitch", "stretch", "trim", "fade", "reverse", "chop", "layer", "drive", "normalize", "resample", "gain", "silence", "part")

# the edits only the Rust editor builds: read and kept here, never built
RUST_ONLY_OPS = ("gain", "silence", "part")
GAIN_RANGE = (-96.0, 24.0)
RUST_ONLY_REFUSAL = "render with --engine rust (daw-rs-rust) or the editor"


def _db(t):
    m = re.fullmatch(r"([+-]?\d+\.?\d*)(db)?", t, re.I)
    if not m:
        raise EditError(f"'{t}' is not a dB value")
    return float(m.group(1))


def _num(t, what):
    try:
        return float(t)
    except ValueError:
        raise EditError(f"{what}: '{t}' is not a number") from None


def _time(t):
    """-> ('s', seconds) | ('b', beats) | ('end', None)"""
    if t == "end":
        return ("end", None)
    m = _TIME.fullmatch(t)
    if not m:
        raise EditError(f"'{t}' is not a time (use 0.5s, 200ms, 2b or end)")
    v, u = float(m.group(1)), m.group(2) or "s"
    return ("b", v) if u == "b" else ("s", v / 1000 if u == "ms" else v)


def note_number(name: str) -> int:
    m = re.fullmatch(r"([A-G])([#b]?)(-?\d)", name)
    if not m:
        raise EditError(f"'{name}' is not a note name like F1 or D#2")
    pc = {"C": 0, "D": 2, "E": 4, "F": 5, "G": 7, "A": 9, "B": 11}[m.group(1)] + {"#": 1, "b": -1, "": 0}[m.group(2)]
    return 12 * (int(m.group(3)) + 1) + pc


def parse_edit(text: str) -> Edit:
    if not isinstance(text, str) or not text.split():
        raise EditError("empty edit")
    t = text.split()
    op, a = t[0], t[1:]
    if op not in OPS:
        raise EditError(f"unknown edit '{op}'; edits: {', '.join(OPS)}")
    e = Edit(op, [], {}, text)

    def need(k):
        if len(a) < k:
            raise EditError(f"'{text}': {op} needs {k} value{'s' if k > 1 else ''}")
    if op == "tune":
        need(1); e.args = [note_number(a[0])]
    elif op == "pitch":
        need(1); v = _num(a[0], "pitch")
        if abs(v) > 36:
            raise EditError("pitch is limited to +-36 semitones")
        e.args = [v]
    elif op == "stretch":
        need(1); e.args = [_num(x, "stretch bpm") for x in a[:2]]
        if any(not 20 <= b <= 400 for b in e.args):
            raise EditError("stretch bpm must be 20..400")
    elif op == "trim":
        need(2); e.args = [_time(a[0]), _time(a[1])]
    elif op == "fade":
        need(2)
        if a[0] not in ("in", "out"):
            raise EditError("fade in <time> or fade out <time>")
        tt = _time(a[1])
        if tt[0] == "end":
            raise EditError("fade length can't be 'end'")
        e.args = [a[0], tt]
    elif op == "reverse":
        pass
    elif op == "chop":
        need(1)
        if a[0] == "beats":
            need(2); e.args = ["beats", _num(a[1], "chop beats")]
            if not 1 / 32 <= e.args[1] <= 64:
                raise EditError("chop beats: 1/32 .. 64")
        elif a[0] == "onsets":
            e.args = ["onsets", _db(a[1]) if len(a) > 1 else 9.0]
        elif a[0] == "at":
            need(2); ts = []
            for x in a[1:]:
                tt = _time(x)
                if tt[0] == "end" or tt[1] <= 0:
                    raise EditError(f"chop at: '{x}' should be a time after 0")
                ts.append(tt)
            e.args = ["at", ts]
        else:
            raise EditError("chop beats <n>, chop onsets [<dB>] or chop at <time> ...")
    elif op == "layer":
        need(1); e.args = [a[0], _db(a[1]) if len(a) > 1 else 0.0, _db(a[2]) if len(a) > 2 else 0.0]
    elif op == "drive":
        need(1); v = _db(a[0])
        if not 0 <= v <= 36:
            raise EditError("drive is 0..36 dB")
        e.args = [v]
    elif op == "normalize":
        e.args = [_db(a[0]) if a else -1.0]
        if e.args[0] > 0:
            raise EditError("normalize peak must be <= 0 dB")
    elif op == "gain":
        need(1); v = _db(a[0])
        if not GAIN_RANGE[0] <= v <= GAIN_RANGE[1]:
            raise EditError(f"gain is {GAIN_RANGE[0]:g}..{GAIN_RANGE[1]:g} dB")
        e.args = [v]
    elif op == "silence":
        need(2); e.args = [_time(a[0]), _time(a[1])]
    elif op == "part":
        need(3)
        frm, to, rest = _time(a[0]), _time(a[1]), a[2:]
        if rest[0] == "reverse":
            e.args = [frm, to, "reverse"]
        elif rest[0] == "gain":
            if len(rest) < 2:
                raise EditError(f"'{text}': part gain needs a dB value")
            v = _db(rest[1])
            if not GAIN_RANGE[0] <= v <= GAIN_RANGE[1]:
                raise EditError(f"gain is {GAIN_RANGE[0]:g}..{GAIN_RANGE[1]:g} dB")
            e.args = [frm, to, "gain", v]
        elif rest[0] == "normalize":
            v = _db(rest[1]) if len(rest) > 1 else -1.0
            if v > 0:
                raise EditError("normalize peak must be <= 0 dB")
            e.args = [frm, to, "normalize", v]
        elif rest[0] == "fade" and len(rest) > 1 and rest[1] in ("in", "out"):
            e.args = [frm, to, "fade", rest[1]]
        elif rest[0] == "fade":
            raise EditError("part <from> <to> fade in|out")
        else:
            raise EditError("part <from> <to> reverse | gain <dB> | normalize [<dB>] | fade in|out")
    elif op == "resample":
        need(2)
        kind = a[0]
        if kind == "synth":
            e.args = ["synth", a[1]]
            for kv in a[2:]:
                if "=" not in kv:
                    raise EditError(f"resample synth: '{kv}' should be key=value")
                k, v = kv.split("=", 1)
                if k not in ("recipe", "note", "beats", "seed", "words"):
                    raise EditError(f"resample synth: unknown key {k}")
                if k == "note":
                    note_number(v)
                e.kw[k] = v
        elif kind in ("track", "group"):
            need(3)
            m = re.fullmatch(r"(\d+)-(\d+)", a[2])
            if not m:
                raise EditError("resample track <name> <first>-<last>")
            e.args = [kind, a[1], int(m.group(1)), int(m.group(2))]
        else:
            raise EditError("resample synth|track|group ...")
    return e


# ---------------------------------------------------------------- the sample
@dataclass
class Sample:
    x: np.ndarray
    sr: int = SR
    slices: list = field(default_factory=list)
    root: float | None = None
    key: str = ""

    def slice(self, i: int) -> "Sample":
        if not self.slices:
            raise EditError(f"sample has no slices (add a chop edit)")
        if not 0 <= i < len(self.slices):
            raise EditError(f"slice {i}: the sample has {len(self.slices)} slices (0..{len(self.slices) - 1})")
        a, b = self.slices[i]
        return Sample(self.x[:, a:b].copy(), self.sr, [], None, f"{self.key}.{i}")


def load_audio(path: Path, sr=SR) -> np.ndarray:
    x, fsr = sf.read(str(path), dtype="float32", always_2d=True)
    x = x.T
    if x.shape[0] == 1:
        x = np.vstack([x, x])
    x = x[:2]
    if fsr != sr:
        x = resample_poly(x, sr, fsr, axis=1).astype(np.float32)
    return np.ascontiguousarray(x, np.float32)


def measure_root(x, sr=SR):
    """Measured fundamental as a MIDI number (float), from the body of the sound after the attack,
    or None if it has no clear pitch."""
    import analysis
    m = analysis.mono(x)
    if len(m) < 4096:
        return None
    for start, length in ((0.05, 0.35), (0.02, 0.2), (0.1, 0.6)):
        f = analysis.yin_pitch(m, sr, fmin=25.0, fmax=2000.0, start=start, length=min(length, len(m) / sr - start - 0.01))
        if f:
            return 69 + 12 * math.log2(f / 440.0)
    return None


def _shift(x, semis, sr, stretch=1.0):
    if abs(semis) < 1e-6 and abs(stretch - 1) < 1e-6:
        return x
    y = pb.time_stretch(np.ascontiguousarray(x), sr, stretch_factor=float(stretch), pitch_shift_in_semitones=float(semis),
                        high_quality=True)
    return np.asarray(y, np.float32)


def onsets(x, sr, rise_db=9.0, min_gap_s=0.05):
    hop = int(0.01 * sr)
    m = np.abs(x).max(axis=0)
    n = len(m) // hop
    if n < 2:
        return [0]
    e = fxm.a2db(m[:n * hop].reshape(n, hop).max(axis=1))
    floor = e.max() - 50
    out, last = [0], -10 ** 9
    for i in range(1, n):
        if e[i] > floor and e[i] - e[i - 1] >= rise_db and (i - last) * hop >= min_gap_s * sr:
            if i * hop - out[-1] >= min_gap_s * sr:
                out.append(i * hop)
            last = i
    return out


# ---------------------------------------------------------------- the editor
CACHE_DIR = None


def _cache_dir() -> Path:
    global CACHE_DIR
    if CACHE_DIR is None:
        from paths import CACHE
        CACHE_DIR = CACHE / "daw_edits"
        CACHE_DIR.mkdir(parents=True, exist_ok=True)
    return CACHE_DIR


def resolve_source(src: str, song_path: Path | None) -> Path:
    """A file path (absolute, or relative to the song file, the repo or the tools folder), or a
    library id through daw.library when it can be imported."""
    from paths import TOOLS
    p = Path(src)
    cands = [p] if p.is_absolute() else ([song_path.parent / p] if song_path else []) + [MUSIC.parents[1] / p, TOOLS / p]
    for c in cands:
        if c.is_file():
            return c
    try:
        from . import library  # built on its own branch; optional here
    except ImportError:
        library = None
    if library is not None:
        for fn in ("resolve", "path", "get"):
            f = getattr(library, fn, None)
            if f is None:
                continue
            try:
                r = f(src)
            except Exception:
                continue
            r = getattr(r, "path", None) or (r.get("path") if isinstance(r, dict) else r)
            if r and Path(r).is_file():
                return Path(r)
    raise EditError(f"sample source '{src}' not found (as a path{', or as a library id' if library else '; daw.library is not available for ids'})")


class Editor:
    """Builds song samples with their edits. render_track(kind, name, first, last) -> ((2, n), key)
    is given by the renderer for `resample track|group`."""

    def __init__(self, song, render_track=None, sr=SR):
        self.song, self.sr = song, sr
        self.render_track = render_track
        self.mem: dict[str, Sample] = {}
        self._building: set = set()
        self._keys: dict | None = None    # set by render.Renderer.keys_pass: keys while the song stays as it is

    def chain_key(self, name: str) -> str:
        """Hash of the sample's source file identity and its edit chain (plus what they depend on)."""
        if self._keys is None:
            return self._chain_key_of(name)
        if name not in self._keys:
            self._keys[name] = self._chain_key_of(name)
        return self._keys[name]

    def _chain_key_of(self, name: str) -> str:
        sd = self.song.sample(name)
        parts = [EDIT_VERSION, self.sr, sd.edits]
        if sd.from_ != "resample":
            p = resolve_source(sd.from_, self.song.path)
            st = p.stat()
            parts += [str(p.resolve()).lower(), st.st_size, int(st.st_mtime)]
        for t in sd.edits:
            e = parse_edit(t)
            if e.op in ("stretch", "chop") or (e.op == "trim" and any(a[0] == "b" for a in e.args)) or e.op == "resample":
                parts.append(self.song.info.bpm)
            if e.op == "layer":
                parts.append(self.chain_key(e.args[0]))
            if e.op == "resample" and e.args[0] == "synth":
                parts += [self.song.info.genre, self.song.info.key]
            if e.op == "resample" and e.args[0] in ("track", "group") and self.render_track:
                parts.append(self.render_track(e.args[0], e.args[1], e.args[2], e.args[3], key_only=True))
        return hashlib.sha256(json.dumps(parts, default=str).encode()).hexdigest()[:24]

    def get(self, name: str) -> Sample:
        base, _, sl = name.partition(".")
        s = self._get(base)
        return s.slice(int(sl)) if sl else s

    def root(self, name: str) -> float | None:
        s = self.get(name)
        if s.root is None:
            s.root = measure_root(s.x, self.sr)
        return s.root

    def _get(self, name: str) -> Sample:
        key = self.chain_key(name)
        if key in self.mem:
            return self.mem[key]
        f = _cache_dir() / f"{name}_{key}.npz"
        if f.exists():
            d = np.load(f)
            s = Sample(d["x"], self.sr, [tuple(r) for r in d["slices"].tolist()], None, name)
            self.mem[key] = s
            return s
        if name in self._building:
            raise EditError(f"sample '{name}' depends on itself (layer or resample loop)")
        self._building.add(name)
        try:
            s = self._build(name)
        finally:
            self._building.discard(name)
        s.key = name
        tmp = f.with_suffix(".tmp.npz")
        np.savez(tmp, x=s.x, slices=np.array(s.slices, dtype=np.int64).reshape(-1, 2))
        tmp.replace(f)
        self.mem[key] = s
        return s

    def _build(self, name: str) -> Sample:
        sd = self.song.sample(name)
        sr, bpm = self.sr, self.song.tempo
        edits = [parse_edit(t) for t in sd.edits]
        if sd.from_ == "resample":
            if not edits or edits[0].op != "resample":
                raise EditError(f"samples.{name}: from = \"resample\" needs a resample edit first")
            x = None
        else:
            x = load_audio(resolve_source(sd.from_, self.song.path), sr)
        slices: list = []
        for e in edits:
            if e.op == "resample":
                x = self._resample(e)
                slices = []
                continue
            if x is None:
                raise EditError(f"samples.{name}: no audio before '{e.text}'")
            if e.op in RUST_ONLY_OPS:
                raise EditError(f"samples.{name}: '{e.text}' is an edit only the Rust editor builds: {RUST_ONLY_REFUSAL}")
            if e.op == "tune":
                r = measure_root(x, sr)
                if r is None:
                    raise EditError(f"samples.{name}: tune: no clear pitch measured, so it can't be tuned")
                x = _shift(x, e.args[0] - r, sr)
            elif e.op == "pitch":
                x = _shift(x, e.args[0], sr)
            elif e.op == "stretch":
                src = e.args[0]
                dst = e.args[1] if len(e.args) > 1 else bpm
                x = _shift(x, 0.0, sr, stretch=dst / src)   # Rubber Band factor is speed: in length / out length
            elif e.op == "trim":
                def pos(t):
                    if t[0] == "end":
                        return x.shape[1]
                    sec = t[1] if t[0] == "s" else t[1] * 60.0 / bpm
                    return int(round(sec * sr))
                a, b = pos(e.args[0]), pos(e.args[1])
                if b <= a or a >= x.shape[1]:
                    raise EditError(f"samples.{name}: '{e.text}' leaves nothing (sample is {x.shape[1] / sr:.2f} s)")
                y = np.zeros((2, b - a), np.float32)          # past the end pads with silence
                take = min(b, x.shape[1]) - a
                y[:, :take] = x[:, a:a + take]
                x = y
            elif e.op == "fade":
                t = e.args[1]
                k = min(x.shape[1], int(round((t[1] if t[0] == "s" else t[1] * 60 / bpm) * sr)))
                if k > 0:
                    ramp = np.linspace(0, 1, k, endpoint=False, dtype=np.float32) ** 2
                    x = x.copy()
                    if e.args[0] == "in":
                        x[:, :k] *= ramp
                    else:
                        x[:, -k:] *= ramp[::-1]
            elif e.op == "reverse":
                x = x[:, ::-1].copy()
                slices = []
            elif e.op == "chop":
                if e.args[0] == "beats":
                    step = int(round(e.args[1] * 60.0 / bpm * sr))
                    starts = list(range(0, x.shape[1], step))
                elif e.args[0] == "at":
                    fr = [int(round((t[1] if t[0] == "s" else t[1] * 60.0 / bpm) * sr)) for t in e.args[1]]
                    starts = sorted({0, *(f for f in fr if 0 < f < x.shape[1])})
                else:
                    starts = onsets(x, sr, e.args[1])
                ends = starts[1:] + [x.shape[1]]
                slices = [(a, b) for a, b in zip(starts, ends) if b - a > 32]
            elif e.op == "layer":
                other = self._get(e.args[0]).x
                n = max(x.shape[1], other.shape[1])
                y = np.zeros((2, n), np.float32)
                y[:, :x.shape[1]] += x * float(fxm.db2a(e.args[2]))
                y[:, :other.shape[1]] += other * float(fxm.db2a(e.args[1]))
                x = y
            elif e.op == "drive":
                g = float(fxm.db2a(e.args[0]))
                y = fxm.oversampled(lambda u: np.tanh(u * g) / g, x, os=2)
                rx, ry = math.sqrt(float((x.astype(np.float64) ** 2).mean())), math.sqrt(float((y.astype(np.float64) ** 2).mean()))
                x = (y * (rx / ry if ry > 0 else 1.0)).astype(np.float32)
            elif e.op == "normalize":
                pk = float(np.abs(x).max())
                if pk > 0:
                    x = (x * (float(fxm.db2a(e.args[0])) / pk)).astype(np.float32)
        return Sample(np.ascontiguousarray(x, np.float32), sr, slices, None, name)

    def _resample(self, e: Edit) -> np.ndarray:
        if e.args[0] == "synth":
            return render_synth(self.song, e.args[1], e.kw, self.sr)
        if self.render_track is None:
            raise EditError("resample track|group needs the renderer (render.Renderer)")
        x = self.render_track(e.args[0], e.args[1], e.args[2], e.args[3])
        return np.ascontiguousarray(x, np.float32)


def render_synth(song, part: str, kw: dict, sr=SR) -> np.ndarray:
    """One held note of a framework/sound.py Surge recipe for the song's genre, through Surge XT."""
    import tomllib
    from framework import sound
    import engine
    from .song import key_root_mode
    if not song.info.genre:
        raise EditError("synth sounds come from the genre's recipes; set the genre first: song genre=riddim")
    if not song.info.bpm:
        raise EditError("the song has no BPM yet; set it first: song bpm=140")
    if not song.info.key and "note" not in kw:
        raise EditError("the song has no key yet; set it (song key=\"F minor\") or give note=")
    gpath = MUSIC.parents[1] / "docs" / "music_research" / "genres" / f"{song.info.genre}.toml"
    genre = tomllib.loads(gpath.read_text(encoding="utf-8"))
    rng = random.Random(int(kw.get("seed", 1)))
    words = kw.get("words", "").replace(",", " ")
    spec = sound.build(genre, part, words, rng, song.info.bpm, recipe=kw.get("recipe"))
    note = note_number(kw["note"]) if "note" in kw else note_number(f"{key_root_mode(song.info.key)[0]}2")
    hold = float(kw.get("beats", 4)) * 60.0 / song.info.bpm
    k = int(note + spec.get("transpose", 0))
    ev = [(bytes([0x90, k, 100]), 0.0), (bytes([0x80, k, 0]), hold)]
    y = np.asarray(engine.plugin_render(spec, ev, hold + 1.0), np.float32)
    if y.ndim == 1:
        y = np.vstack([y, y])
    return (y[:2] * float(fxm.db2a(spec.get("gain_db", 0.0)))).astype(np.float32)


# ---------------------------------------------------------------- the note-clip instrument
SLIDE_MS = 60.0   # the slide time of a slide note (~ in note text) in a clip without glide=


def play_notes(s: Sample, root: float, events, sr=SR, glide_ms=0.0, release_ms=30.0, length=None):
    """Play a one-shot as a mono instrument. events: [(start_s, dur_s, midi, gain[, slide[, pan]])] sorted
    by start. Each note re-pitches the sample from its measured root (resampling, like a sampler). A
    note that starts at or before the previous note's end, with glide_ms > 0, slides the pitch from
    the old note to the new over glide_ms without restarting the sample (a real pitch slide); a
    slide note (slide true) always does, over glide_ms or SLIDE_MS, and holds the sound across a gap
    before it. Otherwise the new note restarts the sample and chokes the last one (3 ms fade). A
    note-off fades the voice over release_ms. midi may have a fraction (fine pitch). pan (-1 left
    to 1 right, default 0) is a balance like a track's: the far side keeps its level, the near
    side drops to 1 - |pan|; a slide or glide note sets it from its start. length: output samples
    (default: last note end + release)."""
    if not events:
        return np.zeros((2, length or 0), np.float32)
    chains, cur = [], [events[0]]
    for e in events[1:]:
        p = cur[-1]
        if (glide_ms > 0 and e[0] <= p[0] + p[1] + 1e-6) or (len(e) > 4 and e[4]):
            cur.append(e)
        else:
            chains.append(cur)
            cur = [e]
    chains.append(cur)
    rel = int(release_ms / 1000 * sr)
    end_all = int(round((events[-1][0] + events[-1][1]) * sr)) + rel
    n = length if length is not None else end_all
    out = np.zeros((2, n), np.float32)
    choke = int(0.003 * sr)
    gl = max(1, int((glide_ms if glide_ms > 0 else SLIDE_MS) / 1000 * sr))
    src = s.x
    for ci, ch in enumerate(chains):
        a = int(round(ch[0][0] * sr))
        off = int(round((ch[-1][0] + ch[-1][1]) * sr))
        b = off + rel
        if ci + 1 < len(chains):
            b = min(b, int(round(chains[ci + 1][0][0] * sr)) + choke)
        b = min(b, n)
        if b <= a:
            continue
        L = b - a
        pitch = np.full(L, float(ch[0][2]), np.float64)
        for prev, e in zip(ch[:-1], ch[1:]):
            k0 = int(round(e[0] * sr)) - a
            if k0 >= L:
                break
            k1 = min(L, k0 + gl)
            pitch[k0:k1] = prev[2] + (e[2] - prev[2]) * (np.arange(k1 - k0) + 1) / gl
            pitch[k1:] = e[2]
        pans = [e[5] if len(e) > 5 else 0.0 for e in ch]
        pan = None
        if any(pans):
            pan = np.full(L, float(pans[0]), np.float32)
            for e, pv in zip(ch[1:], pans[1:]):
                k0 = int(round(e[0] * sr)) - a
                if k0 >= L:
                    break
                pan[max(k0, 0):] = pv
        rate = 2.0 ** ((pitch - root) / 12.0)
        pos = np.concatenate([[0.0], np.cumsum(rate[:-1])])
        ok = pos < src.shape[1] - 1
        i = np.floor(np.where(ok, pos, 0)).astype(np.int64)
        f = (np.where(ok, pos, 0) - i).astype(np.float32)
        j = np.minimum(i + 1, src.shape[1] - 1)
        y = src[:, i] * (1 - f) + src[:, j] * f
        y[:, ~ok] = 0
        env = np.ones(L, np.float32)
        r0 = off - a
        if r0 < L:
            m = L - r0
            env[r0:] = np.linspace(1, 0, max(m, 1), dtype=np.float32)[:m] if rel > 0 else 0
        if ci + 1 < len(chains):
            c0 = int(round(chains[ci + 1][0][0] * sr)) - a
            if c0 < L:
                env[c0:] *= np.linspace(1, 0, L - c0, dtype=np.float32)
        att = min(L, int(0.0005 * sr))
        env[:att] *= np.linspace(0, 1, att, endpoint=False, dtype=np.float32)
        y = y * env[None] * np.float32(ch[0][3])
        if pan is not None:
            y[0] *= np.minimum(1.0, 1.0 - pan)
            y[1] *= np.minimum(1.0, 1.0 + pan)
        out[:, a:b] += y
    return out
