"""Stand-in for framework/sound.py (written elsewhere): same signature, returns catalogue instruments.

build(genre, part, words, rng, bpm) -> instrument spec (instruments.json fields). make.py uses this
only when framework.sound can't be imported or fails for a track. The picks are placeholders, not
riddim sound design: the growls are factory Surge patches with a distortion chain (track_fx).
"""
from __future__ import annotations

import copy

PICKS = {"drums": "drumkit", "sub": "surge_sub", "growl": "surge_fm_slap", "growl_answer": "surge_rubber_bass",
         "lead": "fm_piano", "pad": "surge_pad_warm", "impact": "drumkit", "riser": "surge_choir_ooh"}
WORD_PICKS = [(("choir", "voice", "ooh"), "surge_choir_ooh"), (("bell", "pluck", "fm"), "fm_piano"),
              (("pad", "strings"), "surge_pad_warm"), (("drum", "perc", "kit"), "drumkit"),
              (("sub",), "surge_sub"), (("bass", "growl"), "surge_rubber_bass")]


def pick(part: str, words: str = "") -> str:
    if part == "pad" and any(w in (words or "").lower() for w in ("choir", "ooh", "voice")):
        return "surge_choir_ooh"
    if part in PICKS:
        return PICKS[part]
    text = f"{part} {words}".lower()
    for keys, name in WORD_PICKS:
        if any(k in text for k in keys):
            return name
    return "surge_formant_lead"


def build(genre, part, words, rng, bpm):
    import catalogue
    cat = catalogue.load_catalogue()
    name = pick(part, words)
    spec = copy.deepcopy(cat[name])
    spec["_fallback"] = name
    return spec


def track_fx(part: str):
    """Pedalboard chain for fallback growls so they read as distorted mid basses, not clean patches."""
    import pedalboard as pb
    if part in ("growl", "growl_answer"):
        return [pb.HighpassFilter(110), pb.Distortion(16 if part == "growl" else 12), pb.Clipping(-6),
                pb.LowpassFilter(7000), pb.Chorus(0.6, 0.3, 7.0, 0.0, 0.25)]
    return []
