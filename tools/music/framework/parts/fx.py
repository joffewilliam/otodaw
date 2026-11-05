"""FX: impacts on section downbeats and the final hit (GM crash + kick boom on the impact track),
and a riser in builds (a pitched-up choir rising a semitone a beat under a high-pass sweep). The
silence before each drop is cut by every writer from rolls["silence"]."""
from __future__ import annotations

from compose import Note, Track
from fx import Curve

from framework.roll import broke
from framework.parts.common import GM, bar_beat, in_range, note_log, section_beats, sections_with, tail_beat


def write(plan, genre, rolls, song):
    layers = rolls["layers"]
    impacts, riser, hp = [], [], []
    secs = rolls["sections"]
    fx_secs = {id(s) for s in sections_with(rolls, "fx")}
    if layers.get("impacts_and_hits", True):
        for i, s in enumerate(secs):
            if i == 0 or id(s) not in fx_secs:
                continue
            t = bar_beat(s["start_bar"])
            big = s["kind"] in ("drop", "false_drop") and s.get("first_in_group")
            impacts.append(Note(t, 2.0, GM["crash"], 118 if big else 84))
            if big:
                impacts.append(Note(t, 1.0, GM["kick"], 120))
    else:
        note_log(rolls, "fx", "no impacts (layer rolled off)")
    impacts.append(Note(tail_beat(rolls), 3.0, GM["crash"], 120))
    use_riser = layers.get("riser_noise_sweep") or broke(rolls, "drum_build", "choir build")
    for s in sections_with(rolls, "fx"):
        if s["kind"] != "build" or not use_riser:
            continue
        a, b = section_beats(s)
        end = b
        for w0, w1 in rolls["silence"]:
            if a < w0 <= b:
                end = min(end, w0)
        p = in_range(rolls["scale"].root, 55, 66)
        t, k = a, 0
        while t < end - 1e-6:
            d = min(1.0, end - t)
            riser.append(Note(t, d - 0.02, p + min(k, 12), 60 + min(50, k * 4)))
            t += 1.0
            k += 1
        hp += [(a, 200.0), (end, 6000.0)]
        note_log(rolls, "fx", f"riser over bars {s['start_bar'] + 1}-{s['start_bar'] + s['bars']} (+{min(k, 12)} semitones)")
    if layers.get("reverse_vocal_or_bass"):
        note_log(rolls, "fx", "layer reverse_vocal_or_bass rolled on, but no writer makes reverse hits yet")
    tracks = [Track("impact", "impact", notes=impacts, role="fx", level_db=-7.0, sends={"plate": 0.3})]
    if riser:
        pts = [(0.0, 200.0)] + hp if hp and hp[0][0] > 0 else hp
        tracks.append(Track("riser", "riser", notes=riser, role="fx", level_db=-8.0, sends={"plate": 0.35},
                            automation={"highpass": Curve(pts, "exp")}))
    return tracks
