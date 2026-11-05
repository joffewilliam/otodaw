"""Drums: the genre's weighted drum grid per section, one detail changed in later drops, fills on the
phrase's last bar, a drum-led build, hats only in the intro. GM key map (one kit track)."""
from __future__ import annotations

from compose import Note, Track, humanize, swing

from framework.roll import broke
from framework.parts.common import (GM, apply_silence, bar_beat, energy_vel, fill_bars, fill_silence, note_log,
                                    phrase_pos, rng_for, section_beats, sections_with, tail_beat, windows)

VEL = {"X": 122, "x": 100, "g": 42, "o": 92}


def grid_hits(pattern):
    """{row: [(step, char)]} plus steps per bar for a drum pattern (32-step patterns are two bars)."""
    steps = int(pattern.get("steps", 16))
    rows = {k: pattern[k] for k in ("kick", "snare", "hat") if k in pattern}
    rows.update(pattern.get("other") or {})
    hits = {}
    for name, row in rows.items():
        row = row.replace(" ", "").replace("|", "")
        hits[name] = [(i, c) for i, c in enumerate(row) if c not in ".-"]
    bars = 2 if steps == 32 else 1
    return hits, steps // bars, bars


def write(plan, genre, rolls, song):
    rng = rng_for(rolls, "drums")
    main, perc = [], []          # main = kick/snare/clap on the grid; perc = hats/rims (humanized)
    for s in sections_with(rolls, "drums"):
        kind, e = s["kind"], s["energy"]
        if kind in ("drop", "false_drop"):
            _drop(rolls, s, rng, main, perc)
        elif kind == "build":
            _build(rolls, s, main, perc)
        else:   # intro, break, outro: "no drums or only a hat"
            a, b = section_beats(s)
            if e >= 0.25:
                t = a
                while t < b - 1e-6:
                    perc.append(Note(t + 0.5, 0.1, GM["hat"], energy_vel(60, e, 0.5)))
                    t += 1.0
    # final hit
    main.append(Note(tail_beat(rolls), 0.5, GM["kick"], 124))
    sw = rolls["swing"]
    perc = humanize(swing(perc, sw, 0.25) if sw else perc, rolls["seed"] + 11, timing_ms=6, vel=8, bpm=rolls["bpm"])
    wins = windows(rolls, fill_silence(rolls))
    notes = apply_silence(sorted(main + perc, key=lambda x: x.start), wins)
    return [Track("drums", "drums", notes=notes, role="drums", level_db=-9.0, sends={"room": 0.12})]


def _drop(rolls, s, rng, main, perc):
    pat = s["drum_pattern"]
    hits, spb, pbars = grid_hits(pat)
    step = 4.0 / spb
    e = s["energy"]
    detail = s.get("drum_detail")
    trip_rule = rolls["rules"].get("triplet_perc", True)
    hat_idea = None if trip_rule else (rolls["breaks"].get("triplet_perc") or "")
    fills = set(fill_bars(rolls, s))
    answer_drum = broke(rolls, "answer_voice", "pitched drum")
    for i in range(s["bars"]):
        bar = s["start_bar"] + i
        t0 = bar_beat(bar)
        sub = i % pbars            # which bar of a two-bar pattern
        lo, hi = sub * spb, (sub + 1) * spb
        last_steps = spb // 4      # the last beat, in steps
        is_fill = bar in fills
        if s["kind"] == "false_drop" and i >= max(1, s["bars"] // 2):
            continue
        for name, row in hits.items():
            if name == "hat":
                if hat_idea and "no hats" in hat_idea:
                    continue
                if hat_idea and "straight eighth" in hat_idea:
                    continue
            for st, c in row:
                if not lo <= st < hi:
                    continue
                st -= lo
                if is_fill and st >= spb - last_steps and name in ("hat", "kick", "ghost_kick", "perc", "rim"):
                    continue              # the fill owns the last beat
                key = GM["open"] if c == "o" else GM.get(name, GM["perc"])
                v = energy_vel(VEL.get(c, 100), e)
                if name in ("hat", "rim", "perc"):
                    v = int(v * 0.6)
                n = Note(t0 + st * step, step * 0.9, key, v)
                (perc if name in ("hat", "rim", "perc") else main).append(n)
        if hat_idea and "straight eighth" in hat_idea:
            for k in range(8):
                perc.append(Note(t0 + k * 0.5, 0.1, GM["hat"], energy_vel(58, e)))
        if hat_idea and "no hats" in hat_idea:     # metal ticks instead
            for k in (1.5, 3.5):
                perc.append(Note(t0 + k, 0.08, GM["rim"], energy_vel(50, e)))
        if hat_idea and "trap-style" in hat_idea and s.get("drop_group", 1) > 1 and i % 2 == 1:
            for k in range(8):
                perc.append(Note(t0 + 3.0 + k / 8, 0.05, GM["hat"], 40 + k * 6))
        if trip_rule and spb != 12:       # triplet percussion around the snare
            for k in (2, 5, 11):
                if not is_fill or k < 9:
                    perc.append(Note(t0 + k / 3, 0.1, GM["rim"], energy_vel(rng.choice((34, 40, 48)), e)))
        if detail:
            _detail(detail, t0, spb, step, e, main, perc)
        if answer_drum and phrase_pos(rolls, s, bar) == 1:
            for k, key in ((0.75, GM["tom_hi"]), (1.5, GM["tom_mid"]), (2.75, GM["tom_low"])):
                main.append(Note(t0 + k, 0.2, key, energy_vel(96, e)))
        if is_fill:
            _fill(rolls, t0, e, main)


def _detail(detail, t0, spb, step, e, main, perc):
    if "open hat" in detail:
        perc.append(Note(t0 + 3.5, 0.3, GM["open"], energy_vel(70, e)))
    elif "ghost snare" in detail:
        main.append(Note(t0 + 1.75, 0.1, GM["snare"], 40))
    elif "kick pickup" in detail:
        main.append(Note(t0 + 2.5 + step, step * 0.9, GM["kick"], energy_vel(92, e)))
    elif "drop one hat" in detail:
        cut = [x for x in perc if t0 <= x.start < t0 + 1.0 and x.pitch == GM["hat"]]
        if cut:
            perc.remove(cut[0])


def _fill(rolls, t0, e, main):
    kind = rolls["fill"]
    if kind == "snare_roll":
        for k in range(8):                         # 16ths over the last two beats, rising
            main.append(Note(t0 + 2.0 + k * 0.25, 0.2, GM["snare"], 50 + k * 9))
    elif kind == "triplet_flick":
        for k in range(3):
            main.append(Note(t0 + 3.0 + k / 3, 0.2, GM["snare"], 70 + k * 18))
    elif kind == "gunshot":                        # the bass carries the gunshot; drums leave room
        main.append(Note(t0 + 3.0, 0.1, GM["clap"], energy_vel(90, e)))
    # silence_half_bar: nothing here, the window is cut in write()


def _build(rolls, s, main, perc):
    a, b = section_beats(s)
    e = s["energy"]
    drum_led = rolls["rules"].get("drum_build", True) or rolls["layers"].get("build_drums_amen")
    idea = rolls["breaks"].get("drum_build") or ""
    if not drum_led and ("no build" in idea or "bass chops" in idea):
        note_log(rolls, "drums", f"build at bar {s['start_bar'] + 1}: no drums (break idea: {idea})")
        return
    if not drum_led:                               # choir build: hats only, the riser leads
        t = a
        while t < b - 1e-6:
            perc.append(Note(t + 0.5, 0.1, GM["hat"], energy_vel(60, e)))
            t += 1.0
        return
    # clap every beat, then 8ths, then 16ths over the last quarter; kick on each bar
    n = s["bars"]
    for i in range(n):
        t0 = bar_beat(s["start_bar"] + i)
        main.append(Note(t0, 0.3, GM["kick"], energy_vel(100, e)))
        frac = (i + 1) / n
        rate = 1.0 if frac <= 0.5 else (0.5 if frac <= 0.75 else 0.25)
        k = 0.0
        while k < 4.0 - 1e-6:
            prog = (i * 4 + k) / (n * 4)
            main.append(Note(t0 + k, 0.15, GM["clap"], int(55 + 60 * prog)))
            k += rate
    note_log(rolls, "drums", f"build at bar {s['start_bar'] + 1}: drum-led, claps 1/4 -> 1/8 -> 1/16")
