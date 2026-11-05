"""Lead: writes a hook only when the plan has none (a plan hook becomes a hand-written part in make.py).
Follows [melody]: few pitches (root, b3, 4, 5, b5, b2), descending or hovering, 1 to 4 notes a bar
held 1 to 4 beats, a 1-2 bar motif repeated then answered a step lower. Kept inside the plan's
register and under MIDI 72, so it never becomes the high bright pluck hook. Left out of drops while
the genre's "no melody in the drop" rule applies."""
from __future__ import annotations

from compose import Note, Track

from framework.roll import broke
from framework.parts.common import (apply_silence, bar_beat, energy_vel, note_log, rng_for, sections_with,
                                    windows)

PCS = [0, 3, 7, 5, 1, 6]          # root, b3, 5, 4, b2, b5 (melody.scale_use)
PCS_MAJOR = [0, 4, 7, 5, 2, 9]    # the same few-note palette for a major-ish mode
BAR_RHYTHMS = [[(0, 3), (3, 1)], [(0, 2), (2, 2)], [(0, 4)], [(0, 1.5), (1.5, 2.5)], [(1, 3)],
               [(0, 2), (2.667, 1.333)], [(0, 1), (1, 3)]]


def make_hook(rng, root_pc, lo, hi, pcs=PCS):
    """Two-bar motif [(start, dur, pitch)] plus its answer a scale step lower."""
    cands = sorted(p for p in range(lo, hi + 1) if (p - root_pc) % 12 in pcs)
    upper = [p for p in cands if p >= (lo + hi) / 2] or cands
    p = rng.choice(upper[:4])
    motif, same = [], 0
    for b in range(2):
        for st, d in rng.choice(BAR_RHYTHMS):
            motif.append((b * 4 + st, d, p))
            r = rng.random()
            i = cands.index(p)
            if (r < 0.6 or same >= 1) and i > 0:
                p, same = cands[i - 1], 0              # step down (never three of the same in a row)
            elif r > 0.85 and i + 1 < len(cands):
                p, same = cands[i + 1], 0
            else:
                same += 1
    lower = {c: cands[max(0, cands.index(c) - 1)] for c in cands}
    answer = [(st, d, lower[x]) for st, d, x in motif]
    answer[-1] = (answer[-1][0], answer[-1][1], min(cands, key=lambda c: abs(c - (lo + 12 + root_pc % 12))))
    return motif, answer


def write(plan, genre, rolls, song):
    rng = rng_for(rolls, "lead")
    lo, hi = rolls["hook_range"]
    no_drop = rolls["rules"].get("no_melody_in_drop", True) and not broke(rolls, "no_melody_in_drop", "major-key")
    sc = rolls["scale"]
    pcs = PCS if not sc.contains(sc.root + 4) or sc.contains(sc.root + 3) else PCS_MAJOR
    motif, answer = make_hook(rng, sc.root, lo, hi, pcs)
    note_log(rolls, "lead", f"hook written by the framework in MIDI {lo}-{hi}: "
             + " ".join(str(p) for _, _, p in motif) + " / answer " + " ".join(str(p) for _, _, p in answer))
    out = []
    for s in sections_with(rolls, "lead"):
        if s["kind"] in ("drop", "false_drop") and no_drop:
            note_log(rolls, "lead", f"left out of {s['name']} at bar {s['start_bar'] + 1}: the genre's no-melody-in-the-drop rule applies")
            continue
        e = s["energy"]
        for i in range(0, s["bars"], 2):
            cyc = (i // 2) % 4
            phrase = answer if cyc == 3 else motif
            for st, d, p in phrase:
                t = bar_beat(s["start_bar"] + i) + st
                if t < bar_beat(s["start_bar"] + s["bars"]) - 1e-6:
                    end = min(t + d * 0.95, bar_beat(s["start_bar"] + s["bars"]))
                    out.append(Note(t, end - t, p, energy_vel(84, e, 0.6)))
    notes = apply_silence(out, windows(rolls))
    return [Track("lead", "lead", notes=notes, role="melody", level_db=-2.0, sends={"plate": 0.3})]
