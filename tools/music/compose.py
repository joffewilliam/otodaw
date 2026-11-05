"""Write music as code: notes, tracks, songs, theory helpers and pattern generators.

Time is in beats (quarter notes) from the song start. A song is an optional intro followed by a
loop; the renderer plays intro + loop several times so reverb tails wrap into the loop start.
Every random choice takes a seed, so a song renders the same every time.
"""
from __future__ import annotations

import random
import re
from dataclasses import dataclass, field

import mido

# ---------------------------------------------------------------- notes and tracks
NOTE_NAMES = {"C": 0, "D": 2, "E": 4, "F": 5, "G": 7, "A": 9, "B": 11}


def n(name: str) -> int:
    """'C4' -> 60, 'F#2' -> 42, 'Bb3' -> 58."""
    m = re.fullmatch(r"([A-G])([#b]*)(-?\d)", name)
    pc = NOTE_NAMES[m.group(1)] + m.group(2).count("#") - m.group(2).count("b")
    return 12 * (int(m.group(3)) + 1) + pc


@dataclass
class Note:
    start: float          # beats
    dur: float            # beats
    pitch: int
    vel: int = 96
    # sampler-only options (ignored by plugin instruments)
    opts: dict = field(default_factory=dict)


@dataclass
class Track:
    name: str
    instrument: str                     # key in instruments.json, or "sampler"
    notes: list = field(default_factory=list)
    level_db: float = 0.0
    pan: float = 0.0                    # -1 left .. +1 right
    sends: dict = field(default_factory=dict)   # {"plate": 0.2, "room": 0.1} linear send gains
    fx: list = field(default_factory=list)      # pedalboard plugins or engine.fx callables
    role: str = ""                      # "melody", "chords", "bass", "drums", "pad" (used by lint)
    cc: list = field(default_factory=list)      # [(beat, controller, value)]
    duck: dict | None = None            # {"source": "drums", "depth_db": 6, "attack_ms": 5, "release_ms": 120}
    sampler: object = None              # engine.Sampler for instrument == "sampler"
    automation: dict = field(default_factory=dict)  # {"lowpass": Curve, ...} see engine.auto_filter

    def add(self, notes, offset: float = 0.0):
        for x in notes:
            self.notes.append(Note(x.start + offset, x.dur, x.pitch, x.vel, dict(x.opts)))
        return self

    def note(self, start, dur, pitch, vel=96, **opts):
        self.notes.append(Note(start, dur, pitch if isinstance(pitch, int) else n(pitch), vel, opts))
        return self


@dataclass
class Song:
    name: str
    bpm: float
    meter: tuple = (4, 4)
    intro_bars: int = 0
    loop_bars: int = 8
    tracks: list = field(default_factory=list)
    chords: list = field(default_factory=list)   # [(beat, "Cmaj7", beats)] for the theory lint
    seed: int = 1
    sends: dict = field(default_factory=lambda: {"plate": {"kind": "plate", "decay": 2.2, "predelay_ms": 20},
                                                 "room": {"kind": "room", "decay": 0.6, "predelay_ms": 5}})
    master: dict = field(default_factory=dict)    # overrides for engine.MASTER_DEFAULTS
    passes: int = 3                               # loop passes rendered (keeps pass 2)
    key: str = ""                                 # e.g. "E major", "C# minor"; check.py warns when the analyzer hears another
    # Instruments built for this song (same fields as instruments.json entries), keyed by the name
    # a Track uses. They join the catalogue for this render only; a name here wins over the catalogue.
    instruments: dict = field(default_factory=dict)

    @property
    def beats_per_bar(self):
        return self.meter[0] * 4 / self.meter[1]

    @property
    def intro_beats(self):
        return self.intro_bars * self.beats_per_bar

    @property
    def loop_beats(self):
        return self.loop_bars * self.beats_per_bar

    def sec(self, beats):
        return beats * 60.0 / self.bpm

    def track(self, name, instrument, **kw) -> Track:
        t = Track(name, instrument, **kw)
        self.tracks.append(t)
        return t

    def bar(self, i):
        """Beat where bar i starts (0-based, intro included)."""
        return i * self.beats_per_bar

    def loop_bar(self, i):
        return self.intro_beats + i * self.beats_per_bar

    def export_midi(self, path):
        """One MIDI file, one track per Track (intro + one loop pass), 480 ticks per beat."""
        mf = mido.MidiFile(ticks_per_beat=480)
        meta = mido.MidiTrack()
        meta.append(mido.MetaMessage("set_tempo", tempo=mido.bpm2tempo(self.bpm)))
        meta.append(mido.MetaMessage("time_signature", numerator=self.meter[0], denominator=self.meter[1]))
        if self.intro_bars:
            meta.append(mido.MetaMessage("marker", text="loop", time=int(self.intro_beats * 480)))
        mf.tracks.append(meta)
        for ch, t in enumerate(self.tracks):
            channel = 9 if t.role == "drums" else ch % 16 if ch % 16 != 9 else 15
            ev = []
            for x in t.notes:
                ev.append((round(x.start * 480), 1, mido.Message("note_on", note=x.pitch, velocity=x.vel, channel=channel)))
                ev.append((round((x.start + x.dur) * 480), 0, mido.Message("note_off", note=x.pitch, velocity=0, channel=channel)))
            ev.sort(key=lambda e: (e[0], e[1]))
            mt = mido.MidiTrack()
            mt.append(mido.MetaMessage("track_name", name=t.name))
            last = 0
            for tick, _, msg in ev:
                mt.append(msg.copy(time=max(0, tick - last)))
                last = tick
            mf.tracks.append(mt)
        mf.save(str(path))


# ---------------------------------------------------------------- theory
SCALES = {
    "major": [0, 2, 4, 5, 7, 9, 11], "ionian": [0, 2, 4, 5, 7, 9, 11],
    "dorian": [0, 2, 3, 5, 7, 9, 10], "phrygian": [0, 1, 3, 5, 7, 8, 10],
    "lydian": [0, 2, 4, 6, 7, 9, 11], "mixolydian": [0, 2, 4, 5, 7, 9, 10],
    "minor": [0, 2, 3, 5, 7, 8, 10], "aeolian": [0, 2, 3, 5, 7, 8, 10],
    "locrian": [0, 1, 3, 5, 6, 8, 10], "harmonic_minor": [0, 2, 3, 5, 7, 8, 11],
    "melodic_minor": [0, 2, 3, 5, 7, 9, 11], "major_pentatonic": [0, 2, 4, 7, 9],
    "minor_pentatonic": [0, 3, 5, 7, 10], "blues": [0, 3, 5, 6, 7, 10],
}


class Scale:
    def __init__(self, root: str | int, mode: str = "major"):
        self.root = (n(root + "4") if isinstance(root, str) else root) % 12
        self.steps = SCALES[mode]

    def degree(self, d: int, octave: int = 4) -> int:
        """Scale degree (1-based, may go past 7 or below 1) -> MIDI note."""
        i = d - 1
        o, k = divmod(i, len(self.steps))
        return 12 * (octave + 1 + o) + self.root + self.steps[k]

    def contains(self, pitch: int) -> bool:
        return (pitch - self.root) % 12 in self.steps

    def snap(self, pitch: int) -> int:
        for d in (0, -1, 1, -2, 2):
            if self.contains(pitch + d):
                return pitch + d
        return pitch


CHORD_TYPES = {
    "": [0, 4, 7], "maj": [0, 4, 7], "m": [0, 3, 7], "min": [0, 3, 7], "dim": [0, 3, 6], "aug": [0, 4, 8],
    "sus2": [0, 2, 7], "sus4": [0, 5, 7], "6": [0, 4, 7, 9], "m6": [0, 3, 7, 9],
    "7": [0, 4, 7, 10], "maj7": [0, 4, 7, 11], "m7": [0, 3, 7, 10], "m7b5": [0, 3, 6, 10],
    "dim7": [0, 3, 6, 9], "mmaj7": [0, 3, 7, 11], "7sus4": [0, 5, 7, 10],
    "9": [0, 4, 7, 10, 14], "maj9": [0, 4, 7, 11, 14], "m9": [0, 3, 7, 10, 14], "add9": [0, 4, 7, 14],
    "11": [0, 4, 7, 10, 14, 17], "m11": [0, 3, 7, 10, 14, 17], "13": [0, 4, 7, 10, 14, 21],
    "7#9": [0, 4, 7, 10, 15], "7b9": [0, 4, 7, 10, 13], "6/9": [0, 4, 7, 9, 14],
}


def parse_chord(sym: str):
    """'F#m7/C#' -> (root pc, intervals, bass pc or None)."""
    m = re.fullmatch(r"([A-G][#b]?)([^/]*)(?:/([A-G][#b]?))?", sym.strip())
    if not m:
        raise ValueError(f"bad chord symbol {sym}")
    root = n(m.group(1) + "4") % 12
    q = m.group(2)
    if q not in CHORD_TYPES:
        raise ValueError(f"unknown chord quality '{q}' in {sym}; known: {sorted(CHORD_TYPES)}")
    bass = n(m.group(3) + "4") % 12 if m.group(3) else None
    return root, CHORD_TYPES[q], bass


def chord_tones(sym: str) -> set:
    root, iv, bass = parse_chord(sym)
    s = {(root + i) % 12 for i in iv}
    if bass is not None:
        s.add(bass)
    return s


def _candidates(root, iv, style, low, high):
    pcs = [(root + i) % 12 for i in iv]
    if style == "shell":          # root-less shell: 3rd + 7th (+ top extension if any)
        third = next((root + i) % 12 for i in iv if i in (3, 4, 5, 2))
        sev = next(((root + i) % 12 for i in iv if i in (9, 10, 11)), (root + 7) % 12)
        pcs = [third, sev] + [(root + i) % 12 for i in iv if i > 12][:1]
    out = []
    # every inversion in close position, then optional drop-2 / spread
    for inv in range(len(pcs)):
        order = pcs[inv:] + pcs[:inv]
        for base in range(low - 12, high):
            if base % 12 != order[0]:
                continue
            v = [base]
            for pc in order[1:]:
                p = v[-1] + 1
                while p % 12 != pc:
                    p += 1
                v.append(p)
            if style == "drop2" and len(v) >= 4:
                v = sorted(v[:-2] + [v[-2] - 12] + v[-1:])
            elif style == "spread" and len(v) >= 3:
                v = sorted([v[0] - 12] + v[1:])
            if v[0] >= low and v[-1] <= high:
                out.append(v)
    return out


def voice(sym: str, prev: list | None = None, style: str = "close", low: int = 48, high: int = 79):
    """Chord symbol -> list of MIDI notes. style: close | drop2 | spread | shell.
    With prev, picks the inversion with the smallest total movement (smooth voice leading)."""
    root, iv, _ = parse_chord(sym)
    cands = _candidates(root, iv, style, low, high)
    widen = 0
    while not cands and widen < 12:      # no voicing fits: widen the range a little at a time
        widen += 2
        cands = _candidates(root, iv, style, low - widen, high + widen) or _candidates(root, iv, "close", low - widen, high + widen)
    if not prev:
        mid = (low + high) / 2
        return min(cands, key=lambda v: abs(sum(v) / len(v) - mid))

    def cost(v):
        a, b = sorted(prev), sorted(v)
        k = min(len(a), len(b))
        c = sum(abs(x - y) for x, y in zip(a[:k], b[:k])) + 2 * abs(len(a) - len(b))
        if len(a) == len(b) and a != b:          # penalise parallel 5ths / octaves between any two voices
            for i in range(k):
                for j in range(i + 1, k):
                    i1, i2 = (a[j] - a[i]) % 12, (b[j] - b[i]) % 12
                    if i1 == i2 and i1 in (0, 7) and a[i] != b[i] and (b[i] - a[i]) * (b[j] - a[j]) > 0:
                        c += 8
        return c
    return min(cands, key=cost)


def progression(symbols, beats_each=4.0, start=0.0, style="close", low=48, high=79, vel=80, dur=None):
    """Voice-led block chords. Returns (notes, chord_map) where chord_map feeds Song.chords."""
    out, cmap, prev = [], [], None
    t = start
    for sym in symbols:
        b = beats_each
        if isinstance(sym, tuple):
            sym, b = sym
        v = voice(sym, prev, style, low, high)
        for p in v:
            out.append(Note(t, dur or b, p, vel))
        cmap.append((t, sym, b))
        prev, t = v, t + b
    return out, cmap


# ---------------------------------------------------------------- bass helpers
def bass_line(chords, style="roots", octave=2, start=0.0, vel=100, seed=0, scale: Scale | None = None):
    """chords: [(sym, beats)]. style: roots | root5 | octaves | pumping | walking."""
    rng = random.Random(seed)
    out, t = [], start
    for i, (sym, beats) in enumerate(chords):
        root, iv, bass = parse_chord(sym)
        r = 12 * (octave + 1) + (bass if bass is not None else root)
        if style == "roots":
            out.append(Note(t, beats * 0.95, r, vel))
        elif style == "root5":
            half = beats / 2
            out += [Note(t, half * 0.9, r, vel), Note(t + half, half * 0.9, r + 7 if iv[2:3] == [7] else r + iv[-1] % 12, vel - 8)]
        elif style == "octaves":
            k = 0.0
            while k < beats - 1e-9:
                out.append(Note(t + k, 0.45, r + (12 if int(k * 2) % 2 else 0), vel - (10 if int(k * 2) % 2 else 0)))
                k += 0.5
        elif style == "pumping":
            k = 0.0
            while k < beats - 1e-9:
                out.append(Note(t + k, 0.4, r, vel if k % 1 == 0 else vel - 15))
                k += 0.5
        elif style == "walking":
            nxt_sym = chords[(i + 1) % len(chords)][0]
            nr, _, nb = parse_chord(nxt_sym)
            target = 12 * (octave + 1) + (nb if nb is not None else nr)
            if target - r > 6:
                target -= 12
            elif r - target > 6:
                target += 12
            steps = int(round(beats))
            tones = [r + i for i in iv if i < 12]
            line = [r]
            for k in range(1, steps):
                if k == steps - 1:   # chromatic approach into the next root
                    line.append(target + (-1 if target > line[-1] else 1))
                else:
                    pool = [p for p in tones + [x + 12 for x in tones] if p != line[-1]]
                    line.append(min(pool, key=lambda p: abs(p - line[-1]) + rng.random() * 3))
            for k, p in enumerate(line):
                out.append(Note(t + k, 0.9, p, vel - (0 if k == 0 else 12) + rng.randint(-4, 4)))
        else:
            raise ValueError(style)
        t += beats
    return out


# ---------------------------------------------------------------- drums
GM = {"kick": 36, "side": 37, "snare": 38, "clap": 39, "ghost": 40, "hat": 42, "pedal": 44, "open": 46,
      "tom_low": 43, "tom_mid": 45, "tom_hi": 48, "tom_floor": 41, "crash": 49, "ride": 51, "bell": 53,
      "tamb": 54, "cowbell": 56, "conga_hi": 62, "conga": 63, "tumba": 64, "shaker": 70}


def drum_pattern(grid: dict, bars=1, start=0.0, steps_per_beat=4, beats_per_bar=4, vel=100):
    """grid: {"kick": "x...x...", "snare": "....x...", "hat": "x-x-x-x-"}.
    x = hit, X = accent, g = ghost (soft), o = open hat (on the hat row), - or . = rest."""
    out = []
    step = 1.0 / steps_per_beat
    for b in range(bars):
        for name, row in grid.items():
            row = row.replace(" ", "").replace("|", "")
            for i, c in enumerate(row):
                if c in ".-":
                    continue
                key = GM["open"] if c == "o" else GM[name]
                v = {"x": vel, "X": min(127, vel + 20), "g": max(1, vel - 60), "o": vel}.get(c, vel)
                out.append(Note(start + b * beats_per_bar + i * step, step * 0.9, key, v))
    return out


def fill(kind="toms", start=0.0, beats=1.0, vel=100, seed=0):
    """Short fill: toms (16ths down the toms), snare (16th roll with crescendo), flam_crash."""
    rng = random.Random(seed)
    out, k = [], 0.0
    if kind == "toms":
        toms = [GM["tom_hi"], GM["tom_hi"], GM["tom_mid"], GM["tom_mid"], GM["tom_low"], GM["tom_low"], GM["tom_floor"], GM["tom_floor"]]
        i = 0
        while k < beats - 1e-9:
            out.append(Note(start + k, 0.2, toms[min(i, len(toms) - 1)], vel - 10 + rng.randint(-6, 6)))
            k += 0.25
            i += 1
    elif kind == "snare":
        steps = int(beats * 4)
        for i in range(steps):
            out.append(Note(start + i * 0.25, 0.2, GM["snare"], int(60 + (vel - 60) * i / max(1, steps - 1))))
    out.append(Note(start + beats, 1.0, GM["crash"], vel))
    out.append(Note(start + beats, 0.5, GM["kick"], vel))
    return out


# ---------------------------------------------------------------- feel
def swing(notes, amount=0.0, grid=0.5):
    """Delay every off-beat on `grid` (0.5 = 8ths, 0.25 = 16ths) by amount * grid / 2...
    amount 0 = straight, 1 = full triplet shuffle (2:1)."""
    out = []
    for x in notes:
        pos = x.start / grid
        if abs(pos - round(pos)) < 1e-6 and int(round(pos)) % 2 == 1:
            shift = amount * grid / 3
            out.append(Note(x.start + shift, x.dur, x.pitch, x.vel, dict(x.opts)))
        else:
            out.append(x)
    return out


def humanize(notes, seed, timing_ms=8.0, vel=6, bpm=120.0, keep_first=False):
    """Seeded random timing (ms, gaussian) and velocity offsets. Same seed -> same result."""
    rng = random.Random(seed)
    beat_ms = 60000.0 / bpm
    out = []
    for i, x in enumerate(notes):
        dt = 0.0 if (keep_first and i == 0) else rng.gauss(0, timing_ms / 2) / beat_ms
        dv = rng.randint(-vel, vel)
        out.append(Note(max(0.0, x.start + dt), x.dur, x.pitch, max(1, min(127, x.vel + dv)), dict(x.opts)))
    return out


def repeat(notes, times, every):
    return [Note(x.start + k * every, x.dur, x.pitch, x.vel, dict(x.opts)) for k in range(times) for x in notes]


def shift(notes, beats):
    return [Note(x.start + beats, x.dur, x.pitch, x.vel, dict(x.opts)) for x in notes]


def melody(spec: str, start=0.0, scale: Scale | None = None, octave=5, vel=96):
    """Compact melody text: tokens 'pitch:beats', pitch = note name ('E5'), scale degree ('3', '-2',
    '8'), or 'r' for rest. Example: 'E5:1 G5:0.5 A5:0.5 r:1 3:2'."""
    out, t = [], start
    for tok in spec.split():
        p, _, d = tok.partition(":")
        d = float(d or 1)
        if p != "r":
            if re.fullmatch(r"-?\d+", p):
                pitch = scale.degree(int(p), octave)
            else:
                pitch = n(p)
            out.append(Note(t, d * 0.95, pitch, vel))
        t += d
    return out


def keyswitch(track: Track, beat: float, key: int, vel=100):
    """Add a keyswitch note (very short) for SFZs that define sw_last ranges."""
    track.notes.append(Note(beat - 0.01 if beat > 0.01 else 0.0, 0.005, key, vel))
