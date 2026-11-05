"""Growl (mid bass): the genre's bass rhythm grid as one short motif that repeats through the drop,
answered by a second bass voice (growl_answer) in a 4 bar phrase, with a fill on the last bar.
Note choice follows bass.note_choice: mostly the root and its octave, a few colour notes (b2, b3,
b5, a semitone under), at most four pitches per motif, note lengths that vary."""
from __future__ import annotations

from compose import Note, Track
from fx import Curve

from framework.roll import broke
from framework.parts.common import (apply_silence, bar_beat, energy_vel, fill_bars, fill_silence, in_range,
                                    note_log, phrase_pos, rng_for, root_pc_at, section_beats, sections_with,
                                    tail_beat, windows, chord_at)

# semitones above the root, weight (bass.note_choice)
PALETTE = [(0, 0.50), (12, 0.20), (1, 0.08), (3, 0.07), (6, 0.05), (-1, 0.05), (7, 0.05)]


def rhythm_hits(rhythm):
    """(hits [(step, char)], steps per bar, bars) for a bass rhythm grid."""
    if not rhythm:
        return [(0, "X"), (8, "X")], 16, 1
    steps = int(rhythm.get("steps", 16))
    grid = rhythm["grid"].replace(" ", "").replace("|", "")
    bars = 2 if steps == 32 else 1
    return [(i, c) for i, c in enumerate(grid) if c not in ".-"], steps // bars, bars


def make_motif(rng, rhythm, max_pitches=4, shift=0):
    """Motif over the rhythm: [(start_beats, dur_beats, semitones, accent)], len in bars."""
    hits, spb, bars = rhythm_hits(rhythm)
    step = 4.0 / spb
    total = spb * bars
    hits = [((st + shift) % total, c) for st, c in hits]
    hits.sort()
    pal = [p for p, _ in PALETTE]
    w = [x for _, x in PALETTE]
    ivs = [0] + [rng.choices(pal, weights=w)[0] for _ in hits[1:]]
    used = []
    for k, iv in enumerate(ivs):
        if iv not in used:
            if len(used) >= max_pitches:
                ivs[k] = rng.choice(used)
            else:
                used.append(iv)
    out = []
    for k, (st, c) in enumerate(hits):
        nxt = hits[k + 1][0] if k + 1 < len(hits) else total
        gap = (nxt - st) * step
        frac = rng.choice((1.0, 0.75, 0.5)) if c != "X" else rng.choice((1.0, 0.9, 0.75))
        dur = max(step * 0.9, gap * frac - 0.02)
        out.append((st * step, dur, ivs[k], c == "X"))
    return out, bars


def gap_trim(start, dur, bar_t0):
    """Leave the sixteenth before beat 3 and before the next downbeat silent."""
    end = start + dur
    for cut in (bar_t0 + 1.75, bar_t0 + 3.75):
        if start < cut < end:
            end = cut - 0.01
    return max(0.05, end - start)


def write(plan, genre, rolls, song):
    rng = rng_for(rolls, "growl")
    reg = genre.sec("bass").get("register") or {"low_midi": 28, "high_midi": 60}
    lo, hi = 40, min(60, int(reg["high_midi"]))
    rules, layers = rolls["rules"], rolls["layers"]
    answer_on = rules.get("answer_voice", True)
    idea_answer = rolls["breaks"].get("answer_voice") or ""
    last_beat_only = broke(rolls, "answer_voice", "last beat only")
    self_timbre = broke(rolls, "answer_voice", "own timbre")
    through_snare = broke(rolls, "gap_before_snare", "rolls through")
    follow4 = broke(rolls, "no_melody_in_drop", "four-note")
    half_notes = broke(rolls, "drop_variation", "half the bass")
    motifs = {}

    def motif_for(rhythm, voice):
        key = (rhythm["name"] if rhythm else "none", voice)
        if key not in motifs:
            motifs[key] = make_motif(rng, rhythm, shift=2 if voice == "answer" else 0)
            ivs = sorted({iv for _, _, iv, _ in motifs[key][0]})
            note_log(rolls, "growl", f"{voice} motif on {key[0]}: {len(motifs[key][0])} hits, intervals {ivs}")
        return motifs[key]

    call, answer = [], []
    ans_shift = rng.choice((0, 12)) if answer_on or last_beat_only else 0
    for s in sections_with(rolls, "growl"):
        e = s["energy"]
        a, b = section_beats(s)
        if s["kind"] in ("intro", "break", "outro"):
            # a bass chop in reverb: one hit every two bars
            m, _ = motif_for(s["bass_rhythm"], "call")
            for i in range(0, s["bars"], 2):
                bar = s["start_bar"] + i
                p = in_range(root_pc_at(rolls, bar), lo, hi)
                call.append(Note(bar_beat(bar), 1.5, p, energy_vel(80, e)))
            continue
        if s["kind"] == "build":
            idea = rolls["breaks"].get("drum_build") or ""
            if "bass chops" in idea:
                for k in range(s["bars"] * 4):
                    p = in_range(root_pc_at(rolls, s["start_bar"]), lo, hi)
                    call.append(Note(a + k, 0.3, p + (12 if k % 4 == 3 else 0), 70 + int(40 * k / (s["bars"] * 4))))
            elif layers.get("bass_teaser"):
                bar = s["start_bar"] + s["bars"] - 1
                m, _ = motif_for(s["bass_rhythm"], "call")
                p0 = in_range(root_pc_at(rolls, bar, True), lo, hi)
                for st, dur, iv, acc in m:
                    if st < 4.0:
                        call.append(Note(bar_beat(bar) + st, dur, p0 + iv, 76, {"teaser": True}))
                note_log(rolls, "growl", f"bass teaser in bar {bar + 1} (low-passed)")
            continue
        # drop / false drop
        fills = set(fill_bars(rolls, s))
        rhythm = s["bass_rhythm"]
        m_call, mbars = motif_for(rhythm, "call")
        ans_rhythm = rolls["bass_answer"] if mbars == 1 else rhythm
        m_ans, _ = motif_for(ans_rhythm, "answer")
        for i in range(s["bars"]):
            bar = s["start_bar"] + i
            t0 = bar_beat(bar)
            if s["kind"] == "false_drop" and i >= max(1, s["bars"] // 2):
                continue
            pos = phrase_pos(rolls, s, bar)
            if follow4:
                pc = (rolls["roots"] * 4)[(bar - s["start_bar"]) % 4]
            else:
                pc = root_pc_at(rolls, bar - pos, drop=True)
            root = in_range(pc, lo, hi - 7)
            vel = energy_vel(112, e)
            is_fill = bar in fills
            # which voice plays this bar
            if mbars == 2:
                half = (bar - s["start_bar"]) % 2
                events = [(st - 4.0 * half, d, iv, acc) for st, d, iv, acc in m_call if 4.0 * half <= st < 4.0 * (half + 1)]
                voice = "answer" if (half == 1 and answer_on) else "call"
            elif pos == 1 and (answer_on or self_timbre):
                events, voice = m_ans, ("answer" if answer_on else "call")
            else:
                events, voice = m_call, "call"
            if pos == 2 and voice == "call" and events:        # bar 3: the call with one change
                st, d, iv, acc = events[-1]
                events = events[:-1] + [(st, d, 12 if iv != 12 else 1, acc)]
            if half_notes and s.get("drop_group", 1) > 1:
                events = events[::2]
            for k, (st, d, iv, acc) in enumerate(events):
                if is_fill and st >= (2.0 if rolls["fill"] == "gunshot" else 3.0):
                    continue
                if last_beat_only and st >= 3.0:
                    continue
                dur = d if through_snare else gap_trim(t0 + st, d, t0)
                p = root + iv + (12 if (voice == "call" and self_timbre and pos == 1) else 0)
                v = vel if acc else vel - 14
                target = answer if voice == "answer" else call
                p2 = p + (ans_shift if voice == "answer" else 0)
                while p2 > hi:
                    p2 -= 12
                target.append(Note(t0 + st, dur, p2, v))
            if last_beat_only and pos == 1:
                for k, (st, d, iv, acc) in enumerate(m_ans[:3]):
                    answer.append(Note(t0 + 3.0 + k * 0.25, 0.2, min(hi, root + iv + ans_shift), vel))
            if is_fill and rolls["fill"] == "gunshot":
                # gunshot: a stutter on the octave, then a high hit that falls an octave
                for k in range(4):
                    call.append(Note(t0 + 2.0 + k * 0.25, 0.18, root + 12, vel))
                call.append(Note(t0 + 3.0, 0.12, min(67, root + 24), 124))
                call.append(Note(t0 + 3.125, 0.3, root + 12, 118))
    # final hit
    call.append(Note(tail_beat(rolls), 1.0, in_range(rolls["roots"][0], lo, hi - 7), 120))
    wins = windows(rolls, fill_silence(rolls))
    call = apply_silence(sorted(call, key=lambda x: x.start), wins)
    answer = apply_silence(sorted(answer, key=lambda x: x.start), wins)
    duck = {"source": "drums", "depth_db": 4, "attack_ms": 5, "release_ms": 80} if rules.get("sidechain", True) else None
    teaser = [x for x in call if x.opts.get("teaser")]
    for x in teaser:
        x.opts.pop("teaser", None)
    autom = {}
    if teaser:
        t_a, t_b = min(x.start for x in teaser), max(x.start + x.dur for x in teaser)
        autom["lowpass"] = Curve([(0, 18000), (t_a - 0.01, 18000), (t_a, 900), (t_b, 1400), (t_b + 0.01, 18000)], "exp")
    tracks = [Track("growl", "growl", notes=call, role="bass", level_db=0.0, duck=duck, sends={"plate": 0.06},
                    automation=autom)]
    if answer:
        tracks.append(Track("growl_answer", "growl_answer", notes=answer, role="bass", level_db=-1.0, duck=duck,
                            sends={"plate": 0.06}))
    elif not answer_on:
        note_log(rolls, "growl", f"no answer voice (rule broken: {idea_answer or 'rolled off'})")
    return tracks
