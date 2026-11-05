"""Helpers shared by the part writers: section lookup, chords per bar, silence windows, energy."""
from __future__ import annotations

import random
import zlib

from compose import Note

BEATS_PER_BAR = 4.0
GM = {"kick": 36, "rim": 37, "snare": 38, "clap": 39, "hat": 42, "open": 46, "perc": 37, "ghost_kick": 36,
      "snare_roll": 38, "crash": 49, "tom_low": 43, "tom_mid": 45, "tom_hi": 48}


def rng_for(rolls, part: str) -> random.Random:
    """Each writer gets its own stream from the song seed, so one writer changing doesn't move the
    others' draws."""
    return random.Random(rolls["seed"] * 7919 + zlib.crc32(part.encode()))


def note_log(rolls, part, line):
    rolls.setdefault("writer_log", []).append(f"{part}: {line}")


def sections_with(rolls, part):
    return [s for s in rolls["sections"] if part in s["parts"]]


def bar_beat(bar: int) -> float:
    return bar * BEATS_PER_BAR


def section_beats(s):
    return s["start_bar"] * BEATS_PER_BAR, (s["start_bar"] + s["bars"]) * BEATS_PER_BAR


def tail_beat(rolls):
    return rolls["song_bars"] * BEATS_PER_BAR


def drops_follow_chords(rolls) -> bool:
    return rolls["progression"].get("drop_follows", True)


def root_pc_at(rolls, bar: int, drop: bool = False) -> int:
    """Pitch class of the chord root at song bar `bar`. In drops the bass stays on the first chord
    unless the progression is meant for the drop (harmony.harmonic_rhythm: drops don't change)."""
    roots = rolls["roots"]
    if drop and not drops_follow_chords(rolls):
        return roots[0]
    each = max(1, rolls["progression"]["bars_each"])
    return roots[(bar // each) % len(roots)]


def chord_at(rolls, bar: int) -> str:
    each = max(1, rolls["progression"]["bars_each"])
    ch = rolls["chords"]
    return ch[(bar // each) % len(ch)]


def in_range(pc: int, lo: int, hi: int) -> int:
    """Lowest MIDI note with pitch class pc at or above lo (folded down if it passes hi)."""
    p = lo + ((pc - lo) % 12)
    while p > hi:
        p -= 12
    return p


def energy_vel(base: int, energy: float, floor: float = 0.7) -> int:
    return max(1, min(127, int(round(base * (floor + (1 - floor) * energy)))))


def windows(rolls, extra=()):
    return list(rolls.get("silence", [])) + list(extra)


def apply_silence(notes, wins):
    """Drop notes that start inside a silence window and cut notes that run into one."""
    out = []
    for x in notes:
        if any(a - 1e-6 <= x.start < b - 1e-6 for a, b in wins):
            continue
        end = x.start + x.dur
        for a, b in wins:
            if x.start < a < end:
                end = a - 0.02
        if end - x.start > 0.02:
            out.append(Note(x.start, end - x.start, x.pitch, x.vel, dict(x.opts)))
    return out


def fill_bars(rolls, s):
    """Song bars inside section s that end a phrase and take the fill."""
    out = []
    every = rolls["fill_bar"]
    for i in range(s["bars"]):
        last_of_section = i == s["bars"] - 1 and s["bars"] >= 2
        if (i + 1) % every == 0 or last_of_section:
            out.append(s["start_bar"] + i)
    return out


def fill_silence(rolls):
    """Silence windows of the 'silence_half_bar' fill (every part drops out for the last half bar)."""
    if rolls.get("fill") != "silence_half_bar":
        return []
    w = []
    for s in rolls["sections"]:
        if s["kind"] == "drop":
            for b in fill_bars(rolls, s):
                w.append((bar_beat(b) + 2.0, bar_beat(b + 1)))
    return w


def phrase_pos(rolls, s, bar):
    """Bar position inside the phrase (0-based) for song bar `bar` of section s."""
    return (bar - s["start_bar"]) % rolls["phrase_bars"]
