"""Sub: one fixed root per phrase under the mid bass, on the main bass rhythm's strong hits, held to
the next one. Lowest register of the genre's bass range (MIDI 28 to 44 for riddim)."""
from __future__ import annotations

from compose import Note, Track

from framework.roll import broke
from framework.parts.common import (apply_silence, bar_beat, energy_vel, fill_bars, fill_silence, in_range,
                                    root_pc_at, sections_with, tail_beat, windows)
from framework.parts.growl import rhythm_hits


def write(plan, genre, rolls, song):
    reg = genre.sec("bass").get("register") or {"low_midi": 28, "high_midi": 60}
    lo = int(reg["low_midi"])
    hi = min(lo + 16, int(reg["high_midi"]))
    out = []
    held = broke(rolls, "gap_before_snare", "held sub")
    for s in sections_with(rolls, "sub"):
        drop = s["kind"] in ("drop", "false_drop")
        e = s["energy"]
        fills = set(fill_bars(rolls, s))
        hits, spb, pbars = rhythm_hits(s["bass_rhythm"])
        strong = [(st, c) for st, c in hits if c == "X"] or hits[:1]
        for i in range(s["bars"]):
            bar = s["start_bar"] + i
            if s["kind"] == "false_drop" and i >= max(1, s["bars"] // 2):
                continue
            phrase_bar = bar - ((bar - s["start_bar"]) % rolls["phrase_bars"])
            p = in_range(root_pc_at(rolls, phrase_bar, drop), lo, hi)
            t0 = bar_beat(bar)
            if not drop or e < 0.5 or held:
                if i % 2 == 0 or held:
                    out.append(Note(t0, (8.0 if not held else 4.0) - 0.1, p, energy_vel(100, e)))
                continue
            sub_bar = i % pbars
            starts = [st - sub_bar * spb for st, _ in strong if sub_bar * spb <= st < (sub_bar + 1) * spb]
            if not starts:
                starts = [0]
            for k, st in enumerate(starts):
                t = t0 + st * 4.0 / spb
                end = t0 + (starts[k + 1] * 4.0 / spb if k + 1 < len(starts) else 4.0)
                if bar in fills:
                    end = min(end, t0 + 3.0)
                if rolls["rules"].get("gap_before_snare", True) and t < t0 + 2.0 < end:
                    end = t0 + 1.75
                if end - t > 0.1:
                    out.append(Note(t, end - t - 0.05, p, energy_vel(108, e)))
        if drop and s.get("first_in_group") and rolls["layers"].get("sub_drop") and out:
            first = [x for x in out if abs(x.start - bar_beat(s["start_bar"])) < 1e-6]
            for x in first:          # sub drop: the first hit of the drop rings for two beats
                x.dur, x.vel = max(x.dur, 2.0), 127
    root = in_range(rolls["roots"][0], lo, hi)
    out.append(Note(tail_beat(rolls), 3.0, root, 120))
    notes = apply_silence(sorted(out, key=lambda x: x.start), windows(rolls, fill_silence(rolls)))
    duck = {"source": "drums", "depth_db": 8, "attack_ms": 3, "release_ms": 90} if rolls["rules"].get("sidechain", True) else None
    return [Track("sub", "sub", notes=notes, role="bass", level_db=3.0, duck=duck)]
