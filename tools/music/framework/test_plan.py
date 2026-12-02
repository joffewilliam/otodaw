"""Fast tests for the plan parser and validation (no rendering). Covers framework/plan.py.

    python -m pytest tools/music/framework/test_plan.py -q
    python tools/music/framework/test_plan.py          (plain asserts, no pytest needed)
"""
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from compose import Scale  # noqa: E402
from framework import plan as P  # noqa: E402


def raises(fn, *a, match=""):
    try:
        fn(*a)
    except P.PlanError as e:
        assert match in str(e), f"error '{e}' does not mention '{match}'"
        return str(e)
    raise AssertionError(f"{fn.__name__}{a} did not raise PlanError")


def base(**kw):
    d = {"genre": "riddim"}
    d.update(kw)
    return d


# ---------------------------------------------------------------- note text
def test_tokens():
    assert P.parse_token("1") == (1, 0, 0)
    assert P.parse_token("b3") == (3, -1, 0)
    assert P.parse_token("#4") == (4, 1, 0)
    assert P.parse_token("1'") == (1, 0, 1)
    assert P.parse_token("5,") == (5, 0, -1)
    assert P.parse_token("b2''") == (2, -1, 2)
    assert P.parse_token("bb7,") == (7, -2, -1)
    raises(P.parse_token, "x")
    raises(P.parse_token, "0", match="start at 1")
    raises(P.parse_token, "3b")


def test_holds_and_rests():
    ev, bars = P.parse_note_text("1 . b3 . | 4 . . b3 | 1 . . . | - . . .")
    assert bars == 4
    got = [(e.start, e.dur, e.degree, e.alter) for e in ev]
    assert got == [(0.0, 2.0, 1, 0), (2.0, 2.0, 3, -1), (4.0, 3.0, 4, 0), (7.0, 1.0, 3, -1), (8.0, 4.0, 1, 0)], got


def test_hold_extends_across_bars():
    ev, _ = P.parse_note_text("1 . . . | . . . 5")
    assert [(e.start, e.dur) for e in ev] == [(0.0, 7.0), (7.0, 1.0)]


def test_bars_follow_the_song_bars_they_land_on():
    # 3/4 then 5/4: 9 steps fit a 3/4 bar, 5 a 5/4 bar; 5 doesn't fit 3/4
    lands = lambda k: (3.0, 5.0)[k]  # noqa: E731
    ev, bars = P.parse_note_text("1 . . 2 . . 3 . . | 4 5 6 7 1", bar_beats=lands)
    assert bars == 2
    assert [(e.start, e.dur) for e in ev] == [(0.0, 1.0), (1.0, 1.0), (2.0, 1.0), (3.0, 1.0), (4.0, 1.0), (5.0, 1.0), (6.0, 1.0), (7.0, 1.0)]
    raises(lambda: P.parse_note_text("1 2 3 4 5", bar_beats=lambda k: 3.0), match="bar 1 has 5 steps; it lands on a bar of 3 beats")
    # a 4/4 count in a bar it doesn't divide still reads: each step on the nearest tick
    ev, _ = P.parse_note_text(" ".join("1" if i == 16 else "-" for i in range(32)), bar_beats=lambda k: 3.0)
    assert [(round(e.start * 48, 9), round(e.dur * 48, 9)) for e in ev] == [(72.0, 5.0)]
    # 4 beats a bar reads as without bar_beats
    text = "1 . 3 - | 5 2 3 . . . . 4 ; 1 . . . | 3 . 2 ."
    assert [(e.start, e.dur) for e in P.parse_note_text(text, bar_beats=lambda k: 4.0)[0]] == [(e.start, e.dur) for e in P.parse_note_text(text)[0]]


def test_dot_after_rest_stays_rest():
    ev, _ = P.parse_note_text("- . 1 . ")
    assert [(e.start, e.dur) for e in ev] == [(2.0, 2.0)]


def test_grid_sizes():
    ev, _ = P.parse_note_text(" ".join(["1"] * 16))
    assert len(ev) == 16 and ev[1].start == 0.25 and ev[1].dur == 0.25
    ev, _ = P.parse_note_text(" ".join(["1"] * 12))           # eighth-note triplets
    assert abs(ev[1].start - 1 / 3) < 1e-9
    raises(P.parse_note_text, "1 . 3 . 5", match="5 steps")
    raises(P.parse_note_text, "1 . | | 3 .", match="bar 2")
    raises(P.parse_note_text, "", match="empty")


def test_trailing_bar_line():
    _, bars = P.parse_note_text("1 . . . |")
    assert bars == 1


def test_pitches_in_scale():
    sc = Scale("F", "minor")       # F G Ab Bb C Db Eb; b/# degrees are from the major scale (b3 = Ab)
    notes = P.notes_from_text("1 b2 b3 5 | 1' 5, 8 #4", sc, base_octave=2, vel=90)
    assert [x.pitch for x in notes] == [41, 42, 44, 48, 53, 36, 53, 47], [x.pitch for x in notes]
    assert notes[0].start == 0 and abs(notes[0].dur - 0.95) < 1e-9 and notes[0].vel == 90
    assert notes[4].start == 4.0


def test_notes_from_list():
    ns = P.notes_from_list([[0, 1, "F2", 100], [1.5, 0.5, 41]], "growl")
    assert ns[0].pitch == 41 and ns[0].vel == 100 and ns[1].vel == 96
    raises(P.notes_from_list, [[0, 1]], "growl", match="parts.growl.notes[0]")
    raises(P.notes_from_list, [[0, -1, 40]], "growl", match="dur > 0")


# ---------------------------------------------------------------- keys and chords
def test_keys():
    assert P.parse_key("F minor") == ("F", "minor")
    assert P.parse_key("F# phrygian") == ("F#", "phrygian")
    assert P.parse_key("Eb harmonic minor") == ("Eb", "harmonic_minor")
    raises(P.parse_key, "H minor")
    raises(P.parse_key, "F sad", match="unknown mode")


def test_roman():
    sc = Scale("F", "minor")
    assert P.roman_to_symbol("i", sc) == "Fm"
    assert P.roman_to_symbol("VI", sc) == "C#"           # scale degree 6 of F minor (Db, spelled C#)
    assert P.roman_to_symbol("bVI", sc) == "C#"          # accidental: from the major scale
    assert P.roman_to_symbol("bII", sc) == "F#"          # Gb spelled F#
    assert P.roman_to_symbol("VII", sc) == "Eb"
    assert P.roman_to_symbol("iv", sc) == "Bbm"
    assert P.roman_to_symbol("V7", sc) == "C7"
    assert P.parse_chords_text("i - bII | VI VII") == ["i", "bII", "VI", "VII"]
    raises(P.parse_roman, "x")


# ---------------------------------------------------------------- validation
def test_minimal_plan_defaults():
    p = P.validate(base())
    assert p["tempo"] == "roll" and p["key"] == "roll" and p["swing"] == "roll"
    assert p["seconds"] == 30 and p["break_rules"] == [] and p["parts"] == {} and "sections" not in p


def test_unknown_keys():
    raises(P.validate, base(tempoo=140), match="unknown key tempoo")
    raises(P.validate, base(sections=[{"bars": 4, "energy": 0.5, "parts": [], "enrgy": 1}]), match="sections[0]")
    raises(P.validate, base(hook={"part": "lead", "note": "1 . . ."}), match="hook: unknown key note")
    raises(P.validate, base(blend={"with": "x", "amount": 0.2, "how": 1}), match="blend")
    raises(P.validate, base(parts={"growl": {"notes": "1 . . .", "vel": 3}}), match="parts.growl")


def test_value_errors():
    raises(P.validate, {"tempo": 140}, match="genre")
    raises(P.validate, base(tempo="fast"), match="tempo")
    raises(P.validate, base(tempo=500), match="outside")
    raises(P.validate, base(key="F sad"), match="unknown mode")
    raises(P.validate, base(sections=[]), match="non-empty")
    raises(P.validate, base(sections=[{"bars": 4.5, "energy": 0.5, "parts": []}]), match="integer")
    raises(P.validate, base(sections=[{"bars": 4, "energy": 2, "parts": []}]), match="energy")
    raises(P.validate, base(sections=[{"bars": 4, "parts": []}]), match="missing energy")
    raises(P.validate, base(sections=[{"bars": 4, "energy": 0.5, "parts": [], "name": "chorus"}]), match="name")
    raises(P.validate, base(hook={"register": "very high"}), match="hook.register")
    raises(P.validate, base(hook={"notes": "1 2 3 4 5"}), match="hook.notes")
    raises(P.validate, base(hook={"chords": "i q"}), match="hook.chords")
    raises(P.validate, base(blend={"with": "dubstep", "amount": 1.5}), match="blend.amount")
    raises(P.validate, base(parts={"growl": {"notes": 3}}), match="parts.growl.notes")
    raises(P.validate, base(sounds={"growl": 3}), match="sounds")
    raises(P.validate, base(break_rules="all"), match="break_rules")


def test_full_plan():
    p = P.validate(base(mood="night", seconds=30, tempo=145, key="F minor",
                        sections=[{"bars": 4, "energy": 0.3, "parts": ["pad"], "name": "intro"},
                                  {"bars": 8, "energy": 1.0, "parts": ["drums", "growl"], "drums": "halftime_core"}],
                        hook={"notes": "1 . b3 . | 4 . . b3", "chords": "i VI"},
                        sounds={"growl": "metallic"},
                        parts={"growl": {"notes": "1 - 1' - | b2 - - -", "register": "low"}}))
    assert p["hook"]["part"] == "lead" and p["hook"]["register"] == "mid"
    assert p["sections"][1]["drums"] == "halftime_core"


def test_example_plan_file():
    f = Path(__file__).resolve().parents[1] / "songs" / "riddim_example.plan.toml"
    p = P.load(f)
    assert p["genre"] == "riddim" and p["_name"] == "riddim_example"


if __name__ == "__main__":
    tests = [v for k, v in sorted(globals().items()) if k.startswith("test_")]
    for t in tests:
        t()
    print(f"{len(tests)} tests passed")
