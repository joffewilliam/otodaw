"""Pad: the rolled progression as long, low, voice-led chords (harmony.voicing: MIDI 48 to 72, mostly
root position, minor triads, m7, sus2). Not in drops while the "drop is sparse" rule applies;
break ideas can put a drone under the drop or use chord stabs as the answer."""
from __future__ import annotations

from compose import Note, Track, voice

from framework.roll import broke
from framework.parts.common import (apply_silence, bar_beat, chord_at, energy_vel, note_log, phrase_pos,
                                    rng_for, sections_with, windows)


def colour(sym, kind):
    if kind == "m7" and sym.endswith("m"):
        return sym + "7"
    if kind == "sus2" and not sym.endswith(("m", "dim", "7")):
        return sym + "sus2"
    return sym


def write(plan, genre, rolls, song):
    rng = rng_for(rolls, "pad")
    kind = rng.choices(["triad", "m7", "sus2"], weights=[0.5, 0.3, 0.2])[0]
    note_log(rolls, "pad", f"chord colour {kind} (triad 50%, m7 30%, sus2 20%)")
    drone = broke(rolls, "sparse_drop", "pad hold")
    stabs = broke(rolls, "no_melody_in_drop", "chord stab")
    out, cmap, prev = [], [], None
    for s in sections_with(rolls, "pad"):
        e = s["energy"]
        drop = s["kind"] in ("drop", "false_drop")
        if drop and not (drone or stabs) and rolls["rules"].get("sparse_drop", True):
            note_log(rolls, "pad", f"left out of {s['name']} at bar {s['start_bar'] + 1}: the drop stays sparse")
            continue
        each = max(1, rolls["progression"]["bars_each"])
        i = 0
        while i < s["bars"]:
            bar = s["start_bar"] + i
            span = min(each - (bar % each), s["bars"] - i)
            sym = colour(chord_at(rolls, bar), kind)
            v = voice(sym, prev, "close", 48, 72)
            prev = v
            t = bar_beat(bar)
            if drop and stabs:
                for k in range(span):
                    if phrase_pos(rolls, s, bar + k) == 1:
                        for st in (0.75, 2.5):
                            out += [Note(t + k * 4 + st, 0.35, p, energy_vel(88, e)) for p in v]
            elif drop:
                out += [Note(t, span * 4 - 0.1, v[0], 52)]          # a single low drone note
            else:
                out += [Note(t, span * 4 - 0.05, p, energy_vel(66, e, 0.6)) for p in v]
            cmap.append((t, sym, span * 4.0))
            i += span
    song.chords = sorted(song.chords + cmap)
    notes = apply_silence(out, windows(rolls))
    return [Track("pad", "pad", notes=notes, role="pad", level_db=-13.0, sends={"plate": 0.4})]
