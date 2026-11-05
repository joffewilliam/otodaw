"""Fill every plan field left as "roll" or left out, from the genre file's ranges and weighted lists.

One random.Random(seed) draws everything, in a fixed order, so a seed always gives the same song.
roll() returns (rolls, log): `rolls` is what the part writers read, `log` is a readable list of
what was drawn, from which list, with which odds.
"""
from __future__ import annotations

import math
import random
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from compose import Scale, SCALES  # noqa: E402
from framework.plan import PlanError, parse_key, parse_roman, roman_to_symbol, parse_chords_text  # noqa: E402

TAIL_S = 2.5            # the final hit rings this long after the last section


class Roller:
    def __init__(self, seed):
        self.rng = random.Random(seed)
        self.log = []

    def say(self, line):
        self.log.append(line)

    def weighted(self, what, items, label=lambda x: x.get("name", "?"), weight=lambda x: x.get("weight", 1.0)):
        ws = [max(0.0, float(weight(x))) for x in items]
        tot = sum(ws) or 1.0
        pick = self.rng.choices(items, weights=ws)[0]
        odds = ", ".join(f"{label(x)} {w / tot:.0%}" for x, w in zip(items, ws))
        self.say(f"{what}: {label(pick)}  (from {odds})")
        return pick

    def in_range(self, what, rng_spec, digits=0):
        lo, hi = float(rng_spec["min"]), float(rng_spec["max"])
        mode = float(rng_spec.get("common", (lo + hi) / 2))
        v = self.rng.triangular(lo, hi, min(max(mode, lo), hi))
        v = round(v, digits) if digits else int(round(v))
        self.say(f"{what}: {v}  (triangular {lo:g} to {hi:g}, peak {mode:g})")
        return v

    def chance(self, what, p):
        hit = self.rng.random() < p
        self.say(f"{what}: {'yes' if hit else 'no'}  (odds {p:.0%})")
        return hit


# ---------------------------------------------------------------- rules
STOP = {"a", "an", "the", "is", "are", "of", "or", "and", "to", "with", "in", "on", "by", "before", "than",
        "rather", "only", "no", "not"}


def rule_id(text: str) -> str:
    words = [w for w in re.findall(r"[a-z0-9]+", text.lower()) if w not in STOP]
    return "_".join(words[:4])


# Rule text keyword -> flag the writers read. Each flag lists the break ideas a writer implements
# (matched by keyword in the idea text).
RULE_FLAGS = [
    ("tempo 138", "tempo_range", []),
    ("one short bass motif", "one_motif", []),
    ("synthesized, distorted", "synth_bass", []),
    ("drop is sparse", "sparse_drop", ["pad hold under the drop"]),
    ("leave a gap before the snare", "gap_before_snare", ["rolls through the snare", "held sub note"]),
    ("second bass voice answers", "answer_voice", ["3 bar phrase", "changes its own timbre", "last beat only",
                                                  "pitched drum answers"]),
    ("no chord progression or melody in the drop", "no_melody_in_drop",
     ["four-note chord progression", "chord stab", "major-key"]),
    ("triplet percussion and offbeat hats", "triplet_perc", ["straight eighth-note hat", "no hats at all",
                                                            "trap-style hat roll"]),
    ("lfo rate is tempo-synced", "synced_lfo", []),
    ("ambient intro", "ambient_intro", []),
    ("drop-to-drop variation", "drop_variation", ["half the bass notes"]),
    ("kick is short", "sidechain", ["no sidechain"]),
    ("weapon-like fills", "gun_fills", ["silent bar", "snare roll"]),
    ("drum-led build", "drum_build", ["choir build", "no build", "only of bass chops"]),
    ("vocal topline", "vocal_topline", []),
    ("tempo above 150", "off_tempo", ["130 bpm"]),
]


# Layers that say the same as a rule follow the rule's roll instead of rolling twice.
LAYER_RULES = {"second_bass_voice": "answer_voice", "ambient_intro_pad": "ambient_intro",
               "build_drums_amen": "drum_build"}


def rule_flag(text):
    t = text.lower()
    for key, flag, ideas in RULE_FLAGS:
        if key in t:
            return flag, ideas
    return None, []


def match_break(name: str, rules: list) -> int:
    """Plan break_rules entry -> rule index. Accepts the rule id, 'rule_<n>' (1-based) or a piece of
    the rule text. Raises PlanError when nothing or more than one rule matches."""
    m = re.fullmatch(r"rule_(\d+)", name)
    if m and 1 <= int(m.group(1)) <= len(rules):
        return int(m.group(1)) - 1
    hits = [i for i, r in enumerate(rules) if rule_id(r["rule"]) == name]
    if not hits:
        hits = [i for i, r in enumerate(rules) if name.lower() in r["rule"].lower()]
    if len(hits) != 1:
        ids = "; ".join(f"{rule_id(r['rule'])} ({r['level']})" for r in rules)
        raise PlanError(f"break_rules '{name}' matches {len(hits)} rules; rule ids: {ids}")
    return hits[0]


def roll_rules(R: Roller, genre, plan):
    rules = (genre.sec("rules").get("list") or [])
    forced = {match_break(b, rules): b for b in plan["break_rules"]}
    flags, breaks, rows = {}, {}, []
    R.say("rules:")
    for i, r in enumerate(rules):
        rid = rule_id(r["rule"])
        flag, implemented = rule_flag(r["rule"])
        level = r.get("level", "common")
        if i in forced:
            if not r.get("breakable", True) or level == "required":
                raise PlanError(f"break_rules '{forced[i]}': rule '{rid}' is {level} and can't be broken")
            applies, why = False, "broken by the plan"
        elif level == "required":
            applies, why = True, "required"
        else:
            p = float(r.get("prob", 0.5))
            applies = R.rng.random() < p
            why = f"{level}, odds {p:.0%}"
        idea = None
        if level != "rare" and not applies:
            ideas = r.get("break_ideas") or []
            usable = [x for x in ideas if any(k in x.lower() for k in implemented)]
            if usable:
                idea = R.rng.choice(usable)
            elif ideas:
                idea = R.rng.choice(ideas)
                idea += "  [no writer does this idea yet; the rule is only left out]"
        if flag:
            flags[flag] = applies
            if idea:
                breaks[flag] = idea
        state = "applies" if applies else ("off" if level == "rare" else "broken")
        R.say(f"  {state:8s} {rid}  ({why})" + (f" -> break idea: {idea}" if idea else "")
              + ("" if flag else "  [no writer reads this rule]"))
        rows.append({"id": rid, "level": level, "applies": applies, "flag": flag, "idea": idea})
    return flags, breaks, rows


def broke(rolls, flag, keyword=""):
    """True when a rule's flag is off and (if given) its break idea mentions keyword."""
    if rolls["rules"].get(flag, True):
        return False
    return keyword.lower() in (rolls["breaks"].get(flag) or "").lower()


# ---------------------------------------------------------------- key
KEY_RE = re.compile(r"([A-G][#b]?(?:/[A-G][#b]?)*)\s+(\d+)\s*percent")
ALL_ROOTS = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"]
ENH = {"Db": "C#", "Eb": "D#", "Gb": "F#", "Ab": "G#", "Bb": "A#"}


def key_weights(text: str):
    """Genre key prose ('E/F/F#/G 55 percent, D#/G#/A 30 percent, other 15 percent') -> {root: weight}."""
    w = {}
    for group, pct in KEY_RE.findall(text or ""):
        roots = [ENH.get(r, r) for r in group.split("/")]
        for r in roots:
            w[r] = w.get(r, 0) + float(pct) / len(roots)
    m = re.search(r"other\s+(\d+)\s*percent", text or "")
    rest = [r for r in ALL_ROOTS if r not in w]
    if m and rest:
        for r in rest:
            w[r] = float(m.group(1)) / len(rest)
    return w or {r: 1.0 for r in ALL_ROOTS}


def mode_of(text: str):
    """Genre mode label -> (compose scale name, atonal flag)."""
    t = text.lower()
    if "chromatic" in t or "atonal" in t:
        return "phrygian", True
    if "harmonic" in t:
        return "harmonic_minor", False
    for name in ("phrygian", "dorian", "lydian", "mixolydian", "locrian", "major", "minor"):
        if name in t:
            return name, False
    return "minor", False


# ---------------------------------------------------------------- arrangement
def kind_of(name: str) -> str:
    n = name.lower()
    for k in ("intro", "build", "false_drop", "drop", "break", "outro"):
        if k in n:
            return k
    return "drop"


DROP_PARTS = ["drums", "sub", "growl", "fx"]
KIND_PARTS = {"intro": ["pad", "lead", "growl", "fx"], "build": ["drums", "pad", "growl", "fx"],
              "false_drop": DROP_PARTS, "drop": DROP_PARTS, "break": ["pad", "lead", "fx"], "outro": ["pad", "fx"]}
# Sections dropped first when an order is too long for the song.
CUT_ORDER = ["outro", "break", "false_drop", "build", "drop", "intro"]


def roll_sections(R: Roller, genre, plan, bar_s, rolls):
    arr = genre.sec("arrangement")
    target = max(4, int(round((plan["seconds"] - TAIL_S) / bar_s)))
    if "sections" in plan:
        secs = []
        for i, s in enumerate(plan["sections"]):
            kind = s.get("name") or infer_kind(plan["sections"], i)
            secs.append({"name": kind, "kind": kind, "bars": s["bars"], "energy": float(s["energy"]),
                         "parts": list(s["parts"]), "drums": s.get("drums", "roll"), "bass": s.get("bass", "roll")})
        R.say("sections: from the plan; kinds " + ", ".join(s["kind"] for s in secs))
        return secs
    order = R.weighted("arrangement order", arr.get("orders") or [{"order": "drop", "weight": 1}],
                       label=lambda x: x["order"])["order"]
    names = [re.sub(r"\s*\(.*?\)", "", x).strip() for x in order.split(" - ")]
    defs = {d["name"]: d for d in arr.get("sections") or []}
    secs = []
    for nm in names:
        d = defs.get(nm, {"bars": {"common": 4, "min": 2}, "energy": 5})
        b = d.get("bars", {})
        secs.append({"name": nm, "kind": kind_of(nm), "bars": int(b.get("common", 4)), "min": int(b.get("min", 1)),
                     "energy": min(1.0, float(d.get("energy", 5)) / 10.0), "drums": "roll", "bass": "roll"})
    # cut sections until the common lengths fit, keeping at least one drop
    while sum(s["bars"] for s in secs) > target * 1.6 and len(secs) > 2:
        for kind in CUT_ORDER:
            cands = [i for i, s in enumerate(secs) if s["kind"] == kind]
            if kind == "drop" and len(cands) <= 2:
                continue
            if kind == "intro" and len(secs) <= 3:
                continue
            if cands:
                cut = cands[-1]
                R.say(f"arrangement: cut {secs[cut]['name']} to fit {plan['seconds']} s")
                secs.pop(cut)
                break
        else:
            break
    # scale the bars to the target, drops at least 2 bars, everything at least 1
    tot = sum(s["bars"] for s in secs)
    for s in secs:
        s["bars"] = max(2 if s["kind"] == "drop" else 1, int(round(s["bars"] * target / tot)))
    diff = target - sum(s["bars"] for s in secs)
    drops = [s for s in secs if s["kind"] == "drop"] or secs
    k = 0
    while diff != 0 and k < 200:
        s = drops[k % len(drops)]
        if diff > 0:
            s["bars"] += 1
            diff -= 1
        elif s["bars"] > 2:
            s["bars"] -= 1
            diff += 1
        k += 1
    for s in secs:
        s["parts"] = list(KIND_PARTS.get(s["kind"], DROP_PARTS))
        s.pop("min", None)
    R.say("sections: " + ", ".join(f"{s['name']} {s['bars']} bars e{s['energy']:.1f}" for s in secs))
    return secs


def infer_kind(secs, i):
    e = secs[i]["energy"]
    if e >= 0.7:
        return "drop"
    nxt = secs[i + 1]["energy"] if i + 1 < len(secs) else 0
    if nxt >= 0.7 and e >= 0.35:
        return "build"
    if i == 0:
        return "intro"
    if i == len(secs) - 1:
        return "outro"
    return "break"


# ---------------------------------------------------------------- main
def roll(plan: dict, genre, seed: int):
    R = Roller(seed)
    R.say(f"seed {seed}, genre {genre.id}")
    for line in genre.log:
        R.say("  " + line)
    rolls = {"seed": seed}
    # rules first: the rare tempo rule changes the tempo draw
    flags, breaks, rows = roll_rules(R, genre, plan)
    rolls.update(rules=flags, breaks=breaks, rule_rows=rows)

    tempo = genre.sec("tempo")
    if plan["tempo"] != "roll":
        rolls["bpm"] = float(plan["tempo"])
        R.say(f"tempo: {rolls['bpm']:g} (plan)")
    elif flags.get("off_tempo"):
        lo, hi = tempo["bpm"]["min"], tempo["bpm"]["max"]
        rolls["bpm"] = float(R.in_range("tempo (rare rule: outside the range)", {"min": lo - 10, "max": lo - 2, "common": lo - 6}))
    else:
        rolls["bpm"] = float(R.in_range("tempo", tempo.get("bpm") or {"min": 90, "max": 130}))
    bar_s = 4 * 60.0 / rolls["bpm"]

    if plan["swing"] != "roll":
        rolls["swing"] = float(plan["swing"])
        R.say(f"swing: {rolls['swing']:g} (plan)")
    else:
        rolls["swing"] = R.in_range("swing", tempo.get("swing") or {"min": 0, "max": 0}, digits=2)

    harm = genre.sec("harmony")
    if plan["key"] != "roll":
        root, mode = parse_key(plan["key"])
        atonal = False
        R.say(f"key: {root} {mode} (plan)")
    else:
        kw = key_weights(harm.get("keys", ""))
        items = [{"name": r, "weight": w} for r, w in kw.items()]
        root = R.weighted("key root", items)["name"]
        m = R.weighted("mode", harm.get("modes") or [{"mode": "minor", "weight": 1}], label=lambda x: x["mode"])
        mode, atonal = mode_of(m["mode"])
        if atonal:
            R.say(f"  mode is atonal: scale {mode} for note choice, chromatic neighbours allowed")
    if broke(rolls, "no_melody_in_drop", "major-key") and plan["key"] == "roll":
        mode = "major"
        R.say("  break idea 'major-key melodic riddim drop': mode set to major")
    rolls.update(root=root, mode=mode, atonal=atonal, key=f"{root} {mode.replace('_', ' ')}",
                 scale=Scale(root, mode))

    # progression: plan hook chords win
    hook = plan.get("hook") or {}
    if hook.get("chords"):
        degs = parse_chords_text(hook["chords"])
        rolls["progression"] = {"degrees": degs, "bars_each": 1, "from": "plan", "drop_follows": True}
        R.say(f"progression: {' '.join(degs)}, 1 bar each (plan hook.chords)")
    else:
        pr = R.weighted("progression", harm.get("progressions") or [{"degrees": "i", "bars_each": 4, "weight": 1}],
                        label=lambda x: x["degrees"].split(" (")[0])
        degs = [d for d in re.split(r"\s*-\s*", re.sub(r"\s*\(.*?\)", "", pr["degrees"]).strip()) if d]
        # a progression noted as "not the drop bass" is for pads only; the drop bass stays on chord 1
        follows = "not the drop" not in pr.get("notes", "").lower()
        rolls["progression"] = {"degrees": degs, "bars_each": int(pr.get("bars_each", 2)), "from": "genre",
                                "drop_follows": follows}
        if not follows:
            R.say("  progression is for the intro and break pad; the drop bass stays on the first chord")
    rolls["chords"] = [roman_to_symbol(d, rolls["scale"]) for d in rolls["progression"]["degrees"]]
    if is_major(rolls["scale"]) and rolls["progression"]["from"] == "genre":
        # the genre writes its numerals for minor keys; in a major-ish mode each chord takes the
        # quality the scale gives it (i -> I in F major)
        rolls["chords"] = [diatonic(sym, rolls["scale"]) for sym in rolls["chords"]]
        R.say("  major-ish mode: chord qualities taken from the scale")
    rolls["roots"] = [(rolls["scale"].root + _offset(d, rolls["scale"])) % 12 for d in rolls["progression"]["degrees"]]
    R.say(f"  chords in {rolls['key']}: {' '.join(rolls['chords'])}")

    # layers (common/rare parts of the genre's [layers])
    layers = {}
    for L in genre.sec("layers").get("parts") or []:
        tied = LAYER_RULES.get(L["part"])
        if tied and tied in flags:      # the layer and a rule describe the same thing: the rule's roll decides
            layers[L["part"]] = flags[tied]
            R.say(f"layer {L['part']}: {'yes' if flags[tied] else 'no'}  (follows rule flag {tied})")
            continue
        layers[L["part"]] = R.chance(f"layer {L['part']} ({L.get('level', 'common')})", float(L.get("prob", 0.5)))
    rolls["layers"] = layers

    # arrangement
    secs = roll_sections(R, genre, plan, bar_s, rolls)
    bar = 0
    group, prev_drop = 0, False
    for i, s in enumerate(secs):
        s["start_bar"] = bar
        bar += s["bars"]
        if s["kind"] in ("drop", "false_drop"):
            if not prev_drop:
                group += 1
                s["first_in_group"] = True
            s["drop_group"] = group
            prev_drop = True
        else:
            prev_drop = False
    rolls["sections"] = secs
    rolls["song_bars"] = bar
    rolls["tail_bars"] = max(1, math.ceil(TAIL_S / bar_s))
    rolls["total_bars"] = bar + rolls["tail_bars"]
    R.say(f"length: {bar} bars + {rolls['tail_bars']} tail bars = {rolls['total_bars'] * bar_s:.1f} s "
          f"(plan asks {plan['seconds']} s)")

    # drum patterns: one main pattern; each later drop section changes one detail
    drums = genre.sec("drums")
    pats = drums.get("patterns") or []
    by_name = {p["name"]: p for p in pats}
    main = R.weighted("drum pattern (main)", pats) if pats else None
    rolls["drum_main"] = main
    details = ["add open hat on the last offbeat", "add ghost snare before beat 3", "add a kick pickup",
               "drop one hat"]
    for s in secs:
        if s["drums"] != "roll":
            if s["drums"] not in by_name:
                raise PlanError(f"section drums '{s['drums']}' is not a drum pattern; known: {', '.join(by_name)}")
            s["drum_pattern"] = by_name[s["drums"]]
        else:
            s["drum_pattern"] = main
        s["drum_detail"] = None
        if s["kind"] == "drop" and not (s.get("first_in_group") and s.get("drop_group") == 1):
            s["drum_detail"] = R.rng.choice(details)
            R.say(f"drum detail for {s['name']} at bar {s['start_bar'] + 1}: {s['drum_detail']}  (one of {len(details)}, even odds)")

    # bass rhythm: main motif, answer voice, drop-2 variant. Triplet drums pull toward triplet bass.
    rh = (genre.sec("bass").get("rhythm") or [])
    trip = main is not None and main.get("steps") == 12

    def bw(x):
        w = x.get("weight", 1.0)
        if trip:
            w *= 3.0 if x.get("steps") == 12 else 0.6
        return w
    rolls["bass_main"] = R.weighted("bass rhythm (main)" + (" [triplet drums: 12-step rhythms x3]" if trip else ""),
                                    rh, weight=bw) if rh else None
    rest = [x for x in rh if x is not rolls["bass_main"] and x.get("steps") in (12, 16)]
    rolls["bass_answer"] = R.weighted("bass rhythm (answer voice)", rest, weight=bw) if rest else rolls["bass_main"]
    rest2 = [x for x in rest if x is not rolls["bass_answer"]] or rest
    rolls["bass_alt"] = R.weighted("bass rhythm (second drop)", rest2, weight=bw) if rest2 else rolls["bass_main"]
    bass_by_name = {x["name"]: x for x in rh}
    for s in secs:
        if s["bass"] != "roll":
            if s["bass"] not in bass_by_name:
                raise PlanError(f"section bass '{s['bass']}' is not a bass rhythm; known: {', '.join(bass_by_name)}")
            s["bass_rhythm"] = bass_by_name[s["bass"]]
        elif s.get("drop_group", 1) > 1 and flags.get("drop_variation", True):
            s["bass_rhythm"] = rolls["bass_alt"]
        else:
            s["bass_rhythm"] = rolls["bass_main"]

    # phrase, fills, gap before drops
    rolls["phrase_bars"] = 3 if broke(rolls, "answer_voice", "3 bar") else 4
    fills = ["snare_roll", "triplet_flick", "silence_half_bar"]
    if flags.get("gun_fills"):
        fills = ["gunshot"] + fills
    elif broke(rolls, "gun_fills", "silent bar"):
        fills = ["silence_half_bar"]
    elif broke(rolls, "gun_fills", "snare roll"):
        fills = ["snare_roll"]
    rolls["fill"] = R.weighted("fill on the last bar of each phrase", [{"name": f, "weight": 2 if f == "gunshot" else 1} for f in fills])["name"]
    rolls["fill_bar"] = R.rng.choice([rolls["phrase_bars"]] * 3 + [rolls["phrase_bars"] * 2])
    R.say(f"fill every {rolls['fill_bar']} bars (phrase {rolls['phrase_bars']} bars; one in four songs fills every second phrase)")
    gaps = [{"name": "1 beat", "beats": 1.0, "weight": 0.3}, {"name": "2 beats", "beats": 2.0, "weight": 0.4},
            {"name": "1 bar", "beats": 4.0, "weight": 0.3}]
    rolls["gap_beats"] = R.weighted("silence before each drop", gaps)["beats"]
    silence = []
    for i, s in enumerate(secs):
        start = s["start_bar"] * 4.0
        if s["kind"] in ("drop", "false_drop") and s.get("first_in_group") and i > 0:
            prev = secs[i - 1]
            g = min(rolls["gap_beats"], prev["bars"] * 2.0)
            silence.append((start - g, start))
        if s["kind"] == "false_drop":
            half = max(1, s["bars"] // 2) * 4.0
            silence.append((start + half, start + s["bars"] * 4.0))
    rolls["silence"] = silence
    if silence:
        R.say("silence: " + ", ".join(f"beats {a:g}-{b:g}" for a, b in silence))

    # hook register: plan register, kept away from the high bright pluck
    mel = genre.sec("melody").get("register") or {"low_midi": 48, "high_midi": 76}
    reg = hook.get("register", "mid")
    lo, hi = int(mel["low_midi"]), int(mel["high_midi"])
    third = (hi - lo) / 3
    span = {"low": (lo, lo + 2 * third), "mid": (lo + third * 0.5, lo + third * 2.5), "high": (lo + third, hi)}[reg]
    cap = min(hi, 72)          # always: README steers every genre away from the high bright "do do dooo" hook
    rolls["hook_range"] = (int(span[0]), int(min(span[1], cap)))
    R.say(f"hook register {reg}: MIDI {rolls['hook_range'][0]}-{rolls['hook_range'][1]} (genre melody {lo}-{hi}, capped at 72)")
    return rolls, R.log


def is_major(scale) -> bool:
    return scale.contains(scale.root + 4) and not scale.contains(scale.root + 3)


def diatonic(sym, scale):
    from compose import parse_chord
    from framework.plan import PC_NAMES
    root, iv, _ = parse_chord(sym)
    if 3 in iv[:2] or 4 in iv[:2]:
        major3 = scale.contains(root + 4) or not scale.contains(root + 3)
        return PC_NAMES[root] + ("" if major3 else "m")
    return sym


def _offset(numeral, scale):
    from framework.plan import MAJOR_STEPS
    deg, alter, _, explicit = parse_roman(numeral)
    if explicit:
        return MAJOR_STEPS[deg - 1] + alter
    return scale.steps[(deg - 1) % len(scale.steps)]
